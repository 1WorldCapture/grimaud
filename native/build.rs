fn main() {
    // Cua Driver 用到 Swift 的并发库，系统自带，但要告诉程序去哪里找
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,/usr/lib/swift");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
