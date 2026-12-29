import assert from "node:assert/strict";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, startSite, until } from "./lib.mjs";
import { startFakeModel } from "./responses.mjs";

const data = await mkdtemp(join(tmpdir(), "grimaud-settings-"));
const site = await startSite();
const modelCount = 10;
const model = await startFakeModel(Array.from({ length: modelCount - 2 }, (_, i) => ({ id: "sample-" + i })));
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
  assert.equal((await page()).providerForm, false, "首次进入也显示卡片");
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
  await until(async () => (await page()).models === modelCount, "拉取模型");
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
  assert.equal((await page()).models, modelCount);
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

  await send("resize 1200 840");
  await until(async () => (await status()).size.join() === "1200,840", "设置窗口");
  await send("key cmd-,");
  const presets = [
    "openai", "anthropic", "google", "deepseek", "kimi-code-plan-cn", "moonshotai-cn", "zhipuai", "minimax-cn", "openrouter",
  ];
  for (const [index, preset] of presets.entries()) {
    await send(`click ${475 + 244 * (index % 3)} ${200 + 119 * Math.floor(index / 3)}`);
    assert.equal((await page()).preset, preset);
    await send("key escape");
    assert.equal((await page()).providerForm, false);
  }
  console.log("✓ 九张内置卡片分别打开正确的服务商，Esc 返回卡片页");

  await send("click 963 319");
  await send("click 510 229");
  await send("click 513 284");
  assert.equal((await page()).preset, "moonshotai");
  await send("key escape");
  await send("click 475 440");
  await send("click 510 229");
  await send("click 513 284");
  assert.equal((await page()).preset, "zai");
  await send("click 600 229");
  await send("click 600 284");
  assert.equal((await page()).preset, "zai-coding-plan");
  await send("click 510 229");
  await send("click 513 259");
  assert.equal((await page()).preset, "zhipuai-coding-plan");
  await send("key escape");
  console.log("✓ Moonshot 和智谱可切换国际版，智谱切回中国大陆时保留 Coding Plan");

  async function addCustom(x, name, choice) {
    await send(`click ${x} 610`);
    assert.equal((await page()).preset, "custom");
    await send("type " + model.url);
    await send("click 600 228");
    await send("type " + name);
    await send("click 600 344");
    await send("type test-key");
    await send("click 1040 344");
    await until(async () => (await page()).models === modelCount, "从自定义地址获取模型");
    await send("choose " + choice);
    const count = model.requestCount;
    await send("save");
    await until(async () => !(await page()), "保存连接 " + name);
    assert.equal(model.requestCount, count, "新建连接无需测试");
    await send("key cmd-,");
  }
  await addCustom(475, "work", "see-all");
  await addCustom(719, "personal", "text-only");
  const saved = await readFile(join(data, "model.json"), "utf8");
  assert.ok(!saved.includes("test-key"));
  assert.deepEqual(JSON.parse(saved).providers.map(p => [p.name, p.baseUrl]), [
    ["work", model.url + "/v1"], ["personal", model.url + "/v1"],
  ]);
  await send("click 719 610");
  assert.equal((await page()).vision, false);
  await send("key escape");
  await send("click 475 610");
  assert.equal((await page()).vision, true);
  assert.equal((await page()).providerForm, true);
  console.log("✓ 从卡片添加两个同地址的自定义服务商，按名称独立管理模型");
  const beforeRename = model.requestCount;
  await send("click 640 228");
  await send("type -renamed");
  await send("click 1050 754");
  await until(async () => !(await page()), "只修改名称并保存");
  assert.equal(model.requestCount, beforeRename, "改名不应查询模型或发起测试");
  const expected = JSON.parse(saved);
  expected.providers[0].name = "work-renamed";
  assert.deepEqual(JSON.parse(await readFile(join(data, "model.json"), "utf8")), expected);
  console.log("✓ 只改名后点击保存，零请求，模型、密钥标识和对话分配保持不变");
  await send("key cmd-,");
  await send("click 475 610");
  await send("click 960 754");
  await until(async () => (await page())?.tested, "点击测试模型后留在表单", 65000);
  assert.ok(model.requestCount > beforeRename);
  assert.deepEqual(JSON.parse(await readFile(join(data, "model.json"), "utf8")), expected);
  await send("choose text-only");
  assert.equal((await page()).tested, false);
  await send("choose see-all");
  console.log("✓ 点击测试模型不会保存，切换模型后清除旧测试结果");
  await send("click 650 507");
  await send("type sample");
  assert.equal((await page()).filtered, true, "已过滤模型");
  await send("key escape");
  assert.equal((await page()).filtered, false);
  assert.equal((await page()).providerForm, true);
  await send("type sample");
  assert.equal((await page()).filtered, true, "清空搜索后焦点留在模型搜索框");
  await send("click 85 105");
  await send("type API");
  await send("key escape");
  assert.equal((await page()).filtered, true, "只清除侧栏搜索，保留模型过滤");
  await send("key escape");
  assert.equal((await page()).filtered, false);
  assert.equal((await page()).models, modelCount);
  assert.equal((await page()).vision, true, "保留所选模型和看图选择");
  await send("key escape");
  assert.equal((await page()).providerForm, false, "回到服务商列表");
  await send("key escape");
  assert.equal(await page(), null);
  assert.equal((await status()).composer, "work2");
  console.log("✓ Esc 依次清除侧栏搜索、模型过滤，返回服务商列表，再回工作台");

  await send("key cmd-,");
  await send("click 90 212");
  assert.equal((await page()).section, "模型管理");
  await send("click 560 150");
  await send("type nothing");
  assert.equal((await page()).filtered, true);
  await send("key escape");
  assert.equal((await page()).filtered, false);
  assert.equal((await page()).section, "模型管理");
  await send("key escape");
  assert.equal(await page(), null);
  console.log("✓ 模型管理先清除筛选，保留当前分类");

  await send("key cmd-,");
  await send("click 475 440");
  assert.equal((await page()).providerForm, true);
  await send("click 510 229");
  await send("key escape");
  assert.equal((await page()).providerForm, true, "下拉菜单先消耗 Esc");
  await send("key escape");
  assert.equal((await page()).providerForm, false);
  await send("key escape");
  assert.equal(await page(), null);
  console.log("✓ Esc 先收起下拉菜单，再退出添加表单和设置");
} finally {
  await app.quit();
  model.close();
  site.close();
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
}
