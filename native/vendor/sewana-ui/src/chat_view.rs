//! The conversation: a virtualized message list, collapsible actions with approvals, and the
//! composer.

use std::collections::{HashMap, HashSet};

use gpui_kit::{
    AnyElement, App, AppContext, BoxShadow, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, InteractiveElement, IntoElement, Overflow, ParentElement, Render, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Subscription, Window,
    base::{Button as PlainButton, SelectableText},
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, StyledExt,
        button::{Button, ButtonVariants},
        clipboard::Clipboard,
        h_flex,
        input::{InputEvent, Textarea, TextareaState},
        message_scroller::{MessageScroller, MessageScrollerState},
        spinner::Spinner,
        tag::Tag,
        text::{TextView, TextViewState, TextViewStyle},
        tooltip::Tooltip,
        v_flex,
    },
    div, hsla, point,
    prelude::FluentBuilder,
    px, relative, rems,
};
use serde_json::{Value, json};
use sewana_core::Interrupt;
use sewana_store::{
    Change, ChatMessage, Role, RunStatus, SubagentStatus, Thread, ToolCallState, ToolCallStatus,
};

use crate::{
    markdown::{args_summary, fenced, json_block},
    model::{PART_BYTES, Row, RowLayout, ThreadChanged, ThreadModel, split_markdown},
    panels::subagent_status_label,
    renderers::ToolRenderers,
};

/// What the user asked for; the app turns these into runs.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatEvent {
    Send(String),
    Cancel,
    /// Answer one pending interrupt.
    Answer {
        interrupt_id: String,
        approved: bool,
    },
}

/// Shown in an empty chat unless [`ChatView::set_welcome`] says otherwise.
pub const DEFAULT_WELCOME: &str = "有什么可以帮你的？";

/// Hooks for workspaces that own the title bar, accessibility and navigation policy.
pub struct Embedding {
    pub format_reply: fn(TextView) -> TextView,
    pub open_link: fn(&str, &mut App),
    pub field: fn(&Entity<TextareaState>, Textarea, &Window, &App) -> AnyElement,
    pub activity: Box<dyn Fn(&ChatMessage, &App) -> AnyElement>,
    pub welcome_action: Box<dyn Fn(&App) -> Option<AnyElement>>,
    pub approval: Box<dyn Fn(&App) -> Option<Approval>>,
}

/// A host request may precede the first tool call or even the model request.
pub struct Approval {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub approve: &'static str,
    pub reject: &'static str,
}

const COLUMN: gpui_kit::Pixels = px(744.);

fn command(call: &ToolCallState) -> Option<&str> {
    call.name.strip_prefix("运行命令：")
}

fn exit_code(call: &ToolCallState) -> Option<i64> {
    command(call)?;
    call.result.as_deref()?.lines().next()?.strip_prefix("退出码 ")?.parse().ok()
}

fn failed_call(call: &ToolCallState) -> bool {
    call.result.as_deref().is_some_and(|text| text.starts_with("执行失败："))
        || exit_code(call).is_some_and(|code| code != 0)
}

fn duration_secs(first: &ToolCallState, last: &ToolCallState) -> Option<u64> {
    let seconds = last.finished?.at_ms?.checked_sub(first.started.at_ms?)? / 1000;
    (seconds > 0).then_some(seconds)
}

fn secondary(cx: &App) -> gpui_kit::Hsla {
    if cx.theme().is_dark() { cx.theme().muted_foreground } else { gpui_kit::rgb(0x797c80).into() }
}

fn tool_output(call: &ToolCallState, result: &str, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let muted = secondary(cx);
    let id = &call.id;
    let cmd = command(call);
    let success = call.status == ToolCallStatus::Completed
        && !failed_call(call)
        && result != "已停止"
        && (cmd.is_none() || exit_code(call) == Some(0));
    let output = if let Some(cmd) = cmd {
        let text = if success {
            result.strip_prefix("退出码 0").unwrap_or(result).trim_start_matches('\n')
        } else {
            result
        };
        format!("$ {cmd}\n{text}").trim_end().to_string()
    } else {
        match serde_json::from_str::<Value>(result) {
            Ok(value @ (Value::Object(_) | Value::Array(_))) => {
                serde_json::to_string_pretty(&value).unwrap_or_default()
            }
            _ => result.to_owned(),
        }
    };
    v_flex()
        .w_full()
        .min_w_0()
        .rounded(px(10.))
        .border_1()
        .border_color(theme.foreground.opacity(0.10))
        .bg(theme.foreground.opacity(0.055))
        .px_2()
        .py_1()
        .gap_1()
        .text_size(px(12.5))
        .text_color(theme.foreground.opacity(0.74))
        .font_weight(FontWeight::NORMAL)
        .child(
            h_flex().justify_between().child(if cmd.is_some() { "Shell" } else { "操作结果" }).child(
                Clipboard::new(format!("copy-output-{id}"))
                    .small()
                    .tooltip("复制输出")
                    .accessibility_label("复制输出")
                    .value(output.clone()),
            ),
        )
        .child(
            div()
                .id(SharedString::from(format!("tool-output-{}", call.id)))
                .max_h(px(180.))
                .overflow_y_scroll()
                .line_height(px(20.))
                .font_family(theme.mono_font_family.clone())
                .child(SelectableText::new(SharedString::from(format!("output-text-{id}")), output)),
        )
        .when(success, |el| {
            el.child(
                h_flex()
                    .justify_end()
                    .gap_1()
                    .text_color(muted)
                    .child(Icon::new(IconName::Check).xsmall())
                    .child("成功"),
            )
        })
}

