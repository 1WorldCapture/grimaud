//! 整个窗口：左边的应用栏，中间的对话，右边的应用。

mod dock;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _, dialog::Dialog, h_flex, notification::Notification,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_web::{HoleBackground, Profile};

use crate::agent::models::Models;
use crate::agent::{self, Agent, Item, Stage};
use crate::chat::{Chat, ChatEvent};
use crate::dashboard::Dashboard;
use crate::desktop::Desktop;
use crate::dock::Place;
use crate::desktop_panel::DesktopPanel;
use crate::guide::PermissionGuide;
use crate::page_fit::Fits;
use crate::settings::{Done, Settings};
use crate::store::{App as AppConfig, DesktopApp, Layout, Store, Surface};
use crate::web::{Command, IconFound, WebPanel};

use self::dock::DOCK_WIDTH;

actions!(
    grimaud,
    [
        OpenAddress, Back, Forward, Reload, Home, ZoomIn, ZoomOut, ZoomAuto, OpenHome, OpenSettings, ToggleChat, Minimize, Zoom, ToggleFullscreen
    ]
);

/// 主对话在应用栏里的 id。应用的 id 都是 UUID，不会重
const HOME: &str = "home";

/// 右侧的应用
#[derive(Clone)]
enum Panel {
    Web(Entity<WebPanel>),
    Desktop(Entity<DesktopPanel>),
}

struct SettingsPage {
    view: Entity<Settings>,
    previous_focus: FocusHandle,
    _done: Subscription,
}

pub struct Shell {
    store: Store,
    models: Rc<Models>,
    desktop: Desktop,
    profile: Profile,
    fits: Rc<RefCell<Fits>>,
    /// 主对话，用来添加应用
    home: Entity<Chat>,
    dashboard: Option<Entity<Dashboard>>,
    /// 没有选中应用时显示主对话
    selected: Option<String>,
    chats: HashMap<String, Entity<Chat>>,
    panels: HashMap<String, Panel>,
    /// 网站自己的图标
    icons: HashMap<String, Arc<Image>>,
    /// 给以前没取到图标的应用补上
    fetching: Option<Task<()>>,
    /// 正在拖的应用松手后会放到哪里
    drop: Option<Place>,
    /// 应用栏的右键菜单正开着
    menu: Option<Subscription>,
    resizing: bool,
    focus: FocusHandle,
    dialog: Option<Subscription>,
    settings: Option<SettingsPage>,
    subscriptions: HashMap<String, Vec<Subscription>>,
}

impl Shell {
    pub fn new(
        store: Store,
        models: Rc<Models>,
        desktop: Desktop,
        transcript: Vec<Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let agent = cx.new(|cx| Agent::home(store.home_dir(), models.clone(), this.clone(), transcript, cx));
        let on_agent = cx.observe(&agent, |_, _, cx| cx.notify());
        let home = cx.new(|cx| Chat::home(this, agent, window, cx));
        let fits = Rc::new(RefCell::new(Fits::open(store.root())));
        let dashboard = Dashboard::create(store.root(), window, cx);
        let mut shell = Self {
            store,
            models,
            desktop,
            profile: Profile::default_profile(),
            fits,
            home,
            dashboard,
            selected: None,
            chats: HashMap::new(),
            panels: HashMap::new(),
            icons: HashMap::new(),
            fetching: None,
            drop: None,
            menu: None,
            resizing: false,
            focus: cx.focus_handle(),
            dialog: None,
            settings: None,
            subscriptions: HashMap::from([(HOME.into(), vec![on_agent])]),
        };
        for id in shell.store.apps().iter().map(|app| app.id.clone()).collect::<Vec<_>>() {
            shell.load_icon(&id);
        }
        let recent = crate::web_session::recent(&shell.store);
        shell.fetch_missing_icons(&recent, cx);
        shell.preload(recent, window, cx);
        // 菜单的动作从焦点往上找，所以一开始就要有焦点
        shell.go_home(window, cx);
        shell
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn selected(&self) -> Option<&AppConfig> {
        self.store.get(self.selected.as_deref()?)
    }

    pub fn chat(&self) -> Option<&Entity<Chat>> {
        match &self.selected {
            Some(id) => self.chats.get(id),
            None => Some(&self.home),
        }
    }

    pub fn dashboard(&self) -> Option<&Entity<Dashboard>> {
        self.dashboard.as_ref().filter(|_| self.selected.is_none())
    }

    fn refresh_dashboard(&self, cx: &App) {
        if let Some(dashboard) = self.dashboard() {
            dashboard.read(cx).refresh(cx);
        }
    }

    pub fn driver(&self) -> &Desktop {
        &self.desktop
    }

    pub fn icon(&self, id: &str) -> Option<Arc<Image>> {
        self.icons.get(id).cloned()
    }

    fn agent<'a>(&self, id: &str, cx: &'a App) -> Option<&'a Agent> {
        let chat = if id == HOME { &self.home } else { self.chats.get(id)? };
        Some(chat.read(cx).agent().read(cx))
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

