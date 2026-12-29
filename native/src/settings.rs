//! Window-level settings navigation. Each page keeps its own state.

mod model;
mod routing;
use gpui_kit::component::{
    Disableable as _,
    checkbox::Checkbox,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use routing::Routing;

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon,
    button::Button,
    h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::agent::models::Models;
use crate::desktop::{Desktop, Permissions};
use crate::field;
use crate::guide::PermissionGuide;
use crate::navigation::on_back;
use crate::shell::drag_area;
use model::ModelForm;

pub struct Done;

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Models,
    Management,
    Routes,
    Permissions,
    Shortcuts,
}

impl Section {
    const GROUPS: &[(&str, &[Self])] =
        &[("助手", &[Self::Models, Self::Management, Self::Routes]), ("应用", &[Self::Permissions, Self::Shortcuts])];

    fn label(self) -> &'static str {
        match self {
            Self::Models => "模型服务商",
            Self::Management => "模型管理",
            Self::Routes => "对话模型",
            Self::Permissions => "系统权限",
            Self::Shortcuts => "键盘快捷键",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Models => "icons/boxes.svg",
            Self::Management => "icons/list.svg",
            Self::Routes => "icons/messages-square.svg",
            Self::Permissions => "icons/shield-check.svg",
            Self::Shortcuts => "icons/keyboard.svg",
        }
    }

    fn matches(self, query: &str) -> bool {
        let tags = match self {
            Self::Models => {
                "codex openai responses api key base url 地址 密钥 连接 google anthropic deepseek kimi moonshot 智谱 glm zai 国际 中国大陆 地区 minimax openrouter 自定义"
            }
            Self::Management => "看图 视觉 启用 工具 上下文",
            Self::Routes => "推理 主对话 应用默认 强度",
            Self::Permissions => "辅助功能 屏幕录制 截图 桌面软件 授权 隐私",
            Self::Shortcuts => "快捷方式 工作台 网页 对话栏 缩放 shortcut",
        };
        query.split_whitespace().all(|word| self.label().contains(word) || tags.contains(word))
    }
}

pub struct Settings {
    pub model: Entity<ModelForm>,
    routing: Entity<Routing>,
    desktop: Desktop,
    section: Section,
    search: Entity<InputState>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Done> for Settings {}

impl Focusable for Settings {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.section {
            Section::Models => self.model.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl Settings {
    pub fn new(models: Rc<Models>, desktop: Desktop, apps: Vec<(String, String)>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let routing = cx.new(|cx| Routing::new(models.clone(), apps, window, cx));
        let on_route = cx.observe(&routing, |_, _, cx| cx.notify());
        let model = cx.new(|cx| ModelForm::new(models, window, cx));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索设置"));
        let saved = cx.subscribe(&model, |_, _, _: &Done, cx| cx.emit(Done));
        let filter = cx.subscribe_in(&search, window, |this, search, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let query = search.read(cx).value().to_lowercase();
                if let Some(section) = Section::GROUPS.iter().flat_map(|(_, items)| items.iter()).find(|s| s.matches(&query)) {
                    this.select(*section, window, cx);
                }
            }
            cx.notify();
        });
        let refresh = cx.observe_window_activation(window, |this, _, cx| {
            if this.section == Section::Permissions {
                cx.notify();
            }
        });
        Self {
            model,
            routing,
            desktop,
            section: Section::Models,
            search,
            focus: cx.focus_handle(),
            _subscriptions: vec![saved, filter, refresh, on_route],
        }
    }

    pub fn section(&self) -> &'static str {
        self.section.label()
    }

    // Only the visible page participates. A filter survives moving focus within that page.
    pub fn active_filter(&self, window: &Window, cx: &App) -> Option<Entity<InputState>> {
        let content = match self.section {
            Section::Models => Some(&self.model.read(cx).search),
            Section::Management => Some(&self.routing.read(cx).search),
            _ => None,
        };
        let sidebar = Some(&self.search);
        let candidates = if self.search.focus_handle(cx).is_focused(window) { [sidebar, content] } else { [content, sidebar] };
        candidates.into_iter().flatten().find(|field| !field.read(cx).value().is_empty()).cloned()
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(filter) = self.active_filter(window, cx) {
            filter.update(cx, |input, cx| input.set_value("", window, cx));
        } else if self.section == Section::Models && self.model.read(cx).preset_id().is_some() {
            self.model.update(cx, |form, cx| form.return_to_list(window, cx));
        } else {
            cx.emit(Done);
        }
    }