pub struct ChatView {
    pub embedding: Option<Embedding>,
    model: Entity<ThreadModel>,
    layout: RowLayout,
    scroller: Entity<MessageScrollerState>,
    composer: Entity<TextareaState>,
    renderers: ToolRenderers,
    /// Per-message markdown state, fed incrementally while text streams.
    texts: HashMap<String, Entity<TextViewState>>,
    groups: HashSet<String>,
    expanded: HashSet<String>,
    collapsed: HashSet<String>,
    /// Interrupts answered locally but not yet sent (several may be pending at once).
    answered: HashMap<String, bool>,
    title: SharedString,
    subtitle: SharedString,
    connected: bool,
    welcome: SharedString,
    suggestions: Vec<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ChatEvent> for ChatView {}

impl ChatView {
    pub fn new(
        model: Entity<ThreadModel>,
        renderers: ToolRenderers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let layout = RowLayout::build(&model.read(cx).thread);
        let count = layout.len();
        let scroller = cx.new(|cx| MessageScrollerState::new(count, cx));
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .placeholder("输入消息，按回车发送，Shift + 回车换行")
                .submit_on_enter(true)
        });
        let subscriptions = vec![
            cx.observe_in(&scroller, window, |_, scroller, window, cx| {
                // Expanding a row can create overflow only after the list measures it.
                let before = scroller.read(cx).is_scrolled_up();
                cx.on_next_frame(window, move |this, _, cx| {
                    if before != this.scroller.read(cx).is_scrolled_up() {
                        cx.notify();
                    }
                });
                cx.notify();
            }),
            cx.subscribe(&model, |this, _, event: &ThreadChanged, cx| this.on_thread_changed(event, cx)),
            cx.subscribe_in(&composer, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        ChatView {
            embedding: None,
            model,
            layout,
            scroller,
            composer,
            renderers,
            texts: HashMap::new(),
            groups: HashSet::new(),
            expanded: HashSet::new(),
            collapsed: HashSet::new(),
            answered: HashMap::new(),
            title: "新对话".into(),
            subtitle: SharedString::default(),
            connected: true,
            welcome: DEFAULT_WELCOME.into(),
            suggestions: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn model(&self) -> &Entity<ThreadModel> {
        &self.model
    }

    pub fn set_header(
        &mut self,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.title = title.into();
        self.subtitle = subtitle.into();
        cx.notify();
    }

    /// Whether there is an agent to send to (the composer is disabled otherwise).
    pub fn set_connected(&mut self, connected: bool, cx: &mut Context<Self>) {
        self.connected = connected;
        cx.notify();
    }

    /// What an empty chat shows: a line of text, and suggested drafts.
    pub fn set_welcome<S: Into<SharedString>>(
        &mut self,
        text: impl Into<SharedString>,
        suggestions: impl IntoIterator<Item = S>,
        cx: &mut Context<Self>,
    ) {
        self.welcome = text.into();
        self.suggestions = suggestions.into_iter().map(Into::into).collect();
        cx.notify();
    }

    pub fn row_count(&self) -> usize {
        self.layout.len()
    }

    pub fn rows(&self) -> &[Row] {
        &self.layout.rows
    }

    /// Put the cursor in the composer of `chat`.
    pub fn focus_composer(chat: &Entity<ChatView>, window: &mut Window, cx: &mut App) {
        let composer = chat.read(cx).composer.clone();
        composer.update(cx, |state, cx| state.focus(window, cx));
    }

    /// Replace the text in the composer of `chat` (e.g. to prefill a draft); nothing is sent.
    pub fn set_draft(chat: &Entity<ChatView>, text: &str, window: &mut Window, cx: &mut App) {
        let composer = chat.read(cx).composer.clone();
        composer.update(cx, |state, cx| state.set_value(text.to_string(), window, cx));
    }

    pub fn composer(&self) -> &Entity<TextareaState> {
        &self.composer
    }

    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() || !self.connected || self.model.read(cx).thread.is_running() {
            return;
        }
        self.composer.update(cx, |state, cx| state.set_value("", window, cx));
        self.scroller.update(cx, |state, cx| state.scroll_to_end(cx));
        cx.emit(ChatEvent::Send(text));
    }

    fn on_thread_changed(&mut self, event: &ThreadChanged, cx: &mut Context<Self>) {
        // Feed streamed text to its markdown state; `set_text` appends when the new text
        // extends the old, so only the tail is reparsed.
        let mut updates = Vec::new();
        {
            let thread = &self.model.read(cx).thread;
            for change in &event.changes {
                if let Change::Message(id) = change
                    && let Some(message) = thread.message(id)
                {
                    let parts = part_ranges(message);
                    for (k, range) in parts.iter().enumerate() {
                        if let Some(state) = self.texts.get(&part_key(id, k)) {
                            updates.push((state.clone(), message.content[range.clone()].to_string()));
                        }
                    }
                }
            }
        }
        if event.changes.iter().any(|c| matches!(c, Change::Messages)) {
            self.texts.clear();
            self.groups.clear();
            self.expanded.clear();
            self.collapsed.clear();
            self.answered.clear();
            updates.clear();
        }
        for (state, content) in updates {
            state.update(cx, |state, cx| state.set_text(&content, cx));
        }
        if event.changes.iter().any(|c| matches!(c, Change::Run(_))) {
            // A new run answers (or invalidates) what was clicked before.
            let pending: HashSet<String> =
                self.model.read(cx).thread.pending_interrupts().iter().map(|i| i.id.clone()).collect();
            self.answered.retain(|id, _| pending.contains(id));
        }
        let thread = &self.model.read(cx).thread;
        let new_layout = RowLayout::with_groups(thread, &self.groups);
        let old_len = self.layout.len();
        let mut touched: Vec<usize> =
            event.changes.iter().flat_map(|c| new_layout.affected(thread, c)).collect();
        if new_layout.rows == self.layout.rows {
            touched.sort_unstable();
            touched.dedup();
            self.scroller.update(cx, |scroller, cx| {
                for ix in touched {
                    scroller.remeasure_items(ix..ix + 1, cx);
                }
            });
        } else if new_layout.rows.starts_with(&self.layout.rows) {
            let added = new_layout.len() - old_len;
            self.scroller.update(cx, |scroller, cx| {
                scroller.append(added, cx);
                if old_len > 0 {
                    scroller.remeasure_items(old_len - 1..old_len, cx);
                }
            });
        } else {
            // Rows were inserted or removed in the middle (e.g. a messages snapshot).
            let common = new_layout.rows.iter().zip(&self.layout.rows).take_while(|(a, b)| a == b).count();
            let new_len = new_layout.len();
            self.scroller.update(cx, |scroller, cx| {
                scroller.splice(common..old_len, new_len - common, cx);
                if common > 0 {
                    // Its spacing depends on the row after it, which changed.
                    scroller.remeasure_items(common - 1..common, cx);
                }
            });
        }
        self.layout = new_layout;
        cx.notify();
    }

    fn text_state(&mut self, message: &ChatMessage, cx: &mut Context<Self>) -> Entity<TextViewState> {
        self.part_state(message, 0, cx)
    }

    /// Markdown state for part `k` of a message (the whole text for unsplit messages).
    fn part_state(
        &mut self,
        message: &ChatMessage,
        k: usize,
        cx: &mut Context<Self>,
    ) -> Entity<TextViewState> {
        let key = part_key(&message.id, k);
        if let Some(state) = self.texts.get(&key) {
            return state.clone();
        }
        let content =
            part_ranges(message).get(k).map(|r| message.content[r.clone()].to_string()).unwrap_or_default();
        let state = cx.new(|cx| TextViewState::markdown(&content, cx).selectable(true));
        self.texts.insert(key, state.clone());
        state
    }

    fn text_view(&self, view: TextView) -> TextView {
        if let Some(host) = &self.embedding {
            let open = host.open_link;
            view.on_link_click(move |url, _, _, cx| open(url, cx))
        } else {
            view
        }
    }

    fn render_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.layout.rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let body = match &row {
            Row::Message(id) => self.render_message(id, 0, ix, cx),
            Row::MessagePart(id, k) => self.render_message(id, *k, ix, cx),
            Row::Reasoning(id) => self.render_reasoning(id, cx),
            Row::ToolGroup { calls, working } => self.render_group(calls, *working, cx),
            Row::ToolCall(id) => {
                let nested =
                    ix > 0 && matches!(self.layout.rows[ix - 1], Row::ToolGroup { .. } | Row::ToolCall(_));
                self.render_tool_call(id, nested, window, cx)
            }
            Row::Subagent(id) => self.render_subagent(id, cx),
            Row::RunNotice(id) => self.render_notice(id, cx),
            Row::Working => h_flex()
                .gap_2()
                .text_size(px(13.))
                .text_color(cx.theme().muted_foreground)
                .child(Spinner::new().xsmall())
                .child("正在思考…")
                .into_any_element(),
        };
        let gap = self.layout.spacing_after(ix);
        div().w_full().max_w(COLUMN).mx_auto().px(px(18.)).pb(px(gap)).child(body).into_any_element()
    }

    fn reply(&self, state: &Entity<TextViewState>) -> TextView {
        let mut table = StyleRefinement::default();
        table.overflow.x = Some(Overflow::Scroll);
        let style = TextViewStyle::default()
            .paragraph_gap(rems(1.1))
            .heading_font_size(|level, _| {
                px(match level {
                    1 => 20.,
                    2 => 17.,
                    3 => 15.5,
                    _ => 14.,
                })
            })
            .table(table);
        let view = self
            .text_view(TextView::new(state))
            .text_size(px(14.))
            .font_weight(FontWeight::LIGHT)
            .line_height(px(24.))
            // Give short items more breathing room without adding blank lines to the Markdown.
            .list_style(StyleRefinement::default().pb(px(6.)))
            .style(style)
            .stream_fade(true);
        match &self.embedding {
            Some(host) => (host.format_reply)(view),
            None => view,
        }
    }

    fn render_message(&mut self, id: &str, k: usize, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(message) = self.model.read(cx).thread.message(id).cloned() else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        match message.role {
            Role::User => {
                let state = self.text_state(&message, cx);
                h_flex()
                    .group("user-message")
                    .w_full()
                    .justify_end()
                    .gap_1()
                    .child(
                        div().invisible().group_hover("user-message", |el| el.visible()).child(
                            Clipboard::new(format!("copy-{id}"))
                                .small()
                                .tooltip("复制提问")
                                .accessibility_label("复制提问")
                                .value(message.content),
                        ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("msg-{}", message.id)))
                            .min_w_0()
                            .max_w(relative(0.86))
                            .px(px(14.))
                            .py(px(9.))
                            .rounded(px(18.))
                            .bg(theme.foreground.opacity(0.055))
                            .text_size(px(14.))
                            .line_height(px(23.))
                            .font_weight(FontWeight::LIGHT)
                            .child(self.text_view(TextView::new(&state))),
                    )
                    .into_any_element()
            }
            Role::Activity => {
                if let Some(host) = &self.embedding {
                    return (host.activity)(&message, cx);
                }
                let (kind, content) = message.activity.clone().unwrap_or_default();
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(theme.muted_foreground).child(SharedString::from(kind)))
                    .child(TextView::markdown(format!("activity-{}", message.id), json_block(&content)))
                    .into_any_element()
            }
            Role::Tool => {
                let state = self.text_state(&message, cx);
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(self.text_view(TextView::new(&state)))
                    .into_any_element()
            }
            _ => {
                let state = self.part_state(&message, k, cx);
                let last = !matches!(self.layout.rows.get(ix + 1), Some(Row::MessagePart(..)));
                v_flex()
                    .id(SharedString::from(format!("msg-{}", part_key(id, k))))
                    .w_full()
                    .min_w_0()
                    .child(self.reply(&state))
                    .when(last && !message.streaming, |el| {
                        el.child(
                            h_flex().mt_2().ml(px(-4.)).child(
                                Clipboard::new(format!("copy-{id}"))
                                    .small()
                                    .tooltip("复制完整回答")
                                    .accessibility_label("复制完整回答")
                                    .value(message.content),
                            ),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    fn render_reasoning(&mut self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(message) = self.model.read(cx).thread.message(id).cloned() else {
            return div().into_any_element();
        };
        let open = self.expanded.contains(id);
        let theme = cx.theme().clone();
        let key = id.to_string();
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .id(SharedString::from(format!("reasoning-{id}")))
                    .gap_1()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .child(if message.streaming { "正在思考…" } else { "思考过程" })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !this.expanded.remove(&key) {
                            this.expanded.insert(key.clone());
                        }
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                let state = self.text_state(&message, cx);
                el.child(
                    div()
                        .pl_4()
                        .border_l_2()
                        .border_color(theme.border)
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(self.text_view(TextView::new(&state))),
                )
            })
            .into_any_element()
    }

    fn pending_interrupt(&self, call: &ToolCallState, thread: &Thread) -> Option<Interrupt> {
        let pending = thread.pending_interrupts();
        pending
            .iter()
            .find(|i| i.tool_call_id.as_deref() == Some(&call.id))
            .or_else(|| {
                // An interrupt that names no tool call belongs to the one waiting for approval.
                (call.status == ToolCallStatus::AwaitingApproval)
                    .then(|| pending.iter().find(|i| i.tool_call_id.is_none()))
                    .flatten()
            })
            .cloned()
    }

    fn toggle_group(&mut self, first: &str, cx: &mut Context<Self>) {
        if !self.groups.remove(first) {
            self.groups.insert(first.to_owned());
        }
        let layout = RowLayout::with_groups(&self.model.read(cx).thread, &self.groups);
        let start = layout.rows.iter().zip(&self.layout.rows).take_while(|(a, b)| a == b).count();
        let delta = layout.len().abs_diff(self.layout.len());
        let opening = layout.len() > self.layout.len();
        self.scroller.update(cx, |state, cx| {
            let anchor = state.logical_scroll_top();
            if opening {
                state.splice(start..start, delta, cx);
                // Keep the disclosure in sight even when following a very long tail.
                state.scroll_to_offset(anchor, cx);
            } else {
                state.splice(start..start + delta, 0, cx);
            }
        });
        self.layout = layout;
        cx.notify();
    }

    fn render_group(&self, calls: &[String], working: bool, cx: &Context<Self>) -> AnyElement {
        let thread = &self.model.read(cx).thread;
        let first = calls[0].clone();
        let open = self.groups.contains(&first);
        let actions = || calls.iter().filter_map(|id| thread.tool_call(id));
        let failed = actions().filter(|call| failed_call(call)).count();
        let active = actions().find(|call| call.is_open());
        let stopped = actions()
            .any(|call| call.status == ToolCallStatus::Abandoned || call.result.as_deref() == Some("已停止"));
        let mut label = if let Some(call) = active {
            format!("正在{}", call.name.split('：').next().unwrap_or_default())
        } else if working {
            format!("正在处理 · 已执行 {} 步", calls.len())
        } else if stopped {
            format!("已停止 · {} 步", calls.len())
        } else if actions().all(|call| command(call).is_some()) {
            format!("已运行 {} 条命令", calls.len())
        } else {
            format!("已执行 {} 步操作", calls.len())
        };
        if !working
            && active.is_none()
            && let (Some(start), Some(end)) =
                (actions().next(), actions().max_by_key(|c| c.finished.map(|t| t.seq)))
            && let Some(secs) = duration_secs(start, end)
        {
            label.push_str(&format!(" · 用时 {secs} 秒"));
        }
        let theme = cx.theme();
        PlainButton::new(format!("actions-{first}"))
            .justify_start()
            .aria_expanded(open)
            .accessibility_label(if failed > 0 {
                format!("{label}，{failed} 步失败")
            } else {
                label.clone()
            })
            .cursor_pointer()
            .h(px(28.))
            .gap_1p5()
            .text_size(px(13.5))
            .text_color(secondary(cx))
            .hover(|el| el.text_color(theme.foreground))
            .when(working || active.is_some(), |el| el.child(Spinner::new().xsmall()))
            .when(!working && active.is_none(), |el| {
                el.child(Icon::new(IconName::SquareTerminal).size(px(16.)))
            })
            .child(div().min_w_0().truncate().child(label))
            .when(failed > 0, |el| {
                el.child(div().flex_shrink_0().text_color(theme.danger).child(format!("{failed} 步失败")))
            })
            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(14.)))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_group(&first, cx)))
            .into_any_element()
    }

    fn render_tool_call(
        &mut self,
        id: &str,
        nested: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let model = self.model.read(cx);
        let Some(call) = model.thread.tool_call(id).cloned() else {
            return div().into_any_element();
        };
        let interrupt = self.pending_interrupt(&call, &model.thread);
        let renderer = self.renderers.get(&call.name);
        let thread = renderer.as_ref().map(|_| model.thread.clone());
        let theme = cx.theme().clone();
        let awaiting = interrupt.is_some();
        let open = if awaiting { !self.collapsed.contains(id) } else { self.expanded.contains(id) };
        let args = call.parsed_args();
        let summary = args.as_ref().map(|a| args_summary(a, 72)).unwrap_or_default();

        let status: AnyElement = match call.status {
            ToolCallStatus::Streaming | ToolCallStatus::Called => Spinner::new().xsmall().into_any_element(),
            ToolCallStatus::AwaitingApproval => Tag::warning().small().child("等待确认").into_any_element(),
            ToolCallStatus::AwaitingClient => Tag::info().small().child("等待客户端").into_any_element(),
            ToolCallStatus::Completed if call.result.as_deref() == Some("") => {
                Tag::secondary().small().child("历史").into_any_element()
            }
            ToolCallStatus::Completed if failed_call(&call) => {
                div().text_color(theme.danger).child(IconName::TriangleAlert).into_any_element()
            }
            ToolCallStatus::Completed if call.result.as_deref() == Some("已停止") => {
                Tag::secondary().small().child("已停止").into_any_element()
            }
            ToolCallStatus::Completed => div().into_any_element(),
            ToolCallStatus::Abandoned => Tag::secondary().small().child("已停止").into_any_element(),
        };
        let key = id.to_string();
        let title = match command(&call) {
            Some(cmd) if call.is_open() => format!("正在运行 {cmd}"),
            Some(cmd) if call.status == ToolCallStatus::Completed => match duration_secs(&call, &call) {
                Some(secs) => format!("已在 {secs} 秒内运行 {cmd}"),
                None => format!("已运行 {cmd}"),
            },
            _ if summary.is_empty() => call.name.clone(),
            _ => format!("{}  {summary}", call.name),
        };
        let muted = secondary(cx);
        let header = PlainButton::new(format!("tool-{id}"))
            .justify_start()
            .line_height(px(20.))
            .aria_expanded(open)
            .accessibility_label(call.name.clone())
            .gap_1p5()
            .py_1p5()
            .rounded_md()
            .text_size(px(13.))
            .text_color(muted)
            .hover(|el| el.text_color(theme.foreground.opacity(0.74)))
            .cursor_pointer()
            .child(Icon::new(IconName::SquareTerminal).size(px(16.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(!open || command(&call).is_some(), |el| el.truncate())
                    .child(title),
            )
            .child(status)
            .child(
                div()
                    .flex_shrink_0()
                    .when(!open && !awaiting, |el| {
                        el.invisible().group_hover("tool-header", |el| el.visible())
                    })
                    .child(
                        Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                            .size(px(14.)),
                    ),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let set = if awaiting { &mut this.collapsed } else { &mut this.expanded };
                if !set.remove(&key) {
                    set.insert(key.clone());
                }
                if let Some(ix) = this.layout.position(&Row::ToolCall(key.clone())) {
                    this.scroller.update(cx, |state, cx| {
                        let anchor = state.logical_scroll_top();
                        state.remeasure_items(ix..ix + 1, cx);
                        if !open {
                            state.scroll_to_offset(anchor, cx);
                        }
                    });
                }
                cx.notify();
            }));

        let body = open.then(|| {
            let custom = renderer.zip(thread).and_then(|(render, thread)| render(&call, &thread, window, cx));
            let generic = || {
                let mut parts = Vec::new();
                if !call.args.trim().is_empty() {
                    let text = match &args {
                        Some(value) => json_block(value),
                        None => fenced("json", &call.args),
                    };
                    parts.push(
                        self.text_view(TextView::markdown(format!("tool-{}-args", call.id), text))
                            .selectable(true)
                            .into_any_element(),
                    );
                }
                parts
            };
            let mut body = v_flex().gap_2().pt_1().pb_2();
            body = match custom {
                Some(el) => body.child(el),
                None => body.children(generic()),
            };
            if call.result.as_deref() == Some("") {
                body = body.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("这次调用只保留了操作记录，无法恢复结果。"),
                );
            }
            if let Some(result) = call.result.as_ref().filter(|r| !r.trim().is_empty())
                && !matches!(call.name.as_str(), "read_file" | "ls")
            {
                body = body.child(tool_output(&call, result, cx));
            }
            body
        });

        let approval = interrupt.map(|interrupt| {
            let answered = self.answered.get(&interrupt.id).copied();
            let message =
                interrupt.message.clone().unwrap_or_else(|| format!("助手想执行「{}」。", call.name));
            let (approve_id, reject_id) = (interrupt.id.clone(), interrupt.id.clone());
            h_flex()
                .gap_2()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(theme.border)
                .bg(theme.warning.opacity(0.08))
                .child(div().flex_1().text_sm().child(SharedString::from(message)))
                .child(
                    Button::new(SharedString::from(format!("reject-{}", call.id)))
                        .small()
                        .outline()
                        .label(if answered == Some(false) { "已拒绝" } else { "拒绝" })
                        .disabled(answered.is_some())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.answer(reject_id.clone(), false, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("approve-{}", call.id)))
                        .small()
                        .primary()
                        .label(if answered == Some(true) { "已允许" } else { "允许" })
                        .disabled(answered.is_some())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.answer(approve_id.clone(), true, cx);
                        })),
                )
        });

        v_flex()
            .when(awaiting, |el| el.rounded_lg().border_1().border_color(theme.warning))
            .when(nested && !awaiting, |el| {
                el.ml(px(8.)).pl(px(15.)).border_l_1().border_color(theme.foreground.opacity(0.09))
            })
            .overflow_hidden()
            .child(v_flex().group("tool-header").child(header))
            .children(body)
            .children(approval)
            .into_any_element()
    }

    fn render_approval(&self, request: Approval, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let button = |approved: bool| {
            let id = request.id.clone();
            Button::new(if approved { "allow" } else { "deny" })
                .small()
                .label(if approved { request.approve } else { request.reject })
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    cx.emit(ChatEvent::Answer { interrupt_id: id.clone(), approved });
                }))
        };
        v_flex().w_full().max_w(COLUMN).mx_auto().px_4().pt_2().flex_shrink_0().child(
            v_flex()
                .p_3()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(theme.warning)
                .bg(theme.warning.opacity(0.08))
                .child(div().font_semibold().child(request.title))
                .child(div().text_sm().text_color(theme.muted_foreground).child(request.detail))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(button(false).outline())
                        .child(button(true).primary()),
                ),
        )
    }

    fn answer(&mut self, interrupt_id: String, approved: bool, cx: &mut Context<Self>) {
        if self.answered.contains_key(&interrupt_id) {
            return;
        }
        self.answered.insert(interrupt_id.clone(), approved);
        cx.emit(ChatEvent::Answer { interrupt_id, approved });
        cx.notify();
    }

    fn render_subagent(&mut self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let model = self.model.read(cx);
        let Some(sub) = model.thread.subagent(id).cloned() else {
            return div().into_any_element();
        };
        let messages: Vec<ChatMessage> = model.thread.subagent_messages(id).cloned().collect();
        let tools: Vec<ToolCallState> = model
            .thread
            .tool_calls
            .iter()
            .filter(|c| c.subagent_run_id.as_deref() == Some(id))
            .cloned()
            .collect();
        let theme = cx.theme().clone();
        let open = !self.collapsed.contains(id);
        let key = id.to_string();
        let running = sub.status == SubagentStatus::Running;
        v_flex()
            .ml_6()
            .pl_3()
            .border_l_2()
            .border_color(theme.border)
            .gap_1()
            .child(
                h_flex()
                    .id(SharedString::from(format!("subagent-{id}")))
                    .gap_2()
                    .cursor_pointer()
                    .text_sm()
                    .child(div().text_color(theme.muted_foreground).child(IconName::Bot))
                    .child(div().font_semibold().child(SharedString::from(sub.name.clone())))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(SharedString::from(subagent_status_label(&sub.status))),
                    )
                    .when(running, |el| el.child(Spinner::new().xsmall()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !this.collapsed.remove(&key) {
                            this.collapsed.insert(key.clone());
                        }
                        cx.notify();
                    })),
            )
            .when(open, |el| {
                el.children(
                    messages
                        .iter()
                        .filter(|m| m.role == Role::Assistant && !m.content.trim().is_empty())
                        .map(|m| {
                            let state = self.text_state(m, cx);
                            div().text_sm().child(self.text_view(TextView::new(&state)))
                        }),
                )
                .children(tools.iter().map(|call| {
                    h_flex()
                        .gap_2()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(IconName::SquareTerminal)
                        .child(SharedString::from(call.name.clone()))
                        .child(SharedString::from(
                            call.parsed_args().map(|a| args_summary(&a, 60)).unwrap_or_default(),
                        ))
                }))
            })
            .into_any_element()
    }

    fn render_notice(&mut self, run_id: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(run) = self.model.read(cx).thread.runs.iter().find(|r| r.id == run_id).cloned() else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let (color, text) = match &run.status {
            RunStatus::Failed { code: Some(code), .. } if code == "cancelled" => {
                (theme.muted_foreground, "已停止".to_string())
            }
            RunStatus::Failed { message, code } => (
                theme.danger,
                match code {
                    Some(code) => format!("执行失败（{code}）{message}"),
                    None => format!("{message}"),
                },
            ),
            _ => (theme.muted_foreground, "已停止".to_string()),
        };
        h_flex()
            .gap_2()
            .text_sm()
            .text_color(color)
            .child(IconName::TriangleAlert)
            .child(div().flex_1().child(SharedString::from(text)))
            .into_any_element()
    }

    fn render_composer(
        &self,
        running: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let disabled = !running && (!self.connected || self.composer.read(cx).value().trim().is_empty());
        let label = if running { "停止生成" } else { "发送消息" };
        let accent = if theme.is_dark() { gpui_kit::rgb(0x437ce0) } else { gpui_kit::rgb(0x2964cc) };
        let send = PlainButton::new(if running { "stop" } else { "send" })
            .accessibility_label(label)
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
            .size(px(28.))
            .rounded_full()
            .flex_shrink_0()
            .disabled(disabled)
            .bg(accent)
            .text_color(gpui_kit::white())
            .when(disabled, |el| el.bg(theme.foreground.opacity(0.18)).text_color(theme.popover))
            .when(!disabled, |el| el.hover(|el| el.bg(gpui_kit::rgb(0x2056b8))))
            .when(running, |el| el.child(div().size(px(10.)).rounded(px(2.)).bg(gpui_kit::white())))
            .when(!running, |el| el.child(Icon::new(IconName::ArrowUp).size(px(17.))))
            .on_click(cx.listener(move |this, _, window, cx| {
                if running {
                    cx.emit(ChatEvent::Cancel);
                } else {
                    this.submit(window, cx);
                }
                this.composer.update(cx, |state, cx| state.focus(window, cx));
            }));

        let input = Textarea::new(&self.composer)
            .appearance(false)
            .text_size(px(14.))
            .line_height(px(21.))
            .font_weight(FontWeight::LIGHT)
            .disabled(!self.connected);
        let input = match &self.embedding {
            Some(host) => (host.field)(&self.composer, input, window, cx),
            None => input.into_any_element(),
        };
        let jump = self.scroller.read(cx).is_scrolled_up();
        let shadow = if theme.is_dark() { 0.22 } else { 0.065 };
        let frame = v_flex()
            .w_full()
            .rounded(px(22.))
            .border_1()
            .border_color(theme.foreground.opacity(if theme.is_dark() { 0.15 } else { 0.075 }))
            .bg(theme.popover)
            .shadow(vec![
                BoxShadow {
                    color: hsla(0., 0., 0., shadow),
                    offset: point(px(0.), px(-2.)),
                    blur_radius: px(30.),
                    spread_radius: px(-4.),
                    inset: false,
                },
                BoxShadow {
                    color: hsla(0., 0., 0., shadow * 0.6),
                    offset: point(px(0.), px(2.)),
                    blur_radius: px(6.),
                    spread_radius: px(-1.),
                    inset: false,
                },
            ])
            // Let the textarea measure wrapped lines at the full width, independent of the controls.
            .child(div().w_full().px(px(3.)).pt(px(5.)).child(input))
            .child(
                h_flex()
                    .w_full()
                    .pl(px(13.))
                    .pr(px(8.))
                    .pb(px(8.))
                    .pt(px(2.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .cursor_text()
                            .text_size(px(11.5))
                            .text_color(secondary(cx))
                            .child("Shift + Enter 换行")
                            .on_mouse_down(
                                gpui_kit::MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.focus_handle(cx).focus(window, cx);
                                }),
                            ),
                    )
                    .child(send),
            );
        v_flex()
            .flex_shrink_0()
            .w_full()
            .max_w(COLUMN)
            .mx_auto()
            .px(px(14.))
            .pb(px(10.))
            .pt_2()
            .gap_2()
            .when(jump, |el| {
                el.child(
                    h_flex().justify_center().child(
                        Button::new("latest")
                            .ghost()
                            .small()
                            .rounded(px(14.))
                            .icon(IconName::ArrowDown)
                            .label("回到最新消息")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.scroller.update(cx, |state, cx| state.scroll_to_end(cx));
                            })),
                    ),
                )
            })
            .when(!self.connected, |el| {
                el.child(div().text_xs().text_color(theme.muted_foreground).child("请先连接助手"))
            })
            .child(frame)
    }
}

