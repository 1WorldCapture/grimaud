//! 整个窗口：左边的应用栏，中间的对话，右边的应用。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_web::{HoleBackground, Profile};

use crate::agent::models::Models;
use crate::agent::{self, Agent, Stage};
use crate::add_app::{AddApp, Submit};
use crate::chat::{Chat, ChatEvent};
use crate::desktop::Desktop;
use crate::desktop_panel::DesktopPanel;
use crate::guide::PermissionGuide;
use crate::page_fit::Fits;
use crate::settings::{Done, Settings};
use crate::store::{App as AppConfig, DesktopApp, Layout, Store, Surface};
use crate::theme::app_icon;
use crate::web::{Command, WebPanel};

pub const DOCK_WIDTH: f32 = 84.;

actions!(
    grimaud,
    [
        OpenAddress, Back, Forward, Reload, Home, ZoomIn, ZoomOut, ZoomAuto, AddNew, OpenSettings, ToggleChat, Minimize, Zoom, ToggleFullscreen
    ]
);

/// 右侧的应用
#[derive(Clone)]
enum Panel {
    Web(Entity<WebPanel>),
    Desktop(Entity<DesktopPanel>),
}

pub struct Shell {
    store: Store,
    models: Rc<Models>,
    desktop: Desktop,
    profile: Profile,
    fits: Rc<RefCell<Fits>>,
    selected: Option<String>,
    chats: HashMap<String, Entity<Chat>>,
    panels: HashMap<String, Panel>,
    resizing: bool,
    focus: FocusHandle,
    dialog: Option<Subscription>,
    settings: Option<WeakEntity<Settings>>,
    subscriptions: HashMap<String, Vec<Subscription>>,
}

