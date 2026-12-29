//! Persistent App Server threads. Only the binding and UI transcript live in the bot workspace.
mod server;
use server::Server;
pub(crate) use server::configure;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use async_channel::Sender;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::MAX_STEPS;
use super::models::Ready;
use super::runtime::Update;
use super::tool_preview::{self, Content};
use super::tools::{Call, ToolDef};
use crate::store::{read_json, write_json};

const SHELL_TOOLS: [&str; 2] = ["exec_command", "write_stdin"];

pub(super) struct Request {
    pub shell: Option<Value>,
    pub ready: Ready,
    pub prompt: String,
    pub text: String,
    pub tools: Vec<ToolDef>,
    pub calls: Sender<Call>,
    pub events: UnboundedSender<Update>,
    pub cancel: CancellationToken,
}

#[derive(Serialize, Deserialize)]
struct Binding {
    thread_id: String,
    provider: String,
}

impl Binding {
    fn load(root: &Path) -> Result<Option<Self>> {
        let path = root.join("codex/thread.json");
        ensure!(!root.is_symlink() && !root.join("codex").is_symlink() && !path.is_symlink(), "助手会话路径不能是符号链接");
        read_json(&path)
    }

    async fn verify(&self, server: &Server, root: &Path) -> Result<()> {
        let result = server.rpc("thread/read", json!({"threadId":self.thread_id})).await?;
        ensure!(result["thread"]["id"] == self.thread_id && Path::new(field(&result["thread"], "cwd")?) == root, "会话不属于当前助手");
        Ok(())
    }

    async fn remove(&self, server: &Server, root: &Path) -> Result<()> {
        self.verify(server, root).await?;
        server.rpc("thread/delete", json!({"threadId":self.thread_id})).await?;
        std::fs::remove_file(root.join("codex/thread.json"))?;
        Ok(())
    }
}

pub(crate) fn forget(root: &Path) -> Result<()> {
    if let Some(binding) = Binding::load(root)? {
        let root = root.canonicalize()?;
        super::models::RUNTIME.block_on(async {
            timeout(Duration::from_secs(3), async {
                let server = server::shared().await?;
                binding.remove(&server, &root).await
            })
            .await
            .context("清理会话超时，请重试")?
        })?;
    }
    Ok(())
}

// App Server can issue dynamic tool RPCs concurrently and out of order.
// The bridge observes model order before dispatch. Join both streams by call ID.
#[derive(Default)]
struct Calls {
    order: VecDeque<String>,
    pending: HashMap<String, Value>,
    seen: HashSet<String>,
}

impl Calls {
    fn record(&mut self, id: &str, native: bool) -> Result<()> {
        ensure!(self.seen.insert(id.to_owned()), "Codex 重复请求同一步操作，已停止");
        ensure!(self.seen.len() <= MAX_STEPS, "已连续操作 {MAX_STEPS} 步，先停下来。发“继续”可以接着做");
        // Native commands run inside Codex and never produce an item/tool/call RPC.
        if !native {
            self.order.push_back(id.to_owned());
        }
        Ok(())
    }

    fn enqueue(&mut self, msg: Value) -> Result<()> {
        let id = field(&msg["params"], "callId")?.to_owned();
        ensure!(!self.seen.contains(&id) || self.order.contains(&id), "Codex 重复发送工具请求");
        ensure!(self.pending.len() < MAX_STEPS && self.pending.insert(id, msg).is_none(), "Codex 工具请求异常");
        Ok(())
    }

    fn next(&mut self) -> Option<Value> {
        let msg = self.pending.remove(self.order.front()?)?;
        self.order.pop_front();
        Some(msg)
    }
}

fn field<'a>(object: &'a Value, key: &str) -> Result<&'a str> {
    object[key].as_str().filter(|s| !s.is_empty()).with_context(|| format!("Codex 缺少 {key}"))
}