impl Focusable for ChatView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).focus_handle(cx)
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let thread = &self.model.read(cx).thread;
        let running = thread.is_running();
        let empty = self.layout.is_empty();
        let view = cx.entity().downgrade();
        let surface = if theme.is_dark() { theme.background } else { theme.popover };
        let list = MessageScroller::new("chat-list", self.scroller.clone(), move |ix, window, cx| {
            view.upgrade()
                .map(|view| view.update(cx, |this, cx| this.render_row(ix, window, cx)))
                .unwrap_or_else(|| div().into_any_element())
        })
        // Rows space themselves (see RowLayout::spacing_after).
        .jump_button(false)
        .with_bottom_fade(surface)
        .with_list_style(StyleRefinement::default().px_0().pt_3().pb_3())
        .with_row_style(StyleRefinement::default().pb_0())
        .size_full();

        let header = h_flex()
            .h(px(44.))
            .px_4()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_sm().font_semibold().truncate().child(self.title.clone()))
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(self.subtitle.clone()),
            );

        let composer = self.render_composer(running, window, cx);

        let welcome_action =
            self.embedding.as_ref().filter(|_| empty).and_then(|host| (host.welcome_action)(cx));
        let show_suggestions = empty && welcome_action.is_none() && self.composer.read(cx).value().is_empty();
        v_flex()
            .id("chat-view")
            .when(cfg!(target_os = "macos"), |el| el.font_family("PingFang SC"))
            .size_full()
            .bg(surface)
            .when(!theme.is_dark(), |el| el.text_color(gpui_kit::rgb(0x202124)))
            .when(self.embedding.is_none(), |el| el.child(header))
            .child(div().flex_1().min_h_0().relative().child(list).when(empty, |el| {
                el.child(
                    v_flex()
                        .absolute()
                        .inset_0()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .px_4()
                        .child(
                            div()
                                .mb_2()
                                .text_size(px(19.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_center()
                                .child(self.welcome.clone()),
                        )
                        .children(welcome_action)
                        .children(self.suggestions.iter().filter(|_| show_suggestions).enumerate().map(
                            |(ix, text)| {
                                let message = text.clone();
                                Button::new(("suggestion", ix))
                                    .rounded(px(16.))
                                    .outline()
                                    .label(text.clone())
                                    .tooltip("填入输入框")
                                    .disabled(!self.connected)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        this.composer.update(cx, |state, cx| {
                                            // Inserting into the empty draft leaves the caret after the suggestion.
                                            state.insert(message.clone(), window, cx);
                                            state.focus(window, cx);
                                        });
                                        cx.notify();
                                    }))
                            },
                        )),
                )
            }))
            .when_some(self.embedding.as_ref().and_then(|host| (host.approval)(cx)), |el, request| {
                el.child(self.render_approval(request, cx))
            })
            .child(composer)
    }
}

