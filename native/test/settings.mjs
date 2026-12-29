import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, startSite, until } from "./lib.mjs";
import { startFakeModel } from "./responses.mjs";

const data = await mkdtemp(join(tmpdir(), "grimaud-settings-"));
const site = await startSite();
const model = await startFakeModel();
const app = await openApp(resolve(process.argv[2]), { data, background: true });
const send = app.send;
const status = () => send("status");
const page = async () => (await status()).settings;
const search = async (query) => {
  await send("click 85 105");
  await send("type " + query);
  await send("key enter");
};

try {
  await send("type draft");
  await send(`click 36 ${(await status()).size[1] - 26}`);
  assert.equal((await page()).section, "模型服务商");
  await send("click 70 60");
  assert.equal(await page(), null);
  await send("type 1");
  assert.equal((await status()).composer, "draft1");
  console.log("✓ 左上角返回应用，恢复主对话草稿和输入焦点");

  await send("add 表单=" + site.base + "/form");
  await until(async () => (await status()).title === "表单", "表单加载");
  await send('eval document.querySelector("input").value="保留网页"');
  await send("focus chat");
  await send("type work");
  await send("key cmd-,");
  await send("connect " + model.url + " test-key");
  await until(async () => (await page()).models === 2, "拉取模型");
  await send("choose see-all");
  await search("shortcut");
  assert.equal((await page()).section, "键盘快捷键");
  await send("key cmd-n");
  await send("key cmd-l");
  await send("key cmd-,");
  assert.equal((await page()).section, "键盘快捷键");
  assert.equal((await status()).selected, "表单");
  assert.equal((await status()).bar, false);
  await search("API");
  assert.equal((await page()).section, "模型服务商");
  assert.equal((await page()).vision, true);
  assert.equal((await page()).models, 2);
  console.log("✓ 搜索并切换分类，保留模型选择，隔离工作台快捷键");

  await send("type x");
  assert.equal((await page()).models, null);
  assert.equal((await page()).vision, false);
  await send("dark");
  await send("resize 900 560");
  await until(async () => (await status()).size.join() === "900,560", "最小窗口");
  await send("click 90 330");
  assert.equal((await page()).section, "系统权限");
  await send("key escape");
  assert.equal(await page(), null);
  assert.equal((await status()).selected, "表单");
  assert.equal(await send('eval document.querySelector("input").value'), "保留网页");
  await send("type 2");
  assert.equal((await status()).composer, "work2");
  console.log("✓ 最小窗口下切换页面，Esc 返回原应用，网页和对话均保留");
} finally {
  await app.quit();
  model.close();
  site.close();
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
}
