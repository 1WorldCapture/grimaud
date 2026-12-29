//! A single reader demultiplexes replies and thread events for the entire workbench.
use super::super::bridge::Bridge;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

static HOME: OnceLock<PathBuf> = OnceLock::new();
static SERVER: tokio::sync::Mutex<Option<Arc<Server>>> = tokio::sync::Mutex::const_new(None);

pub(crate) fn configure(home: PathBuf) {
    HOME.set(home).expect("重复初始化 Codex");
}

pub(super) async fn shared() -> Result<Arc<Server>> {
    let mut slot = SERVER.lock().await;
    if let Some(server) = slot.as_ref().filter(|s| !s.commands.is_closed()) {
        return Ok(server.clone());
    }
    let home = HOME.get().context("未初始化 Codex")?;
    let server = Arc::new(Server::spawn(home).await?);
    let info = server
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
    server.send(json!({"method":"initialized"}))?;
    *slot = Some(server.clone());
    Ok(server)
}

struct CommandMessage {
    value: Value,
    reply: Option<oneshot::Sender<Value>>,
}

type Routes = Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>>;

type Loaded = Arc<Mutex<HashMap<String, PathBuf>>>;

pub(super) struct Server {
    loaded: Loaded,
    commands: mpsc::UnboundedSender<CommandMessage>,
    routes: Routes,
    pub bridge: Bridge,
}

pub(super) struct Subscription {
    routes: Routes,
    thread: String,
    pub events: mpsc::UnboundedReceiver<Value>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.routes.lock().unwrap().remove(&self.thread);
    }
}

fn executable() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("找不到程序目录")?;
    if dir.ends_with("Contents/MacOS") {
        return Ok(dir.join("codex"));
    }
    Ok(std::env::var_os("GRIMAUD_CODEX_BIN").map(PathBuf::from).unwrap_or_else(|| "codex".into()))
}

impl Server {
    async fn spawn(home: &Path) -> Result<Self> {
        ensure!(!home.is_symlink(), "Codex 目录不能是符号链接");
        std::fs::create_dir_all(home)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o700))?;
        }
        let home = home.canonicalize()?;
        let work = home.join("work");
        std::fs::create_dir_all(&work)?;
        let bridge = Bridge::start().await?;
        let config = json!({
            "model_provider":"grimaud",
            "model_providers":{"grimaud":{"name":"Grimaud","wire_api":"responses","base_url":bridge.url,
                "env_key":"GRIMAUD_MODEL_KEY","stream_max_retries":0,"request_max_retries":0}},
            "web_search":"disabled","sandbox_mode":"read-only","approval_policy":"never",
            "project_doc_fallback_filenames":["AGENT.md"],
            "skills":{"bundled":{"enabled":false}},
            "agents":{"enabled":false},
            "features":{
                "omit_skill_descriptions":false,"skill_catalog_deltas":true,"skill_mcp_dependency_install":false,
                "shell_tool":false,"unified_exec":false,"view_image":false,"image_generation":false,
                "apps":false,"plugins":false,"hooks":false,"memories":false,"goals":false,
                "multi_agent_v2":false,"computer_use":false,"browser_use":false,"in_app_browser":false,"code_mode_host":false
            }
        });
        std::fs::write(home.join("config.toml"), toml::to_string(&config)?)?;
        let exe = executable()?;
        let mut child = Command::new(&exe)
            .args(["app-server", "--stdio", "--strict-config"])
            .current_dir(&work)
            .env_clear()
            .env("HOME", &home)
            .env("CODEX_HOME", &home)
            .env("TMPDIR", &home)
            .env("PATH", "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin")
            .env("GRIMAUD_MODEL_KEY", &bridge.token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("无法启动 Codex（{}）", exe.display()))?;
        let (commands, rx) = mpsc::unbounded_channel();
        let routes = Routes::default();
        let dispatch = routes.clone();
        let loaded = Loaded::default();
        let live = loaded.clone();
        tokio::spawn(async move {
            if let Err(error) = pump(&mut child, rx, &dispatch, &live).await {
                tracing::warn!("Codex 连接中断：{error:#}");
            }
            dispatch.lock().unwrap().clear();
            let _ = child.kill().await;
        });
        Ok(Self { commands, routes, bridge, loaded })
    }

    pub fn active(&self, id: &str, root: &Path) -> bool {
        self.loaded.lock().unwrap().get(id).is_some_and(|path| path == root)
    }

    pub fn remember(&self, id: &str, root: &Path) {
        self.loaded.lock().unwrap().insert(id.into(), root.into());
    }

    pub fn subscribe(&self, thread: &str) -> Result<Subscription> {
        let (tx, events) = mpsc::unbounded_channel();
        let mut routes = self.routes.lock().unwrap();
        ensure!(!routes.contains_key(thread), "此会话仍有任务在执行");
        routes.insert(thread.into(), tx);
        Ok(Subscription { routes: self.routes.clone(), thread: thread.into(), events })
    }

    pub fn send(&self, value: Value) -> Result<()> {
        self.commands.send(CommandMessage { value, reply: None }).context("Codex 已停止")
    }

    pub async fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let (tx, rx) = oneshot::channel();
        self.commands.send(CommandMessage { value: json!({"method":method,"params":params}), reply: Some(tx) }).context("Codex 已停止")?;
        let mut msg = timeout(Duration::from_secs(30), rx).await.context("等待 Codex 回复超时")?.context("Codex 进程意外退出")?;
        if let Some(error) = msg["error"]["message"].as_str() {
            bail!("Codex {method} 失败：{error}")
        }
        ensure!(msg.get("result").is_some(), "Codex 没有返回结果");
        Ok(msg["result"].take())
    }
}

async fn pump(child: &mut Child, mut rx: mpsc::UnboundedReceiver<CommandMessage>, routes: &Routes, loaded: &Loaded) -> Result<()> {
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next_id = 0u64;
    let mut replies = HashMap::<u64, oneshot::Sender<Value>>::new();
    loop {
        let message = tokio::select! {
            msg = rx.recv() => {
                let Some(CommandMessage { mut value, reply }) = msg else { return Ok(()) };
                if let Some(reply) = reply {
                    next_id += 1;
                    value["id"] = json!(next_id);
                    replies.insert(next_id, reply);
                }
                value
            }
            line = output.next_line() => {
                let msg: Value = serde_json::from_str(&line?.context("Codex 已退出")?)?;
                let Some(method) = msg["method"].as_str() else {
                    if let Some(tx) = msg["id"].as_u64().and_then(|id| replies.remove(&id)) {
                        let _ = tx.send(msg);
                    }
                    continue;
                };
                let id = msg.get("id").cloned();
                if let Some(thread) = msg["params"]["threadId"].as_str() {
                    if matches!(method, "thread/closed" | "thread/deleted") {
                        loaded.lock().unwrap().remove(thread);
                        routes.lock().unwrap().remove(thread);
                        continue;
                    }
                    let target = routes.lock().unwrap().get(thread).cloned();
                    if target.is_some_and(|tx| tx.send(msg).is_ok()) { continue; }
                }
                let Some(id) = id else { continue };
                json!({"id":id,"error":{"code":-32601,"message":"Grimaud 未授权此操作"}})
            }
        };
        let mut line = serde_json::to_vec(&message)?;
        line.push(b'\n');
        timeout(Duration::from_secs(10), input.write_all(&line)).await.context("发送 Codex 请求超时")??;
    }
}
