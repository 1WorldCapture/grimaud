//! 右侧的网页：页面本身、浮在上面的地址栏、域名提示、登录弹窗、打不开时的说明。

mod preview;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{self, InputEvent, InputState},
    notification::Notification,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_web::{DialogKind, Disposition, FileChooser, JsDialog, Profile, WebView, WebViewEvent};

use crate::agent::Rules;
use crate::field;
use crate::web_session::WebSession;
use crate::icon;
use crate::page_fit::{Fits, MEASURE, Measured};
use crate::policy::{host_of, is_host_allowed, parse_web_url};
use crate::reveal::{BAR_HEIGHT, Reveal};

pub const PAGE_CONTEXT: &str = "WebPage";
const NOTICE_TIME: Duration = Duration::from_secs(5);
/// 页面大小、内容会陆续变化，载入后多量几次
const FIT_AFTER_LOAD: &[u64] = &[100, 1500, 4000];
const FIT_AFTER_MOVE: &[u64] = &[500, 2000];
const FIT_AFTER_RESIZE: &[u64] = &[200];
/// 第一次来的网站还不知道要多宽，量得勤一点，一溢出就缩好
const FIT_NEW_SITE: &[u64] = &[50, 250, 450, 700, 1000, 1400, 1900, 2500, 3200, 4000, 6000];
/// 图标定下来再取，有的网站载入时会换几次
const ICON_AFTER: Duration = Duration::from_millis(1000);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Back,
    Forward,
    Reload,
    Home,
    ZoomIn,
    ZoomOut,
    ZoomAuto,
}

/// 拿到了网站的图标（PNG）
pub struct IconFound(pub Vec<u8>);

impl EventEmitter<IconFound> for WebPanel {}

pub struct WebPanel {
    name: String,
    home: String,
    session: WebSession,
    preloading: bool,
    loaded: bool,
    preview: preview::Preview,
    capture: Option<Task<()>>,
    view: Entity<WebView>,
    rules: Rc<Rules>,
    /// 网页打开的登录弹窗，保留着才能把结果传回原来的页面
    popup: Option<Entity<WebView>>,
    address: Entity<InputState>,
    reveal: Reveal,
    reveal_timer: Option<Task<()>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    pointer_left_window: bool,
    /// 网页到了别的网站时，亮一下域名
    notice: Option<Task<()>>,
    last_host: String,
    fits: Rc<RefCell<Fits>>,
    fit: Option<Task<()>>,
    icon: Option<Task<()>>,
    crashes: Vec<Instant>,
    gave_up: bool,
    _subscriptions: Vec<Subscription>,
}

