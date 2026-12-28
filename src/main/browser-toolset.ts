import {
  BetaAbstractBrowserToolset20260801,
  type BetaBrowserNavigateResult,
  type BetaBrowserToolsetOptions,
  type BetaScreenshotResult,
  type BetaToolsetCallContext,
  ToolError,
} from "@anthropic-ai/sdk/helpers/beta/toolsets";
import type {
  BetaBrowserClickTarget,
  BetaBrowserDoubleClickInput,
  BetaBrowserFormInputInput,
  BetaBrowserHoverInput,
  BetaBrowserKeyInput,
  BetaBrowserLeftClickInput,
  BetaBrowserNavigateInput,
  BetaBrowserReadPageInput,
  BetaBrowserRightClickInput,
  BetaBrowserScrollInput,
  BetaBrowserScrollToInput,
  BetaBrowserTripleClickInput,
  BetaBrowserTypeInput,
  BetaBrowserWaitInput,
} from "@anthropic-ai/sdk/resources/beta";
import { nativeImage, type WebContents } from "electron";
import { setTimeout as sleep } from "node:timers/promises";
import { type Chord, type Modifier, parseKeys, parseModifiers } from "../shared/keys";
import { parseWebUrl } from "../shared/url-policy";
import { type AXNode, AxRefs, renderAxTree } from "./ax-tree";

type Ctx = BetaToolsetCallContext;
type StateChange = NonNullable<Awaited<ReturnType<BetaBrowserToolsetOptions["browserState"]>>["state_changes"]>[number];

const TAB = "main";
const MAX_SCREENSHOT_EDGE = 1568;
const MAX_TEXT = 50_000;
const MODIFIER_BITS: Record<Modifier, number> = { alt: 1, ctrl: 2, cmd: 4, shift: 8 };

/** 通过 Chrome 调试接口操作一个内嵌网页。只在 agent 干活时连接，用户自己登录时页面上没有调试器。 */
export class PageDriver {
  private readonly refs = new AxRefs();
  private changes: StateChange[] = [];
  private scale = 1;
  private lastStatus: number | null = null;

  constructor(
    private readonly contents: WebContents,
    private readonly isHostAllowed: (host: string) => boolean,
  ) {}

  private readonly onNavigate = (_event: unknown, _url: string, status: number) => {
    this.lastStatus = status > 0 ? status : null;
    this.refs.clear();
  };

  /** 点链接、提交表单和跳转都绕过 navigate 的检查，在这里拦。 */
  private readonly guard = (event: Electron.Event<{ url: string; isMainFrame: boolean }>) => {
    if (!event.isMainFrame) return;
    const url = parseWebUrl(event.url);
    if (url && this.isHostAllowed(url.hostname)) return;
    event.preventDefault();
    this.changes.push({ type: "navigation_refused" });
  };

  private readonly onMessage = (_event: unknown, method: string, params: { type: string; message: string }) => {
    if (method !== "Page.javascriptDialogOpening") return;
    this.changes.push({ type: "dialog_dismissed", kind: params.type, message: params.message } as StateChange);
    void this.send("Page.handleJavaScriptDialog", { accept: false }).catch(() => {});
  };

  async attach(): Promise<void> {
    const { contents } = this;
    if (!contents.debugger.isAttached()) contents.debugger.attach("1.3");
    contents.debugger.on("message", this.onMessage);
    contents.on("did-navigate", this.onNavigate);
    contents.on("will-frame-navigate", this.guard);
    contents.on("will-redirect", this.guard);
    await this.send("Page.enable");
    await this.send("DOM.enable");
    // 让页面以为自己有焦点，这样切到别的应用时也能输入
    await this.send("Emulation.setFocusEmulationEnabled", { enabled: true });
  }

  detach(): void {
    const { contents } = this;
    if (contents.isDestroyed()) return;
    contents.debugger.off("message", this.onMessage);
    contents.off("did-navigate", this.onNavigate);
    contents.off("will-frame-navigate", this.guard);
    contents.off("will-redirect", this.guard);
    if (contents.debugger.isAttached()) contents.debugger.detach();
  }

