//! “添加应用”对话框的内容。

use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::app_icon;

const SUGGESTED: [(&str, &str); 4] = [
    ("Gmail", "https://mail.google.com/"),
    ("Google 日历", "https://calendar.google.com/"),
    ("Notion", "https://www.notion.so/"),
    ("GitHub", "https://github.com/"),
];

/// 用户要加的网页
pub struct Submit {
    pub url: String,
    pub name: String,
}

pub struct AddApp {
    url: Entity<InputState>,
    name: Entity<InputState>,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Submit> for AddApp {}

impl Focusable for AddApp {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.url.focus_handle(cx)
    }
}

impl AddApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| InputState::new(window, cx).placeholder("mail.google.com"));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("可不填"));
        let subscriptions = [&url, &name]
            .map(|input| {
                cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit(cx);
                    }
                })
            })
            .into();
        Self { url, name, error: None, _subscriptions: subscriptions }
    }

    pub fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let url = self.url.read(cx).value().to_string();
        let name = self.name.read(cx).value().to_string();
        cx.emit(Submit { url, name });
    }
}

impl Render for AddApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1p5()
                .child(div().text_size(px(12.)).text_color(theme.muted_foreground).child(label))
                .child(Input::new(input))
        };
        v_flex()
            .gap_4()
            .child(field("网址", &self.url))
            .child(field("名称", &self.name))
            .when_some(self.error.clone(), |this, error| this.child(div().text_color(theme.danger).child(error)))
            .child(
                h_flex()
                    .justify_end()
                    .child(Button::new("add").primary().label("添加").on_click(cx.listener(|this, _, _, cx| this.submit(cx)))),
            )
            .child(
                h_flex().flex_wrap().gap_2().pt_4().border_t_1().border_color(theme.border).children(SUGGESTED.map(|(name, url)| {
                    h_flex()
                        .id(name)
                        .gap_2()
                        .p_1p5()
                        .pr_3()
                        .rounded(px(9.))
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(app_icon(name, 24.))
                        .child(name)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(Submit { url: url.into(), name: name.into() })))
                })),
            )
    }
}
