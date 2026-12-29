// 检查登录信息是不是真的用钥匙串加密，换了版本后还能不能解开。
// 会弹系统的密码框，要用户在场；用临时数据，不碰正式的登录。
// 用法：node test/keychain.mjs <第一个包> <重新签名过的第二个包>
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, sleep, startSite, until } from "./lib.mjs";

const [first, second] = process.argv.slice(2).map((path) => resolve(path));
const hash = (bundle) => /CDHash=(\w+)/.exec(execFileSync("sh", ["-c", 'codesign -dvvv "$1" 2>&1', "sh", bundle], { encoding: "utf8" }))?.[1];
assert.ok(hash(first) && hash(second) && hash(first) !== hash(second), "两个包要不一样");
const site = await startSite();
const data = await mkdtemp(join(tmpdir(), "grimaud-keychain-"));

/** 打开应用，返回网站收到的 cookie。等得久一点，留时间输密码 */
async function visit(bundle, keychain, prepare) {
  const from = site.seen.length;
  const app = await openApp(bundle, { data, background: true, keychain });
  try {
    // Login URLs are intentionally excluded from automatic page restoration.
    if (prepare) await prepare(app);
    else await app.send("select 0");
    const request = await until(() => site.seen.slice(from).find(({ path }) => path === "/home"), "打开网页", 180_000);
    await sleep(1500);
    return request.cookies;
  } finally {
    await app.quit();
  }
}

try {
  await visit(first, true, async (app) => {
    await app.send(`add 测试=${site.base}/home`);
    await until(() => site.seen.some(({ path }) => path === "/home"), "打开网页", 180_000);
    await app.send("eval (location.href = '/login', true)");
    await until(() => site.seen.some(({ path }) => path === "/login"), "登录");
  });
  const started = Date.now();
  assert.match(await visit(second, true), /user=demo/, "换版本后登录还在");
  console.log(`✓ 换版本后登录还在，用了 ${Math.round((Date.now() - started) / 1000)} 秒（弹过密码框的话会更久）`);
  assert.doesNotMatch(await visit(second, false), /user=demo/, "换成假密钥应该解不开");
  console.log("✓ 换成假密钥就解不开，说明确实用了钥匙串里的密钥");
} finally {
  site.close();
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }).catch(() => {});
}
