// agent 检查：模型设置、对话、网页操作、越界要先问、停止、重开后接着聊。模型是本机假的，不花钱也不需要密钥。
// 用法：node test/agent.mjs <Grimaud.app>。给的不是 .app 时只测不需要网页的部分。
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { lastText, say, startFakeModel, tool } from "../../test/e2e/fake-model.mjs";
import { openApp, sleep, startSite, until } from "./lib.mjs";

const bundle = resolve(process.argv[2]);
const withPages = bundle.endsWith(".app");
const model = await startFakeModel();
const site = await startSite();
const data = await mkdtemp(join(tmpdir(), "grimaud-agent-"));
const results = [];

async function step(name, run) {
  try {
    await run();
    model.check();
    results.push(true);
    console.log(`✓ ${name}`);
  } catch (error) {
    results.push(false);
    console.log(`✗ ${name}：${error.message}`);
    await app.send("stop").catch(() => {});
    await idle().catch(() => {});
  }
}

let app;
const status = () => app.send("status");
const idle = () => until(async () => { const s = await status(); return !s.running && s; }, "agent 做完", 40_000);
const last = (s) => s.transcript.at(-1);
/** 发一句话，等 agent 做完 */
const talk = async (text) => { await app.send(`say ${text}`); return idle(); };
const ref = (body, pattern) => {
  const line = lastText(body).split("\n").find((text) => pattern.test(text));
  assert.ok(line, `页面结构里没有 ${pattern}：\n${lastText(body)}`);
  return /\[(ref_\d+)\]/.exec(line)[1];
};
const settled = () => until(async () => { const { settings } = await status(); return settings && !settings.busy && settings; }, "连接完");
const setModel = async (id) => {
  await app.send("settings");
  await app.send(`connect ${model.url} test-key`);
  const found = await settled();
  await app.send(`choose ${id}`);
  await app.send("save");
  await until(async () => !(await status()).settings, "保存后关掉设置");
  return found;
};