impl Request {
    async fn thread(&self, server: &Server, root: &Path, probe: bool) -> Result<String> {
        let mut params = json!({
            "baseInstructions":self.prompt,"model":self.ready.model.id,"cwd":root,
            "modelProvider":"grimaud","sandbox":"read-only","approvalPolicy":"never"
        });
        if let Some(env) = &self.shell {
            params["sandbox"] = json!("workspace-write");
            params["config"] = json!({
                "features.shell_tool": true,
                "features.unified_exec": true,
                "sandbox_workspace_write.network_access": true,
                "sandbox_workspace_write.exclude_tmpdir_env_var": true,
                "shell_environment_policy.exclude": ["GRIMAUD_MODEL_KEY", "CODEX_HOME"],
                "allow_login_shell": false,
                "shell_environment_policy.set": env
            });
        }
        if let Some(size) = self.ready.model.context_window {
            params["config"]["model_context_window"] = json!(size);
        }
        if !probe && let Some(binding) = Binding::load(root)? {
            if binding.provider == self.ready.scope {
                if server.active(&binding.thread_id, root) {
                    return Ok(binding.thread_id);
                }
                binding.verify(server, root).await?;
                params["threadId"] = json!(binding.thread_id);
                params["excludeTurns"] = json!(true);
                let result = server.rpc("thread/resume", params).await?;
                ensure!(
                    result["thread"]["id"] == binding.thread_id && Path::new(field(&result["thread"], "cwd")?) == root,
                    "恢复了错误的会话"
                );
                server.remember(&binding.thread_id, root);
                return Ok(binding.thread_id);
            }
            binding.remove(server, root).await?;
        }
        params["dynamicTools"] = Value::Array(
            self.tools
                .iter()
                .map(|def| {
                    json!({
                        "type":"function","name":def.name,"description":def.description,"inputSchema":def.schema
                    })
                })
                .collect(),
        );
        params["ephemeral"] = json!(probe);
        let started = server.rpc("thread/start", params).await?;
        let thread = field(&started["thread"], "id")?.to_owned();
        if !probe {
            let binding = Binding { thread_id: thread.clone(), provider: self.ready.scope.clone() };
            if let Err(error) = write_json(&root.join("codex/thread.json"), &binding) {
                let _ = server.rpc("thread/delete", json!({"threadId":thread})).await;
                return Err(error);
            }
            server.remember(&thread, root);
        }
        Ok(thread)
    }

    pub async fn run(self, root: &Path, probe: bool) -> Result<()> {
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        let result = self.drive(&root.canonicalize()?, probe).await;
        result.map_err(|e| {
            let message = format!("{e:#}");
            let safe = if self.ready.key.is_empty() { message } else { message.replace(&self.ready.key, "[已隐藏]") };
            anyhow::anyhow!("{}", tool_preview::redact(&safe))
        })
    }

    fn allowed(&self, def: &ToolDef) -> bool {
        !def.needs_vision || self.ready.model.vision.unwrap_or(false)
    }

    async fn drive(&self, root: &Path, probe: bool) -> Result<()> {
        let server = server::shared().await?;
        // A new thread can otherwise inherit an empty cached catalog for the same cwd.
        if !probe {
            server.rpc("skills/list", json!({"cwds":[root],"forceReload":true})).await?;
        }
        let thread = self.thread(&server, root, probe).await?;
        let mut sub = server.subscribe(&thread)?;
        let mut names: Vec<_> = self.tools.iter().filter(|d| self.allowed(d)).map(|d| d.name).collect();
        if self.shell.is_some() {
            names.extend(SHELL_TOOLS);
        }
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        let mut route = server.bridge.register(&thread, &self.ready, names)?;
        let started = server
            .rpc(
                "turn/start",
                json!({
                    "threadId":thread,"model":self.ready.model.id,"effort":self.ready.effort,
                    "input":[{"type":"text","text":self.text}]
                }),
            )
            .await?;
        let turn = field(&started["turn"], "id")?;
        route.bind(turn);
        let result = self.events(&server, &mut sub, &mut route, turn).await;
        drop(route);
        if result.is_err() || self.cancel.is_cancelled() {
            let _ = timeout(Duration::from_millis(700), server.rpc("turn/interrupt", json!({"threadId":thread,"turnId":turn}))).await;
        }
        if probe {
            let _ = server.rpc("thread/unsubscribe", json!({"threadId":thread})).await;
        }
        result
    }

