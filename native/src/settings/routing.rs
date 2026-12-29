//! Assignments reference account IDs, not display names or server addresses.
use super::*;
use crate::agent::models::{Config, DEFAULT, HOME, Models, Pick};

fn effort_name(value: &str) -> &str {
    match value {
        "none" | "disabled" => "关闭",
        "enabled" => "开启",
        "minimal" => "极低",
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "极高",
        "max" => "最大",
        "ultra" => "超高",
        _ => value,
    }
}

pub struct Routing {
    models: Rc<Models>,
    apps: Vec<(String, String)>,
    pub(super) search: Entity<InputState>,
    error: Option<String>,
    _change: Subscription,
}

impl Routing {
    pub fn new(models: Rc<Models>, apps: Vec<(String, String)>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索模型或服务商"));
        let change = cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify());
        Self { models, apps, search, error: None, _change: change }
    }

    fn assign(&mut self, target: &str, pick: Option<Pick>, cx: &mut Context<Self>) {
        self.error = self.models.route(target, pick).err().map(|e| format!("{e:#}"));
        cx.notify();
    }

    fn row(&self, title: &str, target: &str, c: &Config, cx: &mut Context<Self>) -> Div {
        let mut view = v_flex().gap_2().py_4().border_b_1().border_color(cx.theme().border);
        let (provider, model, selected) = match c.resolve(target) {
            Ok(selection) => selection,
            Err(error) => return view.child(note(error.to_string(), cx)),
        };
        let app = target != DEFAULT && target != HOME;
        let inherited = app && !c.routes.contains_key(target);
        let mut options = vec![];
        if app {
            options.push(("跟随应用默认".to_string(), None, inherited));
        }
        for p in c.providers.iter().filter(|p| !p.needs_probe) {
            for m in p.models.iter().filter(|m| m.enabled && m.tools != Some(false)) {
                let active = p.id == provider.id && model.id == m.id;
                let pick =
                    Pick { provider: p.id.clone(), model: m.id.clone(), effort: if active { selected.effort.clone() } else { None } };
                options.push((format!("{} · {}", p.name, m.id), Some(pick), active && !inherited));
            }
        }
        let name = format!("{} · {}", provider.name, model.id);
        let key = target.to_string();
        let label = if inherited { "跟随应用默认".to_string() } else { name.clone() };
        let mut controls = h_flex()
            .gap_2()
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(title.to_string()))
            .child(menu(format!("model-{target}"), label, options, false, cx, move |this, pick, _, cx| this.assign(&key, pick, cx)));
        if !model.efforts.is_empty() {
            let mut choices = vec![("自动".to_string(), None, selected.effort.is_none())];
            choices
                .extend(model.efforts.iter().map(|e| (effort_name(e).to_string(), Some(e.clone()), selected.effort.as_ref() == Some(e))));
            let key = target.to_string();
            let pick = selected.clone();
            let label = pick.effort.as_deref().map(effort_name).unwrap_or("自动");
            controls = controls.child(menu(
                format!("effort-{target}"),
                format!("推理 · {label}"),
                choices,
                false,
                cx,
                move |this, effort, _, cx| {
                    this.assign(&key, Some(Pick { effort, ..pick.clone() }), cx);
                },
            ));
        } else {
            controls = controls.child(note("推理 · 默认", cx));
        }
        view = view.child(controls);
        if inherited {
            view = view.child(note(name, cx).truncate());
        }
        view
    }

    pub fn routes(&self, cx: &mut Context<Self>) -> Div {
        let c = self.models.snapshot();
        let page = v_flex().child(note("选择服务商、模型和推理强度。修改从下一轮生效，单独调整应用的推理强度时会固定当前模型。", cx));
        if c.providers.is_empty() {
            return page.child(heading("请先添加模型服务商", cx));
        }
        page.child(heading("默认设置", cx))
            .child(self.row("主对话", HOME, &c, cx))
            .child(self.row("应用默认", DEFAULT, &c, cx))
            .child(heading("各应用", cx))
            .when(self.apps.is_empty(), |s| s.child(note("添加应用后，可以在这里单独选择模型。", cx).mt_3()))
            .children(self.apps.iter().map(|(id, title)| self.row(title, id, &c, cx)))
            .when_some(self.error.clone(), |s, e| s.child(div().text_color(cx.theme().danger).child(e)))
    }

    fn update_model(&mut self, provider: &str, id: &str, edit: impl FnOnce(&mut crate::agent::models::Listed), cx: &mut Context<Self>) {
        let mut config = self.models.snapshot();
        let Some(p) = config.providers.iter_mut().find(|p| p.id == provider) else { return };
        let Some(m) = p.models.iter_mut().find(|m| m.id == id) else { return };
        edit(m);
        self.error = self.models.commit(config).err().map(|e| format!("{e:#}"));
        cx.notify();
    }
}

impl Render for Routing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.models.snapshot();
        let theme = cx.theme().clone();
        let q = self.search.read(cx).value().trim().to_lowercase();
        let mut page = v_flex()
            .gap_2()
            .child(note("启用后可在「对话模型」中选择。能力由服务商和 Models.dev 提供，可手动修正看图权限。", cx))
            .child(field::input(&self.search, |i| i.cleanable(true), window, cx))
            .when_some(self.error.clone(), |s, e| s.child(div().text_color(theme.danger).child(e)));
        let mut empty = true;
        for p in &c.providers {
            let rows = p
                .models
                .iter()
                .filter(|m| q.is_empty() || format!("{} {} {}", p.name, m.name, m.id).to_lowercase().contains(&q))
                .collect::<Vec<_>>();
            if rows.is_empty() {
                continue;
            }
            empty = false;
            page = page.child(heading(format!("{}（{}）", p.name, rows.len()), cx).mt_4());
            for m in rows {
                let (pid, id) = (p.id.clone(), m.id.clone());
                let (pid2, id2) = (pid.clone(), id.clone());
                let tools = match m.tools {
                    Some(true) => "工具",
                    Some(false) => "不支持工具",
                    None => "工具待确认",
                };
                let effort = if m.efforts.is_empty() { "默认推理" } else { "可调推理" };
                let limit = m.context_window.map(|n| format!(" · {}K 上下文", n / 1000)).unwrap_or_default();
                page = page.child(
                    h_flex()
                        .gap_4()
                        .py_2()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(div().truncate().child(id.clone()))
                                .child(note(format!("{tools} · {effort}{limit}"), cx)),
                        )
                        .child(
                            Checkbox::new(ElementId::Name(format!("image:{pid}:{id}").into()))
                                .label("看图")
                                .checked(m.vision.unwrap_or(false))
                                .on_click(
                                    cx.listener(move |this, v: &bool, _, cx| this.update_model(&pid, &id, |m| m.vision = Some(*v), cx)),
                                ),
                        )
                        .child(
                            Checkbox::new(ElementId::Name(format!("enable:{pid2}:{id2}").into()))
                                .label("启用")
                                .checked(m.enabled)
                                .disabled(m.tools == Some(false))
                                .on_click(cx.listener(move |this, v: &bool, _, cx| this.update_model(&pid2, &id2, |m| m.enabled = *v, cx))),
                        ),
                );
            }
        }
        page.when(empty, |s| s.child(note(if c.providers.is_empty() { "请先添加模型服务商。" } else { "没有匹配的模型。" }, cx).mt_4()))
    }
}
