//! Grimaud：左边放应用，中间和 agent 说话，右边打开应用。
//! 界面用 GPUI 画，网页用内嵌的 Chromium（CEF）显示。

mod agent;
mod capture;
mod chat;
mod control;
mod dashboard;
mod desktop;
mod desktop_panel;
mod dock;
mod field;
mod group_name;
mod guide;
mod icon;
mod ime;
mod mcp;
mod navigation;
mod page_fit;
mod policy;
mod reveal;
mod settings;
mod shell;
mod store;
mod testing;
mod theme;
mod web;
mod web_session;

use std::borrow::Cow;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::{Theme, input};
use gpui_kit::*;
use gpui_web::{RemoteDebugging, RuntimeOptions};

use agent::models::{Keys, Models};
use shell::*;

actions!(grimaud, [Quit, Hide, HideOthers, ShowAll]);
#[cfg(target_os = "macos")]
actions!(grimaud, [CloseWindow]);

/// 数据目录和应用标识定下后不要再改，否则用户要重新登录
const DATA_NAME: &str = "com.grimaud.desktop";

struct Options {
    /// 只在测试时指定；不指定就用正式的数据目录
    data: Option<PathBuf>,
    control: Option<u16>,
    /// 不抢焦点，自动测试用
    background: bool,
    /// 测试时也用真的钥匙串，验证更新后登录信息还能解开。会弹系统的密码框
    keychain: bool,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Self {
        let mut options = Self { data: None, control: None, background: false, keychain: false };
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--data" => options.data = Some(args.next().expect("--data 目录").into()),
                "--control" => options.control = Some(args.next().and_then(|port| port.parse().ok()).expect("--control 端口")),
                "--keychain" => options.keychain = true,
                "--background" => options.background = true,
                _ => {}
            }
        }
        // 控制口能操作登录过的网页，绝不能在正式数据上打开
        assert!(options.control.is_none() || options.data.is_some(), "--control 要和 --data 一起用");
        options
    }
}

fn default_data_dir() -> PathBuf {
    let home = std::env::home_dir().expect("找不到用户目录");
    home.join(if cfg!(target_os = "macos") { "Library/Application Support" } else { ".local/share" }).join(DATA_NAME)
}

/// 组件的图标，加上我们自己的图片
struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            "logo.png" => Ok(Some(Cow::Borrowed(include_bytes!("../assets/logo.png")))),
            _ => gpui_kit::assets::AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}

fn main() {
    if let Some(code) = gpui_web::handle_subprocess(false) {
        std::process::exit(code);
    }
    // SAFETY: 还没有别的线程
    unsafe { desktop::disable_telemetry() };
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let options = Options::parse(std::env::args().skip(1));
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        if let Err(error) = start(options, cx) {
            eprintln!("没能启动：{error:#}");
            show_start_error(&error, cx);
        }
    });
}