impl WebPanel {
    pub fn new(
        name: String,
        home: String,
        allowed_hosts: Vec<String>,
        profile: &Profile,
        fits: Rc<RefCell<Fits>>,
        session: WebSession,
        preload_width: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let start = session.start(&home);
        let view = cx.new(|cx| WebView::new(profile, start, cx));
        if let Some(width) = preload_width {
            let zoom = fits.borrow().zoom(&host_of(start).unwrap_or_default(), width);
            view.read(cx).preload(width, window.viewport_size().height.into(), window.scale_factor(), zoom);
        }
        // 只让主页面去普通网页，agent 工作时只能留在允许的网站。弹窗会沿用这条规则，它们常从 about:blank 开始
        let rules = Rules::new(&home, allowed_hosts);
        view.read(cx).set_navigation_guard({
            let rules = rules.clone();
            move |url| rules.may_go(url)
        });
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("网址"));
        let on_address = cx.subscribe_in(&address, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.go_to_address(window, cx);
            }
        });
        let on_activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() && !crate::testing::enabled() {
                this.hide_bar(window, cx);
            }
        });
        let mut panel = Self {
            last_host: host_of(&home).unwrap_or_default(),
            name,
            home,
            session,
            preloading: preload_width.is_some(),
            loaded: false,
            preview: Default::default(),
            capture: None,
            view: view.clone(),
            rules,
            popup: None,
            address,
            reveal: Reveal::default(),
            reveal_timer: None,
            bounds: Rc::default(),
            pointer_left_window: false,
            notice: None,
            fits,
            fit: None,
            icon: None,
            crashes: vec![],
            gave_up: false,
            _subscriptions: vec![on_address, on_activation],
        };
        panel.watch(&view, window, cx);
        panel
    }

    pub fn selected(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.preloading) {
            self.view.read(cx).finish_preload();
        }
        self.session.selected();
        self.restore_preview(cx);
        self.schedule_capture(cx);
    }

    fn schedule_capture(&mut self, cx: &mut Context<Self>) {
        if self.preloading || !self.session.preview_enabled() {
            return;
        }
        self.capture = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1000)).await;
            if let Ok(shot) = this.update(cx, |panel, cx| panel.capture_preview(cx)) {
                shot.await;
            }
        }));
    }

    /// 面板里正显示的网页：有弹窗时是弹窗
    pub fn page(&self) -> &Entity<WebView> {
        self.popup.as_ref().unwrap_or(&self.view)
    }

    /// agent 操作的总是应用自己的页面，不碰登录弹窗
    pub fn view(&self) -> &Entity<WebView> {
        &self.view
    }

    pub fn rules(&self) -> &Rc<Rules> {
        &self.rules
    }

    pub fn has_popup(&self) -> bool {
        self.popup.is_some()
    }

    pub fn bar_is_open(&self) -> bool {
        self.reveal.is_open()
    }

    pub fn has_notice(&self) -> bool {
        self.notice.is_some()
    }

    pub fn address(&self) -> &Entity<InputState> {
        &self.address
    }

    pub fn failure(&self, cx: &App) -> Option<(String, String)> {
        let view = self.view.read(cx);
        if self.gave_up {
            return Some((view.url(), "这个网页接连崩溃，先停下了。".into()));
        }
        view.failure().map(|failure| (failure.url, failure_reason(&failure.error)))
    }

    fn watch(&mut self, view: &Entity<WebView>, window: &mut Window, cx: &mut Context<Self>) {
        let subscription = cx.subscribe_in(view, window, |this, view, event: &WebViewEvent, window, cx| {
            this.on_event(view, event, window, cx);
            cx.notify();
        });
        self._subscriptions.push(subscription);
    }

    fn on_event(&mut self, view: &Entity<WebView>, event: &WebViewEvent, window: &mut Window, cx: &mut Context<Self>) {
        let main = *view == self.view;
        match event {
            WebViewEvent::UrlChanged => {
                self.show_address(window, cx);
                if main {
                    self.dismiss_preview();
                    self.session.remember(&self.home, view.read(cx));
                    self.schedule_capture(cx);
                    self.check_host(cx);
                    self.apply_known_fit(cx);
                    self.schedule_fit(FIT_AFTER_MOVE, cx);
                }
            }
            WebViewEvent::LoadingChanged if main && !view.read(cx).is_loading() => {
                self.loaded = true;
                self.reveal_if_ready(cx);
                self.session.remember(&self.home, view.read(cx));
                self.schedule_capture(cx);
                self.schedule_fit(FIT_AFTER_LOAD, cx);
                self.find_icon(cx);
            }
            WebViewEvent::LoadingChanged if main => self.loaded = false,
            WebViewEvent::LoadFailed | WebViewEvent::Closed if main => self.dismiss_preview(),
            WebViewEvent::FaviconChanged if main => self.find_icon(cx),
            WebViewEvent::NewWindow { popup, .. } if self.preloading => popup.read(cx).close(),
            WebViewEvent::FileChooser(_) if self.preloading => view.update(cx, |view, _| view.choose_files(None)),
            WebViewEvent::NewWindow { popup, url, disposition, .. } => match disposition {
                Disposition::Popup | Disposition::Window => {
                    self.dismiss_preview();
                    if let Some(old) = self.popup.replace(popup.clone()) {
                        old.read(cx).close();
                    }
                    self.watch(popup, window, cx);
                    self.show_address(window, cx);
                }
                // 每个应用只有一个页面，新标签页在原地打开
                _ => {
                    popup.read(cx).close();
                    if parse_web_url(url).is_some() {
                        view.update(cx, |view, _| view.load_url(url));
                    }
                }
            },
            WebViewEvent::Closed if self.popup.as_ref() == Some(view) => {
                self.popup = None;
                self.show_address(window, cx);
            }
            WebViewEvent::JsDialog(dialog) => self.ask(view, dialog, window, cx),
            WebViewEvent::FileChooser(chooser) => choose_files(view, chooser, cx),
            WebViewEvent::DownloadFinished { name, path, ok } => {
                let path = path.clone();
                let note = if *ok {
                    Notification::success(name.clone())
                        .title("已下载")
                        .on_click(move |_, _, cx| cx.reveal_path(&path))
                } else {
                    Notification::error(name.clone()).title("没能下载")
                };
                window.push_notification(note, cx);
            }
            WebViewEvent::Crashed if main => {
                self.dismiss_preview();
                let now = Instant::now();
                self.crashes.retain(|at| now - *at < Duration::from_secs(60));
                self.crashes.push(now);
                if self.crashes.len() > 3 {
                    self.gave_up = true;
                } else {
                    view.read(cx).reload();
                }
            }
            WebViewEvent::Crashed => view.read(cx).close(),
            _ => {}
        }
    }

    /// 页面的 alert 和 confirm。prompt 当作取消；agent 工作时全部取消并告诉它，不等用户
    fn ask(&mut self, view: &Entity<WebView>, dialog: &JsDialog, window: &mut Window, cx: &mut Context<Self>) {
        let working = self.rules.is_working();
        if working {
            let message: String = dialog.message.chars().take(500).collect();
            self.rules.note(format!("页面弹出对话框，已取消：{message}"));
        }
        let view = view.downgrade();
        if self.preloading || working || dialog.kind == DialogKind::Prompt {
            cx.defer(move |cx| {
                view.update(cx, |view, _| view.answer_dialog(false, None)).ok();
            });
            return;
        }
        let buttons: &[&str] = if dialog.kind == DialogKind::Alert { &["好"] } else { &["好", "取消"] };
        let answer = window.prompt(PromptLevel::Info, &format!("{}的网页说", self.name), Some(&dialog.message), buttons, cx);
        cx.spawn(async move |_, cx| {
            let accept = answer.await == Ok(0);
            view.update(cx, |view, _| view.answer_dialog(accept, None)).ok();
        })
        .detach();
    }

    pub fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(command, Command::Home | Command::Reload | Command::Back | Command::Forward) {
            self.dismiss_preview();
        }
        let page = self.page().clone();
        match command {
            Command::Back => page.read(cx).go_back(),
            Command::Forward => page.read(cx).go_forward(),
            Command::Reload => self.reload(cx),
            Command::Home => {
                self.gave_up = false;
                self.close_popup(window, cx);
                let home = self.home.clone();
                self.view.update(cx, |view, _| view.load_url(&home));
            }
            Command::ZoomIn => self.zoom_by(1.1, cx),
            Command::ZoomOut => self.zoom_by(1. / 1.1, cx),
            Command::ZoomAuto => {
                let host = host_of(&page.read(cx).url()).unwrap_or_default();
                self.fits.borrow_mut().forget(&host);
                page.read(cx).set_zoom(1.);
                self.schedule_fit(FIT_AFTER_RESIZE, cx);
            }
        }
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.gave_up = false;
        self.page().update(cx, |page, _| match page.failure() {
            // 没打开的页面不在历史里，刷新会回到上一页，所以重新打开那个网址
            Some(failure) => page.load_url(&failure.url),
            None => page.reload(),
        });
    }

    fn zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let page = self.page().read(cx);
        let Some(host) = host_of(&page.url()) else { return };
        let zoom = (page.zoom() * factor).clamp(0.3, 3.);
        page.set_zoom(zoom);
        self.fits.borrow_mut().set_manual(&host, zoom);
    }

    fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(popup) = self.popup.take() {
            popup.read(cx).close();
            self.show_address(window, cx);
        }
        cx.notify();
    }

    /// 应用被移除时，把页面也关掉
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.dismiss_preview();
        self._subscriptions.clear();
        self.capture = None;
        for page in self.popup.iter().chain([&self.view]) {
            page.read(cx).close();
        }
    }

    // ---- 图标 ----

    /// 只在应用自己的网站上取，登录页的图标不算
    fn find_icon(&mut self, cx: &mut Context<Self>) {
        self.icon = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ICON_AFTER).await;
            let Ok(Some(view)) = this.read_with(cx, |this, cx| {
                let view = this.view.read(cx);
                let home = host_of(&view.url()).is_some_and(|host| is_host_allowed(&host, &this.home, &[]));
                (home && view.failure().is_none()).then(|| this.view.downgrade())
            }) else {
                return;
            };
            if let Some(tile) = icon::find(&view, cx).await {
                this.update(cx, |_, cx| cx.emit(IconFound(tile))).ok();
            }
        }));
    }

    // ---- 宽度适配 ----

    /// 知道这个网站要多宽时，不等量就直接用对的大小
    fn apply_known_fit(&self, cx: &App) {
        let view = self.view.read(cx);
        let (width, host) = (f32::from(self.bounds.get().size.width), host_of(&view.url()).unwrap_or_default());
        let zoom = self.fits.borrow().zoom(&host, width);
        if width > 1. && (zoom - view.zoom()).abs() > 0.005 {
            view.set_zoom(zoom);
        }
    }

    fn schedule_fit(&mut self, delays: &'static [u64], cx: &mut Context<Self>) {
        let host = host_of(&self.view.read(cx).url()).unwrap_or_default();
        let delays = if self.fits.borrow().knows(&host) { delays } else { FIT_NEW_SITE };
        self.fit = Some(cx.spawn(async move |this, cx| {
            let mut waited = 0;
            let mut last = None;
            for delay in delays {
                cx.background_executor().timer(Duration::from_millis(delay - waited)).await;
                waited = *delay;
                // 换了大小后排版会变，再量一次才准
                for _ in 0..3 {
                    if !Self::fit_once(&this, &mut last, cx).await {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(300)).await;
                }
            }
            this.update(cx, |this, _| this.fits.borrow_mut().checked(&host)).ok();
        }));
    }

    /// 返回大小有没有变
    async fn fit_once(this: &WeakEntity<Self>, last: &mut Option<f32>, cx: &mut AsyncApp) -> bool {
        let Ok(Some((url, measured))) = this.read_with(cx, |this, cx| {
            let view = this.view.read(cx);
            (view.failure().is_none() && view.size().0 > 1.).then(|| (view.url(), view.evaluate(MEASURE, cx)))
        }) else {
            return false;
        };
        let Some(measured) = measured.await.ok().and_then(|value| serde_json::from_value::<Measured>(value).ok()) else {
            return false;
        };
        this.update(cx, |this, cx| {
            let view = this.view.read(cx);
            let host = host_of(&url).unwrap_or_default();
            if host_of(&view.url()).unwrap_or_default() != host {
                return false;
            }
            // 还在载入时排版没定，连着两次量到一样宽才算
            if last.replace(measured.need) != Some(measured.need) && view.is_loading() {
                return false;
            }
            let Some(zoom) = this.fits.borrow_mut().update(&host, view.size().0, &measured) else { return false };
            let changed = (zoom - view.zoom()).abs() > 0.005;
            if changed {
                view.set_zoom(zoom);
            }
            changed
        })
        .unwrap_or(false)
    }

    // ---- 地址栏和域名提示 ----

    fn show_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 正在输入时不要盖掉
        if self.typing(window, cx) {
            return;
        }
        let url = self.page().read(cx).url();
        self.address.update(cx, |address, cx| address.set_value(url, window, cx));
    }

    /// 离开应用自己的网站时亮一下域名，例如跳到登录页，让用户能看出是不是假网站
    fn check_host(&mut self, cx: &mut Context<Self>) {
        let host = host_of(&self.view.read(cx).url()).unwrap_or_default();
        if host == self.last_host {
            return;
        }
        self.last_host = host;
        if self.last_host.is_empty() || is_host_allowed(&self.last_host, &self.home, &[]) {
            self.notice = None;
            return;
        }
        self.notice = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_TIME).await;
            this.update(cx, |this, cx| {
                this.notice = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn typing(&self, window: &Window, cx: &App) -> bool {
        self.reveal.is_open() && self.address.focus_handle(cx).is_focused(window)
    }

    pub fn open_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_address(window, cx);
        self.reveal.set(true);
        self.address.focus_handle(cx).focus(window, cx);
        self.address.update(cx, |address, cx| address.select_all(window, cx));
        self.watch_pointer(window, cx);
        cx.notify();
    }

    pub fn hide_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reveal.is_open() {
            return;
        }
        let typing = self.typing(window, cx);
        self.reveal.set(false);
        if typing && !self.showing_preview() {
            self.page().focus_handle(cx).focus(window, cx);
        }
        self.show_address(window, cx);
        cx.notify();
    }

    fn go_to_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = parse_web_url(&self.address.read(cx).value());
        self.hide_bar(window, cx);
        if let Some(url) = target {
            self.gave_up = false;
            self.rules.typed(url.as_str());
            self.page().update(cx, |page, _| page.load_url(url.as_str()));
        }
    }

    fn on_pointer(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.pointer_left_window = false;
        if self.reveal.is_open() || Reveal::is_near(f32::from(position.y - self.bounds.get().top())) {
            self.watch_pointer(window, cx);
        }
    }

    /// 只在光标到了顶端或地址栏开着时才定时看，平时不占用处理器
    fn watch_pointer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reveal_timer.is_some() {
            return;
        }
        self.reveal_timer = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                if !this.update_in(cx, |this, window, cx| this.check_pointer(window, cx)).unwrap_or(false) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            this.update(cx, |this, _| this.reveal_timer = None).ok();
        }));
    }

    /// 返回要不要继续看
    fn check_pointer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.typing(window, cx) {
            return true;
        }
        let here = !self.pointer_left_window && (window.is_window_active() || crate::testing::enabled());
        let bounds = self.bounds.get();
        let point = here.then(|| window.mouse_position() - bounds.origin).map(|point| (f32::from(point.x), f32::from(point.y)));
        let was_open = self.reveal.is_open();
        let mut reveal = std::mem::take(&mut self.reveal);
        reveal.update(point, f32::from(bounds.size.width), Instant::now());
        let open = reveal.is_open();
        let pending = reveal.is_pending();
        self.reveal = reveal;
        if open != was_open {
            self.show_address(window, cx);
            cx.notify();
        }
        open || pending
    }

    // ---- 画面 ----

    fn bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let page = self.page().read(cx);
        let (back, forward, loading) = (page.can_go_back(), page.can_go_forward(), page.is_loading());
        let button = |id: &'static str, icon: &'static str, tip: &'static str, command: Command| {
            Button::new(id)
                .icon(Icon::default().path(icon))
                .ghost()
                .small()
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, window, cx| this.run(command, window, cx)))
        };
        h_flex()
            .id("web-bar")
            .occlude()
            .absolute()
            .top(px(6.))
            .left(px(8.))
            .right(px(8.))
            .h(px(BAR_HEIGHT - 14.))
            .px_2()
            .gap_1()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .on_key_down(crate::navigation::on_back(cx, Self::hide_bar))
            .child(button("back", "icons/arrow-left.svg", "后退", Command::Back).disabled(!back))
            .child(button("forward", "icons/arrow-right.svg", "前进", Command::Forward).disabled(!forward))
            .child(if loading {
                Button::new("stop")
                    .icon(Icon::default().path("icons/x.svg"))
                    .ghost()
                    .small()
                    .tooltip("停止")
                    .on_click(cx.listener(|this, _, _, cx| this.page().read(cx).stop()))
            } else {
                button("reload", "icons/rotate-cw.svg", "刷新", Command::Reload)
            })
            .child(button("home", "icons/house.svg", "首页", Command::Home))
            .child(div().flex_1().min_w_0().font_family(theme.mono_font_family.clone()).child(field::input(&self.address, |input| input.small(), window, cx)))
    }

    fn notice_view(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let url = self.view.read(cx).url();
        let plain = url.starts_with("http:");
        h_flex().absolute().top(px(10.)).left_0().right_0().justify_center().child(
            h_flex()
                .id("web-notice")
                .occlude()
                .px_3()
                .py_1p5()
                .gap_2()
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .shadow_md()
                .text_size(px(12.))
                .child(div().text_color(theme.muted_foreground).child("现在在"))
                .child(div().font_family(theme.mono_font_family.clone()).child(tail(&self.last_host, 36)))
                .when(plain, |this| this.child(div().text_color(theme.danger).child("连接没有加密"))),
        )
    }

    fn popup_header(&self, popup: &Entity<WebView>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let host = host_of(&popup.read(cx).url()).unwrap_or_else(|| "正在打开".into());
        h_flex()
            .h(px(40.))
            .flex_shrink_0()
            .px_3()
            .justify_between()
            .bg(theme.background)
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .text_size(px(12.))
                    .child(div().text_color(theme.muted_foreground).child("弹出的窗口"))
                    .child(div().font_family(theme.mono_font_family.clone()).child(tail(&host, 48))),
            )
            .child(
                Button::new("close-popup")
                    .label("关闭")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.close_popup(window, cx))),
            )
    }

    fn failure_view(&self, url: &str, reason: String, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let loading = self.view.read(cx).is_loading();
        v_flex()
            .size_full()
            .bg(theme.background)
            .items_center()
            .justify_center()
            .gap_2()
            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(format!("打不开{}", self.name)))
            .child(reason)
            .child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child(host_of(url).unwrap_or_default()),
            )
            .child(
                h_flex()
                    .pt_3()
                    .gap_2()
                    .child(
                        Button::new("retry")
                            .primary()
                            .label(if loading { "正在重试" } else { "重试" })
                            .disabled(loading)
                            .on_click(cx.listener(|this, _, window, cx| this.run(Command::Reload, window, cx))),
                    )
                    .child(
                        Button::new("go-home")
                            .label("回到首页")
                            .on_click(cx.listener(|this, _, window, cx| this.run(Command::Home, window, cx))),
                    ),
            )
    }

    /// 记下面板的位置；宽度变了就重新适配
    fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (cell, this) = (self.bounds.clone(), cx.weak_entity());
        canvas(
            move |bounds, _, cx| {
                if cell.replace(bounds).size.width != bounds.size.width {
                    this.update(cx, |this, cx| {
                        this.apply_known_fit(cx);
                        this.schedule_fit(FIT_AFTER_RESIZE, cx);
                    })
                    .ok();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}

impl Render for WebPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page().clone();
        let engine_error = page.read(cx).error().map(str::to_string);
        let failure = self.failure(cx).filter(|_| self.popup.is_none());
        let content = if let Some(error) = engine_error {
            div().size_full().bg(cx.theme().background).p_6().child(format!("浏览器没能启动：{error}")).into_any_element()
        } else if let Some((url, reason)) = failure {
            self.failure_view(&url, reason, cx).into_any_element()
        } else {
            page.clone().into_any_element()
        };
        div()
            .id("web-panel")
            .size_full()
            .relative()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| this.on_pointer(event.position, window, cx)))
            .on_mouse_exit(cx.listener(|this, _, _, _| this.pointer_left_window = true))
            .child(self.measure(cx))
            .child(
                page_container(&page)
                    .when_some(self.popup.clone(), |this, popup| this.child(self.popup_header(&popup, cx)))
                    .child(div().flex_1().min_h_0().child(content)),
            )
            .when(self.showing_preview(), |this| this.child(self.preview_layer(cx)))
            .when(self.notice.is_some() && !self.reveal.is_open(), |this| this.child(self.notice_view(cx)))
            .when(self.reveal.is_open(), |this| this.child(self.bar(window, cx)))
    }
}

