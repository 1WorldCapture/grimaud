//! 把编译好的程序和 Chromium 组装成 Grimaud Spike.app。
//! 用法：cargo run --release --bin bundle -- <版本号> <输出目录>

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("只能在 Mac 上打包");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
fn main() {
    use cef::build_util::mac::{BundleInfo, bundle};

    let mut args = std::env::args().skip(1);
    let version = args.next().unwrap_or_else(|| "0.0.1".into());
    let output = std::path::PathBuf::from(args.next().unwrap_or_else(|| "dist".into()));
    let version = semver::Version::parse(&version).expect("版本号要像 0.0.1");
    std::fs::create_dir_all(&output).expect("建输出目录");
    let built = std::env::current_exe().expect("程序路径");
    let info = BundleInfo::new("grimaud-spike", "com.grimaud.spike", "Grimaud Spike", "zh_CN", version);
    let app = bundle(&output, built.parent().expect("编译目录"), "grimaud-spike", "helper", None, info).expect("打包");
    println!("{}", app.display());
}
