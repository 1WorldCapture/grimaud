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

    let use_codecs = match std::env::var("GRIMAUD_CEF_CODECS").as_deref() {
        Err(std::env::VarError::NotPresent) => cfg!(target_arch = "aarch64"),
        Ok("1") => true,
        Ok("0") => false,
        _ => panic!("GRIMAUD_CEF_CODECS 只能设为 0 或 1"),
    };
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
    std::fs::write(app.join("Contents/Resources/sewana-ui-LICENSE-MIT.txt"), include_bytes!("../../vendor/sewana-ui/LICENSE-MIT"))
        .expect("写入 Sewana 许可证");
    if use_codecs {
        let status = std::process::Command::new("sh")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("cef-codecs.sh"))
            .arg(&app)
            .status()
            .expect("无法启动视频解码包安装脚本");
        assert!(status.success(), "安装视频解码包失败");
    }
    own_keychain_item(&app);
    println!("{}", app.display());
}

/// 登录信息的密钥在钥匙串里的条目名写死在 Chromium 里，没有设置可改，会和别的 Chromium 类程序共用一项。
/// 换成等长的名字，用我们自己的一项。名字定下后不要再改，改了旧的登录就解不开。
#[cfg(target_os = "macos")]
fn own_keychain_item(app: &std::path::Path) {
    const SHARED: &[u8; 22] = b"Chromium Safe Storage\0";
    const OWN: &[u8; 22] = b"Grimaud Login Storage\0";
    let library = app.join("Contents/Frameworks/Chromium Embedded Framework.framework/Chromium Embedded Framework");
    let mut code = std::fs::read(&library).expect("读 Chromium");
    let found: Vec<usize> = (0..code.len()).filter(|start| code[*start..].starts_with(SHARED)).collect();
    assert_eq!(found.len(), 1, "Chromium 换版本后要重新确认钥匙串条目名在哪里");
    code[found[0]..][..OWN.len()].copy_from_slice(OWN);
    std::fs::write(&library, code).expect("写 Chromium");
}
