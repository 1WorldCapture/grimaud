//! Each assistant owns an isolated Codex conversation and a main-thread tool dispatcher.

mod ax_tree;
mod bot;
mod browser;
mod bridge;
mod codex;
pub(crate) use codex::{configure as configure_codex,forget as forget_thread};
mod conversation;
mod home;
mod keys;
mod memory;
pub mod models;
mod page;
mod prompt;
mod runtime;
mod tool_preview;
mod tools;
pub mod window;

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Result, anyhow, ensure};
use async_channel::{Receiver, Sender};
use gpui_kit::*;
use futures::FutureExt as _;
use gpui_web::WebView;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use self::bot::Bot;
use self::models::{Models, RUNTIME};
use self::page::PageDriver;
pub use self::page::Rules;
use self::tools::{Call, Output, text_arg};
use self::window::WindowSession;
use crate::desktop::Permissions;
use crate::policy::host_of;
use crate::shell::Shell;
use crate::store::{App as AppConfig, Store, Surface, read_json, write_json};

const MAX_STEPS: usize = 80;
const DENIED: &str = "用户没有允许访问这个网站，请不要重试";
const NOT_APPROVED: &str = "用户没有允许这次操作，请不要重试";

/// agent 操作的东西，和用户在右侧面板看到的是同一个
#[derive(Clone)]
pub enum Stage {
    Web { view: Entity<WebView>, rules: Rc<Rules> },
    Desktop(Rc<WindowSession>),
    /// 主对话，管应用栏里有哪些应用
    Home(WeakEntity<Shell>),
}

/// 对话里显示的一条
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Item {
    User { text: String },
    Agent { text: String },
    Action {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<String>,
    },
    Error { text: String },
    App { text: String },
}

/// 需要用户点头的事
#[derive(Clone, Debug)]
pub struct Ask {
    pub id: String,
    pub title: String,
    pub detail: String,
    /// 两个按钮上的字
    pub yes: &'static str,
    pub no: &'static str,
}

impl Ask {
    fn new(title: String, detail: String) -> Self {
        Self { id: uuid::Uuid::new_v4().to_string(), title, detail, yes: "允许", no: "不允许" }
    }
}

pub enum Event {
    /// 用户允许了一个网站，要记下来
    HostAllowed(String),
    /// 在等用户回答
    Asking,
}

struct Run {
    cancel: CancellationToken,
    _task: Task<()>,
}

pub struct Agent {
    bot: Bot,
    browser: Option<Rc<browser::Browser>>,
    models: Rc<Models>,
    stage: Stage,
    /// 用户允许 agent 操作这个桌面软件，退出 Grimaud 前有效
    approved: bool,
    conversation: conversation::Conversation,
    run: Option<Run>,
    ask: Option<(Ask, Sender<bool>)>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl EventEmitter<Event> for Agent {}

impl Agent {
    pub fn open(app: AppConfig, store: &Store, models: Rc<Models>, stage: Stage, cx: &mut App) -> Result<Self> {
        ensure!(
            matches!((&app.surface, &stage), (Surface::Web { .. }, Stage::Web { .. }) | (Surface::Desktop(_), Stage::Desktop(_))),
            "助手与应用界面不匹配"
        );
        let bot = Bot::application(store, app);
        let transcript = load_transcript(&bot.workspace)?;
        let mut agent = Self::new(bot, models, stage, transcript, cx);
        if matches!(agent.stage, Stage::Web { .. }) {
            agent.browser = Some(Rc::new(browser::Browser::new()?));
        }
        Ok(agent)
    }

    pub fn home(store: &Store, models: Rc<Models>, shell: WeakEntity<Shell>, transcript: Vec<Item>, cx: &mut App) -> Self {
        Self::new(Bot::main(store), models, Stage::Home(shell), transcript, cx)
    }

    fn new(bot: Bot, models: Rc<Models>, stage: Stage, transcript: Vec<Item>, cx: &mut App) -> Self {
        let conversation = conversation::Conversation::new(transcript, cx);
        Self { bot, browser: None, models, stage, approved: false, conversation, run: None, ask: None }
    }

    pub fn has_model(&self) -> bool {
        self.models.configured(self.bot.model_target())
    }

