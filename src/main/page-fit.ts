import type { WebContents } from "electron";
import { parseWebUrl } from "../shared/url-policy";

/** 再小字就看不清了。需要缩得更小的页面本来就是要横向滚动的，不去动它 */
const MIN_ZOOM = 0.7;

/** Chromium 按主机记缩放比例，所以这里也按主机记：页面需要多宽，我们上次设了多大 */
const needs = new Map<string, number>();
const applied = new Map<string, number>();

export function fitZoom(panel: number, need: number): number {
  const zoom = Math.floor((panel / need) * 100) / 100;
  return zoom >= MIN_ZOOM ? Math.min(1, zoom) : 1;
}

/**
 * 在页面里运行，返回放下全部内容需要的宽度。
 * 有的网页（例如 Google 日历）藏掉了横向滚动条，只能看有没有按钮和链接被右边切掉。
 * 整个在外面的，要它所在的一排是从画面里伸出去的才算，否则通常是收起来的侧栏。
 */
const MEASURE = `(() => {
  const root = document.documentElement;
  const inner = innerWidth;
  const hidden = [root, document.body].some((item) => item && /hidden|clip/.test(getComputedStyle(item).overflowX));
  let need = hidden ? 0 : root.scrollWidth;
  const cut = (item) => {
    const box = item.getBoundingClientRect();
    if (box.right <= inner + 1 || box.width === 0 || box.height === 0) return 0;
    let reachable = box.left < inner;
    for (let parent = item.parentElement; parent && parent !== document.body && parent !== root; parent = parent.parentElement) {
      const outer = parent.getBoundingClientRect();
      if (getComputedStyle(parent).overflowX !== "visible" && outer.right <= inner + 1) return 0;
      if (outer.left < inner / 2 && outer.right >= box.right - 1) reachable = true;
    }
    return reachable ? box.right + 8 : 0;
  };
  const items = document.querySelectorAll("a, button, input, select, [role=button]");
  for (let i = 0; i < Math.min(items.length, 3000); i++) need = Math.max(need, cut(items[i]));
  return { inner, need: Math.ceil(need) };
})()`;

/** 网页比面板稍宽时自动缩小到刚好放下，面板变宽后再放大回来。用户自己调过缩放就不再管。 */
export class PageFit {
  private timers: NodeJS.Timeout[] = [];

  /**
   * panelWidth 是面板真正的宽度。不能用页面自己报的：没显示的网页可能还没按新宽度排版，
   * 而同一网站的几个应用共用一个缩放比例，一个算错就会带歪另一个。
   */
  constructor(
    private readonly contents: WebContents,
    private readonly panelWidth: () => number,
  ) {
    // 很多网页载入后还会再排一次版，隔一会儿多量几次
    contents.on("did-stop-loading", () => this.schedule(100, 1500, 4000));
    contents.on("did-navigate-in-page", () => this.schedule(500, 2000));
    contents.once("destroyed", () => this.clear());
  }

  private clear(): void {
    this.timers.forEach(clearTimeout);
    this.timers = [];
  }

  /** 用户自己调缩放。reset 是回到自动大小 */
  zoom(change: "in" | "out" | "reset"): void {
    const host = parseWebUrl(this.contents.getURL())?.host;
    if (!host) return;
    if (change === "reset") {
      this.contents.setZoomFactor(applied.get(host) ?? 1);
      this.schedule(0);
    } else {
      const next = this.contents.getZoomFactor() * (change === "in" ? 1.1 : 1 / 1.1);
      this.contents.setZoomFactor(Math.min(3, Math.max(0.3, next)));
    }
  }

  schedule(...delays: number[]): void {
    this.clear();
    this.timers = delays.map((delay) => setTimeout(() => void this.fit(3).catch(() => {}), delay));
  }

  private async fit(rounds: number): Promise<void> {
    const { contents } = this;
    const host = contents.isDestroyed() ? undefined : parseWebUrl(contents.getURL())?.host;
    if (!host || rounds === 0) return;
    const zoom = contents.getZoomFactor();
    if (Math.abs(zoom - (applied.get(host) ?? 1)) > 0.005) return;

    const { inner, need } = (await contents.executeJavaScriptInIsolatedWorld(1001, [{ code: MEASURE }])) as { inner: number; need: number };
    if (contents.isDestroyed() || parseWebUrl(contents.getURL())?.host !== host) return;
    if (contents.getZoomFactor() !== zoom) return this.again(rounds);
    if (need > inner + 1) needs.set(host, need);
    const known = needs.get(host);
    const next = known ? fitZoom(this.panelWidth(), known) : 1;
    if (Math.abs(next - zoom) <= 0.005) return;
    applied.set(host, next);
    contents.setZoomFactor(next);
    // 缩小后页面会重新排版，可能又露出一点，再量一次
    this.again(rounds);
  }

  private again(rounds: number): void {
    setTimeout(() => void this.fit(rounds - 1).catch(() => {}), 300);
  }
}
