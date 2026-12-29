# X Package

这个包由仓库维护者手工编写，供原生版已有的 X 网页 Bot 使用。主助手不生成或安装包。`manifest.json` 列出本包的应用信息和文件，[指令](AGENTS.md) 由 Codex 按工作目录读取，三项技能按需载入。可以用 `$x-read` 等名称显式选择技能。

| 可以试着问 | Bot 的处理方式 |
| --- | --- |
| “在 X 找最近一周讨论这个项目的原帖，给我五条链接。” | [搜索与调研](.agents/skills/x-search/SKILL.md) 在 X 网页搜索、筛选和去重。 |
| “帮我读一下这条公开帖和作者的后续补充。” | [读取公开内容](.agents/skills/x-read/SKILL.md) 优先使用当前页，需要时借助 FxTwitter 补读。 |
| “帮我写一条简短的回复。” | [起草与发布](.agents/skills/x-publish/SKILL.md) 先在对话里给草稿，实际提交前再确认账号、对象和内容。 |

## 手动安装

X Package 只包含 JSON 和 Markdown。独立的 [Rust 安装器](../../tools/install-x/) 将指令和技能编译进可执行文件，查找应用、安装和使用都无需 Node.js。编译安装器也无需构建 Grimaud 或下载 Chromium。

先在 Grimaud 添加并打开 `https://x.com/`，然后在 `native/` 下列出已有的 X 应用。

```sh
cargo run --locked -p install-x -- --list
```

将下方的 `<应用ID>` 换成目标应用的 ID。

```sh
cargo run --locked -p install-x -- '<应用ID>'
```

安装器只向 `~/.grimaude/bots/<应用ID>/` 写入 `AGENTS.md` 和清单中的三个技能文件。重复安装会跳过内容相同的文件。遇到同名内容冲突时，安装器在写入前停止。已有对话、其他技能和站点授权保持原样。

如果 Grimaud 用 `--data` 启动，给查询和安装命令追加 `--data '<同一个测试目录>'`。移除包时先核对清单，只移走本次新增且未经个人修改的文件，保留安装前就存在的文件。

## 网页与公开数据

[Browser Use 官方技能](https://github.com/browser-use/browser-use/blob/fb2d8d0d31b2ad1203c291c9f304a53e833d360f/skills/browser-use/SKILL.md) 使用 CLI 和 CDP。本包参考它对公开数据读取和登录态交互的分工，使用 Grimaud 已有的网页工具，无需安装外部 CLI。

[FxTwitter 的搜索接口](https://docs.fxembed.com/api/twitter/operations/2search/) 在验证时不可用，关键词和账号搜索都在 X 内进行。补读公开内容时，Bot 会把公开帖子 ID 或账号名交给 [FxTwitter](https://api.fxtwitter.com/2/openapi.json)。当前没有后台 HTTP 工具，右侧面板会暂时打开接口页面，读完后返回 X。首次访问需按 Grimaud 的跨站提示授权，批准的主机会按应用保存。拒绝授权、服务不可用或涉及私密内容时，只使用 X 页面。

## 验证

在 `native/` 下运行安装测试。测试使用临时目录，核对清单与安装结果，并检查文件冲突、符号链接和重复安装。

```sh
cargo test --locked -p install-x
```

原生版的[联网集成测试](../../README.md)另行验证 Bot 加载技能、跨站授权和 FxTwitter 读取流程。