  private async send<T = Record<string, unknown>>(method: string, params: object = {}): Promise<T> {
    const timeout = new AbortController();
    try {
      return await Promise.race([
        this.contents.debugger.sendCommand(method, params) as Promise<T>,
        sleep(15_000, undefined, { signal: timeout.signal }).then(() => {
          throw new ToolError(`${method} 超时，页面没有响应`);
        }),
      ]);
    } finally {
      timeout.abort();
    }
  }

  url(): string {
    return this.contents.getURL();
  }

  state() {
    const state_changes = this.changes;
    this.changes = [];
    return {
      tabs: [{ tab_id: TAB, title: this.contents.getTitle(), url: this.url(), active: true }],
      state_changes,
    };
  }

  /** 操作之后等页面稳定，否则下一次读取会读到旧页面。 */
  private async settle(): Promise<void> {
    await sleep(250);
    for (let waited = 0; this.contents.isLoadingMainFrame() && waited < 10_000; waited += 100) await sleep(100);
  }

  async navigate(target: string): Promise<BetaBrowserNavigateResult> {
    const history = this.contents.navigationHistory;
    this.lastStatus = null;
    if (target === "back" || target === "forward") {
      const possible = target === "back" ? history.canGoBack() : history.canGoForward();
      if (!possible) throw new ToolError(target === "back" ? "没有上一页" : "没有下一页");
      if (target === "back") history.goBack();
      else history.goForward();
    } else if (target === "reload") {
      this.contents.reload();
    } else {
      const url = parseWebUrl(target);
      if (!url) throw new ToolError("只能打开 http 或 https 网址");
      // 页面自己再跳转时 loadURL 会以 ERR_ABORTED 拒绝，不算失败
      let failure: Error | undefined;
      const loading = this.contents.loadURL(url.href).catch((error: Error & { code?: string }) => {
        if (error.code !== "ERR_ABORTED") failure = error;
      });
      await Promise.race([loading, sleep(20_000)]);
      if (failure) throw new ToolError(`打不开这个网址：${failure.message}`);
    }
    await this.settle();
    return { url: this.url(), title: this.contents.getTitle(), status: this.lastStatus ?? undefined };
  }

  private async viewport(): Promise<{ width: number; height: number }> {
    const metrics = await this.send<{ cssLayoutViewport: { clientWidth: number; clientHeight: number } }>("Page.getLayoutMetrics");
    return { width: metrics.cssLayoutViewport.clientWidth, height: metrics.cssLayoutViewport.clientHeight };
  }

  async screenshot(): Promise<BetaScreenshotResult> {
    const { width, height } = await this.viewport();
    const { data } = await this.send<{ data: string }>("Page.captureScreenshot", { format: "png" });
    this.scale = Math.min(1, MAX_SCREENSHOT_EDGE / Math.max(width, height));
    // Retina 截图是两倍大小，缩回 CSS 像素，坐标才能和点击对上
    const image = nativeImage
      .createFromBuffer(Buffer.from(data, "base64"))
      .resize({ width: Math.round(width * this.scale), height: Math.round(height * this.scale), quality: "best" });
    return { data: image.toJPEG(80).toString("base64"), mediaType: "image/jpeg" };
  }

  private nodeId(ref: string): number {
    const id = this.refs.node(ref);
    if (id === undefined) throw new ToolError(`${ref} is stale or not found on the current page. Re-read the page to get fresh references.`);
    return id;
  }

  async scrollTo(ref: string): Promise<void> {
    await this.send("DOM.scrollIntoViewIfNeeded", { backendNodeId: this.nodeId(ref) }).catch(() => {
      throw new ToolError(`${ref} 已经不在页面上或不可见，请重新读取页面`);
    });
  }

