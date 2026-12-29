//! App Server v2 over private stdio. One process serves one turn, so an unresponsive
//! tool, a cancelled turn or a changed credential cannot affect another assistant.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use async_channel::Sender;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::MAX_STEPS;
use super::models::Ready;
use super::tool_preview::{self, Content};
use super::tools::{Call, ToolDef};
use crate::store::{read_json, write_json};

pub(super) enum Update {
    Delta(String),
    Text(String),
    Start(String, &'static str, Value),
    Result(String, String),
}

pub(super) struct Request {
    pub ready: Ready,
    pub prompt: String,
    pub text: String,
    pub tools: Vec<ToolDef>,
    pub calls: Sender<Call>,
    pub events: UnboundedSender<Update>,
    pub cancel: CancellationToken,
}

// Keep only completed actions. App Server rollouts also retain raw screenshots,
// so each task uses an ephemeral thread and restores our bounded history instead.
#[derive(Serialize, Deserialize)]
struct Session {
    provider: String,
    turns: VecDeque<Vec<Value>>,
}

impl Session {
    fn load(path: &Path, provider: &str) -> Result<Self> {
        Ok(read_json::<Option<Self>>(path)?
            .filter(|s| s.provider == provider)
            .unwrap_or_else(|| Self { provider: provider.to_owned(), turns: VecDeque::new() }))
    }

    fn trim(&mut self, bytes: usize) {
        // A long sequence of tool results should not evict the last exchange.
        if let Some(last) = self.turns.back_mut() {
            if serde_json::to_vec(last).is_ok_and(|turn| turn.len() > bytes) {
                last.retain(|item| item["type"] == "message");
            }
        }
        let mut remaining = bytes;
        let mut keep = 0;
        for turn in self.turns.iter().rev() {
            let Ok(json) = serde_json::to_vec(turn) else { break };
            let Some(left) = remaining.checked_sub(json.len()) else { break };
            remaining = left;
            keep += 1;
        }
        self.turns.drain(..self.turns.len() - keep);
    }
}

fn message(role: &str, text: &str) -> Value {
    let kind = if role == "user" { "input_text" } else { "output_text" };
    json!({"type":"message","role":role,"content":[{"type":kind,"text":text}]})
}

// App Server can issue dynamic tool RPCs concurrently and out of order.
// The raw function calls arrive in model order. Join both streams by call ID.
#[derive(Default)]
struct Calls {
    order: VecDeque<String>,
    pending: HashMap<String, Value>,
    seen: HashSet<String>,
}

impl Calls {
    fn record(&mut self, id: &str) -> Result<()> {
        ensure!(self.seen.insert(id.to_owned()), "Codex 重复请求同一步操作，已停止");
        ensure!(self.seen.len() <= MAX_STEPS, "已连续操作 {MAX_STEPS} 步，先停下来。发“继续”可以接着做");
        self.order.push_back(id.to_owned());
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

struct Server {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    next_id: u64,
}

fn executable() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("找不到程序目录")?;
    if dir.ends_with("Contents/MacOS") {
        return Ok(dir.join("codex"));
    }
    Ok(std::env::var_os("GRIMAUD_CODEX_BIN").map(PathBuf::from).unwrap_or_else(|| "codex".into()))
}

fn configuration(ready: &Ready) -> Result<String> {
    let mut provider = json!({
        "name": "Grimaud", "wire_api": "responses", "base_url": ready.base_url,
        "stream_max_retries": 0, "request_max_retries": 2
    });
    if !ready.key.is_empty() {
        provider["env_key"] = json!("GRIMAUD_MODEL_KEY");
    }
    let mut config = json!({
        "model_provider": "grimaud", "model": ready.model.id,
        "model_providers": {"grimaud": provider},
        "web_search": "disabled", "sandbox_mode": "read-only", "approval_policy": "never",
        "features": {
            "shell_tool":false, "unified_exec":false, "view_image":false, "image_generation":false,
            "apps":false, "plugins":false, "hooks":false, "memories":false, "goals":false,
            "multi_agent":false, "multi_agent_v2":false, "computer_use":false,
            "browser_use":false, "in_app_browser":false, "code_mode_host":false
        }
    });
    if let Some(size) = ready.model.context_window {
        config["model_context_window"] = json!(size);
    }
    Ok(toml::to_string(&config)?)
}

impl Server {
    fn spawn(home: &Path, ready: &Ready) -> Result<Self> {
        std::fs::create_dir_all(home)?;
        let home = home.canonicalize()?;
        let work = home.join("work");
        std::fs::create_dir_all(&work)?;
        std::fs::write(home.join("config.toml"), configuration(ready)?)?;
        let exe = executable()?;
        let mut cmd = Command::new(&exe);
        cmd.args(["app-server", "--stdio", "--strict-config"])
            .current_dir(&work)
            .env_clear()
            .env("HOME", &home)
            .env("CODEX_HOME", &home)
            .env("TMPDIR", &home)
            .env("PATH", "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if !ready.key.is_empty() {
            cmd.env("GRIMAUD_MODEL_KEY", &ready.key);
        }
        let mut child = cmd.spawn().with_context(|| format!("无法启动 Codex（{}）", exe.display()))?;
        Ok(Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()).lines(),
            child,
            next_id: 0,
        })
    }