    pub fn transcript(&self, cx: &App) -> Vec<Item> {
        self.conversation.transcript(cx)
    }

    pub fn thread(&self) -> &Entity<sewana_ui::ThreadModel> {
        &self.conversation.model
    }

    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    pub fn pending(&self) -> Option<&Ask> {
        self.ask.as_ref().map(|(ask, _)| ask)
    }

    pub fn answer(&mut self, allow: bool, cx: &mut Context<Self>) {
        if let Some((_, reply)) = self.ask.take() {
            reply.try_send(allow).ok();
        }
        cx.notify();
    }

    pub fn stop(&mut self) {
        if let Some(run) = &self.run {
            self.ask = None;
            run.cancel.cancel();
        }
    }

    /// 清空对话，但保留记忆和技能。
    pub fn reset(&mut self, cx: &mut Context<Self>) -> Result<()> {
        ensure!(!self.is_running(), "请先停止当前任务");
        runtime::reset(&self.bot.workspace)?;
        for name in ["transcript.json", "session.json"] {
            let path = self.bot.workspace.join(name);
            if path.exists() {
                std::fs::remove_file(path)?;
            }
        }
        self.conversation.reset(cx);
        cx.notify();
        Ok(())
    }

    fn add(&mut self, item: Item, cx: &mut Context<Self>) {
        self.conversation.add(item, cx);
    }

    fn save(&self, cx: &App) {
        if let Err(error) = write_json(&self.bot.workspace.join("transcript.json"), &self.transcript(cx)) {
            tracing::warn!("没能保存对话：{error:#}");
        }
    }

    pub fn send(&mut self, text: String, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        self.conversation.start(text.clone(), cx);
        self.save(cx);
        self.set_working(true, cx);
        cx.notify();
        let cancel = CancellationToken::new();
        let task = cx.spawn({
            let cancel = cancel.clone();
            async move |this, cx| {
                let result = Self::work(&this, text, &cancel, cx).await;
                this.update(cx, |this, cx| {
                    this.ask = None;
                    this.set_working(false, cx);
                    let failure = result.err().map(|error| prompt::explain(&format!("{error:#}")));
                    this.conversation.complete(cancel.is_cancelled(), failure, cx);
                    this.save(cx);
                    this.run = None;
                    cx.notify();
                })
                .ok();
            }
        });
        self.run = Some(Run { cancel, _task: task });
    }

    fn set_working(&self, working: bool, cx: &App) {
        match &self.stage {
            Stage::Web { view, rules } => {
                rules.set_working(working);
                // 用户切到别的应用时网页会停止绘制，那样就截不了图
                view.read(cx).set_keep_drawing(working);
            }
            Stage::Desktop(window) if !working => window.end(),
            Stage::Desktop(_) | Stage::Home(_) => {}
        }
    }

