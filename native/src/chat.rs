//! Workspace integration for Sewana's conversation view.

use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use sewana_ui::{
    ChatEvent as ViewEvent, ChatView, ToolRenderers,
    chat_view::{Approval, Embedding},
};

use crate::agent::{Agent, Item};
use crate::field;
use crate::policy::parse_web_url;
use crate::shell::{Shell, drag_area};
use crate::theme::app_tile;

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
    view: Entity<ChatView>,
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
        Self::build(name, icon, None, agent, window, cx)
    }

    pub fn home(shell: WeakEntity<Shell>, agent: Entity<Agent>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build("Grimaud".into(), None, Some(shell), agent, window, cx)
    }

    fn build(
        name: String,
        icon: Option<Arc<Image>>,
        shell: Option<WeakEntity<Shell>>,
        agent: Entity<Agent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let model = agent.read(cx).thread().clone();
        let view = cx.new(|cx| {
            let mut view = ChatView::new(model, ToolRenderers::default(), window, cx);
            let (welcome, hint) = if shell.is_some() {
                ("告诉我你在用的网页或 Mac 软件，我帮你加进来。".into(), "想添加什么应用？比如“添加 GitHub”".into())
            } else {
                (format!("我可以帮你操作「{name}」。"), format!("让 {name} 的助手做点什么"))
            };
            view.set_welcome(welcome, std::iter::empty::<String>(), cx);
            view.composer().update(cx, |input, cx| input.set_placeholder(hint, window, cx));
            view.embedding = Some(embedding(shell.clone(), agent.clone()));
            view
        });
        let events = cx.subscribe(&view, |this, _, event: &ViewEvent, cx| {
            this.agent.update(cx, |agent, cx| match event {
                ViewEvent::Send(text) => agent.send(text.clone(), cx),
                ViewEvent::Cancel => agent.stop(),
                ViewEvent::Answer { interrupt_id, approved } => {
                    if agent.pending().is_some_and(|ask| ask.id == *interrupt_id) {
                        agent.answer(*approved, cx);
                    }
                }
            });
        });
        let changes = cx.observe(&agent, |this, _, cx| {
            cx.notify();
            this.view.update(cx, |_, cx| cx.notify());
        });
        Self { name, icon, shell, agent, view, _subscriptions: vec![events, changes] }
    }

    pub fn view(&self) -> &Entity<ChatView> {
        &self.view
    }

    pub fn set_icon(&mut self, icon: Arc<Image>, cx: &mut Context<Self>) {
        self.icon = Some(icon);
        cx.notify();
    }

    pub fn agent(&self) -> &Entity<Agent> {
        &self.agent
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
        let empty = self.view.read(cx).row_count() == 0;
        h_flex()
            .h(px(46.))
            .flex_shrink_0()
            .pr_2()
            .gap_1()
            .child(
                drag_area("chat-title")
                    .flex()
                    .items_center()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .pl_4()
                    .gap_2()
                    .when(self.shell.is_none(), |bar| bar.child(app_tile(&self.name, self.icon.clone(), 22.)))
                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(self.name.clone())),
            )
            .child(
                button("reset", "icons/message-square-plus.svg", "新对话，记忆会保留")
                    .disabled(running || empty)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_reset(window, cx))),
            )
            // 主对话不能移除，也不用给应用腾地方
            .when(self.shell.is_none(), |this| {
                this.child(
                    button("remove", "icons/trash.svg", "删除这个应用")
                        .disabled(running)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Remove))),
                )
                .child(
                    button("collapse", "icons/panel-left-close.svg", "收起对话栏，给应用腾地方")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Collapse))),
                )
            })
    }
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(self.header(self.agent.read(cx).is_running(), cx))
            .child(div().flex_1().min_h_0().child(self.view.clone()))
    }
}

fn embedding(shell: Option<WeakEntity<Shell>>, agent: Entity<Agent>) -> Embedding {
    let home = shell.clone();
    let setup = agent.clone();
    Embedding {
        open_link: |url, cx| {
            if let Some(url) = parse_web_url(url) {
                cx.open_url(url.as_str());
            }
        },
        field: |state, input, window, cx| field::textarea(state, |_| input, window, cx).into_any_element(),
        welcome_action: Box::new(move |cx| {
            let shell = home.clone().filter(|_| !setup.read(cx).has_model())?;
            Some(
                Button::new("setup-model")
                    .primary()
                    .label("先设置模型")
                    .on_click(move |_, window, cx| {
                        shell.update(cx, |shell, cx| shell.open_settings(window, cx)).ok();
                    })
                    .into_any_element(),
            )
        }),
        approval: Box::new(move |cx| {
            let ask = agent.read(cx).pending()?;
            Some(Approval {
                id: ask.id.clone(),
                title: ask.title.clone(),
                detail: ask.detail.clone(),
                approve: ask.yes,
                reject: ask.no,
            })
        }),
        activity: Box::new(move |message, cx| match Item::from_message(message) {
            Some(Item::App { text: id }) => added(shell.as_ref(), &id, cx),
            Some(Item::Error { text }) => div().text_sm().text_color(cx.theme().danger).child(text).into_any_element(),
            _ => div().into_any_element(),
        }),
    }
}

fn added(shell: Option<&WeakEntity<Shell>>, id: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let shell = shell.and_then(|shell| shell.upgrade());
    let found = shell.and_then(|shell| {
        let app = shell.read(cx).store().get(id)?;
        Some((shell.clone(), app.name.clone(), shell.read(cx).icon(id)))
    });
    let Some((shell, name, icon)) = found else {
        return div().text_size(px(12.)).text_color(theme.muted_foreground).child("这个应用已经删除").into_any_element();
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
