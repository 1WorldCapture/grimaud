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

Codex 始终使用 Responses。未单独设定推理强度的 Responses 连接直接访问服务商。其他请求通过[本机协议转换](../src/agent/bridge/mod.rs)注入推理参数或转换为 Chat Completions、Anthropic Messages、Gemini 流式接口。转换服务仅在本轮监听随机回环端口，使用一次性令牌，推理签名只在本轮内回传。

「测试模型」使用临时会话调用一次 `grimaud_probe` 并等待最终回复。测试不读取工作台数据，不执行应用操作，也不写入连接或密钥。「保存」只在本地校验并保存配置，不向服务商发送请求。密钥留空时保留原钥匙串条目。测试通过后再保存，才会将测试确认的工具能力写入配置。

`model.json` 保存连接和对话分配，不含密钥。旧版单连接在读取时转换，首次保存设置时写入新结构。已经使用 Responses 的配置可以沿用。其他旧协议的连接可直接改名保存，用于对话前需测试通过并保存。主对话和应用默认各自有独立的分配，未单独配置的应用跟随应用默认。移除应用时清除其分配。

旧对话、记忆和技能保留。切换连接后，下一轮会从空的模型上下文开始，即便两条连接的地址相同。同一连接内更换模型时沿用近期上下文。每个助手只保存最近使用的连接上下文。界面上的聊天记录继续保留，应用内记忆和技能仍可由该应用助手按需读取。

## Bot 的本地指令与技能

[Bot](../src/agent/bot.rs) 绑定应用、模型分配和本地目录。[运行时](../src/agent/runtime.rs) 接收当轮指令、工具和会话位置，交给 Codex App Server。工作台仍在主线程执行工具并处理授权。

正式运行时，主助手使用 `~/.grimaude/bots/main/`，应用助手使用 `~/.grimaude/bots/<应用 ID>/`。应用 ID 可在数据目录的 `apps.json` 中查看。指定 `--data` 时，所有助手只使用该测试目录下的 `bots/`。每个 Bot 的对话、模型上下文、笔记和技能都随这个目录保存。程序启动时不从旧目录复制数据。图标、网页快照、浏览器登录和工作台设置仍由应用数据目录管理。

每轮开始时，Grimaud 在内置指令之后追加本地 `AGENT.md` 和按路径排序的 `skills/*.md`、`skills/<技能名>/SKILL.md`。文件可选，保存后下一轮生效。只加载 UTF-8 普通文件，合计上限 64 KiB。文件内容会随请求发给所选模型服务，请勿写入凭证。目录中的文件无法注册额外工具。Codex 仍在临时目录中运行，避免加载本机其他项目的配置。

记忆工具使用的 `notes.md` 对应 `memory/notes.md`，`skills/` 直接对应这个 Bot 的技能目录。清空对话会保留这些文件。移除应用会删除对应的 Bot 目录，包括用户自行放入其中的文件。

## 一轮任务

1. [Agent::work](../src/agent/mod.rs) 在后台加载这个 Bot 的指令和技能，按角色和模型视觉能力选择工具。主助手只包含应用管理和自己的记忆工具。网页、桌面助手只获得各自的操作和记忆工具。
2. Tokio 后台任务为本轮创建临时工作目录和独立的 Codex 配置。子进程只接收必要的环境变量。禁用通用命令、看图、联网搜索、浏览器、插件和子助手等能力。启动时校验版本，使用 `experimentalApi`、`dynamicTools` 和 `experimentalRawEvents`。
3. 每轮用 `thread/start` 创建临时线程，按需用 `thread/inject_items` 装入本应用的历史，再发 `turn/start`。使用临时线程有两个原因。持久化的 Codex 日志会保存截图，且固定版本的 `thread/resume` 无法重新启用排序所需的原始事件。
4. 同一批 `item/tool/call` 请求可能乱序到达。按 `rawResponseItem/completed` 中的模型输出顺序和调用 ID 配对，核对线程、轮次和工具白名单。由 GPUI 主线程依次执行，每轮最多 80 次工具调用。继续沿用网页主机检查、桌面操作授权和换窗确认。工具返回的文字和图片在本轮内交给模型，界面只显示脱敏预览。
5. [Sewana 对话层](../src/agent/conversation.rs) 接收文字分片、完成消息及工具状态。停止时撤销等待中的授权、停止分派新操作，活动轮次发送 `turn/interrupt`。无响应时结束本轮子进程，已经发出的外部操作无法撤销。
6. `transcript.json` 保存界面历史。每个助手分别用 `codex/session.json` 保留近期问答及已完成的工具调用和结果摘要，按完整轮次裁剪，省略截图。清空对话会删除这两份历史与旧模型日志，保留记忆和技能。移除应用则连同其记忆和技能一起删除，保留共用的浏览器登录数据。

## 验证和升级

以下命令在 `native/` 下执行。SDK 脚本使用 uv 下载固定版本的依赖，另行验证官方客户端的线程恢复、图文回传、中断和会话删除。原生应用测试通过 [本地模拟服务](../test/responses.mjs) 发送 Responses 事件，覆盖打包后的 Rust 客户端和真实工具。两组测试都不需要正式模型密钥。

```sh
uv run --no-project test/codex_sdk_probe.py
cargo test --locked --no-default-features
cargo check --locked --no-default-features --features dox
./pack.sh
node test/home.mjs dist/Grimaud.app
node test/agent.mjs dist/Grimaud.app
node test/providers.mjs dist/Grimaud.app
```

桌面测试需要辅助功能和屏幕录制授权，会打开临时 TextEdit 文稿并切换到 Finder。具备条件后执行 `node test/desktop.mjs dist/Grimaud.app`。

动态工具和原始事件接口仍为实验性。升级前用 `codex app-server generate-json-schema --experimental --out <目录>` 对比协议，同步更新打包脚本、运行时版本检查和 SDK 验证脚本。核对实际模型请求里的工具清单，特别检查 V1 子助手、命令行和本地图片工具是否仍关闭。随包的许可证和声明来自 [Codex 0.177.4](https://github.com/openai/codex/tree/rust-v0.177.4)。
