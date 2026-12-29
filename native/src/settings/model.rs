//! 模型设置：填 base URL 和 API key，拉到模型列表后选一个，试用通过才保存。

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Done, compact, heading, note};
use crate::agent::models::{Choice, Connection, Listed, Models, Saved};
use crate::field;

/// 模型多于这么多个时才显示搜索框
const SEARCH_FROM: usize = 12;

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    Connecting,
    Saving,
}

pub struct ModelForm {
    models: Rc<Models>,
    saved: Option<Saved>,
    base_url: Entity<InputState>,
    key: Entity<InputState>,
    search: Entity<InputState>,
    connection: Option<Connection>,
    chosen: Option<String>,
    vision: bool,
    busy: Option<Busy>,
    error: Option<SharedString>,
    /// 关掉设置时，没做完的连接跟着停
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Done> for ModelForm {}

impl Focusable for ModelForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.base_url.focus_handle(cx)
    }
}

impl ModelForm {
    pub fn new(models: Rc<Models>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let saved = models.saved();
        let address = saved.as_ref().map(|saved| saved.base_url.clone()).unwrap_or_default();
        let hint = if saved.is_some() { "已保存，换服务时要重新填" } else { "本机服务可以不填" };
        let base_url = cx.new(|cx| InputState::new(window, cx).placeholder("https://api.openai.com/v1").default_value(address));
        let key = cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(true));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索模型"));
        let mut subscriptions: Vec<_> = [&base_url, &key]
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| match event {
                    // 地址或密钥变了，之前拉到的列表就不算数了
                    InputEvent::Change => {
                        this.search.update(cx, |input, cx| input.set_value("", window, cx));
                        this.task = None;
                        this.busy = None;
                        this.error = None;
                        this.connection = None;
                        this.chosen = None;
                        this.vision = false;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } if this.connection.is_none() => this.connect(cx),
                    InputEvent::PressEnter { .. } => this.save(cx),
                    _ => {}
                })
            })
            .into();
        subscriptions.push(cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()));
        Self {
            models,
            saved,
            base_url,
            key,
            search,
            connection: None,
            chosen: None,
            vision: false,
            busy: None,
            error: None,
            task: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.connection = None;
        self.chosen = None;
        let request = self.models.list(self.base_url.read(cx).value().to_string(), &self.key.read(cx).value());
        self.begin(Busy::Connecting, cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(connection) => {
                        let last = this.saved.as_ref().map(|saved| saved.model.id.clone());
                        let last = last.filter(|id| connection.models.iter().any(|model| model.id == *id));
                        this.connection = Some(connection);
                        this.chosen = None;
                        if let Some(id) = last {
                            this.choose(&id, cx);
                        }
                    }
                    Err(error) => this.error = Some(format!("{error:#}").into()),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn choose(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(model) = self.model(id) else { return };
        // 用户以前选过的以用户的为准
        self.vision = match &self.saved {
            Some(saved) if saved.model.id == id => saved.vision,
            _ => model.vision.unwrap_or(false),
        };
        self.chosen = Some(id.into());
        cx.notify();
    }

    fn model(&self, id: &str) -> Option<&Listed> {
        self.connection.as_ref()?.models.iter().find(|model| model.id == id)
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(model) = self.chosen.as_deref().and_then(|id| self.model(id)).cloned() else { return };
        let Some(connection) = self.connection.clone() else { return };
        let choice = Choice { connection, key: self.key.read(cx).value().to_string(), model, vision: self.vision };
        let request = self.models.clone().save(choice);
        self.begin(Busy::Saving, cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(()) => cx.emit(Done),
                    Err(error) => this.error = Some(format!("{error:#}").into()),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn begin(&mut self, busy: Busy, cx: &mut Context<Self>) {
        self.busy = Some(busy);
        self.error = None;
        cx.notify();
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_ref().map(|error| error.as_ref())
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    pub fn vision(&self) -> bool {
        self.vision
    }

    pub fn connection(&self) -> Option<&Connection> {
        self.connection.as_ref()
    }

    pub fn fields(&self) -> (&Entity<InputState>, &Entity<InputState>) {
        (&self.base_url, &self.key)
    }

    fn list(&self, connection: &Connection, small: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let wanted = self.search.read(cx).value().trim().to_lowercase();
        let shown = connection.models.iter().filter(|model| {
            Some(&model.id) == self.chosen.as_ref() || format!("{} {}", model.id, model.name).to_lowercase().contains(&wanted)
        });
        v_flex()
            .id("models")
            .max_h(px(if small { 108. } else { 220. }))
            .overflow_y_scroll()
            .p_1()
            .rounded(px(9.))
            .border_1()
            .border_color(theme.border)
            .children(shown.map(|model| {
                let id = model.id.clone();
                let selected = self.chosen.as_ref() == Some(&id);
                h_flex()
                    .id(ElementId::Name(id.clone().into()))
                    .flex_shrink_0()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .when(selected, |this| this.bg(theme.primary.opacity(0.09)))
                    .child(
                        v_flex().flex_1().min_w_0().child(div().truncate().child(model.name.clone())).when(
                            model.name != model.id,
                            |this| {
                                this.child(div().truncate().text_size(px(11.)).text_color(theme.muted_foreground).child(model.id.clone()))
                            },
                        ),
                    )
                    .when(selected, |this| this.child(Icon::default().path("icons/check.svg").size(px(16.)).text_color(theme.primary)))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(&id, cx)))
            }))
    }
}

impl Render for ModelForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();

        let small = compact(window);
        let intro: String = match &self.saved {
            Some(saved) if !saved.supports_codex() => "已切换到 Codex，请选择支持 Responses API 的模型并重新试用。".into(),
            Some(saved) => format!("Codex 正在使用 {}。所有应用共用这一个模型。", saved.model.name),
            None => "为 Codex 选择默认模型，主对话和所有应用都将使用它。".into(),
        };
        let connection = self.connection.as_ref();
        let known = self.chosen.as_deref().and_then(|id| self.model(id)).map(|model| model.vision.is_some());
        let button = match (&connection, self.busy) {
            (Some(_), busy) => Button::new("save-model")
                .label(if busy == Some(Busy::Saving) { "正在试用这个模型…" } else { "试用并保存" })
                .disabled(busy.is_some() || self.chosen.is_none())
                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            (None, busy) => Button::new("connect")
                .label(if busy == Some(Busy::Connecting) { "正在连接…" } else { "连接并拉取模型" })
                .disabled(busy.is_some())
                .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
        };
        let field_row = |label: &'static str, hint: &'static str, input| {
            h_flex()
                .gap_5()
                .py(px(if small { 8. } else { 16. }))
                .border_b_1()
                .border_color(theme.border)
                .child(
                    v_flex()
                        .w(relative(0.4))
                        .flex_shrink_0()
                        .gap_1()
                        .child(div().font_weight(FontWeight::MEDIUM).child(label))
                        .child(note(hint, cx)),
                )
                .child(div().flex_1().min_w_0().child(input))
        };
        let disabled = self.busy == Some(Busy::Saving);
        v_flex()
            .child(note(intro, cx))
            .child(heading("服务连接", cx).when(small, |s| s.mt_3().pb_1()))
            .child(field_row("Base URL", "需支持流式 Responses API。", field::input(&self.base_url, |i| i.disabled(disabled), window, cx)))
            .child(field_row("API Key", "密钥保存在 Mac 钥匙串中。", field::input(&self.key, |i| i.disabled(disabled), window, cx)))
            .when_some(connection, |this, connection| {
                let count = connection.models.len();
                this.child(heading(format!("默认模型（{count}）"), cx).when(small, |s| s.mt_3().pb_1())).child(
                    v_flex()
                        .mt_3()
                        .gap_2()
                        .when(count > SEARCH_FROM, |this| this.child(field::input(&self.search, |input| input.cleanable(true), window, cx)))
                        .child(self.list(connection, small, cx)),
                )
            })
            .when_some(known, |this, known| {
                let hint = if known {
                    "允许助手查看截图并按坐标点击。"
                } else {
                    "无法自动判断，请确认模型支持图片后再开启。"
                };
                this.child(
                    v_flex()
                        .mt(px(if small { 8. } else { 16. }))
                        .gap_1()
                        .child(Checkbox::new("vision").label("模型支持看图").checked(self.vision).disabled(disabled).on_click(cx.listener(
                            |this, checked: &bool, _, cx| {
                                this.vision = *checked;
                                cx.notify();
                            },
                        )))
                        .child(note(hint, cx)),
                )
            })
            .when_some(self.error.clone(), |this, error| this.child(div().mt_4().text_color(theme.danger).child(error)))
            .child(h_flex().mt(px(if small { 8. } else { 20. })).justify_end().child(button.primary()))
    }
}
