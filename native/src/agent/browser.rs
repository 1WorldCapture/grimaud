//! Bind the bundled agent-browser CLI to one live WebView without enabling remote debugging on CEF.
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use async_channel::{Receiver, Sender};
use futures::{SinkExt, StreamExt};
use gpui_kit::{AsyncApp, Entity, Task, WeakEntity};
use gpui_web::WebView;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{Request, Response},
};
use tokio_util::sync::CancellationToken;

use super::{Agent, models::RUNTIME};
use crate::policy::host_of;

pub(super) struct Browser {
    dir: PathBuf,
    cli: PathBuf,
}

struct Client {
    commands: Receiver<Value>,
    output: Sender<String>,
}

pub(super) struct Binding {
    server: tokio::task::JoinHandle<()>,
    _page: Task<()>,
    attached: Arc<AtomicBool>,
    _dir: tempfile::TempDir,
}

impl Drop for Binding {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Browser {
    pub fn new() -> Result<Self> {
        // Keep Unix socket names short even for workspaces below a long macOS home directory.
        let dir = Path::new("/tmp").join(format!("grimaud-ab-{}", uuid::Uuid::new_v4().simple()));
        let exe = std::env::current_exe()?;
        let cli =
            if exe.ends_with("Contents/MacOS/grimaud") { exe.with_file_name("agent-browser") } else { PathBuf::from("agent-browser") };
        Ok(Self { dir, cli })
    }

    pub fn environment(&self, root: &Path) -> Result<Value> {
        let path = "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin";
        let path = match self.cli.parent().filter(|p| !p.as_os_str().is_empty()) {
            Some(bin) => {
                ensure!(self.cli.is_file(), "应用包缺少 agent-browser");
                format!("{}:{path}", bin.display())
            }
            None => path.into(),
        };
        let mut env = json!({
            "PATH": path, "HOME": root, "TMPDIR": "/tmp",
            "AGENT_BROWSER_SOCKET_DIR": self.dir,
            "AGENT_BROWSER_CONFIG": self.dir.join("config.json"),
            "AGENT_BROWSER_PROVIDER": "grimaud",
            "AGENT_BROWSER_IDLE_TIMEOUT_MS": "60000"
        });
        if let Some(contents) = self.cli.parent().and_then(Path::parent) {
            env["AGENT_BROWSER_SKILLS_DIR"] = json!(contents.join("Resources/agent-browser/skill-data"));
        }
        Ok(env)
    }

