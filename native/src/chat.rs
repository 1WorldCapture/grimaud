//! 对话。每个应用一份，在中间；主对话占满应用栏右边。切走再回来，没发出去的草稿还在。

use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, TextareaState},
    notification::Notification,
    spinner::Spinner,
    text::TextView,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::agent::{Agent, Ask, Item};
use crate::field;
use crate::policy::parse_web_url;
use crate::shell::{Shell, drag_area};
use crate::theme::app_tile;

/// 主对话很宽，文字排得太长不好读
const HOME_WIDTH: f32 = 720.;

pub enum ChatEvent {
    Remove,
    Collapse,
}

pub struct Chat {
    name: String,
    icon: Option<Arc<Image>>,
    /// 只有主对话有，用来打开应用和设置
    shell: Option<WeakEntity<Shell>>,
    agent: Entity<Agent>,
    composer: Entity<TextareaState>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ChatEvent> for Chat {}

impl Chat {
    pub fn new(
        name: String,
        icon: Option<Arc<Image>>,
        agent: Entity<Agent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let hint = format!("让 {name} 的 agent 做点什么");
        Self::build(name, icon, None, hint, agent, window, cx)
    }

    /// 主对话
    pub fn home(shell: WeakEntity<Shell>, agent: Entity<Agent>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hint = "想添加什么应用？比如“添加 GitHub”".into();
        Self::build("Grimaud".into(), None, Some(shell), hint, agent, window, cx)
    }

    fn build(
        name: String,
        icon: Option<Arc<Image>>,
        shell: Option<WeakEntity<Shell>>,
        hint: String,
        agent: Entity<Agent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| {
            let mut state =
                TextareaState::new(window, cx).auto_grow(2, 8).placeholder(hint);
            state.set_submit_on_enter(true, cx);
            state
        });
        let on_composer = cx.subscribe_in(&composer, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        let on_agent = cx.observe(&agent, |this, _, cx| {
            // 用户往上翻看时不要拽回底部
            if this.scroll.max_offset().y + this.scroll.offset().y < px(80.) {
                this.scroll.scroll_to_bottom();
            }
            cx.notify();
        });
        let scroll = ScrollHandle::new();
        scroll.scroll_to_bottom();
        Self { name, icon, shell, agent, composer, scroll, _subscriptions: vec![on_composer, on_agent] }
    }

    pub fn set_icon(&mut self, icon: Arc<Image>, cx: &mut Context<Self>) {
        self.icon = Some(icon);
        cx.notify();
    }

    pub fn composer(&self) -> &Entity<TextareaState> {
        &self.composer
    }