  private async point(target: BetaBrowserClickTarget): Promise<{ x: number; y: number }> {
    if (target.type === "coordinate") {
      const { width, height } = await this.viewport();
      const point = { x: target.x / this.scale, y: target.y / this.scale };
      if (point.x < 0 || point.y < 0 || point.x >= width || point.y >= height) throw new ToolError("坐标在页面可见范围之外");
      return point;
    }
    await this.scrollTo(target.ref);
    const { quads } = await this.send<{ quads: number[][] }>("DOM.getContentQuads", { backendNodeId: this.nodeId(target.ref) });
    const quad = quads[0];
    if (!quad) throw new ToolError(`${target.ref} 不可见，点不到`);
    const [x1 = 0, y1 = 0, x2 = 0, y2 = 0, x3 = 0, y3 = 0, x4 = 0, y4 = 0] = quad;
    return { x: (x1 + x2 + x3 + x4) / 4, y: (y1 + y2 + y3 + y4) / 4 };
  }

  async hover(target: BetaBrowserClickTarget): Promise<void> {
    await this.send("Input.dispatchMouseEvent", { type: "mouseMoved", ...(await this.point(target)) });
  }

  async click(target: BetaBrowserClickTarget, options: { button?: "left" | "right"; count?: number; modifiers?: string | null } = {}) {
    const { button = "left", count = 1 } = options;
    const modifiers = bits(parseModifiers(options.modifiers));
    const point = await this.point(target);
    await this.send("Input.dispatchMouseEvent", { type: "mouseMoved", ...point, modifiers });
    for (let clickCount = 1; clickCount <= count; clickCount++) {
      const press = { ...point, button, clickCount, modifiers };
      await this.send("Input.dispatchMouseEvent", { type: "mousePressed", ...press });
      await this.send("Input.dispatchMouseEvent", { type: "mouseReleased", ...press });
    }
    await this.settle();
  }

  async scroll(input: BetaBrowserScrollInput): Promise<void> {
    const amount = input.scroll_amount ?? 3;
    if (amount < 1 || amount > 10) throw new ToolError("scroll_amount 要在 1 到 10 之间");
    const delta = amount * 100;
    const [deltaX, deltaY] = { up: [0, -delta], down: [0, delta], left: [-delta, 0], right: [delta, 0] }[input.scroll_direction] as [number, number];
    await this.send("Input.dispatchMouseEvent", { type: "mouseWheel", ...(await this.point(input.target)), deltaX, deltaY });
    await sleep(300);
  }

  async type(text: string): Promise<void> {
    await this.send("Input.insertText", { text });
    await sleep(100);
  }

  async keys(text: string, repeat: number): Promise<void> {
    if (repeat < 1 || repeat > 100) throw new ToolError("repeat 要在 1 到 100 之间");
    const chords = parseKeys(text);
    for (let i = 0; i < repeat; i++) {
      for (const chord of chords) await this.press(chord);
    }
    await this.settle();
  }

  private async press(chord: Chord): Promise<void> {
    const { event, commands } = toKeyEvent(chord, process.platform === "darwin");
    await this.send("Input.dispatchKeyEvent", { type: event.text ? "keyDown" : "rawKeyDown", ...event, commands });
    await this.send("Input.dispatchKeyEvent", { type: "keyUp", ...event, text: undefined });
  }

  async readPage(input: BetaBrowserReadPageInput): Promise<string> {
    const { nodes } = await this.send<{ nodes: AXNode[] }>("Accessibility.getFullAXTree");
    const root = input.ref ? this.nodeId(input.ref) : undefined;
    const text = renderAxTree(nodes, this.refs, { interactiveOnly: input.filter === "interactive", depth: input.depth ?? 15, rootNode: root });
    return clip(text);
  }

  async pageText(): Promise<string> {
    const { result } = await this.send<{ result: { value?: string } }>("Runtime.evaluate", {
      expression: "document.body ? document.body.innerText : ''",
      returnByValue: true,
    });
    return clip(result.value ?? "");
  }

  async setValue(ref: string, value: unknown): Promise<string> {
    const { object } = await this.send<{ object: { objectId: string } }>("DOM.resolveNode", { backendNodeId: this.nodeId(ref) }).catch(() => {
      throw new ToolError(`${ref} 已经不在页面上，请重新读取页面`);
    });
    const { result } = await this.send<{ result: { value?: string } }>("Runtime.callFunctionOn", {
      objectId: object.objectId,
      functionDeclaration: SET_VALUE,
      arguments: [{ value }],
      returnByValue: true,
    });
    if (result.value) throw new ToolError(result.value);
    await this.settle();
    return `${ref} 已填好`;
  }
}

