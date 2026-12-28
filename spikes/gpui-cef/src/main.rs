//! Grimaud 原生外壳的小样：GPUI 画界面，CEF（Chromium）显示网页。
//! 只用来回答四个问题：登录能不能保留、地址栏能不能浮在网页上、中文输入、和 Electron 版比性能。

mod control;
mod ime;
mod reveal;

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_web::{DialogKind, HoleBackground, Profile, RemoteDebugging, RuntimeOptions, WebView, WebViewEvent};
use reveal::{BAR_HEIGHT, Reveal};
use serde_json::{Value, json};

actions!(spike, [Quit, OpenAddress, Reload, Copy, Cut, Paste, SelectAll]);

const DOCK_WIDTH: f32 = 84.;
const PAGE_CONTEXT: &str = "SpikePage";

struct Options {
    data: PathBuf,
    apps: Vec<(String, String)>,
    control: Option<u16>,
    /// 启动后直接打开第一个应用，和 Electron 版的行为一致
    open_first: bool,
    /// 不抢焦点，自动测试用
    background: bool,
}

impl Options {
    fn parse() -> Self {
        let mut options = Self { data: default_data_dir(), apps: vec![], control: None, open_first: false, background: false };
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--data" => options.data = args.next().map(PathBuf::from).expect("--data 目录"),
                "--control" => options.control = args.next().and_then(|port| port.parse().ok()),
                "--app" => {
                    let app = args.next().expect("--app 名字=网址");
                    let (name, url) = app.split_once('=').expect("--app 名字=网址");
                    options.apps.push((name.into(), url.into()));
                    options.open_first = true;
                }
                "--background" => options.background = true,
                _ => {}
            }
        }
        if options.apps.is_empty() {
            options.apps = [
                ("Gmail", "https://mail.google.com"),
                ("日历", "https://calendar.google.com"),
                ("维基百科", "https://zh.wikipedia.org"),
            ]
            .map(|(name, url)| (name.into(), url.into()))
            .into();
        }
        options
    }
}

/// 小样有自己的数据目录，不碰正式的 Grimaud。
fn default_data_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Grimaud Spike")
    } else {
        home.join(".local/share/grimaud-spike")
    }
}

struct WebApp {
    name: String,
    url: String,
    view: Option<Entity<WebView>>,
    /// 网页打开的登录弹窗，保留着才能把结果传回原来的页面
    popup: Option<Entity<WebView>>,
}