    fn preload(&self, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            for id in ids {
                // Give the window its first frame and stagger renderer startup.
                cx.background_executor().timer(Duration::from_millis(350)).await;
                let result = this.update_in(cx, |this, window, cx| {
                    let Some(app) = this.store.get(&id).cloned() else { return };
                    if matches!(app.surface, Surface::Web { .. }) {
                        this.ensure_panel(&app, true, window, cx);
                    }
                });
                if result.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn ensure_panel(&mut self, app: &AppConfig, preload: bool, window: &mut Window, cx: &mut Context<Self>) -> Panel {
        if let Some(panel) = self.panels.get(&app.id) {
            return panel.clone();
        }
        let name = app.name.clone();
        let panel = match app.surface.clone() {
            Surface::Web { url, allowed_hosts } => {
                let session = crate::web_session::WebSession::open(self.store.app_dir(&app.id), &url);
                let layout = self.store.layout;
                let width = f32::from(window.viewport_size().width);
                let chat = if layout.chat_collapsed { 0. } else { layout.chat_width(width) };
                let preload_width = preload.then_some(width - DOCK_WIDTH - chat);
                let panel = cx.new(|cx| {
                    WebPanel::new(name, url, allowed_hosts, &self.profile, self.fits.clone(), session, preload_width, window, cx)
                });
                let id = app.id.clone();
                let icon = cx.subscribe(&panel, move |this, _, IconFound(png), cx| this.set_icon(&id, png, cx));
                self.subscriptions.insert(app.id.clone(), vec![icon]);
                Panel::Web(panel)
            }
            Surface::Desktop(target) => {
                let desktop = self.desktop.clone();
                Panel::Desktop(cx.new(|cx| DesktopPanel::new(&app.id, name, target, desktop, window, cx)))
            }
        };
        self.panels.insert(app.id.clone(), panel.clone());
        panel
    }

    /// 应用面板的左边缘
    pub fn panel_left(&self, window: &Window) -> f32 {
        let layout = self.store.layout;
        DOCK_WIDTH + if self.selected.is_some() && layout.chat_collapsed { 0. } else { layout.chat_width(window.viewport_size().width.into()) }
    }

    /// 切走之前收好现在的面板
    fn leave(&mut self, next: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        match self.panel().cloned() {
            Some(Panel::Web(panel)) => panel.update(cx, |panel, cx| {
                panel.hide_bar(window, cx);
                if self.selected.as_deref() != next {
                    panel.capture_preview(cx).detach();
                }
            }),
            Some(Panel::Desktop(panel)) if self.selected.as_deref() != next => panel.update(cx, |panel, _| panel.hide()),
            _ => {}
        }
    }

    /// 回到主对话，直接就能打字
    pub fn go_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(None, window, cx);
        if self.selected.take().is_some() {
            self.refresh_dashboard(cx);
        }
        let composer = self.home.read(cx).view().focus_handle(cx);
        composer.focus(window, cx);
        cx.notify();
    }

    pub fn select(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.store.get(id).cloned() else { return };
        self.leave(Some(id), window, cx);
        if !self.chats.contains_key(id) {
            let panel = self.ensure_panel(&app, false, window, cx);
            let stage = match &panel {
                Panel::Web(panel) => Stage::Web { view: panel.read(cx).view().clone(), rules: panel.read(cx).rules().clone() },
                Panel::Desktop(panel) => Stage::Desktop(panel.read(cx).session().clone()),
            };
            let agent = match Agent::open(app.clone(), self.store.app_dir(id), self.models.clone(), stage, cx) {
                Ok(agent) => cx.new(|_| agent),
                Err(error) => {
                    self.panels.remove(id);
                    self.subscriptions.remove(id);
                    close(&panel, cx);
                    return self.report("没能打开这个应用", error, window, cx);
                }
            };
            let icon = self.icons.get(id).cloned();
            let chat = cx.new(|cx| Chat::new(app.name.clone(), icon, agent.clone(), window, cx));
            let on_chat = cx.subscribe_in(&chat, window, |this, _, event, window, cx| match event {
                ChatEvent::Remove => {
                    if let Some(id) = this.selected.clone() {
                        this.confirm_remove(&id, window, cx);
                    }
                }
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
            self.subscriptions.entry(id.into()).or_default().extend([on_chat, on_agent, on_change]);
            self.chats.insert(id.into(), chat);
        }
        self.selected = Some(id.into());
        if let Some(panel) = self.web().cloned() {
            panel.update(cx, |panel, cx| panel.selected(cx));
        }
        if let Some(panel) = self.desktop().cloned() {
            panel.update(cx, |panel, cx| panel.show(window, cx));
        }
        if self.agent(id, cx).is_some_and(|agent| agent.pending().is_some()) && self.store.layout.chat_collapsed {
            self.toggle_chat(cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// 添加网页之前先取图标，这样一放进应用栏就是完整的。网址不能添加时不用取
    pub fn icon_for(&self, url: &str, cx: &mut Context<Self>) -> anyhow::Result<Task<Option<Vec<u8>>>> {
        let url = self.store.check_web(url)?;
        Ok(self.fetch_icon(url.into(), cx))
    }

    /// 只放进应用栏，不切过去：用户还在主对话里，可能要接着加别的
    pub fn add_web(&mut self, url: &str, name: &str, icon: Option<Vec<u8>>, cx: &mut Context<Self>) -> anyhow::Result<AppConfig> {
        cx.notify();
        let app = self.store.add_web(url, name)?;
        if let Some(png) = icon {
            self.set_icon(&app.id, &png, cx);
        } else {
            self.refresh_dashboard(cx);
        }
        Ok(app)
    }

    pub fn add_desktop(&mut self, name: &str, target: DesktopApp, cx: &mut Context<Self>) -> anyhow::Result<AppConfig> {
        cx.notify();
        let app = self.store.add_desktop(name, target)?;
        self.refresh_dashboard(cx);
        Ok(app)
    }

    /// 从主对话的卡片打开刚添加的应用
    pub fn open_added(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.select(id, window, cx);
        // 缺授权就直接弹出授权悬浮窗，不用再去找按钮；授权齐了什么也不做
        if self.desktop().is_some() {
            PermissionGuide::start(self.desktop.clone(), cx);
        }
    }

    fn confirm_remove(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.store.get(id).cloned() else { return };
        if self.agent(id, cx).is_some_and(Agent::is_running) {
            return self.report("没能删除", anyhow::anyhow!("请先停止当前任务"), window, cx);
        }
        let detail = match &app.surface {
            Surface::Web { .. } => "它的对话、记忆和技能会一起删除，登录状态会保留。",
            Surface::Desktop(_) => "它的对话、记忆和技能会一起删除。Mac 上的软件还在，不会卸载。",
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("从 Grimaud 删除「{}」？", app.name),
            Some(detail),
            &["删除", "取消"],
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
            return self.report("没能删除", anyhow::anyhow!("请先停止当前任务"), window, cx);
        }
        if let Err(error) = self.store.remove(id) {
            return self.report("没能删除", error, window, cx);
        }
        if self.models.snapshot().routes.contains_key(id)
            && let Err(error) = self.models.route(id, None)
        {
            self.report("没能清理对话模型设置", error, window, cx);
        }
        if let Some(panel) = self.panels.remove(id) {
            close(&panel, cx);
        }
        self.chats.remove(id);
        self.icons.remove(id);
        self.subscriptions.remove(id);
        self.refresh_dashboard(cx);
        if self.selected.as_deref() == Some(id) {
            match self.store.dock().first_app().map(str::to_string) {
                Some(next) => {
                    self.selected = None;
                    self.select(&next, window, cx);
                }
                None => self.go_home(window, cx),
            }
        }
        cx.notify();
    }

    fn report(&self, title: &'static str, error: anyhow::Error, window: &mut Window, cx: &mut Context<Self>) {
        window.push_notification(Notification::error(format!("{error:#}")).title(title), cx);
    }

    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() || window.has_active_dialog(cx) {
            return;
        }
        self.leave(None, window, cx);
        let previous_focus = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let apps = self.store.apps().iter().map(|app| (app.id.clone(), app.name.clone())).collect();
        let view = cx.new(|cx| Settings::new(self.models.clone(), self.desktop.clone(), apps, window, cx));
        let done = cx.subscribe_in(&view, window, |this, _, _: &Done, window, cx| {
            let Some(page) = this.settings.take() else { return };
            if let Some(panel) = this.desktop().cloned() {
                panel.update(cx, |panel, cx| panel.show(window, cx));
            }
            page.previous_focus.focus(window, cx);
            cx.notify();
        });
        view.focus_handle(cx).focus(window, cx);
        self.settings = Some(SettingsPage { view, previous_focus, _done: done });
        cx.notify();
    }

    pub fn settings(&self) -> Option<&Entity<Settings>> {
        Some(&self.settings.as_ref()?.view)
    }

    pub fn toggle_chat(&mut self, cx: &mut Context<Self>) {
        // Keep the home composer accessible even when the app chat is collapsed.
        if self.selected.is_none() {
            return;
        }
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
        self.store.layout.chat_width = Some(Layout::clamp(width));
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

    /// 对话栏和应用之间的分界线
    fn divider(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .id("divider")
            .group("divider")
            .occlude()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(self.panel_left(window) - 4.))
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
                        this.store.layout.chat_width = None;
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

/// 对话框自己也响应回车，默认是直接关掉，填的内容就丢了。回车交给表单处理，提交成功后再关。
fn form_dialog(dialog: Dialog, title: &'static str) -> Dialog {
    dialog.title(title).on_ok(|_, _, _| false)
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let chat_width = self.store.layout.chat_width(window.viewport_size().width.into());
        let layout = self.store.layout;
        let split = self.dashboard().is_some() || (self.selected.is_some() && !layout.chat_collapsed);
        let command = |command: Command| move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| this.run(command, window, cx);
        macro_rules! on {
            ($action:ty, $run:expr) => {
                cx.listener(move |this, _: &$action, window, cx| $run(this, window, cx))
            };
        }
        let root = div()
            .id("shell")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .text_color(theme.foreground)
            .text_size(px(14.))
            .on_action(on!(Minimize, |_: &mut Self, window: &mut Window, _: &mut Context<Self>| window.minimize_window()))
            .on_action(on!(Zoom, |_: &mut Self, window: &mut Window, _: &mut Context<Self>| window.zoom_window()))
            .on_action(on!(ToggleFullscreen, |_: &mut Self, window: &mut Window, _: &mut Context<Self>| window
                .toggle_fullscreen()))
            // 窗口本身是透明的，网页在下面一层；这里铺底色，给网页留洞
            .child(HoleBackground::new(theme.background));
        if let Some(page) = self.settings() {
            return root.child(page.clone());
        }
        root.on_action(on!(OpenAddress, |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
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
            .on_action(on!(OpenHome, Self::go_home))
            .on_action(on!(OpenSettings, Self::open_settings))
            .on_action(on!(ToggleChat, |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| this.toggle_chat(cx)))
            .child(
                h_flex()
                    .size_full()
                    .items_start()
                    .child(self.dock(cx))
                    .when_some(self.chat().filter(|_| split).cloned(), |this, chat| {
                        this.child(div().w(px(chat_width)).h_full().flex_shrink_0().child(chat))
                    })
                    .map(|this| match self.panel().cloned() {
                        Some(panel) => this.child(div().flex_1().min_w_0().h_full().map(|this| match panel {
                            Panel::Web(panel) => this.child(panel),
                            Panel::Desktop(panel) => this.child(panel),
                        })),
                        None => this.child(div().flex_1().min_w_0().h_full().map(|area| match self.dashboard() {
                            Some(dashboard) => area.child(dashboard.clone()),
                            None => area.child(self.home.clone()),
                        })),
                    }),
            )
            .when(split, |this| this.child(self.divider(window, cx)))
            .when(self.resizing, |this| this.child(self.resize_cover(cx)))
    }
}