    async fn work(this: &WeakEntity<Self>, text: String, cancel: &CancellationToken, cx: &mut AsyncApp) -> Result<()> {
        let (ready, bot, stage, browser) = this.read_with(cx, |this, _| {
            (this.models.ready(this.bot.model_target()), this.bot.clone(), this.stage.clone(), this.browser.clone())
        })?;
        let ready = tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            ready = ready => ready?,
        };
        let vision = ready.model.vision.unwrap_or(false);
        let context = tokio::select! {
            _ = cancel.cancelled() => return Ok(()),
            result = RUNTIME.spawn_blocking(move || bot.context(vision)) => result??,
        };
        if let Stage::Desktop(window) = &stage {
            Self::begin(this, window, cancel, cx).await?;
        }
        let mut binding = None;
        let shell = if let (Stage::Web { view, .. }, Some(browser)) = (&stage, browser) {
            let root = context.state.canonicalize()?;
            let env = browser.environment(&root)?;
            let relay = browser.bind(this.clone(), view.clone(), cancel.clone(), cx)?;
            binding = Some((browser, relay, root));
            Some(env)
        } else {
            None
        };
        let runtime::Turn { calls, mut updates, worker } = runtime::start(context, ready, text, cancel.clone(), shell);
        let hands = cx.spawn({
            let this = this.clone();
            let cancel = cancel.clone();
            async move |cx| {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {}
                    _ = handle_calls(this, stage, vision, calls, cx) => {}
                }
            }
        });
        let mut buffer = Vec::new();
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                n = updates.recv_many(&mut buffer, 128) => if n == 0 { break },
            }
            this.update(cx, |this, cx| this.conversation.receive(buffer.drain(..), cx))?;
        }
        drop(hands);
        let result = worker.await;
        if let Some((browser, relay, root)) = binding {
            browser.finish(relay, &root).await;
        }
        result?
    }

    /// 在对话里问用户，等到回答为止。任务停止后没人回答，当作不允许。
    async fn request(this: &WeakEntity<Self>, ask: Ask, cx: &mut AsyncApp) -> bool {
        let (reply, answer) = async_channel::bounded(1);
        let shown = this.update(cx, |this, cx| {
            this.ask = Some((ask, reply));
            cx.emit(Event::Asking);
            cx.notify();
        });
        shown.is_ok() && answer.recv().await.unwrap_or(false)
    }

    /// 面板里显示的窗口就是用户要处理的那个，别的窗口要再问
    async fn begin(this: &WeakEntity<Self>, window: &WindowSession, cancel: &CancellationToken, cx: &mut AsyncApp) -> Result<()> {
        ensure!(Permissions::current().ready(), "请先在右侧面板完成系统授权");
        let name = this.read_with(cx, |this, _| this.bot.name().to_owned())?;
        let (this, cx) = (this.clone(), cx.clone());
        let confirm = Rc::new(move |target: crate::desktop::DesktopWindow| {
            let (this, mut cx) = (this.clone(), cx.clone());
            let title = format!("允许 agent 查看「{name}」的另一个窗口吗？");
            let detail = format!("窗口是「{}」。允许后，它的内容会发给你设置的模型服务，agent 也能操作它。", target.label());
            async move { Self::request(&this, Ask::new(title, detail), &mut cx).await }.boxed_local()
        });
        tokio::select! {
            opened = window.begin(confirm) => opened.map_err(|error| anyhow!(error)),
            // 打开应用可能要等几秒，停止要马上生效
            _ = cancel.cancelled() => Ok(()),
        }
    }

    /// 操作桌面软件前要用户点头，每次打开 Grimaud 问一次
    async fn ensure_approved(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> Result<(), String> {
        let state = this.read_with(cx, |this, _| (this.approved, this.bot.name().to_owned()));
        let (approved, name) = state.map_err(|_| NOT_APPROVED.to_string())?;
        if approved {
            return Ok(());
        }
        let title = format!("允许 agent 操作「{name}」吗？");
        let detail = "它会在后台点击和输入，不占用你的鼠标。这次允许在退出 Grimaud 前有效。".into();
        if !Self::request(this, Ask::new(title, detail), cx).await {
            return Err(NOT_APPROVED.into());
        }
        this.update(cx, |this, _| this.approved = true).map_err(|_| NOT_APPROVED.to_string())
    }

    /// 去应用以外的网站要用户点头，点过一次就记住
    async fn ensure_host(this: &WeakEntity<Self>, url: &str, cx: &mut AsyncApp) -> Result<(), String> {
        let Some(host) = host_of(url) else { return Err(DENIED.into()) };
        let Ok((allowed, name)) = this.read_with(cx, |this, _| {
            let allowed = matches!(&this.stage, Stage::Web { rules, .. } if rules.is_allowed(&host));
            (allowed, this.bot.name().to_owned())
        }) else {
            return Err(DENIED.into());
        };
        if allowed {
            return Ok(());
        }
        let title = format!("允许「{name}」的 agent 操作 {host} 吗？");
        let detail = "这个网站不属于该应用。所有应用共用登录，允许后它能用你在这个网站上的账号。".into();
        if !Self::request(this, Ask::new(title, detail), cx).await {
            return Err(DENIED.into());
        }
        this.update(cx, |this, cx| {
            if let Stage::Web { rules, .. } = &this.stage {
                rules.allow(&host);
            }
            cx.emit(Event::HostAllowed(host));
        })
        .map_err(|_| DENIED.to_string())
    }
}

