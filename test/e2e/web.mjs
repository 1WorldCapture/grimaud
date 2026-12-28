import assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { lastText, say, startFakeModel, tool } from "./fake-model.mjs";
import { idle, inPage, launch, send, until } from "./harness.mjs";

const page = (title, body) => `<!doctype html><meta charset="utf-8"><title>${title}</title><body>${body}</body>`;

export async function startSite() {
  const seen = [];
  const server = createServer((request, response) => {
    const url = new URL(request.url, "http://site");
    seen.push(url.pathname + url.search);
    const user = /user=(\w+)/.exec(request.headers.cookie ?? "")?.[1];
    const html = (body, headers = {}) => response.writeHead(200, { "content-type": "text/html", ...headers }).end(body);
    if (url.pathname === "/login") return html(page("登录", "已登录"), { "set-cookie": "user=demo; Max-Age=86400; Path=/" });
    // 像 Google 日历：顶部有最小宽度，横向滚动条又藏掉了
    if (url.pathname === "/wide") {
      return html(page("宽", `<style>html,body{margin:0;overflow:hidden}header{display:flex;justify-content:space-between;min-width:1000px}</style>
        <header><b>日历</b><button id="avatar" onclick="document.title='点到头像'">头像</button></header>`));
    }
    if (url.pathname === "/done") return html(page("完成", `收到 ${url.searchParams.get("q")}`));
    const other = `http://localhost:${server.address().port}/other`;
    html(
      page(
        url.pathname,
        `<h1>${user ? `你好 ${user}` : "未登录"}</h1>
         <form action="/done"><label>内容 <input name="q"></label>
         <select aria-label="分类"><option>工作</option><option>私人</option></select></form>
         <button onclick="document.title='点到了'">点我</button><a href="${other}">别的网站</a>`,
      ),
    );
  });
  await new Promise((resolve) => server.listen(0, resolve));
  return { base: `http://127.0.0.1:${server.address().port}`, port: server.address().port, seen, close: () => server.close() };
}

export async function addWeb(ui, url, name) {
  await ui.locator(".dock-add").click();
  await ui.getByLabel("网址", { exact: true }).last().fill(url);
  await ui.getByLabel("名称（可不填）").fill(name);
  await ui.locator("dialog button.primary").click();
  await ui.locator("dialog").waitFor({ state: "detached" });
}

const ref = (body, pattern) => {
  const line = lastText(body).split("\n").find((text) => pattern.test(text));
  assert.ok(line, `页面结构里没有 ${pattern}：\n${lastText(body)}`);
  return /\[(ref_\d+)\]/.exec(line)[1];
};