impl Shell {
    pub fn new(store: Store, models: Rc<Models>, desktop: Desktop, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut shell = Self {
            store,
            models,
            desktop,
            profile: Profile::default_profile(),
            fits: Rc::default(),
            selected: None,
            chats: HashMap::new(),
            panels: HashMap::new(),
            resizing: false,
            focus: cx.focus_handle(),
            dialog: None,
            settings: None,
            subscriptions: HashMap::new(),
        };
        // 菜单的动作从焦点往上找，所以一开始就要有焦点
        shell.focus.focus(window, cx);
        if let Some(app) = shell.store.apps().first().cloned() {
            shell.select(&app.id, window, cx);
        }
        shell
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn selected(&self) -> Option<&AppConfig> {
        self.store.get(self.selected.as_deref()?)
    }

    pub fn chat(&self) -> Option<&Entity<Chat>> {
        self.chats.get(self.selected.as_deref()?)
    }

    fn agent<'a>(&self, id: &str, cx: &'a App) -> Option<&'a Agent> {
        Some(self.chats.get(id)?.read(cx).agent().read(cx))
    }

    fn panel(&self) -> Option<&Panel> {
        self.panels.get(self.selected.as_deref()?)
    }

    pub fn web(&self) -> Option<&Entity<WebPanel>> {
        match self.panel()? {
            Panel::Web(panel) => Some(panel),
            Panel::Desktop(_) => None,
        }
    }

    pub fn desktop(&self) -> Option<&Entity<DesktopPanel>> {
        match self.panel()? {
            Panel::Desktop(panel) => Some(panel),
            Panel::Web(_) => None,
        }
    }

    fn create_panel(&self, app: &AppConfig, window: &mut Window, cx: &mut Context<Self>) -> (Panel, Stage) {
        let name = app.name.clone();
        match app.surface.clone() {
            Surface::Web { url, allowed_hosts } => {
                let (profile, fits) = (self.profile.clone(), self.fits.clone());
                let panel = cx.new(|cx| WebPanel::new(name, url, allowed_hosts, &profile, fits, window, cx));
                let stage = Stage::Web { view: panel.read(cx).view().clone(), rules: panel.read(cx).rules().clone() };
                (Panel::Web(panel), stage)
            }
            Surface::Desktop(target) => {
                let desktop = self.desktop.clone();
                let panel = cx.new(|cx| DesktopPanel::new(&app.id, name, target, desktop, window, cx));
                let stage = Stage::Desktop(panel.read(cx).session().clone());
                (Panel::Desktop(panel), stage)
            }
        }
    }

    /// 应用面板的左边缘
    pub fn panel_left(&self) -> f32 {
        let layout = self.store.layout;
        DOCK_WIDTH + if layout.chat_collapsed { 0. } else { layout.chat_width }
    }

    pub fn select(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.store.get(id).cloned() else { return };
        match self.panel().cloned() {
            Some(Panel::Web(panel)) => panel.update(cx, |panel, cx| panel.hide_bar(window, cx)),
            Some(Panel::Desktop(panel)) if self.selected.as_deref() != Some(id) => panel.update(cx, |panel, _| panel.hide()),
            _ => {}
        }
        if !self.panels.contains_key(id) {
            let (panel, stage) = self.create_panel(&app, window, cx);
            let agent = match Agent::open(app.clone(), self.store.app_dir(id), self.models.clone(), stage) {
                Ok(agent) => cx.new(|_| agent),
                Err(error) => {
                    close(&panel, cx);
                    return self.report("没能打开这个应用", error, window, cx);
                }
            };
            let hint = match app.surface {
                Surface::Web { .. } => "先在右侧登录，然后告诉它要做什么。",
                Surface::Desktop(_) => "它会在后台操作这个软件，右侧是实时画面。告诉它要做什么。",
            };
            let chat = cx.new(|cx| Chat::new(app.name.clone(), hint, agent.clone(), window, cx));
            let on_chat = cx.subscribe_in(&chat, window, |this, _, event, window, cx| match event {
                ChatEvent::Remove => this.confirm_remove(window, cx),
                ChatEvent::Collapse => this.toggle_chat(cx),
            });
            let on_agent = cx.subscribe_in(&agent, window, move |this, _, event, window, cx| match event {
                agent::Event::HostAllowed(host) => {
                    if let Err(error) = this.store.allow_host(&app.id, host) {
                        this.report("没能记住这个网站", error, window, cx);
                    }
                }
                // 对话栏收着就看不到问题，agent 会一直等
                agent::Event::Asking if this.selected.as_ref() == Some(&app.id) && this.store.layout.chat_collapsed => {
                    this.toggle_chat(cx);
                }
                agent::Event::Asking => {}
            });
            // 应用栏上要显示谁在工作、谁在等回答
            let on_change = cx.observe(&agent, |_, _, cx| cx.notify());
            self.panels.insert(id.into(), panel);
            self.chats.insert(id.into(), chat);
            self.subscriptions.insert(id.into(), vec![on_chat, on_agent, on_change]);
        }
        self.selected = Some(id.into());
        if let Some(panel) = self.desktop().cloned() {
            panel.update(cx, |panel, cx| panel.show(window, cx));
        }
        if self.agent(id, cx).is_some_and(|agent| agent.pending().is_some()) && self.store.layout.chat_collapsed {
            self.toggle_chat(cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn add_web(&mut self, url: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let app = self.store.add_web(url, name)?;
        self.select(&app.id, window, cx);
        Ok(())
    }

    pub fn add_desktop(&mut self, name: &str, target: DesktopApp, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let app = self.store.add_desktop(name, target)?;
        self.select(&app.id, window, cx);
        Ok(())
    }

    fn confirm_remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.selected().cloned() else { return };
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("移除「{}」？", app.name),
            Some("它的对话、记忆和技能会一起删除，登录状态会保留。"),
            &["移除", "取消"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| this.remove(&app.id, window, cx)).ok();
            }
        })
        .detach();
    }

    pub fn remove(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // 确认框开着的时候 agent 可能又开始工作了
        if self.agent(id, cx).is_some_and(Agent::is_running) {
            return self.report("没能移除", anyhow::anyhow!("请先停止当前任务"), window, cx);
        }
        if let Err(error) = self.store.remove(id) {
            return self.report("没能移除", error, window, cx);
        }
        if let Some(panel) = self.panels.remove(id) {
            close(&panel, cx);
        }
        self.chats.remove(id);
        self.subscriptions.remove(id);
        if self.selected.as_deref() == Some(id) {
            self.selected = None;
            if let Some(next) = self.store.apps().first().map(|app| app.id.clone()) {
                self.select(&next, window, cx);
            }
        }
        cx.notify();
    }

    fn report(&self, title: &'static str, error: anyhow::Error, window: &mut Window, cx: &mut Context<Self>) {
        window.push_notification(Notification::error(format!("{error:#}")).title(title), cx);
    }

    pub fn open_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| AddApp::new(self.desktop.clone(), window, cx));
        self.dialog = Some(cx.subscribe_in(&form, window, |this, form, submit: &Submit, window, cx| {
            let added = match submit {
                Submit::Web { url, name } => this.add_web(url, name, window, cx),
                Submit::Desktop { name, target } => this.add_desktop(name, target.clone(), window, cx),
            };
            match added {
                Ok(()) => {
                    window.close_all_dialogs(cx);
                    // 缺授权就直接弹出授权悬浮窗，不用再去找按钮；授权齐了什么也不做
                    if matches!(submit, Submit::Desktop { .. }) {
                        PermissionGuide::start(this.desktop.clone(), cx);
                    }
                }
                Err(error) => form.update(cx, |form, cx| form.fail(format!("{error:#}"), cx)),
            }
        }));
        let focus = form.focus_handle(cx);
        window.open_dialog(cx, move |dialog, _, _| dialog.title("添加应用").w(px(440.)).child(form.clone()));
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.new(|cx| Settings::new(self.models.clone(), window, cx));
        self.dialog = Some(cx.subscribe_in(&form, window, |_, _, _: &Done, window, cx| window.close_all_dialogs(cx)));
        self.settings = Some(form.downgrade());
        let focus = form.focus_handle(cx);
        window.open_dialog(cx, move |dialog, _, _| dialog.title("模型设置").w(px(460.)).child(form.clone()));
        window.defer(cx, move |window, cx| focus.focus(window, cx));
    }

    /// 正开着的设置，自动测试用
    pub fn settings(&self) -> Option<Entity<Settings>> {
        self.settings.as_ref()?.upgrade()
    }

    pub fn toggle_chat(&mut self, cx: &mut Context<Self>) {
        self.store.layout.chat_collapsed = !self.store.layout.chat_collapsed;
        self.save_layout();
        cx.notify();
    }

    fn save_layout(&self) {
        // 只影响下次打开时的样子，存不下也不打断用户
        if let Err(error) = self.store.save_layout() {
            tracing::warn!("没能保存布局：{error:#}");
        }
    }

    fn resize(&mut self, width: f32, cx: &mut Context<Self>) {
        self.store.layout.chat_width = Layout::clamp(width);
        cx.notify();
    }

    fn end_resize(&mut self, cx: &mut Context<Self>) {
        self.resizing = false;
        self.save_layout();
        cx.notify();
    }

    fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.web().cloned() {
            panel.update(cx, |panel, cx| panel.run(command, window, cx));
        }
    }

    fn dock(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let item = |id: ElementId, icon: Div, name: SharedString, selected: bool| {
            v_flex()
                .id(id)
                .relative()
                .w_full()
                .items_center()
                .gap_1()
                .py_1p5()
                .rounded(px(10.))
                .cursor_pointer()
                .when(selected, |this| {
                    this.bg(theme.accent).child(
                        div().absolute().left(px(-8.)).top(px(16.)).w(px(3.)).h(px(20.)).rounded_r(px(3.)).bg(theme.primary),
                    )
                })
                .hover(|this| this.bg(theme.accent))
                .child(icon)
                .child(div().max_w_full().px_1().text_center().line_clamp(2).text_size(px(11.)).line_height(px(14.)).child(name))
        };
        let add_icon = app_icon("", 40.)
            .bg(transparent_black())
            .border_1()
            .border_color(theme.border)
            .text_color(theme.muted_foreground)
            .child(Icon::default().path("icons/plus.svg"));
        v_flex()
            .w(px(DOCK_WIDTH))
            .h_full()
            .flex_shrink_0()
            .pb_3()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(drag_area("dock-top").h(px(44.)).flex_shrink_0())
            .child(
                v_flex()
                    .id("dock-apps")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .gap_1p5()
                    .children(self.store.apps().iter().map(|app| {
                        let id = app.id.clone();
                        let agent = self.agent(&id, cx);
                        let badge = match agent {
                            Some(agent) if agent.pending().is_some() => Some(("在等你回答", theme.warning)),
                            Some(agent) if agent.is_running() => Some(("正在工作", theme.primary)),
                            _ => None,
                        };
                        item(
                            ElementId::Name(app.id.clone().into()),
                            app_icon(&app.name, 40.).relative().when_some(badge, |this, (tip, color)| {
                                this.child(
                                    div()
                                        .id("badge")
                                        .absolute()
                                        .top(px(-3.))
                                        .right(px(-3.))
                                        .size(px(12.))
                                        .rounded_full()
                                        .border_2()
                                        .border_color(theme.sidebar)
                                        .bg(color)
                                        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx)),
                                )
                            }),
                            app.name.clone().into(),
                            self.selected.as_ref() == Some(&app.id),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| this.select(&id, window, cx)))
                    }))
                    .child(
                        item("add-app".into(), add_icon, "添加".into(), false)
                            .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx))),
                    ),
            )
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .when(self.selected.is_some() && self.store.layout.chat_collapsed, |this| {
                        this.child(
                            Button::new("open-chat")
                                .ghost()
                                .icon(Icon::default().path("icons/panel-left.svg"))
                                .tooltip("打开对话栏")
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_chat(cx))),
                        )
                    })
                    .child(
                        Button::new("settings")
                            .ghost()
                            .icon(Icon::default().path("icons/settings.svg"))
                            .tooltip("模型设置")
                            .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
                    ),
            )
    }

    fn welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .relative()
            .flex_1()
            .h_full()
            .bg(theme.background)
            .items_center()
            .justify_center()
            .gap_3()
            .child(drag_area("welcome-top").absolute().top_0().left_0().right_0().h(px(46.)))
            .child(img("logo.png").size(px(72.)))
            .child(div().pt_2().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).child("把你在用的应用放进来"))
            .child(
                div().text_color(theme.muted_foreground).child("网页或 Mac 软件都可以。每个应用都有一个 agent，会记住你的习惯，越用越熟。"),
            )
            .child(
                div().pt_3().child(
                    Button::new("welcome-add")
                        .primary()
                        .label("添加应用")
                        .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx))),
                ),
            )
    }

    /// 对话栏和应用之间的分界线
    fn divider(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .id("divider")
            .group("divider")
            .occlude()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(self.panel_left() - 4.))
            .w(px(8.))
            .cursor_col_resize()
            .child(
                div()
                    .absolute()
                    .left(px(3.))
                    .w(px(if self.resizing { 2. } else { 1. }))
                    .h_full()
                    .bg(if self.resizing { theme.primary } else { theme.border })
                    .group_hover("divider", |this| this.bg(theme.primary)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    if event.click_count == 2 {
                        this.resize(Layout::DEFAULT_WIDTH, cx);
                        this.end_resize(cx);
                    } else {
                        this.resizing = true;
                        cx.notify();
                    }
                }),
            )
    }

    /// 拖动时盖住整个窗口，光标移到网页上也不会断
    fn resize_cover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("resize-cover")
            .occlude()
            .absolute()
            .inset_0()
            .cursor_col_resize()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.resize(f32::from(event.position.x) - DOCK_WIDTH, cx);
                } else {
                    this.end_resize(cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_resize(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_resize(cx)))
    }
}

