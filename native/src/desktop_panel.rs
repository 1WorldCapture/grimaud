//! 右侧的桌面软件：窗口的实时画面，加上选窗口、重新连接这几个按钮。

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::agent::window::{Pointer, View, WindowSession};
use crate::capture::{Capture, Frame, Update, fit};
use crate::desktop::{Desktop, DesktopWindow, Permissions};
use crate::guide::PermissionGuide;
use crate::shell::drag_area;
use crate::store::DesktopApp;

/// 标题会变，窗口也会开开关关，隔一会儿看一次
const REFRESH: Duration = Duration::from_millis(1500);
const POINTER_SECONDS: f32 = 0.9;

struct Live {
    window: DesktopWindow,
    /// 换大小时先留着上一张，免得闪一下
    frame: Option<Rc<Frame>>,
    _capture: Capture,
    _task: Task<()>,
}

pub struct DesktopPanel {
    name: String,
    app: DesktopApp,
    desktop: Desktop,
    session: Rc<WindowSession>,
    permissions: Permissions,
    view: View,
    problem: Option<SharedString>,
    opening: bool,
    live: Option<Live>,
    /// 收到过多少张画面，自动测试用
    frames: usize,
    /// 显示在屏幕上时才更新和取画面
    watching: Option<Task<()>>,
    _changes: Task<()>,
}

impl DesktopPanel {
    pub fn new(id: &str, name: String, app: DesktopApp, desktop: Desktop, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (session, changes) = WindowSession::new(desktop.clone(), id, &name, app.clone());
        let task = cx.spawn_in(window, async move |this, cx| {
            while changes.recv().await.is_ok() {
                let shown = this.update_in(cx, |this, window, cx| this.sync(window, cx));
                if shown.is_err() {
                    break;
                }
            }
        });
        Self {
            name,
            app,
            desktop,
            session: Rc::new(session),
            permissions: Permissions::current(),
            view: View::default(),
            problem: None,
            opening: false,
            live: None,
            frames: 0,
            watching: None,
            _changes: task,
        }
    }