app = await openApp(bundle, { data, background: true });
try {
  await app.send(`add 表单=${site.base}/form`);
  await step("没设置模型时说清楚", async () => {
    assert.deepEqual(last(await talk("你好")), { kind: "error", text: "还没有设置模型，请点左下角的设置" });
  });
  await step("密钥不对时说清楚，填对后拉到模型、试用并保存", async () => {
    await app.send("settings");
    await app.send(`connect ${model.url} wrong`);
    assert.match((await settled()).error, /API key 不对/);
    await app.send(`connect ${model.url} test-key`);
    assert.equal((await settled()).models, 2);
    await app.send("choose see-all");
    assert.equal((await status()).settings.vision, true, "认出能看图");
    await app.send("save");
    await until(async () => !(await status()).settings, "保存后关掉设置");
    const saved = await readFile(join(data, "model.json"), "utf8");
    assert.ok(saved.includes("see-all") && !saved.includes("test-key"), "密钥不写进文件");
  });
  await step("能对话，会用记忆，没有命令行和文件工具", async () => {
    model.play([
      [tool("memory_list"), tool("memory_write", { path: "skills/submit.md", content: "先填内容再回车" })],
      (body) => { assert.match(lastText(body), /还没有记忆[^]*已保存/); return [tool("memory_read", { path: "../../../model.json" })]; },
      (body) => { assert.match(lastText(body), /只能用记忆目录/); return [say("**记好了**")]; },
    ]);
    const s = await talk("记住怎么提交");
    assert.deepEqual(last(s), { kind: "agent", text: "**记好了**" });
    const names = model.requests[0].tools.map((item) => item.function.name);
    assert.deepEqual(names.filter((name) => !/^(memory_|navigate|read_page|get_page_text|click|fill_field|type_text|press_key|scroll|hover|wait|screenshot)/.test(name)), []);
    assert.ok(names.includes("screenshot"));
  });

  if (withPages) {
    await until(async () => (await app.send("eval document.readyState")) === "complete", "网页打开");
    await step("在没被选中的网页里读取、点击、填写、按键和截图", async () => {
      model.play([
        // 等一下再动手，确认切走之后照样能截图
        [tool("wait", { seconds: 2 }), tool("read_page")],
        (body) => [tool("click", { ref: ref(body, /button "点我"/) }), tool("screenshot")],
        (body) => {
          assert.match(lastText(body), /点到了/);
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
        (body) => { assert.match(lastText(body), /\/done\?q=/, "回车提交了表单"); return [tool("get_page_text")]; },
        (body) => { assert.match(lastText(body), /收到 你好世界/, "全选后替换了旧内容"); return [say("提交好了")]; },
      ]);
      await app.send("say 帮我提交");
      await app.send(`add 旁边=${site.base}/home`);
      await until(() => model.requests.length >= 9, "在后台做完", 40_000);
      await app.send("select 0");
      assert.equal(last(await idle()).text, "提交好了");
    });
    await step("网页弹框自动取消并告诉 agent", async () => {
      model.play([
        [tool("navigate", { url: `${site.base}/form` }), tool("read_page")],
        (body) => [tool("click", { ref: ref(body, /button "弹框"/) })],
        (body) => { assert.match(lastText(body), /已取消：小心/); return [say("看到了")]; },
      ]);
      assert.equal(last(await talk("点弹框")).text, "看到了");
    });
    await step("点链接去别的网站会被拦下，直接打开要先问用户", async () => {
      const other = `http://localhost:${new URL(site.base).port}/home`;
      const from = site.seen.length;
      model.play([
        [tool("navigate", { url: `${site.base}/form` }), tool("read_page")],
        (body) => [tool("click", { ref: ref(body, /link "别的网站"/) })],
        (body) => { assert.match(lastText(body), /已拦下/); return [tool("navigate", { url: other })]; },
        (body) => { assert.match(lastText(body), /用户没有允许/); return [tool("navigate", { url: "javascript:document.title='坏'" })]; },
        (body) => { assert.match(lastText(body), /只能打开/); return [say("不去了")]; },
      ]);
      await app.send("key cmd-\\");
      await app.send("say 去别的网站看看");
      const asked = await until(async () => { const s = await status(); return s.ask && s; }, "弹出提问");
      assert.match(asked.ask, /localhost/);
      assert.ok(asked.panelLeft > 100, "收着的对话栏自己打开");
      await app.send("answer no");
      assert.equal(last(await idle()).text, "不去了");
      assert.ok(!site.seen.slice(from).some(({ path }) => path === "/home"), "没有访问别的网站");

      model.play([[tool("navigate", { url: other })], (body) => { assert.match(lastText(body), /HTTP 200/); return [say("到了")]; }]);
      await app.send("say 这次可以");
      await until(async () => (await status()).ask, "再次提问");
      await app.send("answer yes");
      assert.equal(last(await idle()).text, "到了");
      assert.deepEqual((await status()).apps[0].allowedHosts, ["localhost"], "记住允许过的网站");
    });
    await step("网页缩小后按坐标点击不偏", async () => {
      await app.send(`eval (setTimeout(() => location.href = '${site.base}/wide', 0), true)`);
      await until(async () => (await status()).zoom < 0.95, "缩小", 8000);
      await sleep(700);
      const x = await app.send("eval (r => Math.round((r.left + r.right) / 2))(document.getElementById('last').getBoundingClientRect())");
      model.play([[tool("screenshot")], [tool("click_at", { x, y: 20 })], (body) => { assert.match(lastText(body), /点到头像/); return [say("点到了")]; }]);
      assert.equal(last(await talk("点头像")).text, "点到了");
    });
  }

  await step("能马上停止，停下后还能接着聊", async () => {
    model.play([[tool("wait", { seconds: 30 })]]);
    await app.send("say 等一会儿");
    await until(async () => last(await status()).text === "等待", "开始等待");
    const from = Date.now();
    await app.send("stop");
    assert.equal(last(await idle()).text, "已停止");
    assert.ok(Date.now() - from < 2000, "两秒内停下");

    // 模型迟迟不回时也停得下来
    const asked = model.requests.length;
    let release;
    model.play([() => new Promise((resolve) => (release = () => resolve([say("太晚了")])))]);
    await app.send("say 慢慢想");
    await until(() => model.requests.length > asked, "请求发出");
    await app.send("stop");
    assert.equal(last(await idle()).text, "已停止");
    release();

    model.play([(body) => {
      const calls = body.messages.flatMap((message) => message.tool_calls ?? []).map(({ id }) => id);
      const answers = body.messages.filter(({ role }) => role === "tool").map((message) => message.tool_call_id);
      assert.deepEqual(calls, answers, "每个工具调用都有结果");
      return [say("继续")];
    }]);
    assert.equal(last(await talk("接着来")).text, "继续");
  });
  await step("重开后接着聊；看不了图的模型没有截图工具", async () => {
    await app.quit();
    app = await openApp(bundle, { data, background: true });
    await app.send("select 0");
    assert.equal(last(await status()).text, "继续");
    await setModel("text-only");
    model.play([
      (body) => {
        assert.ok(!body.tools.some(({ function: { name } }) => ["screenshot", "click_at", "scroll_at"].includes(name)));
        assert.ok(JSON.stringify(body.messages).includes("记住怎么提交"), "带上了之前的对话");
        return [tool("memory_read", { path: "skills/submit.md" })];
      },
      (body) => { assert.match(lastText(body), /先填内容再回车/); return [say("我还记得")]; },
    ]);
    assert.equal(last(await talk("你还记得吗")).text, "我还记得");
  });
  await step("清空对话，但记忆还在", async () => {
    await app.send("reset");
    const s = await status();
    assert.deepEqual(s.transcript, []);
    const dir = join(data, "apps", s.apps[0].id);
    assert.ok(!existsSync(join(dir, "session.json")) && existsSync(join(dir, "memory/skills/submit.md")));
  });
} finally {
  await app.quit().catch((error) => console.log(error.message));
  model.close();
  site.close();
  await rm(data, { recursive: true, force: true });
}
const failed = results.filter((ok) => !ok).length;
console.log(failed ? `${failed} 项没过，共 ${results.length} 项` : `全部通过，共 ${results.length} 项`);
process.exit(failed ? 1 : 0);
