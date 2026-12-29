//! Manage connections without committing drafts or forwarding one account's key to another.
mod cards;

use super::{Done, heading, menu, note};
use crate::agent::models::{Api, Connection, Listed, Models, Provider, catalog, normalize};
use crate::field;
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
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    Connecting,
    Testing,
    Saving,
}

pub struct ModelForm {
    pub models: Rc<Models>,
    draft: Option<Provider>,
    editing: bool,
    name: Entity<InputState>,
    base_url: Entity<InputState>,
    key: Entity<InputState>,
    pub(super) search: Entity<InputState>,
    manual: Entity<InputState>,
    connection: Option<Connection>,
    chosen: Option<String>,
    vision: bool,
    tested: bool,
    busy: Option<Busy>,
    error: Option<String>,
    task: Option<Task<()>>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Done> for ModelForm {}
impl Focusable for ModelForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.draft {
            None => self.focus.clone(),
            Some(p) if !self.editing && p.preset == "custom" => self.base_url.focus_handle(cx),
            _ => self.key.focus_handle(cx),
        }
    }
}

impl ModelForm {
    pub fn new(models: Rc<Models>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("例如：工作账号"));
        let base_url = cx.new(|cx| InputState::new(window, cx).placeholder("https://example.com/v1"));
        let key = cx.new(|cx| InputState::new(window, cx).placeholder("保存在系统钥匙串中").masked(true));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索模型"));
        let manual = cx.new(|cx| InputState::new(window, cx).placeholder("手动输入模型 ID"));
        let mut subscriptions: Vec<_> = [&base_url, &key]
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change if this.editing => this.reset_request(cx),
                    InputEvent::Change => this.clear(window, cx),
                    InputEvent::PressEnter { .. } if this.connection.is_none() => this.connect(cx),
                    InputEvent::PressEnter { .. } => this.save(cx),
                    _ => {}
                })
            })
            .into();
        subscriptions.push(cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()));
        subscriptions.push(cx.subscribe_in(&manual, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.add_manual(window, cx);
            }
        }));
        Self {
            models,
            draft: None,
            editing: false,
            name,
            base_url,
            key,
            search,
            manual,
            connection: None,
            chosen: None,
            vision: false,
            tested: false,
            busy: None,
            error: None,
            task: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn reset_request(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        self.busy = None;
        self.tested = false;
        self.error = None;
        cx.notify();
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_request(cx);
        self.connection = None;
        self.chosen = None;
        self.vision = false;
        self.search.update(cx, |field, cx| field.set_value("", window, cx));
    }

    pub fn edit(&mut self, draft: Option<Provider>, editing: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy == Some(Busy::Saving) {
            return;
        }
        self.clear(window, cx);
        self.editing = editing;
        self.draft = draft;
        let p = self.draft.as_ref();
        for (field, value) in [
            (&self.name, p.map(|p| p.name.clone())),
            (&self.base_url, p.map(|p| p.base_url.clone())),
            (&self.key, None),
            (&self.manual, None),
        ] {
            field.update(cx, |input, cx| input.set_value(value.unwrap_or_default(), window, cx));
        }
        if let Some(p) = p.filter(|_| editing) {
            self.connection = Some(Connection { base_url: p.base_url.clone(), models: p.models.clone(), notice: None });
            let id = p.preferred.clone();
            self.choose(&id, cx);
        }
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn return_to_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(None, false, window, cx);
    }

    fn provider(&self, cx: &App) -> Option<Provider> {
        let mut p = self.draft.clone()?;
        p.name = self.name.read(cx).value().trim().to_string();
        if p.preset == "custom" {
            p.base_url = self.base_url.read(cx).value().trim().to_string();
        }
        Some(p)
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(p) = self.provider(cx) else { return };
        let previous = p.clone();
        let request = self.models.clone().list(p, self.key.read(cx).value().to_string());
        self.busy = Some(Busy::Connecting);
        self.tested = false;
        self.error = None;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(mut connection) => {
                        for old in &previous.models {
                            if let Some(m) = connection.models.iter_mut().find(|m| m.id == old.id) {
                                m.enabled = old.enabled;
                                if old.enabled {
                                    m.vision = old.vision;
                                }
                            } else if old.enabled {
                                connection.models.push(old.clone());
                            }
                        }
                        this.chosen = None;
                        this.vision = false;
                        this.connection = Some(connection);
                        this.choose(&previous.preferred, cx);
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn add_manual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(p) = self.provider(cx) else { return };
        let id = self.manual.read(cx).value().trim().to_string();
        if id.is_empty() {
            self.error = Some("请填写模型 ID".into());
            cx.notify();
            return;
        }
        let base_url = match normalize(&p.base_url) {
            Ok(url) => url,
            Err(e) => {
                self.error = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        let c = self.connection.get_or_insert_with(|| Connection { base_url, models: vec![], notice: None });
        if !c.models.iter().any(|m| m.id == id) {
            let mut m = Listed::manual(&id);
            m.enrich(&p.preset);
            c.models.insert(0, m);
        }
        self.manual.update(cx, |field, cx| field.set_value("", window, cx));
        self.search.update(cx, |field, cx| field.set_value("", window, cx));
        self.choose(&id, cx);
    }

    pub fn choose(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(m) = self.connection.as_ref().and_then(|c| c.models.iter().find(|m| m.id == id)) else { return };
        self.vision = m.vision.unwrap_or(false);
        self.tested = false;
        self.chosen = Some(id.into());
        self.error = None;
        cx.notify();
    }

    fn selection(&self, cx: &App) -> Option<Provider> {
        let mut p = self.provider(cx)?;
        let c = self.connection.as_ref()?;
        let id = self.chosen.as_ref()?;
        p.base_url = c.base_url.clone();
        let unchanged = p.preferred == *id && p.models == c.models && p.model(id)?.vision.unwrap_or(false) == self.vision;
        if unchanged {
            // A rename must preserve model edits made on the management page.
            p.models = self.models.snapshot().provider(&p.id)?.models.clone();
        } else {
            p.models = c.models.clone();
            let m = p.models.iter_mut().find(|m| m.id == *id)?;
            m.vision = Some(self.vision);
            m.enabled = true;
        }
        p.preferred = id.clone();
        Some(p)
    }

    pub fn probe(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(p) = self.selection(cx) else { return };
        let request = self.models.clone().probe(p, self.key.read(cx).value().to_string());
        self.busy = Some(Busy::Testing);
        self.tested = false;
        self.error = None;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                this.tested = result.is_ok();
                this.error = result.err().map(|e| format!("{e:#}"));
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(p) = self.selection(cx) else { return };
        let request = self.models.clone().save(p, self.key.read(cx).value().to_string(), self.tested);
        self.busy = Some(Busy::Saving);
        self.error = None;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(()) => cx.emit(Done),
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn tested(&self) -> bool {
        self.tested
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
    pub fn preset_id(&self) -> Option<&str> {
        self.draft.as_ref().map(|p| p.preset.as_str())
    }

    pub fn fields(&self) -> (&Entity<InputState>, &Entity<InputState>) {
        (&self.base_url, &self.key)
    }

    fn list(&self, connection: &Connection, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut shown = connection
            .models
            .iter()
            .filter(|m| query.is_empty() || format!("{} {}", m.id, m.name).to_lowercase().contains(&query))
            .peekable();
        v_flex()
            .id("model-choices")
            .max_h(px(165.))
            .overflow_y_scroll()
            .p_1()
            .border_1()
            .border_color(theme.border)
            .rounded(px(9.))
            .when(shown.peek().is_none(), |s| s.child(note("没有匹配的模型，可手动填写模型 ID。", cx).p_2()))
            .children(shown.map(|m| {
                let id = m.id.clone();
                let selected = self.chosen.as_ref() == Some(&id);
                h_flex()
                    .id(ElementId::Name(id.clone().into()))
                    .px_2()
                    .py_1()
                    .gap_2()
                    .flex_shrink_0()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.accent))
                    .when(selected, |s| s.bg(theme.primary.opacity(0.09)))
                    .child(div().flex_1().truncate().child(m.name.clone()))
                    .when(m.name != m.id, |s| s.child(note(m.id.clone(), cx).truncate().max_w(relative(0.52))))
                    .when(selected, |s| s.child(Icon::default().path("icons/check.svg").size(px(16.)).text_color(theme.primary)))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(&id, cx)))
            }))
    }

    fn add(&mut self, preset: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut p = Provider::new(preset);
        if preset == "custom" {
            p.name.clear();
        } else {
            let providers = self.models.snapshot().providers;
            let mut number = 2;
            while providers.iter().any(|other| other.name == p.name) {
                p.name = format!("{} {number}", catalog::find(preset).label);
                number += 1;
            }
        }
        self.edit(Some(p), false, window, cx);
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.draft else { return };
        let id = p.id.clone();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("移除「{}」及其密钥？", p.name),
            Some("聊天记录将保留。移除最后一个连接后需要重新设置模型。"),
            &["移除", "取消"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| {
                    let result = this.models.remove(&id);
                    if this.models.snapshot().provider(&id).is_none() {
                        this.return_to_list(window, cx);
                    }
                    this.error = result.err().map(|e| e.to_string());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn account_menu(&self, brand: &cards::Brand, current: &Provider, cx: &Context<Self>) -> AnyElement {
        let mut accounts = self
            .models
            .snapshot()
            .providers
            .into_iter()
            .filter(|p| cards::brand(&p.preset).is_some_and(|b| b.id == brand.id))
            .map(|p| (p.name.clone(), Some(p.id.clone()), p.id == current.id))
            .collect::<Vec<_>>();
        let preset = catalog::find(&current.preset).id;
        if accounts.len() <= 1 {
            return Button::new("add-account")
                .label("＋ 添加账号")
                .disabled(self.is_busy())
                .on_click(cx.listener(move |this, _, window, cx| this.add(preset, window, cx)))
                .into_any_element();
        }
        accounts.push(("＋ 添加账号".into(), None, false));
        menu("account", current.name.clone(), accounts, self.is_busy(), cx, move |this, id, window, cx| {
            if let Some(id) = id {
                if this.draft.as_ref().is_some_and(|p| p.id == id) {
                    return;
                }
                if let Some(p) = this.models.snapshot().provider(&id) {
                    this.edit(Some(p.clone()), true, window, cx);
                }
            } else {
                this.add(preset, window, cx);
            }
        })
    }
}

impl Render for ModelForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let error = || self.error.clone().map(|e| div().text_color(theme.danger).child(e));
        let Some(p) = self.draft.as_ref() else { return self.cards(window, cx).children(error()) };
        let preset = catalog::find(&p.preset);
        let busy = self.busy.is_some();
        let saving = self.busy == Some(Busy::Saving);
        let family = catalog::family(&p.preset);
        let brand = cards::brand(&p.preset);
        let custom = brand.is_none();
        let select_preset = |this: &mut Self, id: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            if !this.editing && this.draft.as_ref().is_none_or(|p| p.preset != id) {
                this.add(id, window, cx);
            }
        };
        let row = |label: &'static str| h_flex().gap_3().child(div().w(px(100.)).flex_shrink_0().child(label));
        let mut view = v_flex()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("accounts")
                            .ghost()
                            .icon(Icon::default().path("icons/arrow-left.svg"))
                            .label("返回列表")
                            .disabled(saving)
                            .on_click(cx.listener(|this, _, window, cx| this.return_to_list(window, cx))),
                    )
                    .when(!preset.console.is_empty(), |s| {
                        s.child(Button::new("console").ghost().label("获取密钥 ↗").on_click(move |_, _, cx| cx.open_url(preset.console)))
                    }),
            )
            .child(
                h_flex()
                    .gap_3()
                    .py_3()
                    .mb_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .when_some(brand, |s, b| s.child(b.logo(cx)))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(18.))
                            .child(brand.map_or("自定义服务商", |b| b.title())),
                    )
                    .when_some(brand.filter(|_| self.editing), |s, b| s.child(self.account_menu(b, p, cx))),
            )
            .when_some(family, |s, f| {
                let cn = f.mainland == p.preset;
                let regions = vec![("中国大陆".into(), f.mainland, cn), ("国际".into(), f.international, !cn)];
                let mut line = row("服务地区").child(menu(
                    "region",
                    if cn { "中国大陆" } else { "国际" },
                    regions,
                    self.editing || saving,
                    cx,
                    select_preset,
                ));
                if brand.is_some_and(|b| b.id == "zhipuai") {
                    let coding = f.mainland == "zhipuai-coding-plan";
                    let plans = vec![
                        ("标准 API".into(), if cn { "zhipuai" } else { "zai" }, !coding),
                        ("Coding Plan".into(), if cn { "zhipuai-coding-plan" } else { "zai-coding-plan" }, coding),
                    ];
                    line = line.child(menu(
                        "plan",
                        if coding { "Coding Plan" } else { "标准 API" },
                        plans,
                        self.editing || saving,
                        cx,
                        select_preset,
                    ));
                }
                s.child(line)
            })
            .when(custom || self.editing || p.name != preset.label, |s| {
                s.child(row("连接名称").child(div().flex_1().min_w_0().child(field::input(&self.name, |i| i.disabled(saving), window, cx))))
            })
            .when(custom, |s| {
                s.child(row("Base URL").child(div().flex_1().min_w_0().child(field::input(
                    &self.base_url,
                    |i| i.disabled(self.editing || saving),
                    window,
                    cx,
                ))))
                .child(row("接口协议").child(menu(
                    "protocol",
                    p.api.label(),
                    [Api::Responses, Api::Chat, Api::Messages, Api::Gemini].map(|api| (api.label().to_string(), api, api == p.api)).into(),
                    self.editing || saving,
                    cx,
                    |this, api, window, cx| {
                        this.clear(window, cx);
                        if let Some(p) = this.draft.as_mut() {
                            p.api = api;
                        }
                    },
                )))
            })
            .child(
                row(if self.editing { "新 API Key" } else { "API Key" })
                    .child(div().flex_1().min_w_0().child(field::input(&self.key, |i| i.disabled(saving), window, cx)))
                    .child(
                        Button::new("connect")
                            .label(if self.busy == Some(Busy::Connecting) { "连接中…" } else { "获取模型" })
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                    ),
            )
            .when(self.editing, |s| s.child(note("密钥留空沿用原值。更换地址或地区请新建连接。", cx)))
            .child(
                row("手动添加").child(div().flex_1().min_w_0().child(field::input(&self.manual, |i| i.disabled(busy), window, cx))).child(
                    Button::new("manual")
                        .label("添加模型")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.add_manual(window, cx))),
                ),
            );
        if let Some(c) = &self.connection {
            view = view
                .child(heading(format!("选择模型（{}）", c.models.len()), cx).mt_2())
                .when_some(c.notice.clone(), |s, n| s.child(note(n, cx)))
                .when(c.models.len() > 8, |s| s.child(field::input(&self.search, |i| i.cleanable(true), window, cx)))
                .child(self.list(c, cx))
                .when_some(self.chosen.clone(), |s, id| {
                    s.child(h_flex().gap_3().child(div().flex_1().min_w_0().truncate().child(id)).child(
                        Checkbox::new("vision").label("支持看图").checked(self.vision).disabled(busy).on_click(cx.listener(
                            |this, checked: &bool, _, cx| {
                                this.vision = *checked;
                                this.tested = false;
                                cx.notify();
                            },
                        )),
                    ))
                });
        }
        view.children(error())
            .when(self.connection.is_some(), |s| {
                s.child(
                    h_flex()
                        .gap_3()
                        .child(div().flex_1().min_w_0().child(if self.tested {
                            note("测试通过，模型支持工具调用。", cx).text_color(theme.primary)
                        } else {
                            note(
                                if p.needs_probe {
                                    "旧版连接需测试通过并保存后才能用于对话。"
                                } else {
                                    "测试可能产生费用。保存不会调用模型。"
                                },
                                cx,
                            )
                        }))
                        .child(
                            Button::new("test-model")
                                .label(if self.busy == Some(Busy::Testing) { "测试中…" } else { "测试模型" })
                                .disabled(busy || self.chosen.is_none())
                                .on_click(cx.listener(|this, _, _, cx| this.probe(cx))),
                        )
                        .child(
                            Button::new("save-model")
                                .primary()
                                .label(if saving { "保存中…" } else { "保存" })
                                .disabled(busy || self.chosen.is_none())
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                )
            })
            .when(self.editing, |s| {
                s.child(
                    h_flex().mt_4().pt_3().border_t_1().border_color(theme.border).child(
                        Button::new("remove-provider")
                            .ghost()
                            .disabled(busy)
                            .child(div().text_color(theme.danger).child("移除连接"))
                            .on_click(cx.listener(|this, _, window, cx| this.remove(window, cx))),
                    ),
                )
            })
    }
}
