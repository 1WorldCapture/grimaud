//! Chromium 的渲染、GPU 等子进程都从这里启动。
fn main() {
    std::process::exit(gpui_web::handle_subprocess(false).unwrap_or(1));
}
