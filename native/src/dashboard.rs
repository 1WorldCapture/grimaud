//! A trusted MCP Apps host page with a separate, sandboxed application frame.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::FutureExt as _;
use gpui_kit::component::{button::Button, v_flex};
use gpui_kit::*;
use gpui_web::{Profile, WebView, WebViewEvent};
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Value, json};

use crate::agent::models::RUNTIME;
use crate::mcp::{Action, Request, Session};
use crate::shell::Shell;
use crate::store::Surface;

#[cfg(feature = "cef")]
const HOST: &str = include_str!(concat!(env!("OUT_DIR"), "/host.js"));
#[cfg(feature = "cef")]
const HTML: &str = include_str!(concat!(env!("OUT_DIR"), "/dashboard.html"));
#[cfg(not(feature = "cef"))]
const HOST: &str = "";
#[cfg(not(feature = "cef"))]
const HTML: &str = "";

pub struct Dashboard {
    pub view: Entity<WebView>,
    profile: Profile,
    requests: async_channel::Sender<Request>,
    failed: bool,
    _events: Subscription,
    worker: Option<Task<()>>,
}

impl Dashboard {
    pub fn create(root: &std::path::Path, window: &mut Window, cx: &mut Context<Shell>) -> Option<Entity<Self>> {
        if !cfg!(feature = "cef") {
            return None;
        }
        let (tx, rx) = async_channel::bounded::<Request>(8);
        cx.spawn_in(window, async move |shell, cx| {
            while let Ok(request) = rx.recv().await {
                if request.reply.is_closed() {
                    continue;
                }
                if shell
                    .update_in(cx, |shell, window, cx| {
                        let result = match request.action {
                            Action::List => list_apps(shell),
                            Action::Open(id) => {
                                if shell.selected().is_none() && shell.store().get(&id).is_some() {
                                    shell.select(&id, window, cx);
                                }
                                if shell.selected().is_some_and(|app| app.id == id) {
                                    CallToolResult::success(vec![ContentBlock::text("已打开")])
                                } else {
                                    CallToolResult::error(vec![ContentBlock::text("未能打开应用")])
                                }
                            }
                        };
                        request.reply.send(result).ok();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let profile = Profile::new(root.join("browser/mcp-home"));
        Some(cx.new(|cx| Self::new(profile, tx, cx)))
    }

    fn new(profile: Profile, requests: async_channel::Sender<Request>, cx: &mut Context<Self>) -> Self {
        let view = cx.new(|cx| WebView::new(&profile, "about:blank", cx));
        view.read(cx).set_navigation_guard(|url| url == "about:blank");
        let failed = view.read(cx).error().is_some();
        let events = cx.subscribe(&view, |this, view, event, cx| match event {
            WebViewEvent::Ready if this.worker.is_none() => {
                let view = view.clone();
                let tx = this.requests.clone();
                this.worker = Some(cx.spawn(async move |this, cx| {
                    if let Err(error) = serve(view, tx, cx).await {
                        tracing::warn!("首页连接中断：{error:#}");
                        this.update(cx, |this, cx| {
                            this.failed = true;
                            cx.notify();
                        })
                        .ok();
                    }
                }));
            }
            WebViewEvent::Crashed | WebViewEvent::LoadFailed | WebViewEvent::Closed => {
                this.worker = None;
                this.failed = true;
                cx.notify();
            }
            WebViewEvent::NewWindow { popup, .. } => popup.read(cx).close(),
            _ => {}
        });
        Self { view, profile, requests, failed, _events: events, worker: None }
    }

    pub fn refresh(&self, cx: &App) {
        self.view.read(cx).execute_javascript("window.mcpHost?.refresh()");
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.failed {
            return crate::web::page_container(&self.view).child(self.view.clone()).into_any_element();
        }
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child("暂时无法加载首页")
            .child(Button::new("retry-home").label("重新加载").on_click(cx.listener(|this, _, _, cx| {
                this.view.read(cx).close();
                *this = Self::new(this.profile.clone(), this.requests.clone(), cx);
                cx.notify();
            })))
            .into_any_element()
    }
}

// Keep URLs with query strings, local paths and permissions out of the iframe.
fn list_apps(shell: &Shell) -> CallToolResult {
    let mut icons = serde_json::Map::new();
    let apps: Vec<_> = shell
        .store()
        .apps()
        .iter()
        .map(|app| {
            if let Some(image) = shell.icon(&app.id) {
                icons.insert(app.id.clone(), Value::String(STANDARD.encode(&image.bytes)));
            }
            let (kind, host) = match &app.surface {
                Surface::Web { url, .. } => ("web", crate::policy::host_of(url)),
                Surface::Desktop(_) => ("desktop", None),
            };
            json!({"id": app.id, "name": app.name, "kind": kind, "host": host})
        })
        .collect();
    CallToolResult::structured(json!({"apps": apps})).with_meta(Some(rmcp::object!({"icons": icons}).into()))
}

async fn evaluate(view: &Entity<WebView>, script: &str, cx: &AsyncApp) -> Result<Value> {
    cx.update(|cx| view.read(cx).evaluate(script, cx)).await.map_err(|error| anyhow!(error))
}

async fn serve(view: Entity<WebView>, tx: async_channel::Sender<Request>, cx: &AsyncApp) -> Result<()> {
    let session = Arc::new(RUNTIME.spawn(Session::connect(tx, HTML)).await??);
    let mut html = session.html.clone();
    if crate::testing::enabled() {
        html.push_str(concat!("<script>", include_str!("../test/dashboard-probe.js"), "</script>"));
    }
    let start = format!("{HOST}\nwindow.mcpHost.mount({}, {}, {})", json!(html), json!(session.tool), json!(env!("CARGO_PKG_VERSION")));
    futures::select_biased! {
        result = evaluate(&view, &start, cx).fuse() => { result?; },
        _ = cx.background_executor().timer(Duration::from_secs(15)).fuse() => anyhow::bail!("首页加载超时"),
    }
    // The promise waits for the next call without a polling timer or a local HTTP port.
    loop {
        let params = evaluate(&view, "window.mcpHost.next()", cx).await?;
        let session = session.clone();
        let result = RUNTIME.spawn(async move { session.call(params).await }).await?;
        let reply = match result {
            Ok(result) => format!("window.mcpHost.reply({})", json!(result)),
            Err(error) => {
                tracing::warn!("首页工具调用失败：{error:#}");
                "window.mcpHost.reply(null, '首页工具调用失败')".into()
            }
        };
        evaluate(&view, &reply, cx).await?;
    }
}
