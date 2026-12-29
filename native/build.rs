fn main() {
    // Cua Driver 用到 Swift 的并发库，系统自带，但要告诉程序去哪里找
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,/usr/lib/swift");
    }
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_CEF").is_some() {
        build_apps();
    }
}

fn build_apps() {
    use std::process::Command;
    for file in ["package.json", "package-lock.json", "build.mjs", "host.js", "dashboard.html", "dashboard.js"] {
        println!("cargo:rerun-if-changed=mcp-apps/{file}");
    }
    let status = Command::new("node")
        .current_dir("mcp-apps")
        .arg("build.mjs")
        .arg(std::env::var_os("OUT_DIR").unwrap())
        .status()
        .expect("构建首页需要 Node.js 20 或更高版本");
    assert!(status.success(), "首页构建失败，请先执行 npm ci --prefix mcp-apps");
}