struct Shell {
    profile: Profile,
    apps: Vec<WebApp>,
    selected: Option<usize>,
    messages: Vec<String>,
    composer: Entity<TextareaState>,
    address: Entity<InputState>,
    reveal: Reveal,
    /// 光标相对窗口的位置；测试时由控制口给出
    pointer: Option<Point<Pixels>>,
    overlay_clicks: usize,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    fn new(options: &Options, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).auto_grow(2, 8).placeholder("说点什么，回车发送");
            state.set_submit_on_enter(true, cx);
            state
        });
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("网址"));
        let subscriptions = vec![
            cx.subscribe_in(&composer, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    this.send(window, cx);
                }
            }),
            cx.subscribe_in(&address, window, |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let text = input.read(cx).value().trim().to_string();
                    let url = if text.contains("://") { text } else { format!("https://{text}") };
                    this.reveal.set(false);
                    if let Some(view) = this.page() {
                        view.update(cx, |view, _| view.load_url(&url));
                        window.focus(&view.focus_handle(cx), cx);
                    }
                    cx.notify();
                }
            }),
        ];
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if this.update_in(cx, |this, window, cx| this.tick(window, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        let mut shell = Self {
            profile: Profile::default_profile(),
            apps: options.apps.iter().cloned().map(|(name, url)| WebApp { name, url, view: None, popup: None }).collect(),
            selected: None,
            messages: vec![],
            composer,
            address,
            reveal: Reveal::default(),
            pointer: None,
            overlay_clicks: 0,
            _subscriptions: subscriptions,
        };
        if options.open_first {
            shell.select(0, window, cx);
        }
        shell
    }

    /// 面板里正显示的网页：有弹窗时是弹窗
    fn page(&self) -> Option<Entity<WebView>> {
        let app = &self.apps[self.selected?];
        app.popup.clone().or_else(|| app.view.clone())
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.apps[index].view.is_none() {
            let view = cx.new(|cx| WebView::new(&self.profile, &self.apps[index].url, cx));
            self.watch(index, &view, window, cx);
            self.apps[index].view = Some(view);
        }
        self.selected = Some(index);
        self.reveal.set(false);
        self.show_address(window, cx);
        cx.notify();
    }

    fn watch(&mut self, index: usize, view: &Entity<WebView>, window: &mut Window, cx: &mut Context<Self>) {
        let subscription = cx.subscribe_in(view, window, move |this, view, event: &WebViewEvent, window, cx| {
            match event {
                WebViewEvent::UrlChanged => this.show_address(window, cx),
                WebViewEvent::NewWindow { popup, url, disposition, .. } => {
                    if *disposition == gpui_web::Disposition::Popup {
                        let popup = popup.clone();
                        this.watch(index, &popup, window, cx);
                        this.apps[index].popup = Some(popup);
                    } else {
                        // 每个应用只有一个页面，新标签页在原地打开
                        view.update(cx, |view, _| view.load_url(url));
                    }
                }
                WebViewEvent::Closed => {
                    if this.apps[index].popup.as_ref() == Some(view) {
                        this.apps[index].popup = None;
                    }
                }
                WebViewEvent::JsDialog(dialog) => {
                    let buttons: &[&str] = if dialog.kind == DialogKind::Alert { &["好"] } else { &["好", "取消"] };
                    let answer = window.prompt(PromptLevel::Info, &dialog.message, None, buttons, cx);
                    let view = view.downgrade();
                    let text = (dialog.kind == DialogKind::Prompt).then(|| dialog.default_text.clone());
                    cx.spawn(async move |_, cx| {
                        let accept = answer.await == Ok(0);
                        view.update(cx, |view, _| view.answer_dialog(accept, text.as_deref())).ok();
                    })
                    .detach();
                }
                // 小样不做选文件，直接当作取消，免得页面一直等
                WebViewEvent::FileChooser(_) => view.update(cx, |view, _| view.choose_files(None)),
                WebViewEvent::Crashed => view.read(cx).reload(),
                _ => {}
            }
            cx.notify();
        });
        self._subscriptions.push(subscription);
    }

    fn show_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.page().map(|page| page.read(cx).url()).unwrap_or_default();
        self.address.update(cx, |address, cx| address.set_value(url, window, cx));
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.messages.push(text);
        self.composer.update(cx, |composer, cx| composer.set_value("", window, cx));
        cx.notify();
    }

    fn open_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_none() {
            return;
        }
        self.reveal.set(true);
        window.focus(&self.address.focus_handle(cx), cx);
        cx.notify();
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typing = self.reveal.is_open() && self.address.focus_handle(cx).is_focused(window);
        if self.selected.is_none() || typing {
            return;
        }
        let left = DOCK_WIDTH + CHAT_WIDTH;
        let width = f32::from(window.viewport_size().width) - left;
        let point = self.pointer.map(|point| (f32::from(point.x) - left, f32::from(point.y)));
        if self.reveal.update(point, width, Instant::now()) {
            cx.notify();
        }
    }

    fn dock(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .w(px(DOCK_WIDTH))
            .h_full()
            .flex_shrink_0()
            .pt(px(46.))
            .px_2()
            .gap_1p5()
            .border_r_1()
            .border_color(theme.border)
            .children(self.apps.iter().enumerate().map(|(index, app)| {
                let selected = self.selected == Some(index);
                v_flex()
                    .id(("app", index))
                    .items_center()
                    .gap_1()
                    .py_1p5()
                    .rounded(px(10.))
                    .when(selected, |this| this.bg(theme.accent))
                    .hover(|this| this.bg(theme.accent))
                    .child(
                        div()
                            .size(px(40.))
                            .rounded(px(10.))
                            .bg(hsla((index as f32 * 0.27 + 0.44).fract(), 0.38, 0.38, 1.))
                            .text_color(white())
                            .text_size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(app.name.chars().next().unwrap_or('?').to_string()),
                    )
                    .child(div().text_size(px(11.)).truncate().child(app.name.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| this.select(index, window, cx)))
            }))
    }

    fn chat(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let title = self.selected.map_or("Grimaud 小样".to_string(), |index| self.apps[index].name.clone());
        v_flex()
            .w(px(CHAT_WIDTH))
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(theme.border)
            .child(
                h_flex().h(px(46.)).px_4().border_b_1().border_color(theme.border).font_weight(FontWeight::SEMIBOLD).child(title),
            )
            .child(
                v_flex()
                    .id("messages")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .gap_3()
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .child("这是原生外壳的小样，没有接 agent。这里只用来试中文输入，发出的话会原样显示。"),
                    )
                    .children(self.messages.iter().map(|text| {
                        h_flex().justify_end().child(
                            div().max_w(relative(0.88)).px_3().py_2().rounded(px(12.)).bg(theme.muted).child(text.clone()),
                        )
                    })),
            )
            .child(div().p_3().border_t_1().border_color(theme.border).child(Textarea::new(&self.composer)))
    }

    fn bar(&self, page: &Entity<WebView>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let view = page.read(cx);
        let (back, forward, loading) = (view.can_go_back(), view.can_go_forward(), view.is_loading());
        let button = |id: &'static str, label: &'static str| Button::new(id).label(label).ghost().small();
        h_flex()
            .id("bar")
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
            .bg(theme.background.opacity(0.94))
            .shadow_md()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, _| this.overlay_clicks += 1))
            .child(button("back", "←").disabled(!back).on_click({
                let page = page.clone();
                move |_, _, cx| page.read(cx).go_back()
            }))
            .child(button("forward", "→").disabled(!forward).on_click({
                let page = page.clone();
                move |_, _, cx| page.read(cx).go_forward()
            }))
            .child(button("reload", if loading { "×" } else { "⟳" }).on_click({
                let page = page.clone();
                move |_, _, cx| if loading { page.read(cx).stop() } else { page.read(cx).reload() }
            }))
            .child(div().flex_1().child(Input::new(&self.address).small()))
    }

    fn panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let page = self.page();
        let popup = self.selected.and_then(|index| self.apps[index].popup.clone());
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .when(page.is_none(), |this| {
                this.flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_foreground)
                    .child("点左边的应用打开")
            })
            .when_some(page, |this, page| {
                let error = page.read(cx).error().map(str::to_string);
                this.child(
                    v_flex()
                        .size_full()
                        .key_context(PAGE_CONTEXT)
                        .on_action(on_page(&page, |page, cx| page.copy(cx), Copy))
                        .on_action(on_page(&page, |page, cx| page.cut(cx), Cut))
                        .on_action(on_page(&page, |page, cx| page.paste_from_clipboard(cx), Paste))
                        .on_action(on_page(&page, |page, _| page.select_all(), SelectAll))
                        .when_some(popup, |this, popup| {
                            this.child(
                                h_flex()
                                    .h(px(36.))
                                    .px_3()
                                    .justify_between()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(div().truncate().child(popup.read(cx).url()))
                                    .child(Button::new("close-popup").label("关闭弹窗").ghost().small().on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if let Some(popup) = this.selected.and_then(|index| this.apps[index].popup.take()) {
                                                popup.read(cx).close();
                                            }
                                            cx.notify();
                                        }),
                                    )),
                            )
                        })
                        .when_some(error, |this, error| this.child(div().p_4().child(format!("浏览器没能启动：{error}"))))
                        .child(div().flex_1().min_h_0().child(page.clone())),
                )
                .when(self.reveal.is_open(), |this| this.child(self.bar(&page, cx)))
            })
    }
}

