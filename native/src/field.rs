//! 让系统认得出输入框。
//!
//! 组件库把“文本框”标在外框上，焦点却在里面一层，系统看到的是“没有选中输入框”。
//! 语音输入这类软件先问系统光标在不在输入框里，不在就不放文字。
//! 这里在外面包一层，和里面共用焦点，由它告诉系统这是文本框、写了什么、光标在哪。

use std::ops::Range;

use gpui_kit::accesskit::{ActionData, Node, NodeId, TextDirection, TextPosition, TextSelection};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

macro_rules! field {
    ($name:ident, $state:ty, $element:ident, $role:expr) => {
        /// `adjust` 用来改组件的样子
        pub fn $name(
            state: &Entity<$state>,
            adjust: impl FnOnce($element) -> $element,
            window: &Window,
            cx: &App,
        ) -> Stateful<Div> {
            let input = state.read(cx);
            let shown = input.presentation();
            let secret = shown.is_masked();
            // 没有软件在问的时候不用准备内容
            let content = (window.is_a11y_active() && !secret).then(|| (input.value(), input.selected_range()));
            let (on_focus, on_value) = (state.clone(), state.clone());
            div()
                .id(("field", state.entity_id()))
                .w_full()
                .track_focus(shown.focus_handle())
                .role(if secret { Role::PasswordInput } else { $role })
                .aria_label(shown.placeholder().clone())
                .on_a11y_action(AccessibleAction::Focus, move |_, window, cx| {
                    let focus = on_focus.focus_handle(cx);
                    focus.focus(window, cx);
                })
                .on_a11y_action(AccessibleAction::SetValue, move |data, window, cx| {
                    if let Some(ActionData::Value(value)) = data {
                        let value = value.to_string();
                        on_value.update(cx, |input, cx| input.replace_all(value, window, cx));
                    }
                })
                .when_some(content, |this, (text, selected)| {
                    this.aria_value(text.clone()).a11y_synthetic_children(move |tree| {
                        let lines = lines(&text);
                        let ids: Vec<NodeId> = (0..lines.len()).map(|index| tree.synthetic_node_id(index)).collect();
                        for (id, line) in ids.iter().zip(&lines) {
                            tree.push_child(*id, run(&text[line.clone()]));
                        }
                        let at = |offset| {
                            let (line, character_index) = position(&text, &lines, offset);
                            TextPosition { node: ids[line], character_index }
                        };
                        let selection = TextSelection { anchor: at(selected.start), focus: at(selected.end) };
                        tree.parent_node().set_text_selection(selection);
                    })
                })
                // 外框不再单独算一个文本框
                .child(adjust($element::new(state)).role(None))
        }
    };
}

field!(input, InputState, Input, Role::TextInput);
field!(textarea, TextareaState, Textarea, Role::MultilineTextInput);

/// 每一行的范围，带上行尾的换行。最后总有一行，光标在末尾时才有地方放
fn lines(text: &str) -> Vec<Range<usize>> {
    let mut start = 0;
    let mut lines: Vec<_> = text
        .split_inclusive('\n')
        .map(|line| {
            let range = start..start + line.len();
            start = range.end;
            range
        })
        .collect();
    if text.is_empty() || text.ends_with('\n') {
        lines.push(start..start);
    }
    lines
}

fn run(line: &str) -> Node {
    let mut node = Node::new(Role::TextRun);
    node.set_value(line);
    node.set_character_lengths(line.chars().map(|c| c.len_utf8() as u8).collect::<Vec<_>>());
    node.set_text_direction(TextDirection::LeftToRight);
    node
}

/// 字节位置在第几行的第几个字
fn position(text: &str, lines: &[Range<usize>], offset: usize) -> (usize, usize) {
    let line = lines.iter().rposition(|line| line.start <= offset).unwrap_or(0);
    let before = text.get(lines[line].start..offset).unwrap_or_default();
    (line, before.chars().count())
}

#[cfg(test)]
mod tests {
    use super::{lines, position};

    #[test]
    fn the_caret_is_reported_in_characters_of_its_line() {
        let text = "你好\nab\n";
        let lines = lines(text);
        assert_eq!(lines, [0..7, 7..10, 10..10]);
        let at = |offset| position(text, &lines, offset);
        assert_eq!([at(0), at(6), at(7), at(9), at(10)], [(0, 0), (0, 2), (1, 0), (1, 2), (2, 0)]);
        assert_eq!(position("", &super::lines(""), 0), (0, 0));
    }
}
