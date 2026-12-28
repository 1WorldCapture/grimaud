//! 把编译好的程序和 Chromium 组装成 Grimaud.app，由 pack.sh 调用。
//! 用法：bundle <输出目录>

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("只能在 Mac 上打包");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
fn main() {
    use cef::build_util::mac::{BundleInfo, bundle};
    use std::path::{Path, PathBuf};

    let output = PathBuf::from(std::env::args().nth(1).expect("要写输出目录"));
    std::fs::create_dir_all(&output).expect("建输出目录");
    let app = output.join("Grimaud.app");
    assert!(!app.exists(), "{} 已经有了，先移走", app.display());

    let resources = output.join("resources");
    std::fs::create_dir_all(resources.join("mac")).expect("建资源目录");
    let icon = Path::new(env!("CARGO_MANIFEST_DIR")).join("../build/icon.icns");
    std::fs::copy(icon, resources.join("mac/grimaud.icns")).expect("复制图标");

    let version = semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("版本号");
    // 标识定下后不要再改：钥匙串和系统授权都认它
    let info = BundleInfo::new("Grimaud", "com.grimaud.desktop", "Grimaud", "zh_CN", version);
    let built = std::env::current_exe().expect("程序路径");
    let built = built.parent().expect("编译目录");
    let made = bundle(&output, built, "grimaud", "helper", Some(resources.clone()), info).expect("打包");
    std::fs::remove_dir_all(resources).expect("清理资源目录");
    std::fs::rename(made, &app).expect("改名");
    println!("{}", app.display());
}
