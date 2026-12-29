//! 模型设置：填 base URL 和 API key，拉到模型列表后选一个，试用通过才保存。

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::agent::models::{Choice, Connection, Listed, Models, Saved};
use crate::field;

/// 模型多于这么多个时才显示搜索框
const SEARCH_FROM: usize = 12;

/// 已经保存好，可以关掉设置
pub struct Done;

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    Connecting,
    Saving,
}

pub struct Settings {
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

impl EventEmitter<Done> for Settings {}

impl Focusable for Settings {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.base_url.focus_handle(cx)
    }
}

impl Settings {
    pub fn new(models: Rc<Models>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let saved = models.saved();
        let address = saved.as_ref().map(|saved| saved.base_url.clone()).unwrap_or_default();
        let hint = if saved.is_some() { "已保存，换服务时要重新填" } else { "本机服务可以不填" };
        let base_url =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://api.openai.com/v1").default_value(address));
        let key = cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(true));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索模型"));
        let mut subscriptions: Vec<_> = [&base_url, &key]
            .map(|input| {
                cx.subscribe(input, |this, _, event: &InputEvent, cx| match event {
                    // 地址或密钥变了，之前拉到的列表就不算数了
                    InputEvent::Change => {
                        this.connection = None;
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

    fn list(&self, connection: &Connection, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let wanted = self.search.read(cx).value().trim().to_lowercase();
        let shown = connection.models.iter().filter(|model| {
            Some(&model.id) == self.chosen.as_ref() || format!("{} {}", model.id, model.name).to_lowercase().contains(&wanted)
        });
        v_flex()
            .id("models")
            .max_h(px(220.))
            .overflow_y_scroll()
            .p_1()
            .rounded(px(9.))
            .border_1()
            .border_color(theme.border)
            .children(shown.map(|model| {
                let id = model.id.clone();
                let selected = self.chosen.as_ref() == Some(&id);
                v_flex()
                    .id(ElementId::Name(id.clone().into()))
                    .flex_shrink_0()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|this| this.bg(theme.accent))
                    .when(selected, |this| this.bg(theme.primary).text_color(theme.primary_foreground))
                    .child(div().truncate().child(model.name.clone()))
                    .when(model.name != model.id, |this| {
                        this.child(div().truncate().text_size(px(11.)).opacity(0.7).child(model.id.clone()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(&id, cx)))
            }))
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let small = |text: String| div().text_size(px(12.)).text_color(theme.muted_foreground).child(text);
        let intro = match &self.saved {
            Some(saved) if !saved.supports_codex() => "已切换到 Codex，请选择支持 Responses API 的模型并重新试用。".into(),
            Some(saved) => format!("Codex 正在使用 {}。所有应用共用这一个模型。", saved.model.name),
            None => "Codex 需要支持 OpenAI Responses API 的服务。所有应用共用这一个模型。".into(),
        };
        let connection = self.connection.clone();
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
        v_flex()
            .gap_4()
            .child(small(intro))
            .child(v_flex().gap_1p5().child(small("Base URL".into())).child(field::input(&self.base_url, |input| input, window, cx)))
            .child(v_flex().gap_1p5().child(small("API key".into())).child(field::input(&self.key, |input| input, window, cx)))
            .when_some(connection, |this, connection| {
                let count = connection.models.len();
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(small(format!("默认模型（共 {count} 个）")))
                        .when(count > SEARCH_FROM, |this| this.child(field::input(&self.search, |input| input, window, cx)))
                        .child(self.list(&connection, cx)),
                )
            })
            .when_some(known, |this, known| {
                let hint = if known { "" } else { "没查到，请自己确认。" };
                this.child(
                    v_flex()
                        .gap_1()
                        .child(Checkbox::new("vision").label("这个模型能看图").checked(self.vision).on_click(cx.listener(
                            |this, checked: &bool, _, cx| {
                                this.vision = *checked;
                                cx.notify();
                            },
                        )))
                        .child(small(format!("{hint}能看图才会给它截图和按坐标点击的工具。"))),
                )
            })
            .child(small("API key 存在系统钥匙串里，只发给上面这个地址。".into()))
            .when_some(self.error.clone(), |this, error| this.child(div().text_color(theme.danger).child(error)))
            .child(h_flex().justify_end().child(button.primary()))
    }
}