    async fn send(&mut self, message: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&message)?;
        line.push(b'\n');
        timeout(Duration::from_secs(10), self.input.write_all(&line))
            .await
            .context("发送 Codex 请求超时")?
            .context("无法发送 Codex 请求")
    }

    async fn receive(&mut self) -> Result<Value> {
        let line = self.output.next_line().await?.context("Codex 进程意外退出，请检查版本和模型设置")?;
        Ok(serde_json::from_str(&line)?)
    }

    async fn reject(&mut self, id: &Value) -> Result<()> {
        self.send(json!({"id":id,"error":{"code":-32601,"message":"Grimaud 未授权此操作"}})).await
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        self.send(json!({"id":self.next_id,"method":method,"params":params})).await?;
        loop {
            let msg = self.receive().await?;
            if msg.get("method").is_some() {
                if let Some(id) = msg.get("id") {
                    self.reject(id).await?;
                }
            } else if msg["id"] == self.next_id {
                if let Some(error) = msg["error"]["message"].as_str() {
                    bail!("Codex {method} 失败：{error}");
                }
                return msg.get("result").cloned().context("Codex 没有返回结果");
            }
        }
    }

    async fn initialize(&mut self) -> Result<()> {
        let info = self
            .rpc(
                "initialize",
                json!({
                    "clientInfo":{"name":"grimaud","version":env!("CARGO_PKG_VERSION")},
                    "capabilities":{"experimentalApi":true}
                }),
            )
            .await?;
        let version = info["userAgent"].as_str().unwrap_or_default().split_whitespace().next().unwrap_or_default();
        ensure!(version.ends_with("/0.177.4"), "需要 Codex 0.177.4，当前为 {version}");
        self.send(json!({"method":"initialized"})).await
    }

    async fn close(mut self) {
        drop(self.input);
        if timeout(Duration::from_millis(500), self.child.wait()).await.is_err() {
            let _ = self.child.kill().await;
        }
    }
}

fn field<'a>(object: &'a Value, key: &str) -> Result<&'a str> {
    object[key].as_str().filter(|s| !s.is_empty()).with_context(|| format!("Codex 缺少 {key}"))
}

impl Request {
    async fn thread(&self, server: &mut Server, session: &Session) -> Result<String> {
        server.initialize().await?;
        let tools = Value::Array(
            self.tools
                .iter()
                .map(|def| {
                    json!({
                        "type":"function","name":def.name,"description":def.description,"inputSchema":def.schema
                    })
                })
                .collect(),
        );
        let params = json!({
            "baseInstructions":self.prompt,"model":self.ready.model.id,
            "modelProvider":"grimaud","sandbox":"read-only","approvalPolicy":"never",
            "experimentalRawEvents":true,"dynamicTools":tools,"environments":[],"ephemeral":true
        });
        let started = server.rpc("thread/start", params).await?;
        let thread = field(&started["thread"], "id")?.to_owned();
        if !session.turns.is_empty() {
            let history: Vec<_> = session.turns.iter().flatten().collect();
            server.rpc("thread/inject_items", json!({"threadId":thread,"items":history})).await?;
        }
        Ok(thread)
    }