fn start(options: Options, cx: &mut App) -> anyhow::Result<()> {
    let testing = options.data.is_some();
    let data = options.data.unwrap_or_else(default_data_dir);
    std::fs::create_dir_all(&data)?;
    let store = if testing {
        store::Store::open(&data)?
    } else {
        let bots = std::env::home_dir().expect("找不到用户目录").join(".grimaude/bots");
        store::Store::open_with_bots(&data, bots)?
    };
    agent::configure_codex(store.codex_home());
    let keys = if testing && !options.keychain { Keys::memory() } else { Keys::Keychain };
    let models = Models::open(data.join("model.json"), keys)?;
    let home = agent::load_transcript(&store.home_dir())?;
    let desktop = desktop::Desktop::default();

    gpui_kit::init(cx);
    theme::init(cx);
    #[cfg(target_os = "macos")]
    field::init();
    guide::PermissionGuide::init(&data, cx);
    gpui_web::init(
        RuntimeOptions {
            root_cache_dir: data.join("browser"),
            download_dir: Some(if testing { data.join("downloads") } else { web::dirs_downloads() }),
            // 不开调试口。agent 需要的调试命令走进程内的接口，别的程序连不进来
            remote_debugging: RemoteDebugging::Off,
            log_level: Default::default(),
            log_file: Some(data.join("chromium.log")),
            // 不改 user agent。伪装成别的浏览器会前后矛盾，反而更容易被 Google 拦
            user_agent_product: None,
            system_dns: true,
            allow_local_network: false,
            subprocess_path: None,
            // 登录信息用钥匙串里的密钥加密；自动测试不碰钥匙串
            mock_keychain: testing && !options.keychain,
            // 关掉通行密钥。没有 Apple 的浏览器授权就弹不出系统窗口，页面会一直等；关掉后网站会改用密码
            switches: vec![("disable-blink-features".into(), Some("WebAuth".into()))],
        },
        cx,
    );
    bind(cx);

    let screen = current_screen().and_then(|id| cx.find_display(id)).or_else(|| cx.primary_display());
    // 打开就铺满屏幕，留出菜单栏和程序坞。直接给出大小，不用系统的缩放，免得先小后大跳一下。
    // 自动测试在后台开，用固定的大小
    let bounds = match &screen {
        Some(screen) if !options.background => screen.visible_bounds(),
        _ => Bounds::centered(None, size(px(1440.), px(900.)), cx),
    };
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: screen.map(|screen| screen.id()),
        window_min_size: Some(size(px(900.), px(560.))),
        window_background: gpui_web::window_background(),
        // 先不抢焦点，等窗口建好再激活（见下面）
        focus: false,
        titlebar: Some(TitlebarOptions {
            title: Some("Grimaud".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(6.), px(15.))),
        }),
        ..Default::default()
    };
    let for_shell = desktop.clone();
    let (window, shell) = gpui_kit::open_window(window_options, cx, move |window, cx| {
        #[cfg(target_os = "macos")]
        window.on_window_should_close(cx, |_, cx| {
            cx.defer(|cx| cx.hide());
            false
        });
        window.observe_window_appearance(|window, cx| Theme::sync_system_appearance(Some(window), cx)).detach();
        cx.new(|cx| Shell::new(store, models, for_shell, home, window, cx))
    })?;
    // 组件库会给整个窗口铺底色，盖住下面的网页；底色改由 HoleBackground 画
    if let Some(root) = window.downcast::<gpui_kit::base::Root>() {
        root.update(cx, |root, _, _| root.style().background = Some(transparent_black().into())).ok();
    }
    let main_shell = shell.downgrade();
    cx.on_action(move |_: &Quit, cx| {
        if let Some(shell) = main_shell.upgrade() {
            request_quit(&shell, cx);
        } else {
            cx.quit();
        }
    });
    if let Some(port) = options.control {
        testing::serve(control::listen(port)?, shell, window, cx);
    }
    cx.on_app_quit(move |_| {
        // 让每个页面先存好状态再关 Chromium，登录才不会丢
        gpui_web::shutdown(Duration::from_secs(3));
        let desktop = desktop.clone();
        async move { desktop.shutdown().await }
    })
    .detach();
    // Actual destruction must also dispose of any permission windows.
    let main = window.window_id();
    cx.on_window_closed(move |cx, _| {
        if cx.windows().iter().all(|window| window.window_id() != main) {
            cx.quit();
        }
    })
    .detach();
    // GPUI 建好窗口之后才接上辅助功能。要是建窗口时就拿到焦点，辅助功能会错过这一次，
    // 一直以为窗口不在最前面，语音输入软件就认不出输入框
    if !options.background {
        window.update(cx, |_, window, _| window.activate_window())?;
        cx.activate(true);
    }
    Ok(())
}

/// 接了几个屏幕时，用户正在用的那个
#[cfg(target_os = "macos")]
fn current_screen() -> Option<DisplayId> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    use objc2_foundation::{NSNumber, ns_string};

    let screen = NSScreen::mainScreen(MainThreadMarker::new()?)?;
    let number = screen.deviceDescription().objectForKey(ns_string!("NSScreenNumber"))?;
    Some(DisplayId::new(number.downcast_ref::<NSNumber>()?.unsignedIntValue().into()))
}

#[cfg(not(target_os = "macos"))]
fn current_screen() -> Option<DisplayId> {
    None
}

/// 例如应用列表的文件坏了。这时不能继续，否则会把用户的数据当成空的盖掉。
fn show_start_error(error: &anyhow::Error, cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    struct Failed(String);
    impl Render for Failed {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p_8().bg(white()).text_color(black()).child(format!("Grimaud 没能启动：{}", self.0))
        }
    }
    let message = format!("{error:#}");
    let bounds = Bounds::centered(None, size(px(520.), px(200.)), cx);
    let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
    if cx.open_window(options, |_, cx| cx.new(|_| Failed(message))).is_err() {
        cx.quit();
    }
    cx.on_window_closed(|cx, _| cx.quit()).detach();
}