fn part_key(id: &str, k: usize) -> String {
    if k == 0 { id.to_string() } else { format!("{id}#{k}") }
}

/// Assistant messages render in parts (see [`split_markdown`]); others whole.
fn part_ranges(message: &ChatMessage) -> Vec<std::ops::Range<usize>> {
    if message.role == Role::Assistant && message.subagent_run_id.is_none() {
        split_markdown(&message.content, PART_BYTES)
    } else {
        std::iter::once(0..message.content.len()).collect()
    }
}

/// The resume payload for an approval.
pub fn approval_payload(approved: bool) -> Value {
    if approved {
        json!({ "approved": true })
    } else {
        json!({ "approved": false, "reason": "Rejected in Sewana" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sewana_core::Event;

    #[test]
    fn command_status_and_elapsed_time_require_real_results() {
        let mut thread = Thread::new("chat");
        for (at, event) in [
            (1000, r#"{"type":"TOOL_CALL_START","toolCallId":"c","toolCallName":"运行命令：pwd"}"#),
            (1050, r#"{"type":"TOOL_CALL_END","toolCallId":"c"}"#),
            (
                5300,
                r#"{"type":"TOOL_CALL_RESULT","messageId":"m","toolCallId":"c","content":"退出码 0\n/path"}"#,
            ),
        ] {
            thread.apply_at(&Event::from_json(event).unwrap(), Some(at));
        }
        let mut call = thread.tool_call("c").unwrap().clone();
        assert_eq!(duration_secs(&call, &call), Some(4));
        assert_eq!(exit_code(&call), Some(0));
        assert!(!failed_call(&call));
        call.result = Some("退出码 1\nerror".into());
        assert!(failed_call(&call));
        call.result = Some("执行失败：退出码 0".into());
        assert!(failed_call(&call));
        call.result = Some("已停止".into());
        assert_eq!(exit_code(&call), None);
        call.started.at_ms = None;
        assert_eq!(duration_secs(&call, &call), None);
    }
}
