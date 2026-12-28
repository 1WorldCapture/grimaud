//! 给组起名字的对话框内容。

use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use gpui_kit::*;

use crate::field;

pub struct Named(pub String);

pub struct GroupName {
    name: Entity<InputState>,
    _submit: Subscription,
}

impl EventEmitter<Named> for GroupName {}

impl Focusable for GroupName {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl GroupName {
    pub fn new(current: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(current));
        name.update(cx, |name, cx| name.select_all(window, cx));
        let submit = cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit(cx);
            }
        });
        Self { name, _submit: submit }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().to_string();
        cx.emit(Named(name));
    }
}

impl Render for GroupName {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_4().child(field::input(&self.name, |input| input, window, cx)).child(
            h_flex()
                .justify_end()
                .child(Button::new("name").primary().label("完成").on_click(cx.listener(|this, _, _, cx| this.submit(cx)))),
        )
    }
}
