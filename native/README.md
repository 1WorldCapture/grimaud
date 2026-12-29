# Grimaud（原生版）

界面用 [GPUI](https://github.com/longbridge/gpui-kit)，网页用内嵌的 Chromium（CEF）。做到和 Electron 版功能对等之前，两版并存，互不影响。

关于应用、Bot、共享运行时和后续分发方式的取舍，见 [Grimaud 的 Bot 与应用](docs/bots.md)。

要给已有的 X 网页 Bot 安装搜索、公开内容读取和起草发布技能，见 [X Package 手动安装说明](packages/x/README.md)。

## 目录

- `src/`：应用。`shell` 是整个窗口（`shell/dock` 是左边的应用栏，`dock` 是它的排列和分组），`web` 是网页面板，`chat` 是对话栏和主对话，`policy` 是网址规则，`field` 让系统和语音输入软件认得出输入框，`store` 存应用列表和布局，`agent/` 是每个应用的 agent 和它的工具（`agent/home` 是主对话的，用来添加应用；怎么添加写在 `agent/skills/add-app.md`，改做法改它就行），`desktop`、`desktop_panel`、`capture` 是桌面软件的后台操作和实时画面，`guide` 是授权悬浮窗
- `crates/gpui-web/`：把 Chromium 接进 GPUI。来自 [uxsoft/gpui-web](https://github.com/uxsoft/gpui-web) 246009e（Apache-2.0），我们自己维护；收进来时的原样是单独一个提交，之后的提交都是改动
- `test/`：在 Mac 上跑的检查，用临时数据和本机的测试网页

## 首页 Dashboard

启动时左侧保留主对话，右侧显示内置的 Dashboard。应用列表来自当前工作台，可搜索名称或域名、筛选网页和 Mac 软件、点击卡片切换应用。在首页按 Esc 先清除搜索，再按一次恢复全部应用类型。按 ⌘N 回到首页。查看和打开已添加的应用无需配置模型。

`src/mcp.rs` 用 rmcp 在进程内连接客户端和内置服务。宿主从 `list_apps` 的 `_meta.ui.resourceUri` 发现 `ui://grimaud/dashboard.html`，通过 `resources/read` 加载随包构建的界面。`src/dashboard.rs` 用独立的 CEF 配置承载 `mcp-apps/host.js`，由 AppBridge 和沙箱 iframe 中的 Dashboard 通信。应用只可调用 `list_apps` 和 `open_app`，未开放外部服务接入。图标通过工具结果的 `_meta` 传递，界面只收到网页域名，不接收完整网址和本地软件路径。

构建含 CEF 的版本需要 Node.js 20 以上。`./pack.sh` 自动安装锁定的依赖。直接运行 Cargo 前先执行 `npm ci --prefix mcp-apps --ignore-scripts`，构建脚本会将两个入口打包到 Cargo 输出目录。运行时无需 Node.js。关闭 CEF 的构建仍显示全宽主对话。

## 继续上次的网页

在 macOS 上，点主窗口的红色关闭按钮或按 `⌘W` 会隐藏 Grimaud。再点程序坞图标即可回到原来的工作台。按 `⌘Q` 才会退出，网页中未保存的编辑仍可能丢失。

重新启动后先显示首页，后台按最近使用顺序预加载最多三个有可恢复地址的网页应用。其他应用在点开时加载。恢复地址与添加应用时的首页分开保存，按 `⌘⇧H` 仍能回到原来的首页。恢复仅限同源网页，跳过表单提交结果、常见登录回调和带令牌的链接。预加载会向网站发出请求，但不会启动应用助手。

如果上次的页面快照可用，打开应用时会显示快照和「正在更新页面」。快照不能点击，真实网页载入并画出后即可操作。等待超过 15 秒可以重新加载或回到首页。快照可能包含邮件、聊天等私人内容。右键点击应用栏里的网页应用，取消勾选「保存页面快照」会删除已有快照并停止保存。地址和快照分别保存在本机应用目录的 `web-session.json` 和 `web-preview.jpg`，仅当前用户可读写，未另行加密。移除应用时一并删除，浏览器共享登录数据会保留。

## 设置

点击应用栏底部的齿轮或按 `⌘,`，在当前窗口打开设置。左侧可以搜索模型服务、系统权限和键盘快捷键，按回车打开首个匹配项。切换分类会保留正在填写的模型配置。按 Esc 每次只退一层。例如，在服务商编辑页搜索模型时，第一次按 Esc 清除搜索并保留表单，第二次放弃未保存的编辑并返回服务商列表，第三次回到工作台。左上角「返回应用」始终直接返回工作台。

1. 在「模型服务商」点击 OpenAI、Anthropic、Google Gemini、DeepSeek、Kimi Code、Moonshot、智谱、MiniMax 或 OpenRouter 卡片。内置服务商已预设地址和协议。Moonshot 和智谱均可选中国大陆或国际，智谱还可选标准 API 或 Coding Plan。点击已配置的卡片可管理连接，或从账号菜单添加其他账号。要接入自己的服务，请点「添加自定义服务商」，填写名称、Base URL 并选择协议。每个自定义连接单独显示一张卡片，名称须唯一。
2. 填写 API Key 后点击「获取模型」，也可以手动填写模型 ID。选择模型并确认看图能力后，可直接点「保存」。保存只做本地校验并写入配置，修改连接名称时无需重新填写密钥或测试。首个连接的所选模型会用于主对话和应用默认设置。需要检查连接时，点「测试模型」会请求模型调用一次测试工具并回复，可能产生少量 API 费用。测试结束后仍停留在表单，不会自动保存。
3. 「模型管理」中可以搜索、启用其他模型，或修正看图能力。停用正在使用的模型前，先在「对话模型」中更改分配。
4. 在「对话模型」分别选择主对话、应用默认和单个应用的模型。具有可选推理档位的模型会显示推理菜单。单独调整某个应用的推理会固定当前模型，选「跟随应用默认」可恢复继承。修改会立即保存，从下一轮对话开始生效。

## 对话

主对话和每个应用各有一个独立的 Sewana 会话。后台通过随包的 Codex App Server 运行模型循环，工具仍由 Grimaud 执行。详见 [Codex 接入与验证](docs/codex-agent.md)。`src/agent/conversation.rs` 把文本分片、工具执行和应用卡片转为 AG-UI 事件，交给 `sewana-ui` 的 `ThreadModel` 和 `sewana-store` 的 `Thread`。工具卡片展示操作摘要和工具返回的文字。展开后可滚动查看结果，失败时显示错误原因。

`src/chat.rs` 为每个会话创建一个 `sewana_ui::ChatView`，由组件渲染欢迎页、消息列表、流式 Markdown、工具卡片和输入框。工作台提供标题栏、应用卡片、设置入口、链接检查和 macOS 输入框辅助功能。组件通过 `ChatEvent` 发起发送、停止和授权操作。授权请求可能早于模型调用，所以单独显示在输入框上方，并按请求 ID 校验回答。

磁盘仍使用 `transcript.json` 保存完成的消息，每个 Bot 的 `codex/thread.json` 记录对应的原生 Thread 和模型连接，Codex 在共享目录管理会话历史。停止时丢弃未完成的回复。工具记录的可选字段 `result` 保存文字预览，最多取前 4096 个字符，省略截图，隐藏网址查询参数和常见密钥字段。这个过滤只作用于工具卡片，不能保证识别任意文本中的敏感内容。

打开旧对话时，`src/agent/tool_preview.rs` 从同一目录的 `session.json` 恢复可核对的工具返回值。用户消息必须在两边各出现一次，工具摘要和顺序一致，再按调用 ID 和工具名找返回值。缺少上下文或对应关系不明确时保留“历史”标记。打开时只在内存中恢复，随下次正常保存写入，不会重跑工具。

### 跟进 Sewana 升级

`sewana-core` 和 `sewana-store` 直接使用 crates.io 发布版，`sewana-ui` 通过 Cargo 路径依赖使用 [Sewana 0.2.0 源码](https://github.com/kfuangsung/sewana/tree/96c24717bea6f603a02ea61fe7616715f52a17d9/crates/sewana-ui)。三个版本均精确锁定，单独运行 `cargo update` 不会升级它们。当前 UI 只修改了 `src/chat_view.rs`，另有精简的清单和上游 MIT 许可证。

1. 准备当前版本和目标版本在 crates.io 发布的两份原始 `sewana-ui` 源码，分别设置目录变量 `OLD` 和 `NEW`。从 `native/` 执行下列命令，把本地改动合入临时目录。先核对第一条命令的输出。若除 `chat_view.rs` 外还有改动，需要逐个合并。
2. 检查合并冲突和上游新增的接口。优先使用上游已提供的功能，检查中文文案、链接处理、输入辅助功能、权限请求和工具卡片。确认后用临时目录的源码替换 `vendor/sewana-ui/src`，同步精简清单里的版本、依赖和许可证，更新本节的上游提交链接。
3. 在 `Cargo.toml` 同步调整三个精确版本，核对 GPUI 和 `crates/gpui-web` 的版本兼容性。运行 `cargo check --no-default-features` 更新锁文件并检查差异。再按下方开发命令跑单元测试、打包和助手、主对话、输入、CEF 与视频回归。

```sh
diff -qr "$OLD/src" vendor/sewana-ui/src
work=$(mktemp -d)
cp -R "$NEW/src" "$work/src"
git merge-file -p vendor/sewana-ui/src/chat_view.rs "$OLD/src/chat_view.rs" "$NEW/src/chat_view.rs" > "$work/src/chat_view.rs"
echo "$work/src"
```

## 开发

打包时需要 Codex CLI 0.177.4。默认从 PATH 查找，也可设置 `GRIMAUD_CODEX_BIN` 指向该版本的原生可执行文件。

在 `native/` 下用 rustup 运行命令，`rust-toolchain.toml` 指定 Rust 1.101.0。Sewana 0.2.0 要求 Rust 1.100 或更高版本。升级 GPUI 时同步检查应用和 `crates/gpui-web` 锁定的 `gpui-pre` 版本。

如果本机镜像还没有同步 Sewana 0.2.0，可以在 `native/` 下使用 `CARGO_HOME="$HOME/Library/Caches/grimaud/cargo-home" ./pack.sh`，用仓库外的独立缓存从 crates.io 获取依赖，保留全局镜像设置。

```sh
# 不下载 Chromium，只看界面和跑单元测试，Linux 也能用
cargo test --no-default-features
cargo run --no-default-features -- --data /tmp/grimaud

# Mac 上打包，要先有 Apple Development 证书。第一次会下载约 500MB 的 Chromium
./pack.sh
node test/check.mjs dist/Grimaud.app
node test/session.mjs dist/Grimaud.app
node test/settings.mjs dist/Grimaud.app
node test/agent.mjs dist/Grimaud.app
node test/threads.mjs dist/Grimaud.app
node test/x-package.mjs dist/Grimaud.app
node test/providers.mjs dist/Grimaud.app
node test/dock.mjs dist/Grimaud.app
node test/home.mjs dist/Grimaud.app
node test/dashboard.mjs dist/Grimaud.app
node test/field.mjs dist/Grimaud.app     # 会短暂到前台
node test/desktop.mjs dist/Grimaud.app   # 要先给这个包两项系统授权
```

`x-package.mjs` 复用 Node.js 集成测试框架，在临时目录用 Rust 安装 X Package，再通过真实 Codex App Server 和模拟模型检查跨站授权、读取公开帖子和返回 X。需要能访问 FxTwitter，无需登录个人账号。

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