    async fn events(&self, server: &Server, sub: &mut server::Subscription, route: &mut super::bridge::Turn, turn: &str) -> Result<()> {
        let mut calls = Calls::default();
        let mut has_answer = false;
        loop {
            if let Some(msg) = calls.next() {
                let params = &msg["params"];
                let key = format!("{turn}:{}", field(params, "callId")?);
                let result = tokio::select! {
                    biased;
                    _=self.cancel.cancelled()=>return Ok(()),
                    result=self.call(params,key,route)=>result?,
                };
                server.send(json!({"id":msg["id"],"result":result}))?;
                has_answer = false;
                continue;
            }
            let msg = tokio::select! {
                biased;
                _=self.cancel.cancelled()=>return Ok(()),
                Some((id, name)) = route.orders.recv() => {
                    let native = self.shell.is_some() && SHELL_TOOLS.contains(&name.as_str());
                    ensure!(native || self.tools.iter().any(|d| d.name == name && self.allowed(d)), "当前助手未开放工具 {name}");
                    calls.record(&id, native)?;
                    continue;
                }
                msg = timeout(Duration::from_secs(360), sub.events.recv()) => msg.context("等待 Codex 回复超时")?.context("Codex 连接中断")?,
            };
            let method = msg["method"].as_str().unwrap_or_default();
            let p = &msg["params"];
            if let Some(id) = msg.get("id") {
                if method != "item/tool/call" || p["turnId"] != turn || !p["namespace"].is_null() {
                    server.send(json!({"id":id,"error":{"code":-32601,"message":"Grimaud 未授权此操作"}}))?;
                    continue;
                }
                calls.enqueue(msg)?;
                continue;
            }
            match method {
                "item/started" | "item/completed" if self.shell.is_some() && p["turnId"] == turn && p["item"]["type"] == "commandExecution" => {
                    let item = &p["item"];
                    let key = format!("{turn}:{}", field(item, "id")?);
                    if method == "item/started" {
                        has_answer = false;
                        self.events.send(Update::Start(key, "exec_command", json!({"text":item["command"]}))).ok();
                    } else {
                        let output = item["aggregatedOutput"].as_str().unwrap_or_default();
                        let status = item["exitCode"].as_i64().map(|code| format!("退出码 {code}")).unwrap_or_else(|| "命令结束".into());
                        let preview =
                            tool_preview::render(&[Content::Text { text: format!("{status}\n{output}") }], item["status"] != "completed");
                        self.events.send(Update::Result(key, preview)).ok();
                    }
                }
                "item/agentMessage/delta" if p["turnId"] == turn => {
                    if let Some(text) = p["delta"].as_str() {
                        self.events.send(Update::Delta(text.into())).ok();
                    }
                }
                "item/completed" if p["turnId"] == turn && p["item"]["type"] == "agentMessage" => {
                    let text = p["item"]["text"].as_str().unwrap_or_default();
                    has_answer = !text.trim().is_empty();

                    self.events.send(Update::Text(text.into())).ok();
                }
                "turn/completed" if p["turn"]["id"] == turn => {
                    let state = &p["turn"];
                    ensure!(state["status"] == "completed", "{}", state["error"]["message"].as_str().unwrap_or("Codex 任务中断"));
                    ensure!(calls.pending.is_empty() && calls.order.is_empty(), "Codex 工具调用没有完成");
                    ensure!(has_answer, "Codex 没有返回文字");
                    return Ok(());
                }
                _ => {}
            }
        }
    }

