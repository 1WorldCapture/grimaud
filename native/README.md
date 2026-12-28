# Grimaud（原生版）

界面用 [GPUI](https://github.com/longbridge/gpui-kit)，网页用内嵌的 Chromium（CEF）。做到和 Electron 版功能对等之前，两版并存，互不影响。

## 目录

- `src/`：应用。`shell` 是整个窗口（`shell/dock` 是左边的应用栏，`dock` 是它的排列和分组），`web` 是网页面板，`chat` 是对话栏和主对话，`policy` 是网址规则，`field` 让系统和语音输入软件认得出输入框，`store` 存应用列表和布局，`agent/` 是每个应用的 agent 和它的工具（`agent/home` 是主对话的，用来添加应用；怎么添加写在 `agent/skills/add-app.md`，改做法改它就行），`desktop`、`desktop_panel`、`capture` 是桌面软件的后台操作和实时画面，`guide` 是授权悬浮窗
- `crates/gpui-web/`：把 Chromium 接进 GPUI。来自 [uxsoft/gpui-web](https://github.com/uxsoft/gpui-web) 246009e（Apache-2.0），我们自己维护；收进来时的原样是单独一个提交，之后的提交都是改动
- `test/`：在 Mac 上跑的检查，用临时数据和本机的测试网页

## 开发

```sh
# 不下载 Chromium，只看界面和跑单元测试，Linux 也能用
cargo test --no-default-features
cargo run --no-default-features -- --data /tmp/grimaud

# Mac 上打包，要先有 Apple Development 证书。第一次会下载约 500MB 的 Chromium
./pack.sh
node test/check.mjs dist/Grimaud.app
node test/agent.mjs dist/Grimaud.app
node test/dock.mjs dist/Grimaud.app
node test/home.mjs dist/Grimaud.app
node test/field.mjs dist/Grimaud.app     # 会短暂到前台
node test/desktop.mjs dist/Grimaud.app   # 要先给这个包两项系统授权
```

调试时一定要带 `--data`，否则用的是正式数据。

## 在 Apple 芯片的 Mac 上播放 H.264 和 AAC

在 Apple 芯片的 Mac 上，直接运行 `./pack.sh` 就会启用 H.264 和 AAC。Intel Mac 默认使用官方 CEF。

```sh
./pack.sh
node test/codecs.mjs dist/Grimaud.app
```

如需使用官方 CEF，可运行 `GRIMAUD_CEF_CODECS=0 ./pack.sh dist/official`。原有的 `GRIMAUD_CEF_CODECS=1` 仍可显式启用解码包。

编译时仍用官方 SDK。启用解码包时，`cef-codecs.sh` 从 [GodwinMix 的 CEF 154.0.34 发行页](https://github.com/psmux/godwinmix-cef/releases/tag/cef-154.0.34) 下载第三方运行库，把压缩包缓存在 `~/Library/Caches/grimaud/cef-codecs`。每次打包都核对 SHA-256、架构、CEF 版本和 Chromium 修订号，再沿用原有的钥匙串名称和签名流程。升级 CEF 时需要重新核对来源、版本和校验值。

播放测试需要本机有带 libx264 的 ffmpeg。它使用临时数据目录，生成一段带声音的 MP4，通过 Media Source Extensions 播放并检查画面和音频。测试不使用真实账号。

[发布方说明](https://github.com/psmux/godwinmix-cef#h264-and-aac-licensing)这个包不附带专利许可。对外分发前需要另行确认授权。

## 不能改的东西

- 应用标识 `com.grimaud.desktop` 和数据目录同名。改了用户就要重新登录、重新授权
- 签名要用固定的证书。登录信息的密钥存在钥匙串里，只有同一个团队签名的 Grimaud 才能不问用户直接读
- 登录信息的密钥是钥匙串里的“Grimaud Login Storage”。Chromium 把条目名写死成“Chromium Safe Storage”，会和别的 Chromium 类程序共用，所以打包时在 Chromium 的程序文件里换成我们自己的名字（`src/bin/bundle.rs`）。删掉这一项，新版里的登录就会失效
