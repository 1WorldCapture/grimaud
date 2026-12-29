# Grimaud 项目指南

## 先确认要改哪套实现

仓库同时维护两个同名的 macOS 应用。处理当前原生工作台、网页播放或本机安装时，从 `native/` 开始。用户明确提到 Electron、React 或原型时，再看根目录的 `src/`。两套实现的构建产物都叫 `Grimaud.app`，安装前核对应用标识。

| 范围 | 入口和职责 |
| --- | --- |
| 原生界面 | `native/src/main.rs` 启动应用，`shell.rs` 组织工作台，`shell/dock.rs` 和 `dock.rs` 管理应用栏，`store.rs` 保存应用和布局 |
| 原生网页 | `native/src/web.rs` 管理面板，`page_fit.rs` 计算缩放，`native/crates/gpui-web/` 连接 GPUI 和 CEF |
| 原生桌面软件 | `native/src/desktop.rs` 和 `capture.rs` 负责后台操作与画面捕获，`desktop_panel.rs` 展示窗口，`guide.rs` 引导系统授权 |
| 原生助手 | `native/src/agent/` 管理模型、工具、会话与记忆。主对话管理应用，各应用的助手负责操作自己的页面或窗口 |
| Electron 原型 | `src/main/` 管理应用和工具，`src/preload/` 暴露接口，`src/shared/` 定义通信类型，`src/renderer/` 渲染界面 |

## 修改时保留的行为

- 主对话添加应用的操作说明在 `native/src/agent/skills/add-app.md`，由 `prompt.rs` 在编译时引入。添加应用的工具定义和执行逻辑在 `agent/home.rs`，由 `agent/mod.rs` 按助手类型选择工具，`agent/codex.rs` 向 Codex App Server 注册工具并按模型输出顺序转发调用。不要把应用操作工具暴露给主对话。
- 原生助手的模型循环在后台线程运行，网页操作回到主线程串行执行。新增工具沿用现有请求和取消机制，不启用 Codex 自带的命令行或通用文件工具。打包时需要 Codex CLI 0.177.4，变更版本先看 `native/docs/codex-agent.md`。
- 网页权限由 `native/src/policy.rs` 和 `agent/page.rs` 共同处理。修改导航时同时验证直接打开网址、点击链接和跳转。用户在地址栏打开其他主机时，只放行这次导航。助手读取或操作页面前仍需检查权限，用户批准的额外主机按应用保存。桌面操作的同意仅在本次运行有效，切到其他窗口另行询问。
- 工作台移除应用时会清理该应用的对话、记忆和技能。浏览器登录数据由网页应用共享，删除单个应用时不能顺带清空浏览器目录。
- 原生版的应用标识和数据目录名都是 `com.grimaud.desktop`。打包时在 `native/src/bin/bundle.rs` 中设置独立的 `Grimaud Login Storage` 钥匙串条目。变更签名、打包顺序或 CEF 时要验证旧登录能否继续使用。Electron 原型的标识是 `com.grimaud.app`。

## 启动与调试

下列原生版命令均在 `native/` 下执行。只调界面时可以跳过 CEF。需要网页时运行打包后的应用，使用独立数据目录启动新实例。

```sh
cargo run --no-default-features -- --data "$(mktemp -d)"
```

```sh
./pack.sh
open -n dist/Grimaud.app --args --data "$(mktemp -d)"
```

不传 `--data` 会使用正式数据。测试控制口 `--control` 只能搭配独立的 `--data` 目录，不能指向正式资料。测试默认用内存密钥，`--keychain` 会访问真实钥匙串。自动化测试使用 `test/lib.mjs` 的 `openApp` 和 `app.quit()` 管理自己的进程，手动调试用 `⌘Q` 退出测试实例。

编译使用官方 CEF SDK。Apple 芯片 Mac 默认在打包时替换为带 H.264 和 AAC 的运行库，再处理钥匙串名称和签名。升级 CEF 时同步核对 `cef-codecs.sh` 的下载来源、SHA-256、架构与修订号。用 `GRIMAUD_CEF_CODECS=0 ./pack.sh dist/official` 构建官方运行库对照包。

## 按改动验证

Linux CI 运行原生版的以下两条命令。它们不覆盖 macOS 打包、系统授权或实际视频播放。

```sh
cargo test --locked --no-default-features
cargo check --locked --no-default-features --features dox
```

在 Mac 上重新打包后，按改动选择集成测试。除钥匙串测试外，命令格式为 `node test/脚本名.mjs dist/Grimaud.app`。

| 改动 | 测试脚本和前提 |
| --- | --- |
| 网页、布局、弹窗、登录保留 | `check.mjs` |
| 模型、工具权限、停止与恢复 | `agent.mjs`，使用本地模拟模型 |
| 主对话添加应用、应用栏 | `home.mjs`、`dock.mjs` |
| CEF 或视频解码 | `codecs.mjs`，需要带 libx264 的 ffmpeg，检查分段播放、像素和音频采样 |
| 输入焦点、桌面操作 | `field.mjs` 会短暂到前台。运行 `desktop.mjs` 前确认辅助功能和屏幕录制已授权，它会打开 TextEdit 和 Finder |
| 签名和登录密钥 | `node test/keychain.mjs <旧包> <新包>`，使用同一签名身份、CDHash 不同的两个构建产物，可能触发系统密码框 |

Electron 的命令在仓库根目录执行。用 `npm ci` 安装依赖，`npm run dev` 启动，`npm run typecheck` 和 `npm test` 对应 CI。改网页操作时运行 `npm run test:e2e web`。Electron 使用 `test/e2e/fake-model.mjs`，原生版通过 `native/test/responses.mjs` 模拟 Responses API。

## Handcraft

<!-- Human-maintained. Do not edit in agents-md skill updates. -->