pub fn page_container(page: &Entity<WebView>) -> Div {
    v_flex()
        .size_full()
        .key_context(PAGE_CONTEXT)
        .on_action(on_page(page, |page, _: &input::Copy, cx| page.copy(cx)))
        .on_action(on_page(page, |page, _: &input::Cut, cx| page.cut(cx)))
        .on_action(on_page(page, |page, _: &input::Paste, cx| page.paste_from_clipboard(cx)))
        .on_action(on_page(page, |page, _: &input::SelectAll, _| page.select_all()))
        .on_action(on_page(page, |page, _: &input::Undo, _| page.undo()))
        .on_action(on_page(page, |page, _: &input::Redo, _| page.redo()))
}

fn on_page<A: Action>(
    page: &Entity<WebView>,
    run: impl Fn(&WebView, &A, &mut App) + 'static,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    let page = page.clone();
    move |action, _, cx| page.update(cx, |page, cx| run(page, action, cx))
}

fn choose_files(view: &Entity<WebView>, chooser: &FileChooser, cx: &mut Context<WebPanel>) {
    let view = view.downgrade();
    let (save, default) = (chooser.save, chooser.default_path.clone().unwrap_or_default());
    let options = PathPromptOptions {
        files: !chooser.folder,
        directories: chooser.folder,
        multiple: chooser.multiple,
        prompt: None,
    };
    cx.spawn(async move |_, cx| {
        let chosen: Option<Vec<PathBuf>> = if save {
            let downloads = dirs_downloads();
            let name = default.file_name().map(|name| name.to_string_lossy().into_owned());
            let answer = cx.update(|cx| cx.prompt_for_new_path(&downloads, name.as_deref()));
            answer.await.ok().and_then(Result::ok).flatten().map(|path| vec![path])
        } else {
            let answer = cx.update(|cx| cx.prompt_for_paths(options));
            answer.await.ok().and_then(Result::ok).flatten()
        };
        // 取消也要回话，不然页面会一直等
        view.update(cx, |view, _| view.choose_files(chosen)).ok();
    })
    .detach();
}

