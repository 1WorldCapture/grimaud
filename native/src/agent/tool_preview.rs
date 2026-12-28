//! Text suitable for a tool card, shared by live events and legacy session recovery.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use yoagent::types::{AgentMessage, Content, Message};

use super::{Item, prompt};

const MAX_CHARS: usize = 4096;

pub(super) fn redact(text: &str) -> String {
    static QUERY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)(https?://[^\s?#<>"']+)[?#][^\s<>"']*"#).unwrap());
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(\b(?:authorization|set-cookie|cookie)\s*:\s*)[^\r\n]+|(\b(?:[\w-]*token|password|passwd|api[_-]?key|secret)\b["']?\s*[:=]\s*["']?|\bbearer\s+)[^\s&"',}]+"#).unwrap()
    });
    let text = QUERY.replace_all(text, "$1?…");
    SECRET.replace_all(&text, "$1$2[已隐藏]").into_owned()
}

pub(super) fn render(content: &[Content], failed: bool) -> String {
    let mut output = String::new();
    for part in content {
        let text = match part {
            Content::Text { text } if !text.trim().is_empty() => text.as_str(),
            Content::Image { .. } => "（截图已省略）",
            _ => continue,
        };
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(text);
    }
    if output.is_empty() {
        output.push_str("工具没有返回文字");
    }
    let mut preview = redact(&output);
    if let Some((end, _)) = preview.char_indices().nth(MAX_CHARS) {
        preview.truncate(end);
        preview.push_str("\n…（结果过长，仅显示前 4096 个字符）");
    }
    if failed { format!("执行失败：{preview}") } else { preview }
}

fn user_text(message: &AgentMessage) -> Option<&str> {
    let Message::User { content, .. } = message.as_llm()? else { return None };
    match content.as_slice() {
        [Content::Text { text }] => Some(text),
        _ => None,
    }
}

// Never match by tool name alone. Compaction can remove entire turns, and ids can repeat.
pub(super) fn recover(items: &mut [Item], history: &[AgentMessage]) {
    let mut turns = HashMap::new();
    for turn in history.chunk_by(|_, next| !matches!(next.as_llm(), Some(Message::User { .. }))) {
        if let Some(text) = user_text(&turn[0]) {
            turns.entry(text).and_modify(|entry| *entry = None).or_insert(Some(turn));
        }
    }
    let mut counts = HashMap::new();
    for item in items.iter() {
        if let Item::User { text } = item {
            *counts.entry(text.clone()).or_insert(0) += 1;
        }
    }
    for turn in items.chunk_by_mut(|_, next| !matches!(next, Item::User { .. })) {
        let Item::User { text } = &turn[0] else { continue };
        let Some(Some(history)) = turns.get(text.as_str()) else { continue };
        if counts[text] != 1 {
            continue;
        }
        let actions = turn
            .iter_mut()
            .filter_map(|item| match item {
                Item::Action { text, result } => Some((text, result)),
                _ => None,
            })
            .collect::<Vec<_>>();
        if !actions.iter().any(|(_, result)| result.is_none()) {
            continue;
        }
        let mut calls = Vec::new();
        let mut results = HashMap::new();
        for message in history.iter().filter_map(AgentMessage::as_llm) {
            match message {
                Message::Assistant { content, .. } => {
                    for part in content {
                        if let Content::ToolCall { id, name, arguments, .. } = part {
                            calls.push((id, name, prompt::describe_call(name, arguments)));
                        }
                    }
                }
                Message::ToolResult { tool_call_id, tool_name, content, is_error, .. } => {
                    results
                        .entry((tool_call_id, tool_name))
                        .and_modify(|entry| *entry = None)
                        .or_insert(Some((content, *is_error)));
                }
                _ => {}
            }
        }
        if calls.len() != actions.len()
            || !actions.iter().zip(&calls).all(|((label, _), (_, _, expected))| *label == expected || **label == redact(expected))
        {
            continue;
        }
        for ((_, result), (id, name, _)) in actions.into_iter().zip(calls) {
            if let Some(Some((parts, failed))) = results.remove(&(id, name))
                && result.is_none()
            {
                *result = Some(render(parts, failed));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yoagent::types::{StopReason, Usage};

    #[test]
    fn previews_hide_sensitive_values_and_binary_data() {
        let text = "https://example.org/auth?token=secret1#secret2\nAuthorization: Bearer secret3\napi_key=secret4\nCookie: session=secret5\n{\"access_token\":\"secret6\"}";
        let output = render(
            &[Content::Text { text: text.into() }, Content::Image { data: "photo-data".into(), mime_type: "image/png".into() }],
            true,
        );
        assert!(output.starts_with("执行失败：https://example.org/auth?…"));
        assert!(output.contains("截图已省略"));
        assert!(!output.contains("secret") && !output.contains("photo-data"));
        assert_eq!(redact(&output), output);
    }

    #[test]
    fn preview_limit_counts_whole_characters() {
        let text = "字".repeat(MAX_CHARS + 1);
        let output = render(&[Content::Text { text }], false);
        assert_eq!(output.lines().next().unwrap(), "字".repeat(MAX_CHARS));
        assert!(output.contains("结果过长"));
    }

    #[test]
    fn old_results_are_joined_by_call_id_and_never_guessed() {
        let action = Item::Action { text: "点击".into(), result: None };
        let user = Item::User { text: "继续".into() };
        let call = |id| Content::tool_call(id, "click", serde_json::json!({}));
        let result = |id: &str| {
            Message::ToolResult {
                tool_call_id: id.into(),
                tool_name: "click".into(),
                content: vec![Content::Text { text: id.into() }],
                is_error: false,
                timestamp: 0,
            }
            .into()
        };
        let history = vec![
            Message::user("继续").into(),
            Message::assistant(vec![call("a"), call("b")], StopReason::ToolUse, "m", "p", Usage::default()).into(),
            result("b"),
            result("a"),
        ];
        let mut items = vec![user.clone(), action.clone(), action.clone()];
        recover(&mut items, &history);
        assert!(matches!(&items[1], Item::Action {result:Some(text), ..} if text == "a"));
        assert!(matches!(&items[2], Item::Action {result:Some(text), ..} if text == "b"));
        let mut ambiguous = vec![user.clone(), action.clone(), action.clone(), user, action.clone()];
        let before = ambiguous.clone();
        recover(&mut ambiguous, &history);
        assert_eq!(ambiguous, before);
        recover(&mut ambiguous[..2], &history);
        assert_eq!(ambiguous, before);
    }
}