/** 在页面里运行。成功返回空字符串，失败返回原因。 */
const SET_VALUE = `function (value) {
  const fire = () => {
    this.dispatchEvent(new Event("input", { bubbles: true }));
    this.dispatchEvent(new Event("change", { bubbles: true }));
  };
  if (this instanceof HTMLSelectElement) {
    const wanted = String(value);
    const option = [...this.options].find((o) => o.value === wanted || o.label.trim() === wanted.trim());
    if (!option) return "没有这个选项。可选：" + [...this.options].slice(0, 50).map((o) => o.label).join("、");
    this.value = option.value;
    fire();
    return "";
  }
  if (this instanceof HTMLInputElement && (this.type === "checkbox" || this.type === "radio")) {
    if (this.checked !== (value === true || value === "true")) this.click();
    return "";
  }
  if (this instanceof HTMLInputElement || this instanceof HTMLTextAreaElement) {
    // 走原型上的 setter，React 这类框架才会认为值变了
    const proto = this instanceof HTMLInputElement ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value").set.call(this, String(value));
    fire();
    return "";
  }
  return "这个元素不是表单控件，请点击它再输入";
}`;

const clip = (text: string) =>
  text.length > MAX_TEXT ? `${text.slice(0, MAX_TEXT)}\n（内容过长，已截断。用更小的 depth 或 ref 缩小范围）` : text;

const bits = (modifiers: Modifier[]) => modifiers.reduce((sum, modifier) => sum | MODIFIER_BITS[modifier], 0);

const NAMED_KEYS: Record<string, { key: string; code: string; vk: number; text?: string }> = {
  enter: { key: "Enter", code: "Enter", vk: 13, text: "\r" },
  return: { key: "Enter", code: "Enter", vk: 13, text: "\r" },
  tab: { key: "Tab", code: "Tab", vk: 9 },
  escape: { key: "Escape", code: "Escape", vk: 27 },
  esc: { key: "Escape", code: "Escape", vk: 27 },
  backspace: { key: "Backspace", code: "Backspace", vk: 8 },
  delete: { key: "Delete", code: "Delete", vk: 46 },
  space: { key: " ", code: "Space", vk: 32, text: " " },
  arrowup: { key: "ArrowUp", code: "ArrowUp", vk: 38 },
  up: { key: "ArrowUp", code: "ArrowUp", vk: 38 },
  arrowdown: { key: "ArrowDown", code: "ArrowDown", vk: 40 },
  down: { key: "ArrowDown", code: "ArrowDown", vk: 40 },
  arrowleft: { key: "ArrowLeft", code: "ArrowLeft", vk: 37 },
  left: { key: "ArrowLeft", code: "ArrowLeft", vk: 37 },
  arrowright: { key: "ArrowRight", code: "ArrowRight", vk: 39 },
  right: { key: "ArrowRight", code: "ArrowRight", vk: 39 },
  home: { key: "Home", code: "Home", vk: 36 },
  end: { key: "End", code: "End", vk: 35 },
  pageup: { key: "PageUp", code: "PageUp", vk: 33 },
  page_up: { key: "PageUp", code: "PageUp", vk: 33 },
  pagedown: { key: "PageDown", code: "PageDown", vk: 34 },
  page_down: { key: "PageDown", code: "PageDown", vk: 34 },
};

const EDIT_COMMANDS: Record<string, string> = { a: "selectAll", c: "copy", x: "cut", v: "paste", z: "undo" };

