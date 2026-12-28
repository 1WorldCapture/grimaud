// 桌面软件检查：在后台操作 TextEdit，同时画面投进面板。只能在 Mac 上跑，要先给这个包两项系统授权。
// 会短暂打开 TextEdit 和 Finder，期间不要动鼠标键盘。只碰它自己新建的测试文稿。
// 用法：node test/desktop.mjs <Grimaud.app>
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { lastText, say, startFakeModel, tool } from "../../test/e2e/fake-model.mjs";
import { openApp, until } from "./lib.mjs";

const sh = (file, ...args) => execFileSync(file, args, { encoding: "utf8" }).trim();
/** 当前在最前面的应用。用 bundle id，不受系统语言影响 */
const front = () => /"([\w.-]+)"\s*$/.exec(sh("lsappinfo", "info", "-only", "bundleid", sh("lsappinfo", "front")))?.[1];

/** 保存菜单跟着系统语言变，简体中文各版本 macOS 叫法不同，都试一遍 */
function saveMenus() {
  const language = /"?([a-zA-Z-]+)"?/.exec(sh("defaults", "read", "-g", "AppleLanguages").replace(/^\(\s*/, ""))?.[1] ?? "en";
  if (language.startsWith("zh-Hans")) return [["文件", "保存"], ["文件", "存储"]];
  if (language.startsWith("zh")) return [["檔案", "儲存"]];
  assert.ok(language.startsWith("en"), `测试还不认识系统语言 ${language} 的菜单`);
  return [["File", "Save"]];
}

const token = (body, pattern) => {
  const text = lastText(body);
  const snapshot = /snapshot_id=(\w+)/.exec(text)?.[1];
  const row = text.split("\n").find((line) => /\[\d+\]/.test(line) && pattern.test(line));
  assert.ok(snapshot && row, `窗口里没有 ${pattern}：\n${text.slice(0, 4000)}`);
  return `${snapshot}:${/\[(\d+)\]/.exec(row)[1]}`;
};

/** 行数多一些，好判断坐标点击有没有把光标移到中间 */
const LINES = Array.from({ length: 20 }, (_, index) => `line ${index + 1}`).join("\n");

const model = await startFakeModel();
const data = await mkdtemp(join(tmpdir(), "grimaud-desktop-"));
const file = join(data, `grimaud-test-${Date.now()}.txt`);
const title = basename(file, ".txt");
await writeFile(file, "first line\n");
const app = await openApp(resolve(process.argv[2]), { data, background: true });
const status = () => app.send("status");
try {
  await app.send("desktop TextEdit=com.apple.TextEdit");
  assert.ok((await status()).permitted, "请先给这个 Grimaud 两项系统授权");
  sh("open", "-g", "-a", "TextEdit", file);
  await until(async () => (await status()).windows.some((name) => name.includes(title)), "窗口列表里有测试文稿");
  await app.send(`window ${title}`);
  await until(async () => (await status()).window.includes(title), "选中测试文稿");
  const { frames } = await until(async () => { const s = await status(); return s.frames > 0 && s; }, "面板里有窗口画面");
  console.log("✓ 选中测试文稿的窗口，画面投进面板");

  await app.send("settings");
  await app.send(`connect ${model.url} test-key`);
  await until(async () => { const { settings } = await status(); return settings && !settings.busy; }, "连接完");
  await app.send("choose see-all");
  await app.send("save");
  await until(async () => !(await status()).settings, "保存设置");

  // 用户在用别的软件
  sh("open", "-a", "Finder");
  await until(() => front() === "com.apple.finder", "Finder 在最前");
  let final = "";
  model.play([
    [tool("read_window")],
    (body) => {
      // 没读到测试文稿就停下，绝不往别的文稿里写
      assert.match(lastText(body), /first line/);
      return [tool("set_element_value", { element_token: token(body, /AXTextArea|text ?area/i), value: LINES })];
    },
    [tool("read_window")],
    (body) => { assert.match(lastText(body), /line 20/); return saveMenus().map((path) => tool("invoke_menu", { path })); },
    [tool("screenshot"), tool("click_at", { x: 14, y: 300 }), tool("type_text", { text: "typed" }), tool("read_window")],
    (body) => { final = lastText(body); return [say("写好了")]; },
  ]);
  const fronts = new Set([front()]);
  const watch = setInterval(() => fronts.add(front()), 200);
  await app.send("say 写点东西");
  await until(async () => /允许 agent 操作/.test((await status()).ask ?? ""), "先问能不能操作");
  await app.send("answer yes");
  const done = await until(async () => { const s = await status(); return !s.running && s; }, "agent 做完", 60_000);
  clearInterval(watch);
  model.check();
  assert.deepEqual(done.transcript.at(-1), { kind: "agent", text: "写好了" }, JSON.stringify(done.transcript));
  console.log("✓ 操作前问过用户，读、写、菜单、坐标点击都完成");
  assert.deepEqual([...fronts], ["com.apple.finder"], "没有抢走焦点");
  console.log("✓ 焦点没被抢");
  await until(async () => (await status()).frames > frames, "画面跟着变");
  console.log("✓ 画面实时更新");
  await until(async () => (await readFile(file, "utf8")).startsWith("line 1\nline 2\n"), "内容存进文件", 5000);
  console.log("✓ 后台用菜单存盘");
  // 点在中间某一行：光标真的过去了，字才会落在中间，而不是开头或结尾
  const text = final.replaceAll("\\n", "\n");
  assert.match(text, /typed/, "输入的字进了文稿");
  assert.ok(!/typedline 1\b/.test(text) && !/line 20\s*typed/.test(text), "坐标点击没有移动光标");
  console.log("✓ 后台按坐标点击，光标移到了点的位置");
} finally {
  await app.quit();
  model.close();
  await rm(data, { recursive: true, force: true }).catch(() => {});
}
