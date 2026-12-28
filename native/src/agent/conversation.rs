//! Bridge yoagent events to Sewana. Only persist the existing, compact transcript format.

use gpui_kit::{App, AppContext, Entity};
use sewana_core::{
    ActivitySnapshot, Event, RunError, RunFinished, RunOutcome, RunStarted, TextMessageChunk, TextMessageEnd, ToolCallEnd,
    ToolCallResult, ToolCallStart, ToolContent,
};
use sewana_store::{ChatMessage, Role, RunStatus, Thread, ToolCallStatus};
use sewana_ui::ThreadModel;
use uuid::Uuid;
use yoagent::types::{AgentEvent, AgentMessage, Content, Message, StopReason, StreamDelta};

use super::{Item, prompt, tool_preview};

fn id() -> String {
    Uuid::new_v4().to_string()
}

fn chunk(message_id: &str, role: &str, text: String) -> Event {
    Event::TextMessageChunk(TextMessageChunk {
        message_id: Some(message_id.into()),
        role: Some(role.into()),
        delta: Some(text),
        name: None,
        subagent_run_id: None,
        meta: Default::default(),
    })
}

fn end(message_id: String) -> Event {
    Event::TextMessageEnd(TextMessageEnd { message_id, subagent_run_id: None, meta: Default::default() })
}

fn activity(kind: &str, text: String) -> Event {
    Event::ActivitySnapshot(ActivitySnapshot {
        message_id: id(),
        activity_type: kind.into(),
        content: text.into(),
        replace: None,
        subagent_run_id: None,
        meta: Default::default(),
    })
}

fn tool_start(key: String, name: String) -> [Event; 2] {
    [
        Event::ToolCallStart(ToolCallStart {
            tool_call_id: key.clone(),
            tool_call_name: name,
            parent_message_id: None,
            subagent_run_id: None,
            meta: Default::default(),
        }),
        Event::ToolCallEnd(ToolCallEnd { tool_call_id: key, subagent_run_id: None, meta: Default::default() }),
    ]
}

fn tool_result(key: String, result: &str) -> Event {
    Event::ToolCallResult(ToolCallResult {
        tool_call_id: key,
        message_id: id(),
        content: ToolContent::Text(result.into()),
        role: None,
        subagent_run_id: None,
        meta: Default::default(),
    })
}

impl Item {
    fn events(self) -> Vec<Event> {
        let (role, text) = match self {
            Self::User { text } => ("user", text),
            Self::Agent { text } => ("assistant", text),
            Self::Action { text, result } => {
                let key = id();
                let mut events = Vec::from(tool_start(key.clone(), tool_preview::redact(&text)));
                events.push(tool_result(key, result.as_deref().unwrap_or_default()));
                return events;
            }
            Self::Error { text } => return vec![activity("error", text)],
            Self::App { text } => return vec![activity("app", text)],
        };
        let key = id();
        vec![chunk(&key, role, text), end(key)]
    }