pub fn dirs_downloads() -> PathBuf {
    std::env::home_dir().unwrap_or_default().join("Downloads")
}

/// 太长时留住结尾：真正决定是哪个网站的是后半段
fn tail(host: &str, max: usize) -> String {
    let count = host.chars().count();
    if count <= max {
        return host.into();
    }
    format!("…{}", host.chars().skip(count + 1 - max).collect::<String>())
}

fn failure_reason(error: &str) -> String {
    let has = |parts: &[&str]| parts.iter().any(|part| error.contains(part));
    if has(&["INTERNET_DISCONNECTED"]) {
        "电脑没有联网。".into()
    } else if has(&["NAME_NOT_RESOLVED"]) {
        "找不到这个网站，请检查网址或网络。".into()
    } else if has(&["PROXY", "TUNNEL"]) {
        "代理连不上，请检查代理设置。".into()
    } else if has(&["CERT_"]) {
        "这个网站的安全证书有问题，为了安全没有打开。".into()
    } else if has(&["TIMED_OUT"]) {
        "网站太久没有回应。".into()
    } else if has(&["CONNECTION_", "ADDRESS_"]) {
        "连不上这个网站。".into()
    } else {
        format!("没能打开（{error}）。")
    }
}

#[cfg(test)]
mod tests {
    // 不能用 *：GPUI 有自己的 test 宏
    use super::{failure_reason, tail};

    #[test]
    fn a_long_host_keeps_the_part_that_tells_whose_it_is() {
        let host = format!("accounts.google.com.{}.evil.test", "a".repeat(40));
        let shown = tail(&host, 36);
        assert_eq!(shown.chars().count(), 36);
        assert!(shown.starts_with('…') && shown.ends_with(".evil.test"));
        assert_eq!(tail("a.test", 36), "a.test");
    }

    #[test]
    fn explains_why_a_page_did_not_open() {
        assert_eq!(failure_reason("ERR_NAME_NOT_RESOLVED"), "找不到这个网站，请检查网址或网络。");
        assert_eq!(failure_reason("ERR_PROXY_CONNECTION_FAILED"), "代理连不上，请检查代理设置。");
        assert_eq!(failure_reason("ERR_FAILED"), "没能打开（ERR_FAILED）。");
    }
}