const CHAT_WIDTH: f32 = 380.;

/// 网页自己的编辑快捷键。`_` 只用来定下是哪个动作。
fn on_page<A: Action>(
    page: &Entity<WebView>,
    run: impl Fn(&WebView, &mut App) + 'static,
    _: A,
) -> impl Fn(&A, &mut Window, &mut App) + 'static {
    let page = page.clone();
    move |_, _, cx| page.update(cx, |page, cx| run(page, cx))
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .size_full()
            .relative()
            .text_color(theme.foreground)
            .text_size(px(14.))
            .on_action(cx.listener(|this, _: &OpenAddress, window, cx| this.open_address(window, cx)))
            .on_action(cx.listener(|this, _: &Reload, _, cx| {
                if let Some(page) = this.page() {
                    page.read(cx).reload();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, _| this.pointer = Some(event.position)))
            .child(HoleBackground::new(theme.background))
            .child(h_flex().size_full().items_start().child(self.dock(cx)).child(self.chat(cx)).child(self.panel(cx)))
    }
}

/// 控制口的命令。坐标都相对窗口左上角。
async fn run_command(line: &str, shell: &Entity<Shell>, window: AnyWindowHandle, cx: &mut AsyncApp) -> Result<Value, String> {
    let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
    fn fail(error: impl std::fmt::Display) -> String {
        error.to_string()
    }
    let index = || rest.trim().parse::<usize>().map_err(|error| error.to_string());
    let point = || {
        let (x, y) = rest.split_once(' ').ok_or("要写 x y")?;
        let number = |text: &str| text.trim().parse::<f32>().map_err(|error| error.to_string());
        Ok::<_, String>(gpui_kit::point(px(number(x)?), px(number(y)?)))
    };
    match command {
        "status" => window
            .update(cx, |_, window, cx| {
                let shell = shell.read(cx);
                let page = shell.page();
                let page = page.as_ref().map(|page| page.read(cx));
                json!({
                    "pid": std::process::id(),
                    "chromium": gpui_web::chromium_version(),
                    "engineError": gpui_web::engine_error(),
                    "selected": shell.selected,
                    "url": page.map(|page| page.url()),
                    "title": page.map(|page| page.title()),
                    "loading": page.map(|page| page.is_loading()),
                    "popup": shell.selected.is_some_and(|index| shell.apps[index].popup.is_some()),
                    "bar": shell.reveal.is_open(),
                    "overlayClicks": shell.overlay_clicks,
                    "composer": shell.composer.read(cx).value().to_string(),
                    "address": shell.address.read(cx).value().to_string(),
                    "messages": shell.messages,
                    "size": [f32::from(window.viewport_size().width), f32::from(window.viewport_size().height)],
                    "panelLeft": DOCK_WIDTH + CHAT_WIDTH,
                })
            })
            .map_err(fail),
        "select" => {
            let index = index()?;
            window
                .update(cx, |_, window, cx| shell.update(cx, |shell, cx| shell.select(index, window, cx)))
                .map_err(fail)?;
            Ok(json!(true))
        }
        "focus" => {
            window
                .update(cx, |_, window, cx| {
                    let shell = shell.read(cx);
                    let focus = match rest {
                        "page" => shell.page().map(|page| page.focus_handle(cx)),
                        "address" => Some(shell.address.focus_handle(cx)),
                        _ => Some(shell.composer.focus_handle(cx)),
                    };
                    if let Some(focus) = focus {
                        window.focus(&focus, cx);
                    }
                })
                .map_err(fail)?;
            Ok(json!(true))
        }
        "mark" | "commit" => {
            let input = if command == "mark" { ime::Input::Mark(rest.into()) } else { ime::Input::Commit(rest.into()) };
            window.update(cx, |_, window, _| ime::send(window, input)).map_err(fail)??;
            Ok(json!(true))
        }
        // 只用来试 Command + L：37 是 L 在键盘上的位置
        "command-l" => {
            window.update(cx, |_, window, _| ime::send(window, ime::Input::Command('l', 37))).map_err(fail)??;
            Ok(json!(true))
        }
        "key" => {
            let keystroke = Keystroke::parse(rest).map_err(|error| error.to_string())?;
            let handled = window.update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx)).map_err(fail)?;
            Ok(json!(handled))
        }
        "move" => {
            let position = point()?;
            window.update(cx, |_, window, cx| mouse_move(position, window, cx)).map_err(fail)?;
            Ok(json!(true))
        }
        "click" => {
            let position = point()?;
            window
                .update(cx, |_, window, cx| {
                    mouse_move(position, window, cx);
                    let (button, modifiers) = (MouseButton::Left, Modifiers::default());
                    window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }),
                        cx,
                    );
                    window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }),
                        cx,
                    );
                })
                .map_err(fail)?;
            Ok(json!(true))
        }
        "eval" => {
            let task = window
                .update(cx, |_, _, cx| shell.read(cx).page().map(|page| page.read(cx).evaluate(rest, cx)))
                .map_err(fail)?
                .ok_or("没有打开网页")?;
            task.await
        }
        "quit" => {
            window.update(cx, |_, _, cx| cx.quit()).map_err(fail)?;
            Ok(json!(true))
        }
        _ => Err(format!("不认识的命令：{command}")),
    }
}