enum Hands {
    Web(PageHands),
    Desktop(Rc<WindowSession>),
    Home(WeakEntity<Shell>),
}

/// 读出存下来的对话
pub fn load_transcript(dir: &Path) -> Result<Vec<Item>> {
    let mut items: Vec<Item> = read_json(&dir.join("transcript.json"))?;
    if items.iter().any(|item| matches!(item, Item::Action { result: None, .. })) {
        // Session recovery is optional. A missing or damaged model log must not block opening a chat.
        if let Ok(history) = read_json::<Vec<tool_preview::Message>>(&dir.join("session.json")) {
            tool_preview::recover(&mut items, &history);
        }
    }
    Ok(items)
}

/// 离开作用域时把页面恢复原样，不管任务是做完还是被停止
struct PageHands {
    driver: PageDriver,
    cx: AsyncApp,
}

impl Drop for PageHands {
    fn drop(&mut self) {
        let Some(view) = self.driver.attached_view() else { return };
        // 可能正在关窗口，这时不能直接碰界面的状态，排到下一轮
        self.cx.spawn(async move |cx| cx.update(|cx| page::detach(&view, cx))).detach();
    }
}

async fn handle_calls(this: WeakEntity<Agent>, stage: Stage, vision: bool, calls: Receiver<Call>, cx: &mut AsyncApp) {
    let Ok(workspace) = this.read_with(cx, |this, _| this.bot.workspace.clone()) else { return };
    let mut hands = match stage {
        Stage::Web { view, rules } => Hands::Web(PageHands { driver: PageDriver::new(view, rules), cx: cx.clone() }),
        Stage::Desktop(window) => Hands::Desktop(window),
        Stage::Home(shell) => Hands::Home(shell),
    };
    while let Ok(call) = calls.recv().await {
        let result = if call.name.starts_with("memory_") {
            memory::run(&workspace, call.name, &call.args).map(Into::into)
        } else if call.name == "wait" {
            rest(&call.args, cx).await
        } else {
            match &mut hands {
                Hands::Web(hands) => operate_page(&this, &mut hands.driver, call.name, &call.args, cx).await,
                Hands::Desktop(window) => operate_window(&this, window, call.name, &call.args, vision, cx).await,
                Hands::Home(shell) => home::run(&this, shell, call.name, &call.args, cx).await.map(Into::into),
            }
        };
        call.reply.send(result).await.ok();
    }
}

async fn rest(args: &Value, cx: &AsyncApp) -> Result<Output, String> {
    let seconds = tools::number_arg(args, "seconds")?.clamp(0., 30.);
    cx.background_executor().timer(Duration::from_secs_f64(seconds)).await;
    Ok("完成".to_string().into())
}

async fn operate_window(
    this: &WeakEntity<Agent>,
    window: &WindowSession,
    name: &str,
    args: &Value,
    vision: bool,
    cx: &mut AsyncApp,
) -> Result<Output, String> {
    if !window::only_looks(name) {
        Agent::ensure_approved(this, cx).await?;
    }
    let executor = cx.background_executor().clone();
    window.run(name, args, vision, async |time| executor.timer(time).await).await
}

/// 每一步之前都看当前页面在不在允许的网站里，用户可能自己把页面切走了。
async fn operate_page(
    this: &WeakEntity<Agent>,
    driver: &mut PageDriver,
    name: &str,
    args: &Value,
    cx: &mut AsyncApp,
) -> Result<Output, String> {
    if name == "navigate" {
        let url = text_arg(args, "url")?;
        if !["back", "forward", "reload"].contains(&url) {
            if host_of(url).is_none() {
                return Err("只能打开 http 或 https 网址".into());
            }
            Agent::ensure_host(this, url, cx).await?;
        }
    } else {
        let url = driver.url(cx);
        if !url.is_empty() {
            Agent::ensure_host(this, &url, cx).await?;
        }
    }
    driver.run(name, args, cx).await
}

#[cfg(test)]
mod tests {
    use super::Item;

    #[test]
    fn the_transcript_file_matches_the_electron_version() {
        let item: Item = serde_json::from_str(r#"{"kind":"user","text":"你好"}"#).unwrap();
        assert_eq!(item, Item::User { text: "你好".into() });
    }
}
