//! Chromium 的渲染、GPU 等子进程都从这里启动。
//! 要先进沙盒，再加载 Chromium：恶意网页就算攻破渲染进程，也碰不到用户的文件和登录状态。
fn main() {
    #[cfg(target_os = "macos")]
    let args = cef::args::Args::new();
    #[cfg(target_os = "macos")]
    let _sandbox = {
        let mut sandbox = cef::sandbox::Sandbox::new();
        sandbox.initialize(args.as_main_args());
        sandbox
    };
    std::process::exit(gpui_web::handle_subprocess(false).unwrap_or(1));
}
