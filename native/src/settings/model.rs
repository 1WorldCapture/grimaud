//! Manage connections without committing drafts or forwarding one account's key to another.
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
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("例如：工作账号").default_value("自定义"));
        let base_url = cx.new(|cx| InputState::new(window, cx).placeholder("https://example.com/v1"));
        let key = cx.new(|cx| InputState::new(window, cx).placeholder("保存在系统钥匙串中").masked(true));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索模型"));
        let manual = cx.new(|cx| InputState::new(window, cx).placeholder("手动输入模型 ID"));
        let mut subscriptions: Vec<_> = [&base_url, &key]
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| match event {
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
        let draft = models.snapshot().providers.is_empty().then(|| Provider::new("custom"));
        Self {
            models,
            draft,
            editing: false,
            name,
            base_url,
            key,
            search,
            manual,
            connection: None,
            chosen: None,
            vision: false,
            busy: None,
            error: None,
            task: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.task = None;
        self.busy = None;
        self.connection = None;
        self.chosen = None;
        self.vision = false;
        self.error = None;
        self.search.update(cx, |field, cx| field.set_value("", window, cx));
        cx.notify();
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
        p.base_url = self.base_url.read(cx).value().trim().to_string();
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
        self.error = None;
        self.chosen = None;
        self.connection = None;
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
        self.chosen = Some(id.into());
        self.error = None;
        cx.notify();
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let (Some(mut p), Some(c), Some(id)) = (self.provider(cx), &self.connection, &self.chosen) else { return };
        p.base_url = c.base_url.clone();
        p.preferred = id.clone();
        p.models = c.models.clone();
        let Some(m) = p.models.iter_mut().find(|m| m.id == *id) else { return };
        m.enabled = true;
        m.vision = Some(self.vision);
        let request = self.models.clone().save(p, self.key.read(cx).value().to_string());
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
    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }
    pub fn vision(&self) -> bool {
        self.vision
    }
    pub fn connection(&self) -> Option<&Connection> {
        self.connection.as_ref()
    }
    pub fn editing_provider(&self) -> bool {
        self.draft.is_some()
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

    fn accounts(&self, cx: &mut Context<Self>) -> Div {
        let providers = self.models.snapshot().providers;
        let theme = cx.theme().clone();
        v_flex()
            .track_focus(&self.focus)
            .gap_3()
            .child(note("可以添加多个账号，密钥分别保存在 Mac 钥匙串中。", cx))
            .child(
                h_flex().mt_4().justify_between().child(div().font_weight(FontWeight::SEMIBOLD).child("已添加的连接")).child(
                    Button::new("new-provider")
                        .primary()
                        .label("＋ 添加服务商")
                        .on_click(cx.listener(|this, _, window, cx| this.edit(Some(Provider::new("custom")), false, window, cx))),
                ),
            )
            .children(providers.into_iter().map(|p| {
                let id = p.id.clone();
                let detail = format!("{}  ·  {} 个模型", catalog::find(&p.preset).label, p.models.len());
                h_flex()
                    .gap_3()
                    .py_4()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(p.name.clone()))
                            .child(note(detail, cx).truncate())
                            .child(note(p.base_url.clone(), cx).truncate()),
                    )
                    .child(
                        Button::new(ElementId::Name(format!("edit-{id}").into()))
                            .label("管理")
                            .on_click(cx.listener(move |this, _, window, cx| this.edit(Some(p.clone()), true, window, cx))),
                    )
                    .child(Button::new(ElementId::Name(format!("remove-{id}").into())).ghost().label("移除").on_click(cx.listener(
                        move |_, _, window, cx| {
                            let answer = window.prompt(
                                PromptLevel::Warning,
                                "移除此连接及其密钥？",
                                Some("聊天记录将保留。移除最后一个连接后需要重新设置模型。"),
                                &["移除", "取消"],
                                cx,
                            );
                            let id = id.clone();
                            cx.spawn(async move |this, cx| {
                                if answer.await == Ok(0) {
                                    this.update(cx, |this, cx| {
                                        this.error = this.models.remove(&id).err().map(|e| e.to_string());
                                        cx.notify();
                                    })
                                    .ok();
                                }
                            })
                            .detach();
                        },
                    )))
            }))
    }
}

