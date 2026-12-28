# 原生外壳小样（GPUI + CEF）

只为回答一个问题：Grimaud 的外壳要不要从 Electron 换成原生界面。不是产品代码，不合并到 main。

- 界面：[GPUI](https://www.gpui.rs) + [GPUI Kit](https://github.com/longbridge/gpui-kit)（Apache-2.0）
- 网页：[gpui-web](https://github.com/uxsoft/gpui-web)（Apache-2.0，锁定提交 246009e），把 CEF 154 接进 GPUI。上游关掉了 Chromium 沙盒，`vendor.sh` 取源码时用 `patches/` 里的补丁打开。网页在 GPUI 下面的一层，GPUI 在上面留洞，所以界面可以浮在网页上
- 没有接 agent 和桌面软件

## 打包和运行（只支持 Mac）

需要 Rust、cmake、ninja、Xcode。第一次会下载约 500MB 的 Chromium。国内的 crates 镜像可能还没同步到需要的版本，可以单独设一个 `CARGO_HOME` 走官方源。

```bash
./pack.sh 0.0.1 dist
open dist/grimaud-spike.app
```

数据在 `~/Library/Application Support/Grimaud Spike`，应用标识是 `com.grimaud.spike`，都和正式的 Grimaud 分开。

## 测试

```bash
./pack.sh 0.0.1 dist/a && ./pack.sh 0.0.2 dist/b
node test/check.mjs dist/a/grimaud-spike.app dist/b/grimaud-spike.app   # 登录保留、地址栏、中文输入
node test/perf.mjs dist/a/grimaud-spike.app <Grimaud.app>               # 和 Electron 版比性能，会反复弹窗口
GPUI_WEB_MODE=windowed node test/check.mjs dist/a/grimaud-spike.app dist/b/grimaud-spike.app   # 同样的检查，换成网页直接显示
node test/guard.mjs                                                       # 演习：不开窗口，看有人用电脑时会不会停
node test/pages.mjs dist/a/grimaud-spike.app                             # 网页的内存和 CPU 花在哪个进程，约 6 分钟，窗口在后台开
node test/compare.mjs dist/a/grimaud-spike.app <Grimaud.app>            # 同样的网页分进程比，并确认网页真的在动，约 18 分钟
```

会弹窗口的测试只在键盘鼠标空闲 5 分钟后才开始，一有人用电脑就整个停下，并关掉自己打开的窗口。

测试只访问本机测试网页，性能测试另外打开三个公开网页，都不碰 Google。自动测试通过控制口操作（`--control 端口`，只听本机，平时不开）。

## 已知的安全欠账

- cookie 用的是固定的假钥匙串密钥，等于没有加密。正式发布、有固定签名后要改。