fn mouse_move(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let event = MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() };
    window.dispatch_event(PlatformInput::MouseMove(event), cx);
}

/// 关掉通行密钥，让网站改用密码：没有 Apple 的浏览器授权时，页面会一直等系统窗口。
/// Chromium 从命令行读这个开关，所以带着它重新启动自己（进程号不变）。
#[cfg(unix)]
fn restart_with_switches() {
    use std::os::unix::process::CommandExt as _;
    const MARK: &str = "GRIMAUD_SPIKE_SWITCHES";
    if std::env::var_os(MARK).is_some() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let error = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .arg("--disable-blink-features=WebAuth")
        .env(MARK, "1")
        .exec();
    eprintln!("没能带上开关重新启动：{error}");
}

fn main() {
    #[cfg(unix)]
    restart_with_switches();
    if let Some(code) = gpui_web::handle_subprocess(false) {
        std::process::exit(code);
    }
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
    eprintln!("started {started}");
    let options = Options::parse();
    std::fs::create_dir_all(&options.data).expect("建数据目录");

    gpui_kit::application().run(move |cx: &mut App| {
        gpui_kit::init(cx);
        gpui_web::init(
            RuntimeOptions {
                root_cache_dir: options.data.join("browser"),
                download_dir: Some(options.data.join("downloads")),
                // 不开调试口。agent 需要的调试命令走进程内的接口，别的程序连不进来
                remote_debugging: RemoteDebugging::Off,
                log_level: Default::default(),
                log_file: Some(options.data.join("chromium.log")),
                user_agent_product: None,
                system_dns: true,
                allow_local_network: false,
                subprocess_path: None,
            },
            cx,
        );
        cx.on_action(|_: &Quit, cx| cx.quit());
        let page = Some(PAGE_CONTEXT);
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-l", OpenAddress, None),
            KeyBinding::new("cmd-r", Reload, None),
            KeyBinding::new("cmd-c", Copy, page),
            KeyBinding::new("cmd-x", Cut, page),
            KeyBinding::new("cmd-v", Paste, page),
            KeyBinding::new("cmd-a", SelectAll, page),
        ]);
        cx.set_menus([
            Menu::new("Grimaud Spike").items([MenuItem::action("退出", Quit)]),
            Menu::new("网页").items([MenuItem::action("打开地址栏", OpenAddress), MenuItem::action("重新载入", Reload)]),
        ]);

        let background = options.background;
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1440.), px(900.)), cx))),
            window_background: gpui_web::window_background(),
            focus: !background,
            titlebar: Some(TitlebarOptions { title: Some("Grimaud Spike".into()), appears_transparent: true, traffic_light_position: None }),
            ..Default::default()
        };
        let control = options.control.map(|port| control::listen(port).expect("打开控制口"));
        let (window, shell) = gpui_kit::open_window(window_options, cx, move |window, cx| {
            cx.new(|cx| Shell::new(&options, window, cx))
        })
        .expect("打开窗口");
        // 组件库会给整个窗口铺底色，盖住下面的网页；底色改由 HoleBackground 画
        if let Some(root) = window.downcast::<gpui_kit::base::Root>() {
            root.update(cx, |root, _, _| root.style().background = Some(transparent_black().into())).ok();
        }
        if let Some(requests) = control {
            cx.spawn(async move |cx| {
                while let Ok((line, reply)) = requests.recv().await {
                    let value = match run_command(&line, &shell, window, cx).await {
                        Ok(value) => json!({ "ok": value }),
                        Err(error) => json!({ "error": error }),
                    };
                    reply.send(value).await.ok();
                }
            })
            .detach();
        }
        cx.on_app_quit(|_| {
            // 让每个页面先存好状态再关 Chromium，登录才不会丢
            gpui_web::shutdown(Duration::from_secs(3));
            async {}
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        if !background {
            cx.activate(true);
        }
    });
}