    pub fn session(&self) -> &Rc<WindowSession> {
        &self.session
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn permissions(&self) -> Permissions {
        self.permissions
    }

    /// 切到这个应用
    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.watching.is_some() {
            return;
        }
        self.permissions = Permissions::current();
        if self.permissions.ready() {
            self.open(window, cx);
        }
        self.watching = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                let Ok(session) = this.update_in(cx, |this, window, cx| this.check_permissions(window, cx)) else { break };
                if let Some(session) = session {
                    // 有变化时会通知 `sync`；偶尔读不到就等下一次
                    session.refresh(false).await.ok();
                }
            }
        }));
    }

    /// 切走了，不再取画面
    pub fn hide(&mut self) {
        self.watching = None;
        self.live = None;
    }

    /// 用户在系统设置里打开授权后，这里自动跟上。已经连着窗口时返回它
    fn check_permissions(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Rc<WindowSession>> {
        if self.permissions.ready() {
            return (!self.opening).then(|| self.session.clone());
        }
        let now = Permissions::current();
        if now != self.permissions {
            self.permissions = now;
            cx.notify();
            if now.ready() {
                self.open(window, cx);
            }
        }
        None
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opening = true;
        self.problem = None;
        self.live = None;
        cx.notify();
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = session.refresh(true).await;
            this.update_in(cx, |this, window, cx| {
                this.opening = false;
                this.problem = match result {
                    Ok(View { current: Some(_), .. }) => None,
                    Ok(_) => Some(format!("{} 没有打开的窗口", this.name).into()),
                    Err(error) => Some(error.into()),
                };
                this.sync(window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn choose(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = session.choose(id).await;
            this.update_in(cx, |this, window, cx| {
                this.problem = result.err().map(Into::into);
                this.sync(window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn focus_original(&mut self, cx: &mut Context<Self>) {
        let (desktop, app, target) = (self.desktop.clone(), self.app.clone(), self.view.current.clone());
        cx.spawn(async move |this, cx| {
            if let Err(error) = desktop.focus(&app, target.as_ref()).await {
                this.update(cx, |this, cx| {
                    this.problem = Some(error.into());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// 跟上会话里的当前窗口。换了窗口或大小就重新取画面
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let view = self.session.view();
        let switched = view.current.as_ref().map(|window| window.id) != self.view.current.as_ref().map(|window| window.id);
        self.view = view;
        if switched && self.view.current.is_some() {
            self.problem = None;
        }
        if self.watching.is_none() || !self.permissions.ready() || self.problem.is_some() {
            return;
        }
        let Some(target) = self.view.current.clone() else {
            self.live = None;
            self.problem = (!self.opening).then(|| "窗口关掉了，点“重新连接”再打开".into());
            return;
        };
        let same = |live: &Live| (live.window.id, live.window.width, live.window.height) == (target.id, target.width, target.height);
        if self.live.as_ref().is_some_and(same) {
            return;
        }
        let old = self.live.take().filter(|live| live.window.id == target.id).and_then(|live| live.frame);
        let scale = f64::from(window.scale_factor());
        let pixels = |side: f64| ((side * scale / 2.).round() as usize * 2).max(2);
        let (capture, updates) = Capture::start(target.id, (pixels(target.width), pixels(target.height)));
        let task = cx.spawn(async move |this, cx| {
            while let Ok(update) = updates.recv().await {
                let shown = this.update(cx, |this, cx| {
                    match update {
                        Update::Frame(frame) => {
                            this.frames += 1;
                            if let Some(live) = &mut this.live {
                                live.frame = Some(Rc::new(frame));
                            }
                        }
                        Update::Stopped(reason) => this.problem = Some(reason.into()),
                    }
                    cx.notify();
                });
                if shown.is_err() {
                    break;
                }
            }
        });
        self.live = Some(Live { window: target, frame: old, _capture: capture, _task: task });
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let current = self.view.current.as_ref();
        let title = current.map(|window| window.title.clone()).filter(|title| !title.is_empty()).unwrap_or_else(|| self.name.clone());
        let panel = cx.weak_entity();
        let (windows, selected) = (self.view.windows.clone(), current.map(|window| window.id));
        h_flex()
            .h(px(46.))
            .flex_shrink_0()
            .gap_1p5()
            .pr_3()
            .border_b_1()
            .border_color(theme.border)
            .child(
                drag_area("window-title")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl_4()
                    .flex()
                    .items_center()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(title)),
            )
            .when(windows.len() > 1, |this| {
                this.child(
                    Button::new("pick-window")
                        .ghost()
                        .icon(Icon::default().path("icons/chevron-down.svg"))
                        .label(format!("{} 个窗口", windows.len()))
                        .dropdown_menu(move |menu, _, _| {
                            windows.iter().enumerate().fold(menu, |menu, (index, item)| {
                                let (panel, id) = (panel.clone(), item.id);
                                menu.item(
                                    PopupMenuItem::new(format!("{}. {}", index + 1, item.label()))
                                        .checked(Some(id) == selected)
                                        .on_click(move |_, window, cx| {
                                            panel.update(cx, |panel, cx| panel.choose(id, window, cx)).ok();
                                        }),
                                )
                            })
                        }),
                )
            })
            .child(
                Button::new("reconnect")
                    .ghost()
                    .label("重新连接")
                    .disabled(!self.permissions.ready() || self.opening)
                    .on_click(cx.listener(|this, _, window, cx| this.open(window, cx))),
            )
            .child(
                Button::new("focus-original")
                    .ghost()
                    .label("切到原窗口")
                    .disabled(current.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.focus_original(cx))),
            )
    }

    fn permission_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let item = |granted: bool, name: &'static str, purpose: &'static str| {
            h_flex()
                .gap_3()
                .child(
                    div()
                        .w(px(52.))
                        .text_size(px(12.))
                        .text_color(if granted { theme.success } else { theme.warning })
                        .child(if granted { "已授权" } else { "未授权" }),
                )
                .child(div().w(px(64.)).font_weight(FontWeight::MEDIUM).child(name))
                .child(div().text_color(theme.muted_foreground).child(purpose))
        };
        v_flex()
            .max_w(px(420.))
            .gap_3()
            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child("需要两项系统授权"))
            .child(item(self.permissions.accessibility, "辅助功能", "用来点击和输入"))
            .child(item(self.permissions.screen_recording, "屏幕录制", "用来显示窗口画面"))
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child("会打开系统设置，旁边有个悬浮窗，把里面的 Grimaud 图标拖进列表就行。"),
            )
            .child(
                h_flex().pt_2().child(Button::new("grant").primary().label("去授权").on_click(cx.listener(|this, _, _, cx| {
                    PermissionGuide::start(this.desktop.clone(), cx);
                }))),
            )
    }
}

impl Render for DesktopPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let notice = |text: SharedString| div().text_color(theme.muted_foreground).child(text).into_any_element();
        let live = self.live.as_ref().and_then(|live| Some((live.frame.clone()?, live.window.width, live.window.height)));
        let content = if !self.permissions.ready() {
            self.permission_page(cx).into_any_element()
        } else if let Some(problem) = self.problem.clone() {
            notice(problem)
        } else if let Some((frame, width, height)) = live {
            picture(frame, size(px(width as f32), px(height as f32)), self.session.pointer(), theme.primary).into_any_element()
        } else {
            notice(format!("正在打开 {}", self.name).into())
        };
        v_flex().size_full().bg(theme.background).child(self.toolbar(cx)).child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .p_4()
                .bg(theme.muted)
                .flex()
                .items_center()
                .justify_center()
                .child(content),
        )
    }
}

/// 窗口画面，加上 agent 刚点过的位置
fn picture(frame: Rc<Frame>, original: Size<Pixels>, pointer: Option<Pointer>, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |area, _, window, _| {
            let bounds = fit(area, original);
            frame.paint(bounds, window);
            let Some(pointer) = pointer else { return };
            let age = pointer.at.elapsed().as_secs_f32() / POINTER_SECONDS;
            if age >= 1. {
                return;
            }
            let center = bounds.origin + point(bounds.size.width * pointer.x, bounds.size.height * pointer.y);
            let radius = px(8. + 10. * age);
            let dot = Bounds::new(center - point(radius, radius), size(radius * 2., radius * 2.));
            window.paint_quad(fill(dot, color.opacity(0.7 * (1. - age))).corner_radii(radius));
            window.request_animation_frame();
        },
    )
    .size_full()
}
