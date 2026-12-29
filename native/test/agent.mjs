// agent 检查：模型设置、对话、网页操作、越界要先问、停止、重开后接着聊。模型是本机假的，不花钱也不需要密钥。
// 用法：node test/agent.mjs <Grimaud.app>。给的不是 .app 时只测不需要网页的部分。
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { lastText, say, startFakeModel, tool } from "./responses.mjs";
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
  await app.send("settings");
  await app.send("route default 0 " + id);
  await app.send("key escape");
  return found;
};

app = await openApp(bundle, { data, background: true });
try {
  await app.send(`add 表单=${site.base}/form`);
  await step("没设置模型时说清楚", async () => {
    assert.deepEqual(last(await talk("你好")), { kind: "error", text: "还没有设置模型，请点左下角的设置" });
  });
  await step("密钥不对时说清楚，填对后拉到模型并直接保存", async () => {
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
  await step("网页助手能用记忆和原生 Shell，不额外开放文件工具", async () => {
    model.play([
      [tool("memory_list"), tool("memory_write", { path: "skills/submit.md", content: "先填内容再回车" })],
      (body) => { assert.match(lastText(body), /还没有记忆[^]*已保存/); return [tool("memory_read", { path: "../../../model.json" })]; },
      (body) => { assert.match(lastText(body), /只能用记忆目录/); return [say("**记好了**")]; },
    ]);
    const before = await status();
    const s = await talk("记住怎么提交");
    assert.equal(s.chatRows, before.chatRows + 3, "提问、折叠的操作过程和回答各占一行");
    assert.deepEqual(last(s), { kind: "agent", text: "**记好了**" });
    const actions = s.transcript.filter(({ kind }) => kind === "action");
    assert.match(actions[0].result, /还没有记忆/);
    assert.match(actions[1].result, /已保存/);
    assert.match(actions[2].result, /执行失败：.*只能用记忆目录/s);
    const names = model.requests[0].tools.map((item) => item.name);
    assert.deepEqual(names.filter((name) => !/^(exec_command$|write_stdin$|message_user$|memory_|navigate|read_page|get_page_text|click|fill_field|type_text|press_key|scroll|hover|wait|screenshot)/.test(name)), []);
    assert.ok(names.includes("exec_command") && names.includes("write_stdin"));
    assert.ok(names.includes("screenshot"));
  });

  await step("分批显示长回复，结束时只保留一条，停止后丢弃未完成的文字", async () => {
    for (const cancel of [false, true]) {
      const prefix = "第一段。\n\n".repeat(140);
      const { promise, resolve } = Promise.withResolvers();
      model.play([async function* () {
        yield say(prefix);
        yield say("**好");
        await promise;
        yield say("了**");
      }]);
      const { transcript, chatRows } = await status();
      const before = transcript.length;
      await app.send("say 分段回答");
      try {
        const streaming = await until(async () => {
          const s = await status();
          return s.streaming === prefix + "**好" && s;
        }, "最后一个分片到达前先显示前两个分片");
        assert.equal(streaming.transcript.length, before + 1);
        assert.equal(streaming.chatRunning, true);
        assert.ok(streaming.chatRows >= chatRows + 3, "ChatView 把长回复拆为多行");
        if (cancel) {
          await app.send("stop");
          await idle();
        }
      } finally {
        resolve();
      }
      const s = await idle();
      assert.equal(s.streaming, null);
      assert.equal(s.chatRunning, false);
      if (cancel) assert.equal(s.chatRows, chatRows + 2, "只留下问题和一条停止提示");
      assert.equal(s.transcript.length, before + 2);
      assert.deepEqual(last(s), cancel ? { kind: "error", text: "已停止" } : { kind: "agent", text: prefix + "**好了**" });
    }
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
          assert.ok(JSON.stringify(body.input.at(-1)).includes("data:image/jpeg;base64,"), "有截图");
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
      const calls = body.input.filter((item) => item.type === "function_call").map((item) => item.call_id);
      const answers = body.input.filter((item) => item.type === "function_call_output").map((item) => item.call_id);
      assert.deepEqual(calls, answers, "每个工具调用都有结果");
      return [say("继续")];
    }]);
    assert.equal(last(await talk("接着来")).text, "继续");
  });
  await step("重开后接着聊；看不了图的模型没有截图工具", async () => {
    const before = await status();
    await app.quit();
    const path = join(data, "bots", before.apps[0].id, "transcript.json");
    const saved = JSON.parse(await readFile(path, "utf8"));
    assert.deepEqual(saved, before.transcript);
    const codex = join(data, "bots", before.apps[0].id, "codex");
    const binding = JSON.parse(await readFile(join(codex, "thread.json"), "utf8"));
    const sessions = join(data, "codex", "sessions");
    const files = await readdir(sessions, { recursive: true });
    const log = files.find(name => name.endsWith(binding.thread_id + ".jsonl"));
    assert.ok(log, "会话由 Codex 持久化");
    const history = await readFile(join(sessions, log), "utf8");
    assert.doesNotMatch(history, /test-key|data:image|太晚了/);
    assert.match(history, /记住怎么提交/);
    if (withPages) assert.match(history, /本轮截图/);
    assert.ok(!existsSync(join(codex, "session.json")));
    // Exercise legacy preview recovery without sending the old model log to Codex.
    const legacy = [{ role: "user", content: [{ type: "text", text: "记住怎么提交" }] }];
    const actions = saved.filter(({ kind }) => kind === "action").slice(0, 3);
    const turn = model.requests[2].input;
    for (const [i, call] of turn.filter((item) => item.type === "function_call").entries()) {
      const { name, call_id: id } = call;
      const args = JSON.parse(call.arguments);
      legacy.push({ role: "assistant", content: [{ type: "toolCall", id, name, arguments: args }] });
      const text = actions[i].result.replace(/^执行失败：/, "");
      legacy.push({ role: "toolResult", toolCallId: id, toolName: name, isError: i === 2, content: [{ type: "text", text }] });
      delete actions[i].result;
    }
    legacy.push({ role: "user", content: [{ type: "text", text: "仅存在于旧模型日志" }] });
    await writeFile(join(data, "bots", before.apps[0].id, "session.json"), JSON.stringify(legacy));
    await writeFile(path, JSON.stringify(saved));
    app = await openApp(bundle, { data, background: true });
    await app.send("select 0");
    const restored = await status();
    assert.equal(last(restored).text, "继续");
    assert.deepEqual(restored.transcript, before.transcript);
    assert.equal(restored.chatRows, before.chatRows);
    await setModel("text-only");
    model.play([
      (body) => {
        assert.ok(!body.tools.some(({ name }) => ["screenshot", "click_at", "scroll_at"].includes(name)));
        assert.ok(JSON.stringify(body.input).includes("记住怎么提交"), "带上了之前的对话");
        assert.doesNotMatch(JSON.stringify(body.input), /仅存在于旧模型日志|data:image/);
        return [tool("memory_read", { path: "skills/submit.md" }), tool("memory_list")];
      },
      (body) => { assert.match(lastText(body), /先填内容再回车/); return [say("我还记得")]; },
    ]);
    assert.equal(last(await talk("你还记得吗")).text, "我还记得");
    assert.deepEqual(JSON.parse(await readFile(join(codex, "thread.json"), "utf8")), binding);
    assert.deepEqual((await status()).transcript.slice(-3, -1).map(item => item.text), ["读取记忆：skills/submit.md", "查看记忆"]);
  });
  await step("模型请求越权工具时整轮停止，下一轮仍可对话", async () => {
    const count = (await status()).apps.length;
    model.play([[tool("add_web_app", { url: site.base, name: "越权" })]]);
    const denied = await talk("尝试添加应用");
    assert.equal(denied.apps.length, count);
    assert.equal(last(denied).kind, "error");
    assert.match(last(denied).text, /未开放工具/);
    model.play([[say("可以继续")]]);
    assert.equal(last(await talk("继续吗")).text, "可以继续");
  });
  await step("清空对话，但记忆还在", async () => {
    const binding = JSON.parse(await readFile(join(data, "bots", (await status()).apps[0].id, "codex/thread.json")));
    await app.send("reset");
    assert.ok(!(await readdir(join(data, "codex"), { recursive: true })).some(file => file.endsWith(binding.thread_id + ".jsonl")));
    const s = await status();
    assert.deepEqual(s.transcript, []);
    assert.equal(s.chatRows, 0);
    const dir = join(data, "bots", s.apps[0].id);
    assert.ok(!existsSync(join(dir, "codex")) && !existsSync(join(dir, "session.json")) && existsSync(join(dir, "skills/submit.md")));
  });
  await step("原生技能按需加载，清空后保留指令和技能，删除应用同时删除会话", async () => {
    const dir = join(data, "bots", (await status()).apps[0].id);
    const skill = join(dir, ".agents", "skills", "orders");
    await mkdir(skill, { recursive: true });
    await writeFile(join(data, "bots", "main", "AGENTS.md"), "主助手专属指令");
    await writeFile(join(dir, "AGENTS.md"), "专属指令第一版");
    await writeFile(join(skill, "SKILL.md"), "---\nname: orders\ndescription: 处理订单\n---\n核对订单编号");
    model.play([(body) => {
      const input = JSON.stringify(body.input);
      assert.match(input, /专属指令第一版/);
      assert.match(input, /orders\/SKILL.md/);
      assert.match(input, /处理订单/);
      assert.doesNotMatch(input, /主助手专属指令|# 添加应用|核对订单编号|先填内容再回车/);
      return [say("该应用的上一轮回复")];
    }]);
    const checked = await talk("首次检查");
    model.check();
    assert.equal(last(checked).text, "该应用的上一轮回复");
    model.play([(body) => {
      const input = JSON.stringify(body.input);
      assert.match(input, /核对订单编号/);
      assert.match(input, /该应用的上一轮回复/);
      return [say("已加载")];
    }]);
    assert.equal(last(await talk("$orders 检查订单")).text, "已加载");
    const previous = JSON.parse(await readFile(join(dir, "codex/thread.json")));
    await app.send("reset");
    model.play([(body) => {
      const input = JSON.stringify(body.input);
      assert.match(input, /专属指令第一版/);
      assert.match(input, /orders\/SKILL.md/);
      assert.doesNotMatch(input, /该应用的上一轮回复|核对订单编号/);
      return [say("已清空")];
    }]);
    assert.equal(last(await talk("重置后检查")).text, "已清空");
    const binding = JSON.parse(await readFile(join(dir, "codex/thread.json")));
    assert.notEqual(binding.thread_id, previous.thread_id);
    await app.send("remove");
    assert.ok(!existsSync(dir));
    assert.ok(!(await readdir(join(data, "codex"), { recursive: true })).some(file => file.endsWith(binding.thread_id + ".jsonl")));
    assert.ok(existsSync(join(data, "bots", "main", "AGENTS.md")));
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