    async fn call(&self, params: &Value, key: String, route: &super::bridge::Turn) -> Result<Value> {
        let name = field(params, "tool")?;
        let def = self.tools.iter().find(|t| t.name == name && self.allowed(t)).context("Codex 请求了当前应用未开放的工具")?;
        let args = params["arguments"].clone();
        ensure!(args.is_object(), "工具参数格式错误");
        self.events.send(Update::Start(key.clone(), def.name, args.clone())).ok();
        let (reply, answer) = async_channel::bounded(1);
        self.calls.send(Call { name: def.name, args, reply }).await.context("工具已停止")?;
        let result = answer.recv().await.context("工具已停止")?;
        let success = result.is_ok();
        let output = result.unwrap_or_else(Into::into);
        let mut content = Vec::new();
        let mut preview = Vec::new();
        if !output.text.is_empty() || output.image.is_none() {
            let text = if output.text.is_empty() { "完成".into() } else { output.text };
            content.push(json!({"type":"inputText","text":text}));
            preview.push(Content::Text { text });
        }
        if let Some(image) = output.image {
            ensure!(self.ready.model.vision.unwrap_or(false), "当前模型不支持图片");
            content.push(json!({"type":"inputText","text":route.image(format!("data:{};base64,{}",image.mime_type,image.data))}));
            preview.push(Content::Image);
        }
        let summary = tool_preview::render(&preview, !success);
        self.events.send(Update::Result(key, summary)).ok();
        Ok(json!({"success":success,"contentItems":content}))
    }
}

pub(super) async fn probe(ready: Ready) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (calls, incoming) = async_channel::bounded(1);
    let (events, _) = tokio::sync::mpsc::unbounded_channel();
    let request = Request {
        shell: None,
        ready,
        tools: vec![ToolDef::new("grimaud_probe", "测试工具连接，返回 OK。", json!({}), &[])],
        prompt: "先调用一次 grimaud_probe，再原样回复工具返回的文字。".into(),
        text: "请调用 grimaud_probe 测试连接。".into(),
        events,
        calls,
        cancel: CancellationToken::new(),
    };
    let test = async {
        let run = request.run(dir.path(), true);
        tokio::pin!(run);
        tokio::select! {
            biased;
            result = &mut run => {
                result?;
                bail!("模型没有按要求调用测试工具，请选择支持工具的模型")
            }
            call = incoming.recv() => {
                let call = call?;
                incoming.close();
                call.reply.send(Ok(String::from("OK").into())).await.map_err(|_| anyhow::anyhow!("测试工具已停止"))?;
                run.await
            }
        }
    };
    timeout(Duration::from_secs(60), test).await.context("一分钟没有回复")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_order_wins_over_concurrent_rpc_delivery() {
        let mut calls = Calls::default();
        let request = |id| json!({"params":{"callId":id}});
        calls.record("read", false).unwrap();
        calls.record("shell", true).unwrap();
        calls.record("write", false).unwrap();
        calls.enqueue(request("write")).unwrap();
        assert!(calls.next().is_none());
        calls.enqueue(request("read")).unwrap();
        assert_eq!(calls.next(), Some(request("read")));
        assert_eq!(calls.next(), Some(request("write")));
        assert!(calls.record("write", false).is_err());
        assert!(calls.enqueue(request("read")).is_err());
        calls.enqueue(request("late")).unwrap();
        assert!(calls.next().is_none());
        calls.record("late", false).unwrap();
        assert_eq!(calls.next(), Some(request("late")));
    }

    #[test]
    fn an_over_budget_batch_cannot_run_extra_tools() {
        let mut calls = Calls::default();
        for n in 0..MAX_STEPS {
            calls.record(&n.to_string(), n % 2 == 0).unwrap();
        }
        assert!(calls.record("extra", false).is_err());
        assert_eq!(calls.order.len(), MAX_STEPS / 2);
    }
}
