//! 常驻 agent：每个应用一个，主对话也有一个。循环、重试和对话压缩由 yoagent 负责，工具全部是我们自己的。
//!
//! yoagent 在后台线程上跑；网页只能在主线程上操作，所以工具的调用送回这里一个个执行。

mod ax_tree;
mod home;
mod keys;
mod memory;
pub mod models;
mod page;
mod prompt;
mod tools;
pub mod window;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Result, anyhow, ensure};
use async_channel::{Receiver, Sender};
use gpui_kit::*;
use futures::FutureExt as _;
use gpui_web::WebView;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use yoagent::agent_loop::{AgentLoopConfig, agent_loop};
use yoagent::context::ContextConfig;
use yoagent::types::{
    AgentContext, AgentEvent, AgentMessage, CacheConfig, Content, Message, StopReason, StreamDelta, ThinkingLevel, ToolExecutionStrategy,
};

use self::models::{Api, Models, RUNTIME, Ready};
use self::page::PageDriver;
pub use self::page::Rules;
use self::tools::{Call, Output, RemoteTool, text_arg};
use self::window::WindowSession;
use crate::desktop::Permissions;
use crate::policy::host_of;
use crate::shell::Shell;
use crate::store::{App as AppConfig, read_json, write_json};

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
#[serde(tag = "kind", content = "text", rename_all = "lowercase")]
pub enum Item {
    User(String),
    Agent(String),
    Action(String),
    Error(String),
    /// 主 agent 刚添加的应用，内容是它的 id
    App(String),
}

/// 需要用户点头的事
#[derive(Clone, Debug)]
pub struct Ask {
    pub title: String,
    pub detail: String,
    /// 两个按钮上的字
    pub yes: &'static str,
    pub no: &'static str,
}

impl Ask {
    fn new(title: String, detail: String) -> Self {
        Self { title, detail, yes: "允许", no: "不允许" }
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
    /// 主对话的 agent 没有对应的应用
    app: Option<AppConfig>,
    dir: PathBuf,
    models: Rc<Models>,
    stage: Stage,
    /// 用户允许 agent 操作这个桌面软件，退出 Grimaud 前有效
    approved: bool,
    transcript: Vec<Item>,
    /// 正在写的回复
    streaming: String,
    run: Option<Run>,
    ask: Option<(Ask, Sender<bool>)>,
}

impl EventEmitter<Event> for Agent {}

impl Agent {
    pub fn open(app: AppConfig, dir: PathBuf, models: Rc<Models>, stage: Stage) -> Result<Self> {
        let transcript = load_transcript(&dir)?;
        Ok(Self::new(Some(app), dir, models, stage, transcript))
    }

    /// 主对话的 agent
    pub fn home(dir: PathBuf, models: Rc<Models>, shell: WeakEntity<Shell>, transcript: Vec<Item>) -> Self {
        Self::new(None, dir, models, Stage::Home(shell), transcript)
    }

    fn new(app: Option<AppConfig>, dir: PathBuf, models: Rc<Models>, stage: Stage, transcript: Vec<Item>) -> Self {
        Self { app, dir, models, stage, approved: false, transcript, streaming: String::new(), run: None, ask: None }
    }

    fn name(&self) -> String {
        self.app.as_ref().map(|app| app.name.clone()).unwrap_or_default()
    }

    pub fn has_model(&self) -> bool {
        self.models.saved().is_some()
    }

    pub fn transcript(&self) -> &[Item] {
        &self.transcript
    }

    pub fn streaming(&self) -> &str {
        &self.streaming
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
            run.cancel.cancel();
        }
    }

    /// 清空对话，但保留记忆和技能。
    pub fn reset(&mut self, cx: &mut Context<Self>) -> Result<()> {
        ensure!(!self.is_running(), "请先停止当前任务");
        for name in ["transcript.json", "session.json"] {
            let path = self.dir.join(name);
            if path.exists() {
                std::fs::remove_file(path)?;
            }
        }
        self.transcript.clear();
        cx.notify();
        Ok(())
    }