export function toKeyEvent(chord: Chord, mac: boolean) {
  const lower = chord.key.toLowerCase();
  let modifiers = chord.modifiers;
  const command = modifiers.length === 1 && (modifiers[0] === "ctrl" || modifiers[0] === "cmd") ? EDIT_COMMANDS[lower] : undefined;
  // agent 常写 ctrl+a。在 Mac 上按 cmd 发，并附上编辑命令，否则合成的快捷键不生效
  if (command) modifiers = [mac ? "cmd" : "ctrl"];
  const printable = !modifiers.some((modifier) => modifier !== "shift");

  const named = NAMED_KEYS[lower];
  let event: { key: string; code: string; windowsVirtualKeyCode: number; modifiers: number; text?: string };
  if (named) {
    event = { key: named.key, code: named.code, windowsVirtualKeyCode: named.vk, modifiers: bits(modifiers), text: printable ? named.text : undefined };
  } else if (/^f([1-9]|1[0-2])$/.test(lower)) {
    const name = lower.toUpperCase();
    event = { key: name, code: name, windowsVirtualKeyCode: 111 + Number(lower.slice(1)), modifiers: bits(modifiers) };
  } else if ([...chord.key].length === 1) {
    const key = modifiers.includes("shift") ? chord.key.toUpperCase() : chord.key;
    const letter = /^[a-z]$/.test(lower);
    const digit = /^[0-9]$/.test(lower);
    event = {
      key,
      code: letter ? `Key${lower.toUpperCase()}` : digit ? `Digit${lower}` : "",
      windowsVirtualKeyCode: letter || digit ? lower.toUpperCase().charCodeAt(0) : 0,
      modifiers: bits(modifiers),
      text: printable ? key : undefined,
    };
  } else {
    throw new ToolError(`不认识的按键：${chord.key}`);
  }
  return { event, commands: mac && command ? [command] : undefined };
}

/** 把 Claude 的浏览器工具接到内嵌网页上。没有实现的成员 SDK 会自动标成不可用。 */
export class BrowserToolset extends BetaAbstractBrowserToolset20260801 {
  constructor(
    private readonly page: PageDriver,
    options: Omit<BetaBrowserToolsetOptions, "browserState">,
  ) {
    super({ ...options, browserState: () => page.state() });
  }

  protected override navigate(_ctx: Ctx, input: BetaBrowserNavigateInput) {
    return this.page.navigate(input.url);
  }
  protected override screenshot() {
    return this.page.screenshot();
  }
  protected override left_click(_ctx: Ctx, input: BetaBrowserLeftClickInput) {
    return this.page.click(input.target, { modifiers: input.modifiers });
  }
  protected override right_click(_ctx: Ctx, input: BetaBrowserRightClickInput) {
    return this.page.click(input.target, { button: "right", modifiers: input.modifiers });
  }
  protected override double_click(_ctx: Ctx, input: BetaBrowserDoubleClickInput) {
    return this.page.click(input.target, { count: 2, modifiers: input.modifiers });
  }
  protected override triple_click(_ctx: Ctx, input: BetaBrowserTripleClickInput) {
    return this.page.click(input.target, { count: 3, modifiers: input.modifiers });
  }
  protected override hover(_ctx: Ctx, input: BetaBrowserHoverInput) {
    return this.page.hover(input.target);
  }
  protected override scroll(_ctx: Ctx, input: BetaBrowserScrollInput) {
    return this.page.scroll(input);
  }
  protected override scroll_to(_ctx: Ctx, input: BetaBrowserScrollToInput) {
    return this.page.scrollTo(input.target.ref);
  }
  protected override type_(_ctx: Ctx, input: BetaBrowserTypeInput) {
    return this.page.type(input.text);
  }
  protected override key(_ctx: Ctx, input: BetaBrowserKeyInput) {
    return this.page.keys(input.text, input.repeat ?? 1);
  }
  protected override form_input(_ctx: Ctx, input: BetaBrowserFormInputInput) {
    return this.page.setValue(input.target.ref, input.value);
  }
  protected override read_page(_ctx: Ctx, input: BetaBrowserReadPageInput) {
    return this.page.readPage(input);
  }
  protected override get_page_text() {
    return this.page.pageText();
  }
  protected override async wait(ctx: Ctx, input: BetaBrowserWaitInput) {
    if (input.duration < 0 || input.duration > 30) throw new ToolError("最多等 30 秒");
    await sleep(input.duration * 1000, undefined, { signal: ctx.signal ?? undefined });
  }
}
