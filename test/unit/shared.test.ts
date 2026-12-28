import { describe, expect, it } from "vitest";
import { parseKeys } from "../../src/shared/keys";
import { isHostAllowed, parseWebUrl } from "../../src/shared/url-policy";

describe("parseWebUrl", () => {
  it("补上 https", () => expect(parseWebUrl("mail.google.com")?.href).toBe("https://mail.google.com/"));
  it("认得不带 scheme 的端口", () => expect(parseWebUrl("localhost:3000/a")?.href).toBe("https://localhost:3000/a"));
  it.each(["javascript:alert(1)", "file:///etc/passwd", "data:text/html,x", "chrome://settings", ""])("拒绝 %s", (url) =>
    expect(parseWebUrl(url)).toBeNull(),
  );
});

describe("isHostAllowed", () => {
  const app = "https://mail.google.com/";
  it("放行自己的主机和子域名", () => {
    expect(isHostAllowed("mail.google.com", app, [])).toBe(true);
    expect(isHostAllowed("app.notion.so", "https://www.notion.so/", [])).toBe(true);
  });
  it("拦住同一个大域名下的其他产品，以及长得像的域名", () => {
    expect(isHostAllowed("drive.google.com", app, [])).toBe(false);
    expect(isHostAllowed("evilmail.google.com.attacker.test", app, [])).toBe(false);
    expect(isHostAllowed("notmail.google.com", app, [])).toBe(false);
    expect(isHostAllowed("", app, [])).toBe(false);
  });
  it("放行用户点过头的主机", () => expect(isHostAllowed("drive.google.com", app, ["drive.google.com"])).toBe(true));
});

describe("parseKeys", () => {
  it("拆开组合键和按键序列", () => {
    expect(parseKeys("ctrl+shift+a Return")).toEqual([
      { key: "a", modifiers: ["ctrl", "shift"] },
      { key: "Return", modifiers: [] },
    ]);
  });
  it("加号键本身", () => {
    expect(parseKeys("+")).toEqual([{ key: "+", modifiers: [] }]);
    expect(parseKeys("cmd++")).toEqual([{ key: "+", modifiers: ["cmd"] }]);
  });
  it("不认识的修饰键会报错", () => expect(() => parseKeys("foo+a")).toThrow());
});