    fn add(&mut self, item: Item, cx: &mut Context<Self>) {
        self.transcript.push(item);
        cx.notify();
    }

    fn save(&mut self) {
        if let Err(error) = write_json(&self.dir.join("transcript.json"), &self.transcript) {
            tracing::warn!("没能保存对话：{error:#}");
        }
    }

    pub fn send(&mut self, text: String, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        self.add(Item::User(text.clone()), cx);
        self.save();
        self.set_working(true, cx);
        let cancel = CancellationToken::new();
        let task = cx.spawn({
            let cancel = cancel.clone();
            async move |this, cx| {
                let result = Self::work(&this, text, &cancel, cx).await;
                this.update(cx, |this, cx| {
                    this.streaming.clear();
                    this.ask = None;
                    this.set_working(false, cx);
                    if cancel.is_cancelled() {
                        this.add(Item::Error("已停止".into()), cx);
                    } else if let Err(error) = result {
                        this.add(Item::Error(prompt::explain(&format!("{error:#}"))), cx);
                    }
                    this.save();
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
        let (ready, session, app, stage) = this.read_with(cx, |this, _| {
            (this.models.ready(), this.dir.join("session.json"), this.app.clone(), this.stage.clone())
        })?;
        let ready = ready.await?;
        let history: Vec<AgentMessage> = read_json(&session)?;

        let (calls, incoming) = async_channel::unbounded();
        let definitions = match &stage {
            Stage::Web { .. } => page::definitions(),
            Stage::Desktop(window) => {
                Self::begin(this, window, cancel, cx).await?;
                window::definitions()
            }
            Stage::Home(_) => home::definitions(),
        };
        let tools = definitions
            .into_iter()
            .chain(memory::definitions())
            .filter(|def| ready.vision || !def.needs_vision)
            .map(|def| Box::new(RemoteTool { def, calls: calls.clone() }) as _)
            .collect();
        drop(calls);
        let mut context = AgentContext { system_prompt: prompt::system_prompt(app.as_ref(), ready.vision), messages: history, tools };
        let steps = Arc::new(AtomicUsize::new(0));
        let config = loop_config(&ready, steps.clone());
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();

        let vision = ready.vision;
        // 停止时丢掉这个任务，正在做的一步和等着的提问都跟着停
        let hands = cx.spawn({
            let this = this.clone();
            async move |cx| handle_calls(this, stage, vision, incoming, cx).await
        });
        let worker = RUNTIME.spawn({
            let cancel = cancel.clone();
            async move {
                tokio::select! {
                    _ = agent_loop(vec![Message::user(text).into()], &mut context, &config, events, cancel.clone()) => {}
                    // yoagent 等重试时不理会停止，所以这里直接放下
                    _ = cancel.cancelled() => {}
                }
                context.messages
            }
        });

        let mut failure = None;
        while let Some(event) = received.recv().await {
            if cancel.is_cancelled() {
                break;
            }
            this.update(cx, |this, cx| this.on_event(event, &mut failure, cx))?;
        }
        let messages = worker.await?;
        if cancel.is_cancelled() {
            drop(hands);
        } else {
            hands.await;
        }
        write_json(&session, &tidy(messages))?;
        if steps.load(Ordering::Relaxed) >= MAX_STEPS {
            failure = Some(format!("已连续操作 {MAX_STEPS} 步，先停下来。发“继续”可以接着做"));
        }
        if let Some(failure) = failure.filter(|_| !cancel.is_cancelled()) {
            this.update(cx, |this, cx| this.add(Item::Error(failure), cx))?;
        }
        Ok(())
    }

    fn on_event(&mut self, event: AgentEvent, failure: &mut Option<String>, cx: &mut Context<Self>) {
        match event {
            AgentEvent::MessageUpdate { delta: StreamDelta::Text { delta }, .. } => {
                self.streaming.push_str(&delta);
                cx.notify();
            }
            AgentEvent::MessageEnd { message: AgentMessage::Llm(Message::Assistant { content, stop_reason, error_message, .. }) } => {
                self.streaming.clear();
                *failure = match stop_reason {
                    StopReason::Error => Some(prompt::explain(error_message.as_deref().unwrap_or("模型出错了"))),
                    StopReason::Refusal => Some(error_message.unwrap_or_else(|| "模型拒绝了这个请求".into())),
                    StopReason::Length => Some("回复太长被截断了，可以让它继续".into()),
                    _ => None,
                };
                if !matches!(stop_reason, StopReason::Error | StopReason::Aborted) {
                    for block in content {
                        match block {
                            Content::Text { text } if !text.trim().is_empty() => self.transcript.push(Item::Agent(text)),
                            Content::ToolCall { name, arguments, .. } => {
                                self.transcript.push(Item::Action(prompt::describe_call(&name, &arguments)));
                            }
                            _ => {}
                        }
                    }
                }
                cx.notify();
            }
            _ => {}
        }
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
        let name = this.read_with(cx, |this, _| this.name())?;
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
        let state = this.read_with(cx, |this, _| (this.approved, this.name()));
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
            (allowed, this.name())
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
    read_json(&dir.join("transcript.json"))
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
    let Ok(memory) = this.read_with(cx, |this, _| this.dir.join("memory")) else { return };
    let mut hands = match stage {
        Stage::Web { view, rules } => Hands::Web(PageHands { driver: PageDriver::new(view, rules), cx: cx.clone() }),
        Stage::Desktop(window) => Hands::Desktop(window),
        Stage::Home(shell) => Hands::Home(shell),
    };
    while let Ok(call) = calls.recv().await {
        let result = if call.name.starts_with("memory_") {
            memory::run(&memory, call.name, &call.args).map(Into::into)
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

fn loop_config(ready: &Ready, steps: Arc<AtomicUsize>) -> AgentLoopConfig {
    let mut context = ContextConfig::from_context_window(ready.config.context_window);
    // 页面结构有几百行是正常的，不能只留头尾
    context.truncate_tool_output_on_append = false;
    let api = ready.api;
    AgentLoopConfig {
        provider: ready.provider(),
        model: ready.config.id.clone(),
        api_key: ready.key.clone(),
        // yoagent 不会把思考内容带回给 DeepSeek 这类服务，开着思考时下一步会被拒绝，所以先关掉
        thinking_level: ThinkingLevel::Off,
        max_tokens: Some(ready.config.max_tokens),
        temperature: None,
        model_config: Some(ready.config.clone()),
        convert_to_llm: Some(Box::new(move |messages| for_model(messages, api))),
        transform_context: None,
        get_steering_messages: None,
        get_follow_up_messages: None,
        context_config: Some(context),
        compaction_strategy: None,
        execution_limits: None,
        cache_config: CacheConfig::default(),
        // 都在操作同一个页面，必须一个接一个
        tool_execution: ToolExecutionStrategy::Sequential,
        tool_middleware: vec![],
        output_schema: None,
        retry_config: Default::default(),
        before_turn: Some(Arc::new(move |_, _| steps.fetch_add(1, Ordering::Relaxed) < MAX_STEPS)),
        after_turn: None,
        on_error: None,
        input_filters: vec![],
        turn_delay: None,
    }
}

/// OpenAI 格式的工具结果只能放文字，图片要跟在后面用一条用户消息送过去。
fn for_model(messages: &[AgentMessage], api: Api) -> Vec<Message> {
    let mut result = vec![];
    let mut images = vec![];
    for message in messages.iter().filter_map(AgentMessage::as_llm) {
        let mut message = message.clone();
        match &mut message {
            Message::ToolResult { content, .. } if api == Api::OpenAi => {
                let (pictures, words) = std::mem::take(content).into_iter().partition(|part| matches!(part, Content::Image { .. }));
                *content = words;
                images.extend::<Vec<_>>(pictures);
            }
            // 一次可能有几个工具结果，它们必须连在一起
            _ => attach_images(&mut images, &mut result),
        }
        result.push(message);
    }
    attach_images(&mut images, &mut result);
    result
}

fn attach_images(images: &mut Vec<Content>, messages: &mut Vec<Message>) {
    if images.is_empty() {
        return;
    }
    let mut message = Message::user("（工具返回的截图）");
    if let Message::User { content, .. } = &mut message {
        content.append(images);
    }
    messages.push(message);
}

/// 存下来以后接着聊用。模型服务要求每个工具调用都有结果，出错的回复也不能带回去；旧截图又大又过时，换成一句话。
fn tidy(messages: Vec<AgentMessage>) -> Vec<AgentMessage> {
    let answered: HashSet<String> = messages
        .iter()
        .filter_map(|message| match message.as_llm()? {
            Message::ToolResult { tool_call_id, .. } => Some(tool_call_id.clone()),
            _ => None,
        })
        .collect();
    let mut called = HashSet::new();
    let mut result = vec![];
    for message in messages {
        let AgentMessage::Llm(mut message) = message else { continue };
        let keep = match &mut message {
            Message::User { .. } => true,
            Message::Assistant { stop_reason: StopReason::Error | StopReason::Aborted, .. } => false,
            Message::Assistant { content, .. } => {
                content.retain(|part| match part {
                    Content::ToolCall { id, .. } => answered.contains(id) && called.insert(id.clone()),
                    _ => true,
                });
                !content.is_empty()
            }
            Message::ToolResult { tool_call_id, content, .. } => {
                for part in content.iter_mut().filter(|part| matches!(part, Content::Image { .. })) {
                    *part = Content::Text { text: "（旧截图已省略）".into() };
                }
                called.contains(tool_call_id)
            }
        };
        if keep {
            result.push(message.into());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{AgentMessage, Api, Content, Item, Message, StopReason, for_model, tidy};
    use serde_json::json;
    use yoagent::types::Usage;

    fn assistant(content: Vec<Content>, stop: StopReason) -> AgentMessage {
        Message::assistant(content, stop, "m", "p", Usage::default()).into()
    }

    fn call(id: &str) -> Content {
        Content::tool_call(id, "screenshot", json!({}))
    }

    fn result(id: &str) -> AgentMessage {
        let content =
            vec![Content::Text { text: "页面".into() }, Content::Image { data: "AAAA".into(), mime_type: "image/jpeg".into() }];
        Message::ToolResult { tool_call_id: id.into(), tool_name: "screenshot".into(), content, is_error: false, timestamp: 0 }.into()
    }

    #[test]
    fn a_stopped_task_leaves_a_conversation_that_can_go_on() {
        let kept = tidy(vec![
            Message::user("开始").into(),
            assistant(vec![call("1"), call("2")], StopReason::ToolUse),
            result("1"),
            assistant(vec![call("3")], StopReason::ToolUse),
            assistant(vec![], StopReason::Error),
        ]);
        let text = serde_json::to_string(&kept).unwrap();
        assert_eq!(kept.len(), 3, "{text}");
        assert!(!text.contains("AAAA") && text.contains("旧截图已省略"));
        assert!(!text.contains("\"2\"") && !text.contains("\"3\""));
    }

    #[test]
    fn screenshots_follow_all_results_of_one_step() {
        let messages = [assistant(vec![call("1"), call("2")], StopReason::ToolUse), result("1"), result("2")];
        let sent = for_model(&messages, Api::OpenAi);
        assert_eq!(sent.iter().map(Message::role).collect::<Vec<_>>(), ["assistant", "toolResult", "toolResult", "user"]);
        let Message::User { content, .. } = &sent[3] else { panic!() };
        assert_eq!(content.len(), 3);
        assert_eq!(for_model(&messages, Api::Anthropic).len(), 3);
    }

    #[test]
    fn the_transcript_file_matches_the_electron_version() {
        let item: Item = serde_json::from_str(r#"{"kind":"user","text":"你好"}"#).unwrap();
        assert_eq!(item, Item::User("你好".into()));
    }
}
