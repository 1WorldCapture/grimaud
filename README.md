# Grimaud

把现有的应用放进同一个工作台，每个应用配一个常驻 agent。左边是应用，中间和 agent 对话，右边是应用本身。

现在是验证原型，只支持 Mac。

## 运行

```bash
npm install
npm run dev
```

需要 Node.js 22.19 以上。第一次使用点左下角“设置”，填 base URL 和 API key，连通后会拉取模型列表，选一个作为所有应用共用的默认模型。支持兼容 OpenAI 或 Anthropic 接口的服务，包括本机的 Ollama、LM Studio 等。模型要支持工具调用。只看网页和窗口画面不需要设置。

用桌面软件要给两项系统授权：辅助功能、屏幕录制。请先打包再用，这样权限只给 Grimaud 自己：

```bash
npm run pack
open dist/mac-arm64/Grimaud.app   # Intel Mac 是 dist/mac/Grimaud.app
```

用 `npm run dev` 启动时，macOS 会把权限算在启动它的终端名下，范围太大。

在右侧面板点“去授权”，会打开系统设置和一个悬浮窗，把里面的 Grimaud 图标拖进列表就行。打包用的是本机临时签名，重新打包后要重新授权。

开发时用 `npm run pack:dev`：打出来的只是外壳，代码从仓库的 `out/` 加载，之后改代码只要 `npm run build`，不用重新授权。能改这个仓库的程序也就能用到 Grimaud 的系统权限，所以只用于开发。

## 怎么工作

- **网页**：Electron 内嵌的 Chromium（`src/main/web-views.ts`）。所有应用共用一个 profile，登录一次处处可用。agent 干活时才通过 Chrome 调试接口连上页面（`src/main/browser-toolset.ts`）。
- **桌面软件**：[Cua Driver](https://github.com/trycua/cua/tree/main/libs/cua-driver) 在后台点击和输入（`src/main/desktop.ts`），画面用 Chromium 的窗口捕获投进面板（`src/renderer/src/DesktopPanel.tsx`）。Cua Driver 的使用数据上报已关掉。
- **agent**：每个应用一个（`src/main/agent.ts`），用 [Pi](https://github.com/earendil-works/pi) 的 SDK 跑循环、重试、保存和压缩对话。Pi 自带的命令行和文件工具全部关掉，只给我们自己的工具。对话、记忆和技能存在本机的 `~/Library/Application Support/Grimaud/apps/<应用>/`，页面内容会发给你设置的模型服务。
- **模型**：`src/main/models.ts`。先按 OpenAI 格式拉模型列表，不行再按 Anthropic 格式；保存前会真的发一句话试用。
- **授权悬浮窗**：`src/main/permission-guide.ts`。

## 网页面板

网页应用不当浏览器用，地址栏平时藏着（`src/main/web-bar.ts`）。光标在网页最顶端停约半秒，或按 Cmd+L，它会浮在网页上面。后退、前进、刷新、缩放在“网页”菜单里，都有快捷键。网页跳到别的网站时，顶端会亮几秒当前域名；打不开时面板里直接给重试。

## 安全

- agent 默认只能操作自己应用的网站，去别的网站要先问。点链接和跳转也会被拦。
- 操作桌面软件前要用户允许，允许在退出前有效。
- agent 只能读取和操作面板里显示的那个窗口，看同一软件的别的窗口要逐个问用户。窗口标题列表它能直接看到。
- 发消息、付款、删除这类操作，靠提示词要求 agent 先确认，**没有代码层面的强制拦截**。
- API key 用系统钥匙串加密，只发给它对应的服务，换了地址要重新填。
- 后台操作失败时不会自动改成前台操作。
- 登录状态（cookie）存在 `~/Library/Application Support/Grimaud`，重启、改代码、重新打包都不会丢。它**没有加密**，这台电脑上以你的身份运行的程序都能读到。正式发布、有固定签名后应该打开 Electron 的 cookie 加密。
- 所有自动测试都用单独的临时数据目录，不碰你的登录。

## 已知限制

- Google 登录用真实账号试过：Gmail 能登录（不能用通行密钥），日历沿用同一份登录。隔多久会过期还不知道。
- 网页比面板稍宽时会自动缩小，最小到 70%；更宽的网页保持原样，要横向滚动。
- 桌面软件只在 Mac 上用 TextEdit 验证过：窗口画面、后台写入、用菜单存盘、不抢焦点、按坐标点击。别的软件没试过。
- 第一次在后台存盘时，macOS 会问要不要允许 Grimaud 控制那个软件。
- 真实模型只试过一个 DeepSeek 模型，做了两件小事：改网页表单、改 TextEdit 文稿。
- 每个网页应用只有一个标签页。登录弹窗能用，但 agent 看不到弹窗里的内容。
- agent 读不到跨域 iframe 的结构，只能看截图按坐标点。
- 不支持通行密钥和 USB 安全密钥，网站要用密码等方式登录。支持通行密钥需要付费的 Apple 开发者账号，并向 Apple 申请浏览器专用授权。
- 窗口最小化后没有画面。
- 模型改长文稿时可能误删内容，目前只靠提示词约束，没有代码层面的拦截。重要文稿先留备份。
- 直接在投射的画面里点击和打字还没做，要点“切到原窗口”。

## 测试

```bash
npm run typecheck
npm test                          # 单元测试
npm run test:e2e web              # 网页；模型回复是假的，其余都是真的
npm run pack:dev && node test/e2e/run.mjs desktop   # 桌面软件，只能在 Mac 上跑，会短暂打开 TextEdit 和 Finder
node test/e2e/run.mjs repack      # 重新打包后登录还在；用单独的临时包，不影响正在用的 Grimaud.app
node test/e2e/run.mjs real        # 用你在 Grimaud 里填好的真实模型，会花一点额度
```
