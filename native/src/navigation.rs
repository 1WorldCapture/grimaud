//! Bind Back in the bubble phase so focused controls and overlays go first.

use gpui_kit::*;

pub fn on_back<T: 'static>(
    cx: &Context<T>,
    back: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, event: &KeyDownEvent, window, cx| {
        if event.keystroke.key != "escape" || event.keystroke.modifiers != Modifiers::default() {
            return;
        }
        cx.stop_propagation();
        if !event.is_held {
            back(this, window, cx);
        }
    })
}