    fn select(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.section = section;
        self.search.update(cx, |input, cx| input.set_value("", window, cx));
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let query = self.search.read(cx).value().to_lowercase();
        let row = |name: &'static str, icon: &'static str| {
            h_flex()
                .id(name)
                .role(Role::Button)
                .aria_label(name)
                .h(px(34.))
                .px_2()
                .gap_2()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|s| s.bg(theme.foreground.opacity(0.05)))
                .child(Icon::default().path(icon).size(px(16.)))
                .child(name)
        };
        let mut links = v_flex().id("settings-links").flex_1().min_h_0().overflow_y_scroll().gap_1();
        let mut empty = true;
        for &(group, sections) in Section::GROUPS {
            let mut visible = sections.iter().filter(|s| s.matches(&query)).peekable();
            if visible.peek().is_none() {
                continue;
            }
            empty = false;
            links = links.child(div().mt_5().px_2().text_size(px(12.)).text_color(theme.muted_foreground).child(group));
            for &section in visible {
                links = links.child(
                    row(section.label(), section.icon())
                        .when(self.section == section, |s| s.bg(theme.foreground.opacity(0.075)).font_weight(FontWeight::MEDIUM))
                        .on_click(cx.listener(move |this, _, window, cx| this.select(section, window, cx))),
                );
            }
        }
        v_flex()
            .w(px(232.))
            .h_full()
            .flex_shrink_0()
            .px_3()
            .child(drag_area("settings-traffic-lights").h(px(43.)))
            .child(
                row("返回应用", "icons/arrow-left.svg").font_weight(FontWeight::MEDIUM).on_click(cx.listener(|_, _, _, cx| cx.emit(Done))),
            )
            .child(div().mt_3().child(field::input(
                &self.search,
                |input| {
                    input
                        .prefix(Icon::default().path("icons/search.svg").size(px(15.)).text_color(theme.muted_foreground))
                        .cleanable(true)
                        .rounded_full()
                },
                window,
                cx,
            )))
            .child(links.when(empty, |s| s.child(div().mt_5().px_2().text_color(theme.muted_foreground).child("没有匹配的设置"))))
    }

    fn permissions(&self, cx: &mut Context<Self>) -> Div {
        let status = Permissions::current();
        let theme = cx.theme().clone();
        let row = |name, detail, allowed| {
            h_flex()
                .justify_between()
                .gap_4()
                .py_4()
                .border_b_1()
                .border_color(theme.border)
                .child(v_flex().gap_1().child(name).child(note(detail, cx)))
                .child(div().flex_shrink_0().text_color(if allowed { theme.primary } else { theme.muted_foreground }).child(if allowed {
                    "已允许"
                } else {
                    "未允许"
                }))
        };
        v_flex()
            .child(note("操作 Mac 上的桌面软件需要以下权限。仅使用网页应用时无需开启。", cx))
            .child(heading("桌面软件", cx))
            .child(row("辅助功能", "读取窗口中的控件，执行点击和输入。", status.accessibility))
            .child(row("屏幕录制", "在工作台显示所选窗口的画面。", status.screen_recording))
            .child(h_flex().mt_4().justify_end().when(!status.ready(), |s| {
                s.child(Button::new("grant").label("前往系统设置").on_click(cx.listener(|this, _, _, cx| {
                    PermissionGuide::start(this.desktop.clone(), cx);
                })))
            }))
    }

    fn shortcuts(&self, cx: &App) -> Div {
        let mut page = v_flex().child(note("在工作台中使用以下快捷键。", cx));
        for (group, rows) in [
            (
                "工作台",
                &[
                    ("打开设置", "⌘ ,"),
                    ("逐层返回（设置中）", "Esc"),
                    ("回到首页", "⌘ N"),
                    ("显示或收起对话栏", "⌘ \\"),
                    #[cfg(target_os = "macos")]
                    ("关闭窗口并保留工作台", "⌘ W"),
                    ("退出 Grimaud", "⌘ Q"),
                ] as &[(&str, &str)],
            ),
            (
                "网页",
                &[
                    ("显示网址", "⌘ L"),
                    ("后退", "⌘ ["),
                    ("前进", "⌘ ]"),
                    ("刷新", "⌘ R"),
                    ("回到网页首页", "⇧ ⌘ H"),
                    ("放大", "⌘ ="),
                    ("缩小", "⌘ −"),
                    ("自动大小", "⌘ 0"),
                ],
            ),
        ] {
            page = page.child(heading(group, cx));
            for &(label, keys) in rows {
                page = page.child(h_flex().justify_between().py_3().border_b_1().border_color(cx.theme().border).child(label).child(
                    h_flex().gap_1().children(keys.split_whitespace().map(|key| {
                        div()
                            .min_w(px(26.))
                            .text_center()
                            .text_size(px(13.))
                            .px_1()
                            .py_0p5()
                            .rounded(px(5.))
                            .bg(cx.theme().muted)
                            .child(key)
                    })),
                ));
            }
        }
        page
    }
}

