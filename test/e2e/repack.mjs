import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { openBundle, until } from "./harness.mjs";
import { addWeb, startSite } from "./web.mjs";

const root = join(import.meta.dirname, "../..");

/** 打一个单独的包，签名每次都不同。换了应用标识，不会和用户在用的 Grimaud 混在一起 */
function pack(output, version) {
  execFileSync(
    join(root, "node_modules/.bin/electron-builder"),
    ["--dir", "--publish", "never", `-c.directories.output=${output}`, "-c.appId=com.grimaud.repack-test", `-c.extraMetadata.version=${version}`],
    { cwd: root, stdio: process.env.VERBOSE ? "inherit" : "ignore" },
  );
  const bundle = join(output, process.arch === "arm64" ? "mac-arm64" : "mac", "Grimaud.app");
  const hash = /^CDHash=(\w+)/m.exec(spawnSync("codesign", ["-dvvv", bundle], { encoding: "utf8" }).stderr)?.[1];
  assert.ok(hash, "读到签名");
  return { bundle, hash };
}

/** 只看 cookie 有没有加密，不输出内容 */
async function cookieStorage(data) {
  const file = (await readdir(data, { recursive: true })).find((path) => /(^|\/)Cookies$/.test(path) && path.includes("grimaud"));
  assert.ok(file, "找到 cookie 文件");
  const sql = "select count(*), sum(length(value) > 0), sum(length(encrypted_value) > 0) from cookies";
  const [total, plain, encrypted] = execFileSync("sqlite3", ["-readonly", join(data, file), sql], { encoding: "utf8" }).trim().split("|");
  return `${file}：共 ${total} 条，明文 ${plain}，加密 ${encrypted}`;
}

/** 在一个包里登录，重新打包后用新包打开，登录还在。只能在 Mac 上跑。 */
export async function run() {
  const work = await mkdtemp(join(tmpdir(), "grimaud-repack-"));
  const data = join(work, "data");
  const site = await startSite();
  let opened;
  try {
    const first = pack(join(work, "first"), "0.0.1");
    opened = await openBundle({ GRIMAUD_DATA_DIR: data }, first.bundle);
    await addWeb(opened.ui, `${site.base}/mail`, "邮箱");
    const page = await opened.embedded("/mail");
    assert.match(await page.locator("h1").innerText(), /未登录/);
    await page.goto(`${site.base}/login`);
    await page.goto(`${site.base}/mail`);
    assert.match(await page.locator("h1").innerText(), /你好 demo/);
    await opened.close();
    console.log("cookie 存储：", await cookieStorage(data));

    const second = pack(join(work, "second"), "0.0.2");
    assert.notEqual(second.hash, first.hash, "两个包的签名不同");
    opened = await openBundle({ GRIMAUD_DATA_DIR: data }, second.bundle);
    const again = await opened.embedded("/mail");
    await until(async () => (await again.locator("h1").innerText()) === "你好 demo", "重新打包后还是登录状态");
    console.log("✓ 重新打包、签名变了以后，登录还在");
  } finally {
    await opened?.close();
    site.close();
    await rm(work, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }).catch(() => console.log("临时目录没删干净：", work));
  }
}