    pub fn bind(&self, agent: WeakEntity<Agent>, view: Entity<WebView>, cancel: CancellationToken, cx: &mut AsyncApp) -> Result<Binding> {
        // Codex caches the shell environment per thread. Reuse the name but never the socket or credentials.
        let mut builder = tempfile::Builder::new();
        builder.prefix(self.dir.file_name().unwrap()).rand_bytes(0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let dir = builder.tempdir_in("/tmp")?;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let path = format!("/{}", uuid::Uuid::new_v4());
        let url = format!("ws://{}{path}", listener.local_addr()?);
        let reply = json!({"protocol":"agent-browser.plugin.v1","success":true,"browser":{"cdpUrl":url,"directPage":true}});
        // Keep the capability out of argv, shell history and the persistent bot workspace.
        let file = self.dir.join("provider.json");
        crate::store::write_json(&file, &reply)?;
        let config = json!({"plugins":[{
            "name":"grimaud","capabilities":["browser.provider"],"command":"/bin/sh",
            "args":["-c",r#"cat >/dev/null; cat "$1""#,"grimaud",file]
        }]});
        crate::store::write_json(&self.dir.join("config.json"), &config)?;
        let (tx, rx) = async_channel::bounded::<Client>(1);
        let attached = Arc::new(AtomicBool::new(false));
        let connected = attached.clone();
        let server = RUNTIME.spawn(async move {
            let Ok(listener) = TcpListener::from_std(listener) else { return };
            while let Ok((stream, _)) = listener.accept().await {
                if let Err(e) = serve(stream, &path, &tx).await {
                    tracing::debug!("Agent Browser 已断开：{e}");
                }
            }
        });
        let page = cx.spawn(async move |cx| {
            while let Ok(client) = rx.recv().await {
                connected.store(true, Ordering::Relaxed);
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    _ = drive(&agent, &view, client, cx) => {}
                }
            }
        });
        Ok(Binding { server, _page: page, attached, _dir: dir })
    }

    pub async fn finish(&self, binding: Binding, root: &Path) {
        binding.server.abort();
        if !binding.attached.load(Ordering::Relaxed) {
            return;
        }
        let cli = self.cli.clone();
        let root = root.to_owned();
        let socket = self.dir.clone();
        let _ = RUNTIME
            .spawn(async move {
                let mut cmd = tokio::process::Command::new(cli);
                cmd.arg("close")
                    .env_clear()
                    .env("HOME", &root)
                    .env("AGENT_BROWSER_SOCKET_DIR", socket)
                    .env("PATH", "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin")
                    .current_dir(root)
                    .kill_on_drop(true);
                if !matches!(timeout(Duration::from_secs(2), cmd.output()).await, Ok(Ok(output)) if output.status.success()) {
                    tracing::warn!("Agent Browser 未正常关闭");
                }
            })
            .await;
    }
}

async fn serve(stream: TcpStream, path: &str, tx: &Sender<Client>) -> Result<()> {
    let handshake = tokio_tungstenite::accept_hdr_async(stream, |req: &Request, response: Response| {
        if req.uri().path() != path || req.headers().contains_key("origin") {
            return Err(tokio_tungstenite::tungstenite::http::Response::builder().status(403).body(None).unwrap());
        }
        Ok(response)
    });
    let mut ws = timeout(Duration::from_secs(2), handshake).await??;
    let (commands, input) = async_channel::bounded(64);
    let (output, replies) = async_channel::bounded(256);
    tx.send(Client { commands: input, output }).await.context("页面已关闭")?;
    loop {
        tokio::select! {
            message = ws.next() => match message.transpose()? {
                Some(Message::Text(text)) => commands.try_send(serde_json::from_str(&text)?).context("页面忙")?,
                Some(Message::Close(_)) | None => break,
                Some(_) => ws.flush().await?,
            },
            reply = replies.recv() => ws.send(Message::Text(reply?)).await?,
        }
    }
    Ok(())
}

async fn drive(agent: &WeakEntity<Agent>, view: &Entity<WebView>, client: Client, cx: &mut AsyncApp) {
    let events = cx.update(|cx| view.read(cx).devtools_events());
    let allowed = |cx: &AsyncApp| {
        agent
            .read_with(cx, |a, cx| {
                let url = view.read(cx).url();
                matches!(&a.stage, super::Stage::Web { rules, .. } if host_of(&url).is_some_and(|h| rules.is_allowed(&h)))
            })
            .unwrap_or(false)
    };
    loop {
        let reply = tokio::select! {
            event = events.recv() => {
                let Ok(event) = event else { break };
                if !allowed(cx) { continue; }
                event
            }
            msg = client.commands.recv() => {
                let Ok(msg) = msg else { break };
                let method = msg["method"].as_str().unwrap_or_default();
                let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
                let result = if method.starts_with("Target.") || method.starts_with("Browser.") || !msg["sessionId"].is_null() {
                    Err("仅可操作当前应用页面".into())
                } else if !allowed(cx) {
                    Err("请先使用 navigate 请求当前站点的授权".into())
                } else if method == "Page.navigate" && Agent::ensure_host(agent, params["url"].as_str().unwrap_or_default(), cx).await.is_err() {
                    Err(super::DENIED.into())
                } else {
                    cx.update(|cx| view.read(cx).devtools_call(method, params, cx)).await
                };
                match result {
                    Ok(value) => json!({"id":msg["id"],"result":value}),
                    Err(error) => {
                        let err = serde_json::from_str::<Value>(&error).ok().filter(|e| e["code"].is_number())
                            .unwrap_or_else(|| json!({"code":-32000,"message":error}));
                        json!({"id":msg["id"],"error":err})
                    }
                }.to_string()
            }
        };
        if client.output.send(reply).await.is_err() {
            break;
        }
    }
}
