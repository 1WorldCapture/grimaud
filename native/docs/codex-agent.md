# 原生助手的 Codex 接入

主助手、网页助手和桌面助手共用 [Rust 客户端](../src/agent/codex.rs)。正式应用通过标准输入输出调用随包签名的 [Codex App Server](https://developers.openai.com/codex/app-server/)。[官方 Python SDK](https://developers.openai.com/codex/sdk/) 用来独立验证同一版本的协议。用户运行应用无需安装 Python、Node.js 或全局 Codex。

## 模型与旧数据

服务须提供模型列表和流式 Responses API。模型设置先拉取列表，再由 App Server 发一条“回复 OK”的试用请求。成功后保存配置，API key 继续使用系统钥匙串。旧模型设置仍可打开，需重新试用。仅提供 Chat Completions 或 Anthropic Messages 的端点无法使用。

旧对话、记忆和技能保留。旧版的模型日志只用于恢复缺失的工具卡片预览，不会自动发给新的服务。切换 Base URL 后从空的模型上下文开始。同一 Base URL 下更换模型时沿用已有上下文。应用内保存的记忆和技能仍可由该应用助手按需读取。

## 一轮任务

1. [Agent::work](../src/agent/mod.rs) 选择当前角色的工具，按模型视觉能力过滤。主助手只包含应用管理和自己的记忆工具。网页、桌面助手只获得各自的操作和记忆工具。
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
```

桌面测试需要辅助功能和屏幕录制授权，会打开临时 TextEdit 文稿并切换到 Finder。具备条件后执行 `node test/desktop.mjs dist/Grimaud.app`。

动态工具和原始事件接口仍为实验性。升级前用 `codex app-server generate-json-schema --experimental --out <目录>` 对比协议，同步更新打包脚本、运行时版本检查和 SDK 验证脚本。核对实际模型请求里的工具清单，特别检查 V1 子助手、命令行和本地图片工具是否仍关闭。随包的许可证和声明来自 [Codex 0.177.4](https://github.com/openai/codex/tree/rust-v0.177.4)。