    pub async fn run(self, home: &Path) -> Result<()> {
        if self.cancel.is_cancelled() {
            return Ok(());
        }
        let path = home.join("session.json");
        let mut session = Session::load(&path, &self.ready.scope)?;
        let budget = self.ready.model.context_window.unwrap_or(128_000).clamp(1024, 256_000) as usize;
        session.trim(budget);
        let tmp = tempfile::tempdir()?;
        let bridge = super::bridge::Bridge::start(&self.ready).await?;
        let mut server = Server::spawn(tmp.path(), bridge.as_ref().map_or(&self.ready, |b| &b.local))?;
        let mut current = Vec::new();
        let result = self.drive(&mut server, &session, &mut current).await;
        server.close().await;
        if !self.tools.is_empty() && !current.is_empty() {
            session.turns.push_back(current);
            session.trim(budget);
            write_json(&path, &session)?;
        }
        result.map_err(|e| {
            let message = format!("{e:#}");
            let safe = if self.ready.key.is_empty() { message } else { message.replace(&self.ready.key, "[已隐藏]") };
            anyhow::anyhow!("{}", tool_preview::redact(&safe))
        })
    }

    async fn drive(&self, server: &mut Server, session: &Session, current: &mut Vec<Value>) -> Result<()> {
        let start = async {
            let thread = self.thread(server, session).await?;
            let started = server
                .rpc(
                    "turn/start",
                    json!({
                        "threadId":thread,"effort":self.ready.effort,"input":[{"type":"text","text":self.text}],"environments":[]
                    }),
                )
                .await?;
            Ok::<_, anyhow::Error>((thread, field(&started["turn"], "id")?.to_owned()))
        };
        let (thread, turn) = tokio::select! {
            _ = self.cancel.cancelled() => return Ok(()),
            result = timeout(Duration::from_secs(40), start) => result.context("Codex 启动超时")??,
        };
        let mut calls = Calls::default();
        current.push(message("user", &self.text));
        let mut has_answer = false;
        let mut active = false;
        let mut responses = 0;
        loop {
            if let Some(msg) = calls.next() {
                let params = &msg["params"];
                let key = format!("{turn}:{}", field(params, "callId")?);
                let result = tokio::select! {
                    biased;
                    _ = self.cancel.cancelled() => continue,
                    result = self.call(params,key,current) => result?,
                };
                server.send(json!({"id":msg["id"],"result":result})).await?;
                has_answer = false;
                continue;
            }
            let msg = tokio::select! {
                biased;
                _ = self.cancel.cancelled() => {
                    if active {
                        let _ = timeout(Duration::from_millis(450), server.rpc("turn/interrupt",json!({"threadId":thread,"turnId":turn}))).await;
                    }
                    return Ok(());
                }
                msg = timeout(Duration::from_secs(360),server.receive()) => msg.context("等待 Codex 回复超时")??,
            };
            let method = msg["method"].as_str().unwrap_or_default();
            let p = &msg["params"];
            if let Some(id) = msg.get("id") {
                if method != "item/tool/call" || p["threadId"] != thread || p["turnId"] != turn || !p["namespace"].is_null() {
                    server.reject(id).await?;
                    continue;
                }
                calls.enqueue(msg)?;
                continue;
            }
            if p["threadId"] != thread {
                continue;
            }
            match method {
                "rawResponse/completed" if p["turnId"] == turn => {
                    responses += 1;
                    ensure!(responses <= MAX_STEPS, "已连续请求模型 {MAX_STEPS} 次，先停下来");
                }
                "rawResponseItem/completed" if p["turnId"] == turn && p["item"]["type"] == "function_call" => {
                    let item = &p["item"];
                    let name = field(item, "name")?;
                    ensure!(self.tools.iter().any(|tool| tool.name == name), "当前助手未开放工具 {name}");
                    calls.record(field(item, "call_id")?)?;
                }
                "turn/started" if p["turn"]["id"] == turn => active = true,
                "item/agentMessage/delta" if p["turnId"] == turn => {
                    if let Some(text) = p["delta"].as_str() {
                        self.events.send(Update::Delta(text.into())).ok();
                    }
                }
                "item/completed" if p["turnId"] == turn && p["item"]["type"] == "agentMessage" => {
                    let text = p["item"]["text"].as_str().unwrap_or_default();
                    has_answer = !text.trim().is_empty();
                    if has_answer {
                        current.push(message("assistant", text));
                    }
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

    async fn call(&self, params: &Value, key: String, current: &mut Vec<Value>) -> Result<Value> {
        let name = field(params, "tool")?;
        let def = self.tools.iter().find(|t| t.name == name).context("Codex 请求了当前应用未开放的工具")?;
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
            content.push(json!({"type":"inputImage","imageUrl":format!("data:{};base64,{}", image.mime_type,image.data)}));
            preview.push(Content::Image);
        }
        let summary = tool_preview::render(&preview, !success);
        let call_id = format!("call_{}", uuid::Uuid::new_v4().simple());
        let args = tool_preview::redact(&params["arguments"].to_string());
        let args = if serde_json::from_str::<Value>(&args).is_ok() { args } else { "{}".to_string() };
        current.push(json!({"type":"function_call","call_id":call_id,"name":name,"arguments":args}));
        current.push(json!({"type":"function_call_output","call_id":call_id,"output":summary}));
        self.events.send(Update::Result(key, summary)).ok();
        Ok(json!({"success":success,"contentItems":content}))
    }
}

pub(super) async fn probe(ready: Ready) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (calls, incoming) = async_channel::bounded(1);
    let (events, _) = tokio::sync::mpsc::unbounded_channel();
    let request = Request {
        ready,
        tools: vec![ToolDef::new("grimaud_probe", "测试工具连接，返回 OK。", json!({}), &[])],
        prompt: "先调用一次 grimaud_probe，再原样回复工具返回的文字。".into(),
        text: "请调用 grimaud_probe 测试连接。".into(),
        events,
        calls,
        cancel: CancellationToken::new(),
    };
    let test = async {
        let run = request.run(dir.path());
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
        calls.record("read").unwrap();
        calls.record("write").unwrap();
        calls.enqueue(request("write")).unwrap();
        assert!(calls.next().is_none());
        calls.enqueue(request("read")).unwrap();
        assert_eq!(calls.next(), Some(request("read")));
        assert_eq!(calls.next(), Some(request("write")));
        assert!(calls.record("write").is_err());
        assert!(calls.enqueue(request("read")).is_err());
        calls.enqueue(request("late")).unwrap();
        assert!(calls.next().is_none());
        calls.record("late").unwrap();
        assert_eq!(calls.next(), Some(request("late")));
    }

    #[test]
    fn an_over_budget_batch_cannot_run_extra_tools() {
        let mut calls = Calls::default();
        for n in 0..MAX_STEPS {
            calls.record(&n.to_string()).unwrap();
        }
        assert!(calls.record("extra").is_err());
        assert_eq!(calls.order.len(), MAX_STEPS);
    }

    #[test]
    fn large_tool_outputs_do_not_erase_the_conversation() {
        let mut session = Session { provider: "p".into(), turns: VecDeque::new() };
        let question = message("user", "读页面");
        let answer = message("assistant", "页面标题");
        session.turns.push_back(vec![
            question.clone(),
            json!({"type":"function_call"}),
            json!({"type":"function_call_output","output":"a".repeat(2000)}),
            answer.clone(),
        ]);
        session.trim(1024);
        assert_eq!(session.turns[0], [question, answer]);
    }

    #[test]
    fn history_is_bounded_by_turn_and_scoped_to_a_provider() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let mut session = Session::load(&path, "https://one.test/v1").unwrap();
        session.turns.push_back(vec![message("user", "a"), message("assistant", "b")]);
        let latest = vec![message("user", "最新问题")];
        session.turns.push_back(latest.clone());
        session.trim(serde_json::to_vec(&latest).unwrap().len());
        write_json(&path, &session).unwrap();
        assert_eq!(Session::load(&path, "https://one.test/v1").unwrap().turns, [latest]);
        assert!(Session::load(&path, "https://two.test/v1").unwrap().turns.is_empty());
    }
}
