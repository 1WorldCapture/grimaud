//! Workspace integration for Sewana's conversation view.

use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    text::{MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast},
    tooltip::Tooltip,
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
            let (welcome, hint, suggestions) = if shell.is_some() {
                ("想添加什么应用？".to_string(), "输入应用名称或网址".to_string(), ["添加 GitHub", "添加 Mac 上的备忘录"])
            } else {
                (format!("想让我在 {name} 做什么？"), format!("给 {name} 发送任务"), ["总结当前内容", "帮我查找信息"])
            };
            view.set_welcome(welcome, suggestions, cx);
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
            Button::new(id).icon(Icon::default().path(icon)).ghost().small().accessibility_label(tip).tooltip(tip)
        };
        let empty = self.view.read(cx).row_count() == 0;
        h_flex()
            .h(px(48.))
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
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(self.name.clone())),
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
            .bg(if cx.theme().is_dark() { cx.theme().background } else { cx.theme().popover })
            .child(self.header(self.agent.read(cx).is_running(), cx))
            .child(div().flex_1().min_h_0().child(self.view.clone()))
    }
}

fn open_link(url: &str, cx: &mut App) {
    if let Some(url) = parse_web_url(url) {
        cx.open_url(url.as_str());
    }
}

// Only replace URL-shaped labels. Named links, code and the stored Markdown remain intact.
struct SourceLink;

impl MarkdownPlugin for SourceLink {
    fn name(&self) -> &str {
        "grimaud-source"
    }

    fn parse(&self, node: &markdown_ast::Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let markdown_ast::Node::Link(link) = node else { return None };
        let [markdown_ast::Node::Text(text)] = link.children.as_slice() else { return None };
        if text.value != link.url {
            return None;
        }
        let label = source_label(&link.url)?;
        Some(MarkdownNode::new(self.name(), link.url.clone()).text(label).accessibility_label(link.url.clone()))
    }

    fn render(&self, node: &MarkdownNode, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let url = node.data::<String>().cloned().unwrap_or_default();
        let tip = url.clone();
        let theme = cx.theme();
        div()
            .id(("source", node.source_range().map_or(0, |range| range.start)))
            .role(Role::Link)
            .aria_label(url.clone())
            .cursor_pointer()
            .px(px(6.))
            .rounded(px(9.))
            .bg(theme.foreground.opacity(0.065))
            .text_color(theme.muted_foreground)
            .text_size(px(11.))
            .line_height(px(17.))
            .font_weight(FontWeight::MEDIUM)
            .hover(|el| el.bg(theme.foreground.opacity(0.11)).text_color(theme.foreground))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(move |_, _, cx| open_link(&url, cx))
            .child(node.as_text().to_owned())
    }
}

fn source_label(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.port().is_some() || !url.username().is_empty() {
        return None;
    }
    let host = url.host_str()?;
    let host = host.strip_prefix("www.").unwrap_or(host);
    // Keep the whole domain visible, including its suffix, even in a narrow pane.
    (host.len() <= 24 && raw.len() > host.len() + 10).then(|| host.to_owned())
}

fn embedding(shell: Option<WeakEntity<Shell>>, agent: Entity<Agent>) -> Embedding {
    let home = shell.clone();
    let setup = agent.clone();
    Embedding {
        format_reply: |view| view.plugin(SourceLink),
        open_link,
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

#[cfg(test)]
mod tests {
    use super::source_label;

    #[test]
    fn source_labels_keep_the_real_host_and_leave_ambiguous_links_alone() {
        assert_eq!(source_label("https://www.x.com/user/status/123?lang=zh").as_deref(), Some("x.com"));
        for url in [
            "https://x.com",
            "mailto:you@x.com",
            "file:///tmp/document",
            "https://x.com@other.example/a",
            "http://localhost:8000/path",
            "https://this-is-a-very-long-domain.example.com/path",
        ] {
            assert_eq!(source_label(url), None, "{url}");
        }
    }
}