fn menu<T: 'static, V: Clone + 'static>(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    options: Vec<(String, V, bool)>,
    disabled: bool,
    cx: &Context<T>,
    choose: impl Fn(&mut T, V, &mut Window, &mut Context<T>) + 'static,
) -> AnyElement {
    let weak = cx.weak_entity();
    let choose = Rc::new(choose);
    let label: SharedString = label.into();
    let button = Button::new(ElementId::Name(id.into()))
        .disabled(disabled)
        .child(div().max_w(px(250.)).truncate().child(label))
        .child(Icon::default().path("icons/chevron-down.svg").size(px(14.)));
    if disabled {
        return button.into_any_element();
    }
    button
        .dropdown_menu(move |menu, _, _| {
            options.iter().fold(menu.scrollable(true).max_h(px(340.)), |menu, (title, value, checked)| {
                let (weak, value, choose) = (weak.clone(), value.clone(), choose.clone());
                menu.item(PopupMenuItem::new(title.clone()).checked(*checked).on_click(move |_, window, cx| {
                    weak.update(cx, |this, cx| choose(this, value.clone(), window, cx)).ok();
                }))
            })
        })
        .into_any_element()
}

fn compact(window: &Window) -> bool {
    window.viewport_size().height < px(700.)
}

fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_size(px(13.)).text_color(cx.theme().muted_foreground).child(text.into())
}

fn heading(text: impl Into<SharedString>, cx: &App) -> Div {
    div().mt_8().pb_3().border_b_1().border_color(cx.theme().border).font_weight(FontWeight::SEMIBOLD).text_size(px(16.)).child(text.into())
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let content = match self.section {
            Section::Models => self.model.clone().into_any_element(),
            Section::Management => self.routing.clone().into_any_element(),
            Section::Routes => self.routing.update(cx, |routing, cx| routing.routes(cx)).into_any_element(),
            Section::Permissions => self.permissions(cx).into_any_element(),
            Section::Shortcuts => self.shortcuts(cx).into_any_element(),
        };
        h_flex()
            .size_full()
            .track_focus(&self.focus)
            .bg(theme.sidebar)
            .on_key_down(on_back(cx, Self::back))
            .child(self.sidebar(window, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(theme.popover)
                    .rounded_l(px(14.))
                    .border_l_1()
                    .border_color(theme.border)
                    .child(drag_area("settings-titlebar").h(px(40.)).flex_shrink_0())
                    .child(
                        v_flex().id(self.section.label()).flex_1().min_h_0().overflow_y_scroll().items_center().px_10().child(
                            v_flex()
                                .w_full()
                                .max_w(px(720.))
                                .flex_shrink_0()
                                .when(!compact(window), |s| s.pt_6())
                                .pb_8()
                                .gap_2()
                                .child(div().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).child(self.section.label()))
                                .child(content),
                        ),
                    ),
            )
    }
}
