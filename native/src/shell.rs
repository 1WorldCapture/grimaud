//! 整个窗口：左边的应用栏，中间的对话，右边的应用。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Icon, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    notification::Notification,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_web::{HoleBackground, Profile};

use crate::add_app::{AddApp, Submit};
use crate::chat::{Chat, ChatEvent};
use crate::page_fit::Fits;
use crate::store::{App as AppConfig, Layout, Store};
use crate::theme::app_icon;
use crate::web::{Command, WebPanel};

pub const DOCK_WIDTH: f32 = 84.;

actions!(
    grimaud,
    [
        OpenAddress, Back, Forward, Reload, Home, ZoomIn, ZoomOut, ZoomAuto, AddNew, ToggleChat, Minimize, Zoom, ToggleFullscreen
    ]
);

pub struct Shell {
    store: Store,
    profile: Profile,
    fits: Rc<RefCell<Fits>>,
    selected: Option<String>,
    chats: HashMap<String, Entity<Chat>>,
    panels: HashMap<String, Entity<WebPanel>>,
    resizing: bool,
    focus: FocusHandle,
    adding: Option<Subscription>,
    subscriptions: HashMap<String, Subscription>,
}

impl Shell {
    pub fn new(store: Store, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut shell = Self {
            store,
            profile: Profile::default_profile(),
            fits: Rc::default(),
            selected: None,
            chats: HashMap::new(),
            panels: HashMap::new(),
            resizing: false,
            focus: cx.focus_handle(),
            adding: None,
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

    pub fn panel(&self) -> Option<&Entity<WebPanel>> {
        self.panels.get(self.selected.as_deref()?)
    }

    /// 应用面板的左边缘
    pub fn panel_left(&self) -> f32 {
        let layout = self.store.layout;
        DOCK_WIDTH + if layout.chat_collapsed { 0. } else { layout.chat_width }
    }

    pub fn select(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.store.get(id).cloned() else { return };
        if let Some(panel) = self.panel().cloned() {
            panel.update(cx, |panel, cx| panel.hide_bar(window, cx));
        }
        if !self.panels.contains_key(id) {
            let (profile, fits) = (self.profile.clone(), self.fits.clone());
            let panel = cx.new(|cx| WebPanel::new(app.clone(), &profile, fits, window, cx));
            self.panels.insert(id.into(), panel);
            let chat = cx.new(|cx| Chat::new(app.name.clone(), window, cx));
            let subscription = cx.subscribe_in(&chat, window, |this, _, event, window, cx| match event {
                ChatEvent::Remove => this.confirm_remove(window, cx),
                ChatEvent::Collapse => this.toggle_chat(cx),
            });
            self.chats.insert(id.into(), chat);
            self.subscriptions.insert(id.into(), subscription);
        }
        self.selected = Some(id.into());
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn add_web(&mut self, url: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let app = self.store.add_web(url, name)?;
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
        if let Err(error) = self.store.remove(id) {
            return self.report("没能移除", error, window, cx);
        }
        if let Some(panel) = self.panels.remove(id) {
            panel.update(cx, |panel, cx| panel.close(cx));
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
        let form = cx.new(|cx| AddApp::new(window, cx));
        self.adding = Some(cx.subscribe_in(&form, window, |this, form, submit: &Submit, window, cx| {
            match this.add_web(&submit.url, &submit.name, window, cx) {
                Ok(()) => window.close_all_dialogs(cx),
                Err(error) => form.update(cx, |form, cx| form.fail(format!("{error:#}"), cx)),
            }
        }));
        let focus = form.focus_handle(cx);
        window.open_dialog(cx, move |dialog, _, _| dialog.title("添加应用").w(px(440.)).child(form.clone()));
        window.defer(cx, move |window, cx| focus.focus(window, cx));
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
        if let Some(panel) = self.panel().cloned() {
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
                        item(
                            ElementId::Name(app.id.clone().into()),
                            app_icon(&app.name, 40.),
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
            .when(self.selected.is_some() && self.store.layout.chat_collapsed, |this| {
                this.child(
                    h_flex().justify_center().child(
                        Button::new("open-chat")
                            .ghost()
                            .icon(Icon::default().path("icons/panel-left.svg"))
                            .tooltip("打开对话栏")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_chat(cx))),
                    ),
                )
            })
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
                div().text_color(theme.muted_foreground).child("每个应用都有一个 agent，会记住你的习惯，越用越熟。"),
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
                if let Some(panel) = this.panel().cloned() {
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
                        Some(panel) => this.child(div().flex_1().min_w_0().h_full().child(panel)),
                        None => this.child(self.welcome(cx)),
                    }),
            )
            .when(self.selected.is_some() && !layout.chat_collapsed, |this| this.child(self.divider(cx)))
            .when(self.resizing, |this| this.child(self.resize_cover(cx)))
    }
}