fn request_quit(shell: &Entity<Shell>, cx: &mut App) {
    let Some(panel) = shell.read(cx).web().cloned() else { return cx.quit() };
    let shot = panel.update(cx, |panel, cx| panel.capture_preview(cx));
    cx.spawn(async move |cx| {
        let timeout = cx.background_executor().timer(Duration::from_millis(600));
        let _ = futures::future::select(shot, timeout).await;
        cx.update(|cx| cx.quit());
    }).detach();
}

fn bind(cx: &mut App) {
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    #[cfg(target_os = "macos")]
    {
        cx.on_action(|_: &CloseWindow, cx| cx.hide());
        cx.bind_keys([KeyBinding::new("cmd-w", CloseWindow, None)]);
    }
    let page = Some(web::PAGE_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullscreen, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-n", OpenHome, None),
        KeyBinding::new("cmd-\\", ToggleChat, None),
        KeyBinding::new("cmd-l", OpenAddress, None),
        KeyBinding::new("cmd-[", Back, None),
        KeyBinding::new("cmd-]", Forward, None),
        KeyBinding::new("cmd-r", Reload, None),
        KeyBinding::new("cmd-shift-h", Home, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-0", ZoomAuto, None),
        KeyBinding::new("cmd-c", input::Copy, page),
        KeyBinding::new("cmd-x", input::Cut, page),
        KeyBinding::new("cmd-v", input::Paste, page),
        KeyBinding::new("cmd-a", input::SelectAll, page),
        KeyBinding::new("cmd-z", input::Undo, page),
        KeyBinding::new("cmd-shift-z", input::Redo, page),
    ]);
    let item = |name: &'static str, action: Box<dyn Action>| MenuItem::Action {
        name: name.into(),
        action,
        os_action: None,
        checked: false,
        disabled: false,
    };
    cx.set_menus([
        Menu::new("Grimaud").items([
            item("设置…", Box::new(OpenSettings)),
            MenuItem::separator(),
            MenuItem::os_submenu("服务", SystemMenuType::Services),
            MenuItem::separator(),
            item("隐藏 Grimaud", Box::new(Hide)),
            item("隐藏其他", Box::new(HideOthers)),
            item("全部显示", Box::new(ShowAll)),
            MenuItem::separator(),
            item("退出 Grimaud", Box::new(Quit)),
        ]),
        Menu::new("编辑").items([
            MenuItem::os_action("撤销", input::Undo, OsAction::Undo),
            MenuItem::os_action("重做", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("剪切", input::Cut, OsAction::Cut),
            MenuItem::os_action("复制", input::Copy, OsAction::Copy),
            MenuItem::os_action("粘贴", input::Paste, OsAction::Paste),
            MenuItem::os_action("全选", input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("应用").items([
            item("首页", Box::new(OpenHome)),
            item("显示或收起对话栏", Box::new(ToggleChat)),
        ]),
        Menu::new("网页").items([
            item("显示网址", Box::new(OpenAddress)),
            MenuItem::separator(),
            item("后退", Box::new(Back)),
            item("前进", Box::new(Forward)),
            item("刷新", Box::new(Reload)),
            item("回到首页", Box::new(Home)),
            MenuItem::separator(),
            item("放大", Box::new(ZoomIn)),
            item("缩小", Box::new(ZoomOut)),
            item("自动大小", Box::new(ZoomAuto)),
        ]),
        Menu::new("窗口").items([
            #[cfg(target_os = "macos")]
            item("关闭窗口", Box::new(CloseWindow)),
            item("最小化", Box::new(Minimize)),
            item("缩放", Box::new(Zoom)),
            item("进入或退出全屏", Box::new(ToggleFullscreen)),
        ]),
    ]);
}

#[cfg(test)]
mod tests {
    use super::Options;

    #[test]
    #[should_panic(expected = "--data")]
    fn the_control_port_never_opens_on_real_data() {
        Options::parse(["--control", "9000"].map(String::from).into_iter());
    }
}
