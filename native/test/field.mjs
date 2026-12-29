// 语音输入这类软件认不认得出输入框。只能在 Mac 上跑。
// 系统只回答最前面的窗口，所以会短暂到前台，几秒就好，期间不要动鼠标键盘。
// 用法：node test/field.mjs <Grimaud.app>
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, until } from "./lib.mjs";

const data = await mkdtemp(join(tmpdir(), "grimaud-field-"));
const app = await openApp(resolve(process.argv[2]), { data });
/** 等到系统报告的输入框符合要求；等不到时把最后一次的回答写进错误里 */
const field = async (check, what) => {
  let last;
  const good = async () => { last = await app.send("field"); return last && check(last) && last; };
  return until(good, what, 5000).catch(() => { throw new Error(`${what}：系统的回答是 ${JSON.stringify(last)}`); });
};
try {
  // 一打开光标就在主对话里，不用先点
  const composer = await field(({ role }) => role === "AXTextArea", "主对话的输入框");
  assert.deepEqual([composer.value, composer.selected, composer.writable], ["", [0, 0], true]);
  await app.send("commit 你好👍");
  await field(({ value, selected }) => value === "你好👍" && selected[0] === 4, "内容和光标跟着变");
  await app.send("key shift-enter");
  await app.send("commit 第二行");
  const draft = "你好👍\n第二行";
  await field(({ value, selected }) => value === draft && selected[0] === draft.length, "多行草稿保留换行和光标位置");
  assert.equal((await app.send("status")).composer, draft);
  console.log("✓ 对话输入框可识别，换行后草稿和光标位置正确");
  await app.send("settings");
  await app.send("click 85 105");
  await field(({ role }) => role === "AXTextField", "设置里的输入框");
  console.log("✓ 设置里的输入框认得出");
} finally {
  await app.quit().catch((error) => console.log(error.message));
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }).catch(() => {});
}
