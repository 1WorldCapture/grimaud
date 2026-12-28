import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { lastText, say, startFakeModel, tool } from "./fake-model.mjs";
import { idle, launchBundle, send, until } from "./harness.mjs";

const sh = (file, ...args) => execFileSync(file, args, { encoding: "utf8" }).trim();

const TEXT_EDIT = "com.apple.TextEdit";

/** 当前在最前面的应用。用 bundle id，不受系统语言影响 */
const front = () => /"([\w.-]+)"\s*$/.exec(sh("lsappinfo", "info", "-only", "bundleid", sh("lsappinfo", "front")))?.[1];

/** TextEdit 的保存菜单跟着系统语言变，简体中文各版本 macOS 叫法不同，都试一遍 */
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

/** 新建一个测试文稿，在 TextEdit 里后台打开。名字每次都不同，免得碰到用户自己的文稿 */
export async function testDocument(content) {
  const file = join(await mkdtemp(join(tmpdir(), "grimaud-")), `grimaud-test-${Date.now()}.txt`);
  await writeFile(file, content);
  sh("open", "-g", "-a", "TextEdit", file);
  return file;
}

/** 把 TextEdit 加进 Grimaud，并选中这个文稿的窗口 */
export async function openTextEdit(ui, file) {
  const title = basename(file, ".txt");
  await ui.locator(".dock-add").click();
  await ui.getByRole("tab", { name: "Mac 软件" }).click();
  // 中文系统上它显示为“文本编辑”
  const name = await ui.evaluate(async (id) => (await window.grimaud.installedApps()).find((item) => item.bundleId === id)?.name, TEXT_EDIT);
  assert.ok(name, "软件列表里没有 TextEdit");
  await ui.getByLabel("搜索软件").fill(name);
  await ui.locator(".installed button", { has: ui.getByText(name, { exact: true }) }).first().click();
  await ui.locator(".live, .notice").first().waitFor();
  const shown = ui.locator(".window-title", { hasText: title });
  const option = ui.locator(".window-picker option", { hasText: title });
  await until(async () => (await shown.count()) || (await option.count()), `窗口列表里有 ${title}`).catch(async (error) => {
    console.log("面板：", await ui.locator(".panel").innerText());
    throw error;
  });
  if (!(await shown.count())) await ui.getByLabel("选择窗口").selectOption(await option.getAttribute("value"));
  await shown.waitFor();
  console.log("✓ 选中测试文稿的窗口，TextEdit 共开着", (await ui.locator(".window-picker option").count()) || 1, "个窗口");
}

/** 在真的 Mac 上：TextEdit 在后台被操作，同时画面投进面板。 */
export async function run(shots) {
  const file = await testDocument("first line\n");
  let last = "";
  const model = await startFakeModel();
  const { ui, close } = await launchBundle(model.url);
  try {
    const permissions = await ui.evaluate(() => window.grimaud.desktopPermissions(false));
    console.log("系统授权：", permissions);
    if (!permissions.accessibility || !permissions.screenRecording) await ui.evaluate(() => window.grimaud.desktopPermissions(true));
    assert.deepEqual(permissions, { accessibility: true, screenRecording: true }, "请给 Grimaud 授权后重跑");

    await openTextEdit(ui, file);

    const frame = () =>
      ui.evaluate(() => {
        const video = document.querySelector(".live video");
        if (!video?.videoWidth) return null;
        const canvas = document.createElement("canvas");
        canvas.width = 160;
        canvas.height = 100;
        const context = canvas.getContext("2d");
        context.drawImage(video, 0, 0, 160, 100);
        const { data } = context.getImageData(0, 0, 160, 100);
        let hash = 0;
        const colors = new Set();
        for (let i = 0; i < data.length; i += 4) {
          const value = (data[i] << 16) | (data[i + 1] << 8) | data[i + 2];
          colors.add(value);
          hash = (hash * 31 + value) | 0;
        }
        return { width: video.videoWidth, height: video.videoHeight, colors: colors.size, hash };
      });
    const before = await until(async () => {
      const seen = await frame();
      return seen && seen.colors > 5 ? seen : null;
    }, "面板里有窗口画面").catch(async (error) => {
      console.log("面板：", await ui.locator(".panel").innerText());
      throw error;
    });
    console.log("✓ 窗口画面投进面板", before);

    // 用户在用别的软件
    sh("open", "-a", "Finder");
    await until(() => front() === "com.apple.finder", `Finder 在最前，现在是 ${front()}`);

    model.play([
      [tool("read_window")],
      (body) => {
        // 没读到测试文稿就停下，绝不往别的文稿里写
        assert.match(lastText(body), /first line/);
        return [tool("set_element_value", { element_token: token(body, /AXTextArea|text ?area/i), value: LINES })];
      },
      [tool("read_window")],
      (body) => {
        assert.match(lastText(body), /line 20/);
        return saveMenus().map((path) => tool("invoke_menu", { path }));
      },
      (body) => {
        console.log("保存菜单（最后一种叫法）：", lastText(body));
        return [tool("screenshot"), tool("click_at", { x: 14, y: 300 }), tool("type_text", { text: "typed" }), tool("screenshot")];
      },
      (body) => {
        console.log("按坐标点击和输入：", lastText(body));
        return [tool("read_window")];
      },
      (body) => {
        last = lastText(body);
        console.log("最后的窗口内容：", last.slice(0, 1500));
        return [say("写好了")];
      },
    ]);
    await send(ui, "写点东西");
    await ui.getByRole("button", { name: "允许", exact: true }).click();

    // 整个过程里最前面的应用一直没变
    const fronts = new Set([front()]);
    const watch = setInterval(() => fronts.add(front()), 200);
    await ui.locator(".message.agent, .message.error").last().waitFor({ timeout: 60_000 });
    await idle(ui);
    clearInterval(watch);
    if (shots) {
      await ui.screenshot({ path: `${shots}/desktop.png` });
      // 终端自己没有屏幕录制权限时拍不到全屏，不影响测试
      try {
        sh("screencapture", "-x", `${shots}/desktop-screen.png`);
      } catch {
        console.log("没拍到全屏截图");
      }
    }
    console.log("操作期间在最前面的应用：", [...fronts]);
    model.check();
    assert.equal(await ui.locator(".message.agent").last().innerText(), "写好了", await ui.locator(".messages").innerText());
    assert.deepEqual([...fronts], ["com.apple.finder"], "没有抢走焦点");

    const after = await until(async () => {
      const seen = await frame();
      return seen && seen.hash !== before.hash ? seen : null;
    }, "画面跟着变");
    console.log("✓ 后台写入，画面实时更新，焦点没被抢", after);
    await until(async () => (await readFile(file, "utf8")).startsWith("line 1\nline 2\n"), "内容存进文件", 5000);
    console.log("✓ 后台用菜单存盘成功");
    // 点在中间某一行：光标真的过去了，字才会落在中间，而不是开头或结尾
    const text = last.replaceAll("\\n", "\n");
    assert.match(text, /typed/, "输入的字进了文稿");
    assert.ok(!/typedline 1\b/.test(text) && !/line 20\s*typed/.test(text), "坐标点击没有移动光标");
    console.log("✓ 后台按坐标点击，光标移到了点的位置");
  } finally {
    await close();
    model.close();
  }
}
