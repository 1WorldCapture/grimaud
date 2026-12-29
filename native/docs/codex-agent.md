# 原生助手的 Codex 接入

主助手、网页助手和桌面助手共用 [Rust 客户端](../src/agent/codex.rs)。正式应用通过标准输入输出调用随包签名的 [Codex App Server](https://developers.openai.com/codex/app-server/)。[官方 Python SDK](https://developers.openai.com/codex/sdk/) 用来独立验证同一版本的协议。用户运行应用无需安装 Python、Node.js 或全局 Codex。

## 模型与旧数据

[模型服务商](../src/agent/models/catalog.rs) 按地区分别指定接口和目录 ID。Kimi Code 的订阅和 Moonshot 开放平台的 API 账号分别添加。每条连接拥有独立 ID 和钥匙串条目。切换地区会清空待提交的密钥和模型列表。已有连接只允许更新名称、模型和密钥，更改地区、地址或协议需要添加新连接。

| 服务 | 中国大陆 | 国际 |
| --- | --- | --- |
| Moonshot | `moonshotai-cn` · api.moonshot.cn/v1 | `moonshotai` · api.moonshot.ai/v1 |
| 智谱 GLM | `zhipuai` · open.bigmodel.cn/api/paas/v4 | `zai` · api.z.ai/api/paas/v4 |
| 智谱 Coding Plan | `zhipuai-coding-plan` · open.bigmodel.cn/api/v1 | `zai-coding-plan` · api.z.ai/api/v1 |
| Kimi Code | `kimi-code-plan-cn` · api.kimi.com/coding/v1 | `kimi-code-plan-global` · api.kimi.ai/coding/v1 |
| MiniMax | `minimax-cn` · api.minimax.cn/v1 | `minimax` · api.minimax.io/v1 |

目录设计参考 [ORCA 的服务商目录](https://github.com/Nethyric/orca/blob/main/src/core/catalog.js)。优先查询服务商的 `/models`，按对应地区的 [Models.dev](https://models.dev/) 快照补充上下文、视觉、工具和推理档位。服务商无法列举模型时，内置连接可使用离线目录。认证失败会提示检查密钥。自定义连接可以手填模型 ID，同名模型的目录记录一致时才补充能力。目录不提供请求地址，也不会收到用户的密钥。开发者可在 `native/` 执行 `node vendor/models-dev/update.mjs` 更新裁剪后的快照，或传入本地 api.json 路径。提交前检查目录差异和地区测试。

Codex 始终使用 Responses。共享的[本机协议转换服务](../src/agent/bridge/mod.rs)监听随机回环端口，按进程令牌、Thread 和 Turn 核对请求，再发给本轮指定的模型连接。服务商密钥保留在 Grimaud，子进程只收到本机服务的随机令牌。服务支持 Responses、Chat Completions、Anthropic Messages 和 Gemini，推理签名限本轮使用。

「测试模型」使用临时会话调用一次 `grimaud_probe` 并等待最终回复。测试不读取工作台数据，不执行应用操作，也不写入连接或密钥。「保存」只在本地校验并保存配置，不向服务商发送请求。密钥留空时保留原钥匙串条目。测试通过后再保存，才会将测试确认的工具能力写入配置。

`model.json` 保存连接和对话分配，不含密钥。旧版单连接在读取时转换，首次保存设置时写入新结构。已经使用 Responses 的配置可以沿用。其他旧协议的连接可直接改名保存，用于对话前需测试通过并保存。主对话和应用默认各自有独立的分配，未单独配置的应用跟随应用默认。移除应用时清除其分配。

旧对话、记忆和技能保留。切换连接后，下一轮会从空的模型上下文开始，即便两条连接的地址相同。同一连接内更换模型时沿用近期上下文。每个助手只保存最近使用的连接上下文。界面上的聊天记录继续保留，应用内记忆和技能仍可由该应用助手按需读取。

## 共享进程与独立会话

[运行时](../src/agent/codex/server.rs)按需启动一个 Codex App Server。正式环境的 `CODEX_HOME` 是 `~/.grimaude/codex/`。主助手的工作目录是 `~/.grimaude/bots/main/`，应用助手使用 `~/.grimaude/bots/<应用 ID>/`。使用 `--data` 时，上述目录都位于独立数据目录内。

每个 Bot 将工作目录作为 `cwd`。首次通过 `thread/start` 创建持久化会话，`codex/thread.json` 只记录 Thread ID 和模型连接标识。已加载的会话直接使用 `turn/start` 发送消息。进程重启或会话卸载后，先用 `thread/read` 核对目录和 ID，再通过 `thread/resume` 接续。Codex 保存会话、工具结果和上下文。工作台用 `transcript.json` 展示聊天记录和操作卡片。旧版本的界面记录仍然可见，升级时旧模型缓存不会导入新 Thread。

## 原生技能

- 在工作目录的 `AGENTS.md` 写长期指令。旧的 `AGENT.md` 是备用文件名。技能放在 `.agents/skills/<名称>/SKILL.md`，开头使用带 `name` 和 `description` 的 YAML 元数据。
- 每轮开始前调用 `skills/list`，为当前目录指定 `forceReload`，让 Codex 刷新技能目录。默认提供名称、描述和路径，正文按需载入。用 `$技能名` 显式调用时，Codex 将选中技能的内容加入会话。模型也可以通过受限的 `memory_read` 读取当前助手技能目录中的 Markdown 文件。旧 `skills/*.md` 仍可通过记忆工具访问。
- 主助手的添加应用技能仅在主助手目录缺少该文件时写入。X Package 使用[独立的 Rust 安装器](../packages/x/README.md)。技能无法改变宿主授权的工具清单。

## Web Bot 与 Agent Browser

共享 App Server 默认关闭 Shell。网页助手在创建和恢复 Thread 时启用 Codex 原生的 `exec_command` 和 `write_stdin`。主助手、桌面助手和模型连接测试沿用关闭状态。命令由 Codex 执行，计入每轮操作次数，执行状态和输出摘要显示在操作卡片中。

网页助手用 Bot 工作目录作为命令的初始目录和 `HOME`，使用 `workspace-write` 沙箱，可联网，无逐条命令确认。命令可以读取工作目录以外的文件，Shell 发起的网络请求也不经过网页面板的站点授权。只在可信环境中试用。Grimaud 不向命令环境传递模型转发令牌。

[打包脚本](../agent-browser.sh)从官方 npm 发布包提取 [Agent Browser 0.45.1](https://github.com/vercel-labs/agent-browser/releases/tag/v0.45.1) 的 macOS 原生 CLI 和配套操作指南。打包时按架构校验 SHA-256，核对仓库中的 [官方 Skill](../vendor/agent-browser/SKILL.md) 与同版本发布包完全相同，并签名。升级时同步更新版本号、三个校验值、Skill 和许可证。用户无需全局安装 CLI、Node.js 或 Chrome。

启动 Grimaud 和新增应用时会把官方 Skill 补到每个 Web Bot 的 `.agents/skills/agent-browser/SKILL.md`，已有同名文件保留。主助手与桌面助手不安装。Codex 原生发现技能后，网页助手可用 `agent-browser skills get core` 读取与 CLI 匹配的操作指南。交互从 `agent-browser snapshot -i` 开始，无需传入端口、会话名或 Provider。应用专用技能仍可使用原有工具，两套工具的元素编号各自独立。

[页面连接](../src/agent/browser.rs)通过每个 Web Bot 私有的临时目录配置 `browser.provider`，只向 CLI 提供当前 WebView 的连接。CEF 的全局远程调试保持关闭。每轮使用一个随机路径的本地 WebSocket，转发页面 DevTools 命令、响应和事件。宿主对页面访问和跨站导航沿用站点检查。弹窗和其他应用的页面不参与目标选择。结束或取消时关闭本轮连接，保留面板和原登录状态。下一轮重新获取元素编号。

### 验证网页绑定

在 macOS 打包后运行 `node test/agent-browser.mjs dist/Grimaud.app`。可将旧版应用路径作为第二个参数验证 Thread 升级。测试用独立临时目录、内存密钥、本地测试站和模拟模型，实际运行 Codex App Server、Shell、随包 CLI 和 CEF。两个 Web Bot 并发读取快照、填写并点击，测试核对每个面板的输入值、点击次数、页面 ID 和测试登录态，再检查重连、导航和拒绝跨站请求。

## 工具、停止与清理

1. App Server 的单个读取循环按请求 ID 分发回复，按 Thread ID 分发事件。各 Bot 再核对 Turn ID 和工具权限。网页、桌面和应用管理工具继续在 GPUI 主线程执行。
2. 0.177.4 恢复 Thread 后不再提供原始响应事件。本机转换服务在转发模型响应时记录函数调用的顺序，按调用 ID 配对可能乱序抵达的工具请求。每轮最多 80 次操作。
3. 截图工具只向 Codex 返回本轮随机标记。本机转换服务仅在送往视觉模型的工具结果中还原图片，本轮结束或取消时清除内存中的映射。Codex 的会话日志可能包含工具参数、网页文字和模型描述的图片内容。工作台的网页预览快照另行管理。
4. 停止使用 `turn/interrupt`，不关闭共享进程。清空对话或移除应用时用 `thread/delete` 删除对应会话。清空保留指令、技能和记忆，移除应用会删除整个 Bot 工作目录。两种操作都保留共用的浏览器登录数据。

## 验证和升级

以下命令在 `native/` 下执行。SDK 脚本使用 uv 下载固定版本的依赖，另行验证官方客户端的线程恢复、图文回传、中断和会话删除。原生应用测试通过 [本地模拟服务](../test/responses.mjs) 发送 Responses 事件，覆盖打包后的 Rust 客户端和真实工具。两组测试都不需要正式模型密钥。

```sh
uv run --no-project test/codex_sdk_probe.py
cargo test --locked --no-default-features
cargo check --locked --no-default-features --features dox
./pack.sh
node test/home.mjs dist/Grimaud.app
node test/agent.mjs dist/Grimaud.app
node test/threads.mjs dist/Grimaud.app
node test/providers.mjs dist/Grimaud.app
```

可运行 `TEST_AGENT_BROWSER=1 node test/threads.mjs dist/Grimaud.app` 验证恢复 Thread 后可以调用随包 CLI。

桌面测试需要辅助功能和屏幕录制授权，会打开临时 TextEdit 文稿并切换到 Finder。具备条件后执行 `node test/desktop.mjs dist/Grimaud.app`。

动态工具接口仍为实验性。升级时还要验证回环请求的 Thread 和 Turn 标识。升级前用 `codex app-server generate-json-schema --experimental --out <目录>` 对比协议，同步更新打包脚本、运行时版本检查和 SDK 验证脚本。核对实际模型请求里的工具清单，检查 Shell 是否只对网页助手开放，以及 V1 子助手和本地图片工具是否仍关闭。随包的许可证和声明来自 [Codex 0.177.4](https://github.com/openai/codex/tree/rust-v0.177.4)。