impl Render for ModelForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let error = || self.error.clone().map(|e| div().text_color(theme.danger).child(e));
        let Some(p) = self.draft.as_ref() else { return self.accounts(cx).children(error()) };
        let preset = catalog::find(&p.preset);
        let busy = self.busy.is_some();
        let saving = self.busy == Some(Busy::Saving);
        let family = catalog::family(&p.preset);
        let options = catalog::PRESETS
            .iter()
            .filter_map(|item| {
                let group = catalog::family(item.id);
                if group.is_some_and(|f| f.international == item.id) {
                    return None;
                }
                let active = item.id == p.preset || group.is_some_and(|f| f.international == p.preset);
                Some((group.map_or(item.label, |f| f.name).to_string(), if active { preset.id } else { item.id }, active))
            })
            .collect();
        let select_preset = |this: &mut Self, id: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            if !this.editing && this.draft.as_ref().is_none_or(|p| p.preset != id) {
                this.edit(Some(Provider::new(id)), false, window, cx);
            }
        };
        let row = |label: &'static str| h_flex().gap_3().child(div().w(px(112.)).flex_shrink_0().child(label));
        let custom = p.preset == "custom";
        let mut view = v_flex()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .child(note(
                        if self.editing {
                            "更新密钥或模型。更换地区、地址或协议请新建连接。"
                        } else {
                            "每个地区和账号使用独立的连接。"
                        },
                        cx,
                    ))
                    .child(
                        Button::new("accounts")
                            .ghost()
                            .label("返回列表")
                            .disabled(saving)
                            .on_click(cx.listener(|this, _, window, cx| this.return_to_list(window, cx))),
                    ),
            )
            .child(
                row("服务商")
                    .child(menu("provider", family.map_or(preset.label, |f| f.name), options, self.editing || saving, cx, select_preset))
                    .when_some(family, |s, f| {
                        let cn = f.mainland == p.preset;
                        let regions = vec![("中国大陆".into(), f.mainland, cn), ("国际".into(), f.international, !cn)];
                        s.child(menu("region", if cn { "中国大陆" } else { "国际" }, regions, self.editing || saving, cx, select_preset))
                    })
                    .when(!preset.console.is_empty(), |s| {
                        s.child(Button::new("console").ghost().label("获取密钥 ↗").on_click(move |_, _, cx| cx.open_url(preset.console)))
                    }),
            )
            .child(row("连接名称").child(div().flex_1().min_w_0().child(field::input(&self.name, |i| i.disabled(saving), window, cx))))
            .when(custom, |s| {
                s.child(row("接口协议").child(menu(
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
            .child(row("Base URL").child(div().flex_1().min_w_0().child(field::input(
                &self.base_url,
                |i| i.disabled(!custom || self.editing || saving),
                window,
                cx,
            ))))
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
            .when(self.editing, |s| s.child(note("密钥留空沿用原值。", cx)))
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
                .child(heading(format!("选择试用模型（{}）", c.models.len()), cx).mt_2())
                .when_some(c.notice.clone(), |s, n| s.child(note(n, cx)))
                .when(c.models.len() > 8, |s| s.child(field::input(&self.search, |i| i.cleanable(true), window, cx)))
                .child(self.list(c, cx))
                .when_some(self.chosen.clone(), |s, id| {
                    s.child(h_flex().gap_3().child(div().flex_1().min_w_0().truncate().child(id)).child(
                        Checkbox::new("vision").label("支持看图").checked(self.vision).disabled(saving).on_click(cx.listener(
                            |this, checked: &bool, _, cx| {
                                this.vision = *checked;
                                cx.notify();
                            },
                        )),
                    ))
                });
        }
        view.children(error()).when(self.connection.is_some(), |s| {
            s.child(
                h_flex().justify_between().gap_3().child(note("试用会调用一次测试工具。成功后启用此模型。", cx)).child(
                    Button::new("save-model")
                        .primary()
                        .label(if saving { "试用中…" } else { "试用并保存" })
                        .disabled(busy || self.chosen.is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                ),
            )
        })
    }
}