    pub fn from_message(message: &ChatMessage) -> Option<Self> {
        match message.role {
            Role::User => Some(Self::User { text: message.content.clone() }),
            Role::Assistant if !message.content.trim().is_empty() => Some(Self::Agent { text: message.content.clone() }),
            Role::Activity => {
                let (kind, value) = message.activity.as_ref()?;
                let text = value.as_str()?.to_owned();
                match kind.as_str() {
                    "error" => Some(Self::Error { text }),
                    "app" => Some(Self::App { text }),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

fn restore(items: Vec<Item>) -> Thread {
    let mut thread = Thread::new(id());
    for event in items.into_iter().flat_map(Item::events) {
        thread.apply(&event);
    }
    thread
}

fn transcript(thread: &Thread) -> Vec<Item> {
    let mut items = Vec::new();
    let notices: std::collections::HashMap<_, _> = thread
        .runs
        .iter()
        .filter_map(|run| {
            let text = match &run.status {
                RunStatus::Cancelled => "已停止",
                RunStatus::Failed { message, .. } => message.as_str(),
                _ => return None,
            };
            Some((run.id.as_str(), text))
        })
        .collect();
    let mut messages = thread.main_messages().filter(|m| !m.streaming).peekable();
    while let Some(message) = messages.next() {
        items.extend(Item::from_message(message));
        for key in &message.tool_call_ids {
            if let Some(call) = thread.tool_call(key) {
                let result = match call.status {
                    ToolCallStatus::Abandoned => Some("已停止".into()),
                    _ => call.result.clone().filter(|text| !text.is_empty()),
                };
                items.push(Item::Action { text: call.name.clone(), result });
            }
        }
        // The run notice is a row in ChatView, not a second message in the thread.
        if let Some(run) = message.run_id.as_deref()
            && messages.peek().and_then(|next| next.run_id.as_deref()) != Some(run)
            && let Some(text) = notices.get(run)
        {
            items.push(Item::Error { text: (*text).into() });
        }
    }
    items
}

pub(super) struct Conversation {
    pub model: Entity<ThreadModel>,
    pending: Option<String>,
    // Tool ids returned by the provider can repeat across turns.
    turn: String,
}

impl Conversation {
    pub fn new(items: Vec<Item>, cx: &mut App) -> Self {
        let model = cx.new(|_| ThreadModel::new(restore(items)));
        Self { model, pending: None, turn: id() }
    }

    pub fn reset(&mut self, cx: &mut App) {
        self.pending = None;
        self.model.update(cx, |model, cx| model.replace(Thread::new(id()), cx));
    }

    pub fn transcript(&self, cx: &App) -> Vec<Item> {
        transcript(&self.model.read(cx).thread)
    }

    pub fn start(&self, text: String, cx: &mut App) {
        let mut events = vec![Event::RunStarted(RunStarted {
            thread_id: self.model.read(cx).thread.id.clone(),
            run_id: id(),
            protocol_version: None,
            parent_run_id: None,
            input: None,
            meta: Default::default(),
        })];
        events.extend(Item::User { text }.events());
        self.apply(events, cx);
    }

    pub fn complete(&mut self, cancelled: bool, failure: Option<String>, cx: &mut App) {
        self.discard_partial(cx);
        let thread = &self.model.read(cx).thread;
        let Some(run) = thread.runs.last().filter(|run| run.is_running()) else { return };
        let event = match failure {
            Some(message) if !cancelled => {
                Event::RunError(RunError { message, code: None, usage: None, meta: Default::default() })
            }
            _ => Event::RunFinished(RunFinished {
                thread_id: thread.id.clone(),
                run_id: run.id.clone(),
                outcome: cancelled.then_some(RunOutcome::Cancelled),
                result: None,
                usage: None,
                meta: Default::default(),
            }),
        };
        self.apply(vec![event], cx);
    }

    pub fn add(&self, item: Item, cx: &mut App) {
        self.apply(item.events(), cx);
    }

    fn apply(&self, events: Vec<Event>, cx: &mut App) {
        if !events.is_empty() {
            let batch: Vec<_> = events.into_iter().map(|event| (event, None)).collect();
            self.model.update(cx, |model, cx| model.apply_batch(&batch, cx));
        }
    }

    // Use the final provider text even when a retry, refusal or stop cut the stream short.
    fn finish(&mut self, mut texts: impl Iterator<Item = String>, cx: &mut App) {
        let mut events = Vec::new();
        if let Some(key) = self.pending.take() {
            self.model.update(cx, |model, _| {
                if let Some(message) = model.thread.messages.iter_mut().rev().find(|m| m.id == key) {
                    message.content = texts.next().unwrap_or_default();
                }
            });
            events.push(end(key));
        }
        events.extend(texts.flat_map(|text| Item::Agent { text }.events()));
        self.apply(events, cx);
    }

    fn discard_partial(&mut self, cx: &mut App) {
        self.finish(std::iter::empty(), cx);
    }

    pub fn receive(&mut self, events: impl Iterator<Item = AgentEvent>, failure: &mut Option<String>, cx: &mut App) {
        let mut batch = Vec::new();
        for event in events {
            match event {
                AgentEvent::MessageStart { message: AgentMessage::Llm(Message::Assistant { .. }) } => {
                    self.apply(std::mem::take(&mut batch), cx);
                    self.discard_partial(cx);
                    self.turn = id();
                }
                AgentEvent::MessageUpdate { delta: StreamDelta::Text { delta }, .. } => {
                    batch.push(chunk(self.pending.get_or_insert_with(id), "assistant", delta));
                }
                AgentEvent::MessageEnd {
                    message: AgentMessage::Llm(Message::Assistant { content, stop_reason, error_message, .. }),
                } => {
                    self.apply(std::mem::take(&mut batch), cx);
                    *failure = match stop_reason {
                        StopReason::Error => Some(prompt::explain(error_message.as_deref().unwrap_or("模型出错了"))),
                        StopReason::Refusal => Some(error_message.unwrap_or_else(|| "模型拒绝了这个请求".into())),
                        StopReason::Length => Some("回复太长被截断了，可以让它继续".into()),
                        _ => None,
                    };
                    if matches!(stop_reason, StopReason::Error | StopReason::Aborted) {
                        self.discard_partial(cx);
                    } else {
                        self.finish(
                            content.into_iter().filter_map(|block| match block {
                                Content::Text { text } if !text.trim().is_empty() => Some(text),
                                _ => None,
                            }),
                            cx,
                        );
                    }
                }
                // Only pass a display label and a bounded text preview to the UI store.
                AgentEvent::ToolExecutionStart { tool_call_id, tool_name, args } => {
                    let key = format!("{}:{tool_call_id}", self.turn);
                    batch.extend(tool_start(key, tool_preview::redact(&prompt::describe_call(&tool_name, &args))));
                }
                AgentEvent::ToolExecutionEnd { tool_call_id, result, is_error, .. } => {
                    let preview = tool_preview::render(&result.content, is_error);
                    batch.push(tool_result(format!("{}:{tool_call_id}", self.turn), &preview));
                }
                _ => {}
            }
        }
        self.apply(batch, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sewana_ui::{Row, RowLayout};

    #[test]
    fn legacy_transcript_round_trips_without_exposing_internal_rows() {
        let json = r#"[{"kind":"user","text":"加一个网页"},{"kind":"action","text":"添加网页"},{"kind":"app","text":"id-1"},{"kind":"agent","text":"**完成**"},{"kind":"error","text":"已停止"}]"#;
        let thread = restore(serde_json::from_str(json).unwrap());
        assert!(thread.issues.is_empty());
        assert_eq!(RowLayout::build(&thread).len(), 5);
        assert_eq!(serde_json::to_string(&transcript(&thread)).unwrap(), json);
    }

    #[test]
    fn an_unfinished_reply_is_visible_but_not_persisted() {
        let mut thread = restore(vec![Item::User { text: "你好".into() }]);
        let prefix = "这是第一段。\n\n".repeat(100);
        thread.apply(&chunk("reply", "assistant", prefix.clone()));
        thread.apply(&chunk("reply", "assistant", "第二段".into()));
        let rows = RowLayout::build(&thread);
        assert!(matches!(rows.rows.last(), Some(Row::MessagePart(id, _)) if id == "reply"));
        assert_eq!(transcript(&thread), [Item::User { text: "你好".into() }]);
        thread.apply(&end("reply".into()));
        assert_eq!(transcript(&thread), [Item::User { text: "你好".into() }, Item::Agent { text: format!("{prefix}第二段") }]);
        assert!(thread.issues.is_empty());
    }
}
