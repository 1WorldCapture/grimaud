//! 中间的对话栏。每个应用一份，切走再回来，没发出去的草稿还在。

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::shell::drag_area;

pub enum ChatEvent {
    Remove,
    Collapse,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    User(String),
    /// 应用自己说的话，不是 agent 的回复
    Notice(String),
}

pub struct Chat {
    name: String,
    items: Vec<Item>,
    composer: Entity<TextareaState>,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

impl EventEmitter<ChatEvent> for Chat {}

impl Chat {
    pub fn new(name: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            let mut state =
                TextareaState::new(window, cx).auto_grow(2, 8).placeholder(format!("让 {name} 的 agent 做点什么"));
            state.set_submit_on_enter(true, cx);
            state
        });
        let subscription = cx.subscribe_in(&composer, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        Self { name, items: vec![], composer, scroll: ScrollHandle::new(), _subscription: subscription }
    }

    pub fn composer(&self) -> &Entity<TextareaState> {
        &self.composer
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.items.push(Item::User(text));
        self.items.push(Item::Notice("agent 还没有接上，这一版先用来试外壳和网页。".into()));
        self.composer.update(cx, |composer, cx| composer.set_value("", window, cx));
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, icon: &'static str, tip: &'static str| {
            Button::new(id).icon(Icon::default().path(icon)).ghost().small().tooltip(tip)
        };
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
                button("remove", "icons/trash.svg", "移除这个应用").on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Remove))),
            )
            .child(
                button("collapse", "icons/panel-left-close.svg", "收起对话栏，给应用腾地方")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Collapse))),
            )
    }

    fn item(item: &Item, cx: &App) -> AnyElement {
        let theme = cx.theme();
        match item {
            Item::User(text) => h_flex()
                .justify_end()
                .child(div().max_w(relative(0.88)).px_3().py_2().rounded(px(12.)).bg(theme.muted).child(text.clone()))
                .into_any_element(),
            Item::Notice(text) => {
                div().text_size(px(13.)).text_color(theme.muted_foreground).child(text.clone()).into_any_element()
            }
        }
    }
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let empty = self.composer.read(cx).value().trim().is_empty();
        v_flex()
            .size_full()
            .bg(theme.background)
            .child(self.header(cx))
            .child(
                v_flex()
                    .id("messages")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px_4()
                    .py_2()
                    .gap_3()
                    .line_height(relative(1.55))
                    .when(self.items.is_empty(), |this| {
                        this.child(
                            div().text_color(theme.muted_foreground).child("先在右侧登录，然后告诉它要做什么。"),
                        )
                    })
                    .children(self.items.iter().map(|item| Self::item(item, cx))),
            )
            .child(
                div().p_3().child(
                    v_flex()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.popover)
                        .p_1()
                        .child(Textarea::new(&self.composer).appearance(false))
                        .child(
                            h_flex().justify_end().p_1().child(
                                Button::new("send")
                                    .primary()
                                    .small()
                                    .icon(Icon::default().path("icons/arrow-up.svg"))
                                    .tooltip("发送")
                                    .disabled(empty)
                                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                            ),
                        ),
                ),
            )
    }
}