fn close(panel: &Panel, cx: &mut App) {
    // 桌面软件的画面随面板一起停
    if let Panel::Web(panel) = panel {
        panel.update(cx, |panel, cx| panel.close(cx));
    }
}

/// 没有标题栏，所以留几块空白处拖动窗口，双击按系统设置缩放。
/// 里面不要放按钮：开始拖动后，按钮收不到松开。
pub fn drag_area(id: &'static str) -> Stateful<Div> {
    div().id(id).on_mouse_down(MouseButton::Left, |event, window, _| {
        if event.click_count == 2 {
            window.titlebar_double_click();
        } else {
            window.start_window_move();
        }
    })
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let layout = self.store.layout;
        let command = |command: Command| move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| this.run(command, window, cx);
        macro_rules! on {
            ($action:ty, $run:expr) => {
                cx.listener(move |this, _: &$action, window, cx| $run(this, window, cx))
            };
        }
        div()
            .id("shell")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .text_color(theme.foreground)
            .text_size(px(14.))
            .on_action(on!(OpenAddress, |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                if let Some(panel) = this.web().cloned() {
                    panel.update(cx, |panel, cx| panel.open_address(window, cx));
                }
            }))
            .on_action(on!(Back, command(Command::Back)))
            .on_action(on!(Forward, command(Command::Forward)))
            .on_action(on!(Reload, command(Command::Reload)))
            .on_action(on!(Home, command(Command::Home)))
            .on_action(on!(ZoomIn, command(Command::ZoomIn)))
            .on_action(on!(ZoomOut, command(Command::ZoomOut)))
            .on_action(on!(ZoomAuto, command(Command::ZoomAuto)))
            .on_action(on!(AddNew, Self::open_add))
            .on_action(on!(OpenSettings, Self::open_settings))
            .on_action(on!(ToggleChat, |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| this.toggle_chat(cx)))
            .on_action(on!(Minimize, |_: &mut Self, window: &mut Window, _: &mut Context<Self>| window.minimize_window()))
            .on_action(on!(Zoom, |_: &mut Self, window: &mut Window, _: &mut Context<Self>| window.zoom_window()))
            .on_action(on!(ToggleFullscreen, |_: &mut Self, window: &mut Window, _: &mut Context<Self>| window
                .toggle_fullscreen()))
            // 窗口本身是透明的，网页在下面一层；这里铺底色，给网页留洞
            .child(HoleBackground::new(theme.background))
            .child(
                h_flex()
                    .size_full()
                    .items_start()
                    .child(self.dock(cx))
                    .when_some(self.chat().filter(|_| !layout.chat_collapsed).cloned(), |this, chat| {
                        this.child(div().w(px(layout.chat_width)).h_full().flex_shrink_0().child(chat))
                    })
                    .map(|this| match self.panel().cloned() {
                        Some(panel) => this.child(div().flex_1().min_w_0().h_full().map(|this| match panel {
                            Panel::Web(panel) => this.child(panel),
                            Panel::Desktop(panel) => this.child(panel),
                        })),
                        None => this.child(self.welcome(cx)),
                    }),
            )
            .when(self.selected.is_some() && !layout.chat_collapsed, |this| this.child(self.divider(cx)))
            .when(self.resizing, |this| this.child(self.resize_cover(cx)))
    }
}
