# X Package

这个包由仓库维护者手工编写，供原生版已有的 X 网页 Bot 使用。主助手不生成或安装包。`manifest.json` 列出本包的应用信息和文件，安装后 Bot 在下一轮对话中加载 [指令](AGENT.md) 和三项技能。

| 可以试着问 | Bot 的处理方式 |
| --- | --- |
| “在 X 找最近一周讨论这个项目的原帖，给我五条链接。” | [搜索与调研](skills/x-search.md) 在 X 网页搜索、筛选和去重。 |
| “帮我读一下这条公开帖和作者的后续补充。” | [读取公开内容](skills/x-read.md) 优先使用当前页，需要时借助 FxTwitter 补读。 |
| “帮我写一条简短的回复。” | [起草与发布](skills/x-publish.md) 先在对话里给草稿，实际提交前再确认账号、对象和内容。 |

## 手动安装

在 `native/` 下执行以下命令。先确认 Grimaud 已添加并打开过 `https://x.com/`。在 macOS 上可用下列命令列出本机已有的 X 应用及其 ID。

```sh
node -e 'for (const a of require(process.argv[1])) if (a.kind === "web" && new URL(a.url).origin === "https://x.com") console.log(a.id, a.name)' \
  "$HOME/Library/Application Support/com.grimaud.desktop/apps.json"
```

将下方的 `<应用ID>` 换成目标应用的 ID。

```sh
node packages/x/install.mjs '<应用ID>'
```

安装脚本只向 `~/.grimaude/bots/<应用ID>/` 写入 `AGENT.md` 和清单中的三个技能文件。重复安装会跳过内容相同的文件。遇到同名内容冲突或指令与技能合计超过 64 KiB 时，脚本在写入前停止。已有对话、其他技能和站点授权保持原样。

如果 Grimaud 用 `--data` 启动，给安装命令追加 `--data '<同一个测试目录>'`，脚本会在该目录内查找应用和 Bot。移除包时先核对清单，只移走本次新增且未经个人修改的文件，保留安装前就存在的文件。

## 网页与公开数据

[Browser Use 官方技能](https://github.com/browser-use/browser-use/blob/fb2d8d0d31b2ad1203c291c9f304a53e833d360f/skills/browser-use/SKILL.md) 使用 CLI 和 CDP。本包参考它对公开数据读取和登录态交互的分工，使用 Grimaud 已有的网页工具，无需安装外部 CLI。

[FxTwitter 的搜索接口](https://docs.fxembed.com/api/twitter/operations/2search/) 在验证时不可用，关键词和账号搜索都在 X 内进行。补读公开内容时，Bot 会把公开帖子 ID 或账号名交给 [FxTwitter](https://api.fxtwitter.com/2/openapi.json)。当前没有后台 HTTP 工具，右侧面板会暂时打开接口页面，读完后返回 X。首次访问需按 Grimaud 的跨站提示授权，批准的主机会按应用保存。拒绝授权、服务不可用或涉及私密内容时，只使用 X 页面。

## 验证

在 `native/` 下运行离线安装检查。传入打包后的应用路径可追加联网检查。

```sh
node test/x-package.mjs
node test/x-package.mjs dist/Grimaud.app
```

联网检查使用独立临时数据、真实 Codex App Server 和本地模拟模型，验证指令加载、拒绝和同意跨站访问、读取真实公开帖子以及返回 X。它不登录个人账号、不发布内容，也不评估真实模型的自主判断。