export async function run(shots) {
  const model = await startFakeModel();
  const site = await startSite();
  let { app, ui, data } = await launch();
  try {
    // 设置模型：密钥不对时说清楚，填对后拉到列表，选一个并保存
    await ui.getByRole("button", { name: "设置" }).click();
    await ui.getByLabel("Base URL").fill(model.url);
    await ui.getByLabel("API key").fill("wrong");
    await ui.getByRole("button", { name: "连接并拉取模型" }).click();
    await ui.getByRole("alert").filter({ hasText: "API key 不对" }).waitFor();
    await ui.getByLabel("API key").fill("test-key");
    await ui.getByRole("button", { name: "连接并拉取模型" }).click();
    await ui.getByLabel(/默认模型/).selectOption("see-all");
    assert.ok(await ui.getByLabel(/能看图/).isChecked(), "自动认出能看图");
    if (shots) await ui.screenshot({ path: `${shots}/settings.png` });
    await ui.getByRole("button", { name: "试用并保存" }).click();
    await ui.locator("dialog").waitFor({ state: "detached" });
    assert.equal((await ui.evaluate(() => window.grimaud.modelSettings())).modelId, "see-all");
    console.log("✓ 填 base URL 和密钥，拉取模型并选默认模型");

    await ui.getByRole("main").getByRole("button", { name: "添加应用" }).click();
    await ui.getByLabel("网址", { exact: true }).fill(`${site.base}/mail`);
    await ui.getByLabel("名称（可不填）").fill("邮箱");
    await ui.locator("dialog button.primary").click();
    await until(() => inPage(app, "/mail", "document.body.innerText.includes('未登录')"), "第一个应用打开");
    assert.equal(await inPage(app, "/mail", "typeof PublicKeyCredential"), "undefined", "网页知道这里不支持通行密钥");

    // 在一个应用里登录，另一个应用打开时就已经登录
    await inPage(app, "/mail", `location.href = "${site.base}/login"`);
    await until(() => inPage(app, "/login", "true"), "登录页");
    await addWeb(ui, `${site.base}/calendar`, "日历");
    await until(() => inPage(app, "/calendar", "document.body.innerText.includes('你好 demo')"), "日历沿用登录");
    console.log("✓ 所有应用共用登录");

    // agent 操作日历，用户同时切到邮箱
    model.play([
      [tool("memory_list"), tool("read_page", {})],
      (body) => [tool("click", { ref: ref(body, /button "点我"/) }), tool("screenshot")],
      (body) => {
        assert.match(lastText(body), /点到了/, "点击生效，状态里有新标题");
        assert.ok(JSON.stringify(body.messages.at(-1)).includes("data:image/jpeg;base64,"), "有截图");
        return [tool("read_page", { interactive_only: true })];
      },
      (body) => [
        tool("fill_field", { ref: ref(body, /combobox|PopUpButton/), value: "私人" }),
        tool("click", { ref: ref(body, /textbox/) }),
        tool("type_text", { text: "旧内容" }),
        tool("press_key", { keys: "ctrl+a" }),
        tool("type_text", { text: "你好世界" }),
        tool("press_key", { keys: "Return" }),
      ],
      (body) => {
        assert.match(lastText(body), /\/done\?q=/, "回车提交了表单");
        return [tool("get_page_text")];
      },
      (body) => {
        assert.match(lastText(body), /收到 你好世界/, "全选后替换了旧内容");
        return [tool("memory_write", { path: "skills/submit.md", content: "先填内容再回车" })];
      },
      [say("提交好了")],
    ]);
    await send(ui, "帮我提交");
    await ui.locator(".dock-app", { hasText: "邮箱" }).click();
    await until(() => model.requests.length >= 7, "agent 在后台做完", 60_000);
    await ui.locator(".dock-app", { hasText: "日历" }).click();
    await ui.locator(".message.agent", { hasText: "提交好了" }).waitFor();
    await idle(ui);
    if (shots) await ui.screenshot({ path: `${shots}/web.png` });
    model.check();
    const offered = model.requests[0].tools.map((item) => item.function.name);
    assert.ok(!offered.some((name) => ["bash", "read", "write", "edit"].includes(name)), "Pi 自带的命令行和文件工具没有开");
    console.log("✓ agent 在没被选中的网页里完成读取、点击、填写、按键和截图");

    // 越界：点链接被拦下，直接打开要先问用户
    model.play([
      [tool("navigate", { url: `${site.base}/calendar` }), tool("read_page")],
      (body) => [tool("click", { ref: ref(body, /link "别的网站"/) })],
      (body) => {
        assert.match(lastText(body), /已拦下/, "告诉 agent 跳转被拦");
        return [tool("navigate", { url: `http://localhost:${site.port}/other` })];
      },
      (body) => {
        assert.match(lastText(body), /用户没有允许/);
        return [tool("navigate", { url: "javascript:document.title='坏'" })];
      },
      (body) => {
        assert.match(lastText(body), /只能打开/);
        return [say("好的，不去那个网站")];
      },
    ]);
    await send(ui, "去别的网站看看");
    await ui.getByRole("button", { name: "不允许" }).click();
    await ui.locator(".message.agent", { hasText: "不去那个网站" }).waitFor();
    model.check();
    assert.ok(!site.seen.includes("/other"), "没有访问别的网站");
    await idle(ui);
    console.log("✓ 去别的网站要先问用户，点链接也绕不过去");

    // 地址栏平时藏着，光标在顶端停一会儿才浮出来，移开就收起
    const bar = () =>
      app.evaluate(async ({ BrowserWindow }) => {
        const view = BrowserWindow.getAllWindows()[0].contentView.children.find((item) => item.webContents.getURL().endsWith("/bar.html"));
        if (!view.getVisible()) return null;
        const read = "({ address: document.querySelector('input')?.value, notice: document.querySelector('.bar-notice')?.innerText })";
        return { ...(await view.webContents.executeJavaScript(read)), top: BrowserWindow.getAllWindows()[0].contentView.children.at(-1) === view };
      });
    const cursor = (dx, dy) =>
      app.evaluate(({ BrowserWindow, screen }, [x, y]) => {
        const [window] = BrowserWindow.getAllWindows();
        window.isFocused = () => true;
        const { x: left, y: top } = window.getContentBounds();
        screen.getCursorScreenPoint = () => ({ x: left + x, y: top + y });
      }, [dx, dy]);
    const shot = async (name) => {
      if (!shots) return;
      const data = await app.evaluate(async ({ BrowserWindow }) => {
        const view = BrowserWindow.getAllWindows()[0].contentView.children.find((item) => item.webContents.getURL().endsWith("/bar.html"));
        return (await view.webContents.capturePage()).toPNG().toString("base64");
      });
      await writeFile(`${shots}/${name}.png`, Buffer.from(data, "base64"));
    };
    assert.equal((await ui.locator(".slot").boundingBox()).y, 0, "网页占满整个高度");
    await until(async () => (await bar()) === null, "地址栏默认藏着");
    await cursor(700, 3);
    const revealed = await until(bar, "光标停在顶端，地址栏浮出来");
    assert.ok(revealed.top && revealed.address.includes("/calendar"), JSON.stringify(revealed));
    await shot("bar");
    await cursor(700, 400);
    await until(async () => (await bar()) === null, "光标移开就收起");
    await app.evaluate(({ Menu }) => Menu.getApplicationMenu().getMenuItemById("address").click());
    await until(bar, "快捷键也能叫出来");
    await cursor(700, 400);
    await app.evaluate(({ BrowserWindow }) => {
      const view = BrowserWindow.getAllWindows()[0].contentView.children.find((item) => item.webContents.getURL().endsWith("/bar.html"));
      return view.webContents.executeJavaScript("bar.run({ type: 'close' })");
    });
    await until(async () => (await bar()) === null, "关掉地址栏");

    // 跳到别的网站时亮一下域名；打不开时给重试
    await inPage(app, "/calendar", `location.href = "http://localhost:${site.port}/elsewhere"`);
    const notice = await until(async () => (await bar())?.notice, "亮出域名");
    assert.match(notice, /localhost/);
    await shot("notice");
    await until(async () => (await bar()) === null, "几秒后自己消失");
    await inPage(app, "/elsewhere", `location.href = "http://127.0.0.1:59999/dead"`);
    await ui.getByRole("alert").getByText("连不上这个网站").waitFor();
    if (shots) await ui.screenshot({ path: `${shots}/failure.png` });
    await ui.getByRole("button", { name: "回到首页" }).click();
    await until(() => inPage(app, "/calendar", "true"), "回到首页");
    await ui.getByRole("alert").waitFor({ state: "detached" });
    console.log("✓ 地址栏按需浮出，跳到别处时亮出域名，打不开时能重试");

    // 稍宽的网页缩小到放得下，agent 按坐标点也不偏；对话栏收起后又放大回来
    await inPage(app, "/calendar", `location.href = "${site.base}/wide"`);
    const fit = () => inPage(app, "/wide", "({ inner: innerWidth, right: document.getElementById('avatar').getBoundingClientRect().right })");
    const shrunk = await until(async () => {
      const seen = await fit();
      return seen.right <= seen.inner + 1 && seen;
    }, "右上角的头像完整露出来");
    assert.ok(shrunk.inner > 990, `靠缩小放下，现在 ${JSON.stringify(shrunk)}`);
    model.play([
      [tool("read_page"), tool("screenshot")],
      [tool("click_at", { x: Math.round(shrunk.right - 15), y: 10 })],
      (body) => {
        assert.match(lastText(body), /点到头像/, "缩小后按坐标点击不偏");
        return [say("点到了头像")];
      },
    ]);
    await send(ui, "点头像");
    await ui.locator(".message.agent", { hasText: "点到了头像" }).waitFor();
    await idle(ui);
    model.check();
    const zoom = () => app.evaluate(({ webContents }) => webContents.getAllWebContents().find((item) => item.getURL().includes("/wide")).getZoomFactor());
    const small = await zoom();
    await ui.getByRole("separator").focus();
    for (let i = 0; i < 3; i++) await ui.keyboard.press("ArrowLeft");
    await until(async () => (await zoom()) > small, "分界线左移后网页变大");
    if (shots) await ui.screenshot({ path: `${shots}/divider.png` });
    await ui.getByRole("button", { name: "收起" }).click();
    await until(async () => (await zoom()) === 1, "收起对话栏后恢复原大小");
    if (shots) await ui.screenshot({ path: `${shots}/collapsed.png` });
    await ui.getByRole("button", { name: "对话", exact: true }).click();
    await until(async () => (await zoom()) < 1, "展开后又缩小");
    console.log("✓ 网页稍宽时自动缩小，坐标不偏，对话栏可以调宽和收起");

    // 重开之后对话、记忆和登录都还在
    await app.close();
    ({ app, ui } = await launch(data));
    await ui.locator(".dock-app", { hasText: "日历" }).click();
    await ui.locator(".message.agent", { hasText: "提交好了" }).waitFor();
    await until(() => inPage(app, "/calendar", "document.body.innerText.includes('你好 demo')"), "重开后还是登录状态");
    model.play([[tool("memory_read", { path: "skills/submit.md" })], (body) => {
      assert.match(lastText(body), /先填内容再回车/);
      assert.ok(JSON.stringify(body.messages).includes("帮我提交"), "带上了之前的对话");
      return [say("我还记得")];
    }]);
    await send(ui, "你还记得吗");
    await ui.locator(".message.agent", { hasText: "我还记得" }).waitFor();
    model.check();
    console.log("✓ 重开后对话、技能和登录都还在");

    // 在桌面软件和网页之间来回切，始终只有一个对话和一个面板
    await ui.evaluate(() => window.grimaud.addApp({ kind: "desktop", name: "不存在的软件" }));
    for (const name of ["不存在的软件", "日历", "不存在的软件", "邮箱"]) {
      await ui.locator(".dock-app", { hasText: name }).click();
      await ui.locator(".chat h2", { hasText: name }).waitFor();
      assert.deepEqual([await ui.locator(".chat").count(), await ui.locator(".panel").count()], [1, 1]);
    }
    console.log("✓ 网页和桌面软件之间切换正常");
  } finally {
    await app.close();
    model.close();
    site.close();
  }
}