    pub fn agent(&self) -> &Entity<Agent> {
        &self.agent
    }

    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() || self.agent.read(cx).is_running() {
            return;
        }
        self.agent.update(cx, |agent, cx| agent.send(text, cx));
        self.composer.update(cx, |composer, cx| composer.set_value("", window, cx));
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn confirm_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detail = "现在的对话会清空，记忆和技能会保留。";
        let answer = window.prompt(PromptLevel::Info, "开始新对话？", Some(detail), &["开始", "取消"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            this.update_in(cx, |this, window, cx| {
                if let Err(error) = this.agent.update(cx, |agent, cx| agent.reset(cx)) {
                    window.push_notification(Notification::error(format!("{error:#}")).title("没能清空对话"), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn header(&self, running: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, icon: &'static str, tip: &'static str| {
            Button::new(id).icon(Icon::default().path(icon)).ghost().small().tooltip(tip)
        };
        let empty = self.agent.read(cx).transcript().is_empty();
        h_flex()
            .h(px(46.))
            .flex_shrink_0()
            .pr_2()
            .gap_1()
            .child(
                drag_area("chat-title").flex().items_center().h_full().flex_1().min_w_0().pl_4().child(
                    div().truncate().font_weight(FontWeight::SEMIBOLD).child(self.name.clone()),
                ),
            )
            .child(
                button("reset", "icons/message-square-plus.svg", "新对话，记忆会保留")
                    .disabled(running || empty)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_reset(window, cx))),
            )
            // 主对话不能移除，也不用给应用腾地方
            .when(self.shell.is_none(), |this| this.child(
                button("remove", "icons/trash.svg", "移除这个应用")
                    .disabled(running)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Remove))),
            ).child(
                button("collapse", "icons/panel-left-close.svg", "收起对话栏，给应用腾地方")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Collapse))),
            ))
    }

    /// 还没说过话时，在中间打个招呼
    fn welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (picture, title, detail) = match &self.shell {
            Some(_) => (
                div().size(px(64.)).child(img("logo.png").size_full()),
                "你好，我是 Grimaud".to_string(),
                "告诉我你在用的网页或 Mac 软件，我帮你加进来。",
            ),
            None => (
                app_tile(&self.name, self.icon.clone(), 52.),
                format!("你好，我是 {} 的 agent", self.name),
                "我可以帮你操作这个应用。",
            ),
        };
        // 没有模型就什么也加不了，所以第一次打开先带用户去设置
        let setup = self.shell.clone().filter(|_| !self.agent.read(cx).has_model());
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .px_6()
            .gap_2()
            .text_center()
            .child(picture.mb_2())
            .child(
                div()
                    .w_full()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .w_full()
                    .text_color(cx.theme().muted_foreground)
                    .child(detail),
            )
            .when_some(setup, |this, shell| {
                this.child(div().pt_3().child(Button::new("setup-model").primary().label("先设置模型").on_click(
                    move |_, window, cx| {
                        shell.update(cx, |shell, cx| shell.open_settings(window, cx)).ok();
                    },
                )))
            })
    }

    fn item(&self, index: usize, item: &Item, cx: &App) -> AnyElement {
        let theme = cx.theme();
        match item {
            Item::User(text) => h_flex()
                .justify_end()
                .child(div().max_w(relative(0.88)).px_3().py_2().rounded(px(12.)).bg(theme.muted).child(text.clone()))
                .into_any_element(),
            Item::Agent(text) => reply(("reply", index), text.clone()).into_any_element(),
            Item::Action(text) => h_flex()
                .gap_2()
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child(div().size(px(5.)).flex_shrink_0().rounded_full().bg(theme.primary))
                .child(div().min_w_0().truncate().child(text.clone()))
                .into_any_element(),
            Item::Error(text) => {
                div().text_size(px(13.)).text_color(theme.danger).child(text.clone()).into_any_element()
            }
            Item::App(id) => self.added(id, cx).into_any_element(),
        }
    }

    /// 刚添加的应用，点一下就打开
    fn added(&self, id: &str, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let shell = self.shell.as_ref().and_then(|shell| shell.upgrade());
        let found = shell.and_then(|shell| {
            let app = shell.read(cx).store().get(id)?;
            Some((shell.clone(), app.name.clone(), shell.read(cx).icon(id)))
        });
        let Some((shell, name, icon)) = found else {
            return div().text_size(px(12.)).text_color(theme.muted_foreground).child("这个应用已经移除").into_any_element();
        };
        let id = id.to_string();
        h_flex()
            .id(ElementId::Name(format!("open-{id}").into()))
            .max_w(px(320.))
            .gap_3()
            .p_2p5()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .cursor_pointer()
            .hover(|this| this.border_color(theme.primary))
            .child(app_tile(&name, icon, 32.))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(name))
            .child(div().flex_shrink_0().text_size(px(13.)).text_color(theme.primary).child("打开"))
            .on_click(move |_, window, cx| shell.update(cx, |shell, cx| shell.open_added(&id, window, cx)))
            .into_any_element()
    }

    fn ask(&self, ask: &Ask, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let answer = |allow: bool| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| this.agent.update(cx, |agent, cx| agent.answer(allow, cx)))
        };
        v_flex()
            .mx_3()
            .p_3()
            .gap_2()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.primary)
            .bg(theme.popover)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(ask.title.clone()))
            .child(div().text_size(px(12.)).text_color(theme.muted_foreground).child(ask.detail.clone()))
            .child(
                h_flex()
                    .pt_1()
                    .gap_2()
                    .justify_end()
                    .child(Button::new("deny").small().label(ask.no).on_click(answer(false)))
                    .child(Button::new("allow").small().primary().label(ask.yes).on_click(answer(true))),
            )
    }

    /// 对话的一栏。主对话里居中，不铺满
    fn column(&self) -> Div {
        v_flex().w_full().flex_shrink_0().when(self.shell.is_some(), |this| this.max_w(px(HOME_WIDTH)).mx_auto())
    }

    fn composer_view(&self, running: bool, asking: bool, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let empty = self.composer.read(cx).value().trim().is_empty();
        let button = if running {
            Button::new("stop-agent")
                .small()
                .label("停止")
                .on_click(cx.listener(|this, _, _, cx| this.agent.update(cx, |agent, _| agent.stop())))
        } else {
            Button::new("send")
                .primary()
                .small()
                .icon(Icon::default().path("icons/arrow-up.svg"))
                .tooltip("发送")
                .disabled(empty)
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
        };
        div().p_3().child(
            v_flex()
                .rounded(px(12.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .p_1()
                .child(field::textarea(&self.composer, |input| input.appearance(false), window, cx))
                .child(
                    h_flex()
                        .justify_between()
                        .p_1()
                        .child(
                            h_flex()
                                .gap_2()
                                .pl_1()
                                .text_size(px(12.))
                                .text_color(theme.muted_foreground)
                                .when(running && !asking, |this| this.child(Spinner::new().xsmall()).child("正在工作")),
                        )
                        .child(button),
                ),
        )
    }
}

/// 回复是 Markdown。GPUI 没有接网络，所以里面的网络图片不会加载，网页内容没法借图片地址把数据带出去。
fn reply(id: impl Into<ElementId>, text: String) -> impl IntoElement {
    TextView::markdown(id, text).selectable(true).on_link_click(|url, _, _, cx| {
        if let Some(url) = parse_web_url(url) {
            cx.open_url(url.as_str());
        }
    })
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let agent = self.agent.read(cx);
        let running = agent.is_running();
        let ask = agent.pending().cloned();
        let streaming = agent.streaming().to_string();
        let items: Vec<_> =
            agent.transcript().iter().enumerate().map(|(index, item)| self.item(index, item, cx)).collect();
        let empty = items.is_empty();
        v_flex()
            .size_full()
            .bg(theme.background)
            .child(self.header(running, cx))
            .when(empty, |this| this.child(self.welcome(cx)))
            .when(!empty, |this| {
                this.child(
                    div().id("messages").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(
                        self.column()
                            .px_4()
                            .py_2()
                            .gap_3()
                            .line_height(relative(1.55))
                            .children(items)
                            .when(!streaming.trim().is_empty(), |this| this.child(reply("streaming", streaming))),
                    ),
                )
            })
            .when_some(ask.as_ref(), |this, ask| this.child(self.column().child(self.ask(ask, cx))))
            .child(self.column().child(self.composer_view(running, ask.is_some(), window, cx)))
    }
}
