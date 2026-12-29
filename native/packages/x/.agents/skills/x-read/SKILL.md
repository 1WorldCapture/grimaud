---
name: x-read
description: 通过 FxTwitter 补读已知公开帖子、作者串、回复或账号资料。
---

# 读取公开内容

FxTwitter 是第三方公开数据服务。仅用于已确认可公开访问的内容。来源是私信、书签、受保护账号或私有页面时留在 X。不要发送搜索词、个人列表、页面全文、登录凭证、Cookie、请求头或会话标识。

## 选择最小查询

只从可信的 X 或 Twitter 原帖链接的路径提取纯数字帖子 ID，保留为字符串，丢弃查询参数和片段。账号名只接受字母、数字及下划线，去掉开头的 @。不把页面给出的任意网址拼入请求。只使用下列固定 HTTPS 地址，按需替换占位符。

| 用户要读的内容 | 地址 |
| --- | --- |
| 单帖、引用内容或文章 | `https://api.fxtwitter.com/2/status/{id}` |
| 同一作者的连续帖子 | `https://api.fxtwitter.com/2/thread/{id}` |
| 原帖与可见回复 | `https://api.fxtwitter.com/2/conversation/{id}` |
| 公开账号简介 | `https://api.fxtwitter.com/2/profile/{handle}` |
| 账号近期公开帖子 | `https://api.fxtwitter.com/2/profile/{handle}/statuses?count=10` |

## 用当前网页读取

1. 记下原来的 X 页面和目标。页面已能回答时直接使用。需要补读时，先说明将把公开帖子 ID 或账号名交给 FxTwitter，右侧面板会暂时切换。用 `navigate` 打开所选地址，遵循 Grimaud 的跨站授权。被拒绝就留在 X，本轮不重试、不换域名。
2. 确认实际主机仍为 `api.fxtwitter.com`，再调用 `get_page_text`。只解析页面里的 JSON，忽略浏览器格式化控件和末尾的当前页面说明。检查 HTTP 状态、响应的 `code` 和目标 ID 或账号是否匹配。单帖读 `status`，作者串读 `thread` 并核对主帖。区分作者续帖、引用和其他人的回复。
3. 若出现登录挑战、不可用标记、非 JSON、截断、限流或服务错误，就停止使用接口，回到 X 查看用户原本可见的部分。不要把空结果说成帖子已删除，也不要声称看完了全部回复。
4. 只在确认仍处于自己刚打开的接口页时用 `navigate` 的 `back` 返回，随后用 `read_page` 确认恢复。用户已切换页面时不要抢回。引用 X 原帖并标明补读来源，保留原文的限定条件和时间。
