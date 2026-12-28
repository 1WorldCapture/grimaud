import { nativeImage, type WebContents } from "electron";
import { setTimeout as sleep } from "node:timers/promises";
import { z } from "zod";
import { type Chord, type Modifier, parseKeys, parseModifiers } from "../shared/keys";
import { parseWebUrl } from "../shared/url-policy";
import { type AXNode, AxRefs, renderAxTree } from "./ax-tree";
import { type AgentTool, defineTool, ToolError, type ToolOutput, WAIT } from "./tools";

type Target = { ref: string } | { x: number; y: number };

const MAX_SCREENSHOT_EDGE = 1568;
const MAX_TEXT = 50_000;
const MODIFIER_BITS: Record<Modifier, number> = { alt: 1, ctrl: 2, cmd: 4, shift: 8 };

/** 通过 Chrome 调试接口操作一个内嵌网页。只在 agent 干活时连接，用户自己登录时页面上没有调试器。 */
export class PageDriver {
  private readonly refs = new AxRefs();
  private notices: string[] = [];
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
    this.notices.push(`页面想跳转到 ${url?.hostname ?? "别的地址"}，已拦下。确实需要去的话，用 navigate 打开，会先问用户`);
  };

  private readonly onMessage = (_event: unknown, method: string, params: { type: string; message: string }) => {
    if (method !== "Page.javascriptDialogOpening") return;
    this.notices.push(`页面弹出 ${params.type} 对话框，已取消：${params.message.slice(0, 500)}`);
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

  /** 每一步之后告诉 agent 现在在哪个页面、刚才发生了什么。 */
  state(): string {
    const notices = this.notices;
    this.notices = [];
    return [`当前页面：${this.contents.getTitle()} ${this.url()}`, ...notices].join("\n");
  }

  /** 操作之后等页面稳定，否则下一次读取会读到旧页面。 */
  private async settle(): Promise<void> {
    await sleep(250);
    for (let waited = 0; this.contents.isLoadingMainFrame() && waited < 10_000; waited += 100) await sleep(100);
  }

  async navigate(target: string): Promise<string> {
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
    return this.lastStatus ? `已打开，HTTP ${this.lastStatus}` : "已打开";
  }

  private async viewport(): Promise<{ width: number; height: number }> {
    const metrics = await this.send<{ cssLayoutViewport: { clientWidth: number; clientHeight: number } }>("Page.getLayoutMetrics");
    return { width: metrics.cssLayoutViewport.clientWidth, height: metrics.cssLayoutViewport.clientHeight };
  }

  async screenshot(): Promise<NonNullable<ToolOutput["image"]>> {
    const { width, height } = await this.viewport();
    const { data } = await this.send<{ data: string }>("Page.captureScreenshot", { format: "png" });
    this.scale = Math.min(1, MAX_SCREENSHOT_EDGE / Math.max(width, height));
    // Retina 截图是两倍大小，缩回 CSS 像素，坐标才能和点击对上
    const image = nativeImage
      .createFromBuffer(Buffer.from(data, "base64"))
      .resize({ width: Math.round(width * this.scale), height: Math.round(height * this.scale), quality: "best" });
    return { data: image.toJPEG(80).toString("base64"), mimeType: "image/jpeg" };
  }

  private nodeId(ref: string): number {
    const id = this.refs.node(ref);
    if (id === undefined) throw new ToolError(`${ref} 已经失效或不在当前页面，请重新读取页面`);
    return id;
  }

  async scrollTo(ref: string): Promise<void> {
    await this.send("DOM.scrollIntoViewIfNeeded", { backendNodeId: this.nodeId(ref) }).catch(() => {
      throw new ToolError(`${ref} 已经不在页面上或不可见，请重新读取页面`);
    });
  }

  private async point(target: Target): Promise<{ x: number; y: number }> {
    if ("x" in target) {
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

  async hover(target: Target): Promise<void> {
    await this.send("Input.dispatchMouseEvent", { type: "mouseMoved", ...(await this.point(target)) });
  }

  async click(target: Target, options: { button?: "left" | "right"; count?: number; modifiers?: string } = {}) {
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

  async scroll(direction: "up" | "down" | "left" | "right", amount: number, target?: Target): Promise<void> {
    const delta = amount * 100;
    const { width, height } = await this.viewport();
    const at = target ? await this.point(target) : { x: width / 2, y: height / 2 };
    const [deltaX, deltaY] = { up: [0, -delta], down: [0, delta], left: [-delta, 0], right: [delta, 0] }[direction] as [number, number];
    await this.send("Input.dispatchMouseEvent", { type: "mouseWheel", ...at, deltaX, deltaY });
    await sleep(300);
  }

  async type(text: string): Promise<void> {
    await this.send("Input.insertText", { text });
    await sleep(100);
  }

  async keys(text: string, repeat: number): Promise<void> {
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

  async readPage(input: { interactive_only: boolean; depth: number; ref?: string }): Promise<string> {
    const { nodes } = await this.send<{ nodes: AXNode[] }>("Accessibility.getFullAXTree");
    const root = input.ref ? this.nodeId(input.ref) : undefined;
    const text = renderAxTree(nodes, this.refs, { interactiveOnly: input.interactive_only, depth: input.depth, rootNode: root });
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

export interface BrowserPolicy {
  /** 用户允许 agent 操作这个网址所在的主机时返回 true，必要时先问用户 */
  allow(url: string): Promise<boolean>;
}

const DENIED = "用户没有允许访问这个网站，请不要重试";

/** 操作内嵌网页的工具。每一步之前都检查当前页面在不在允许的网站里。 */
export function browserTools(page: PageDriver, policy: BrowserPolicy): AgentTool[] {
  const step = <S extends z.ZodObject>(options: {
    name: string;
    description: string;
    input: S;
    needsVision?: boolean;
    run(input: z.output<S>): Promise<ToolOutput | string | void>;
  }) =>
    defineTool({
      ...options,
      run: async (input) => {
        // 用户可能自己把页面切到了别的网站，所以每一步都看当前页面在哪
        if (options.name !== "navigate" && page.url() && !(await policy.allow(page.url()))) throw new ToolError(DENIED);
        const result = await options.run(input);
        const output = typeof result === "string" ? { text: result } : (result ?? {});
        return { ...output, text: [output.text || (output.image ? "" : "完成"), page.state()].filter(Boolean).join("\n\n") };
      },
    });
  const ref = z.string().describe("read_page 返回的编号，例如 ref_12");
  const x = z.number().describe("截图里的横坐标，像素");
  const y = z.number().describe("截图里的纵坐标，像素");
  const button = z.enum(["left", "right"]).default("left");
  const count = z.int().min(1).max(3).default(1).describe("连续点几下，2 是双击");
  const modifiers = z.string().optional().describe("同时按住的修饰键，例如 shift 或 cmd+shift");
  const direction = z.enum(["up", "down", "left", "right"]);
  const amount = z.int().min(1).max(10).default(3);

  return [
    step({
      name: "navigate",
      description: "打开网址，或用 back、forward、reload 后退、前进、刷新。",
      input: z.object({ url: z.string() }),
      run: async ({ url }) => {
        if (!["back", "forward", "reload"].includes(url)) {
          if (!parseWebUrl(url)) throw new ToolError("只能打开 http 或 https 网址");
          if (!(await policy.allow(url))) throw new ToolError(DENIED);
        }
        return page.navigate(url);
      },
    }),
    step({
      name: "read_page",
      description: "读取页面的结构。每个元素后面的 [ref_N] 是它的编号，点击和填写时用。",
      input: z.object({
        interactive_only: z.boolean().default(false).describe("只看能操作的元素"),
        depth: z.int().min(1).max(50).default(15),
        ref: ref.optional().describe("只读这个元素里面的内容"),
      }),
      run: (input) => page.readPage(input),
    }),
    step({ name: "get_page_text", description: "读取页面上的全部文字，适合看文章和长内容。", input: z.object({}), run: () => page.pageText() }),
    step({
      name: "click",
      description: "点击一个元素。",
      input: z.object({ ref, button, count, modifiers }),
      run: ({ ref, ...options }) => page.click({ ref }, options),
    }),
    step({
      name: "fill_field",
      description: "设置输入框、下拉菜单、复选框的值。下拉菜单填选项的文字，复选框填 true 或 false。",
      input: z.object({ ref, value: z.string() }),
      run: ({ ref, value }) => page.setValue(ref, value),
    }),
    step({ name: "type_text", description: "在当前有焦点的地方输入文字。先点击输入框。", input: z.object({ text: z.string() }), run: ({ text }) => page.type(text) }),
    step({
      name: "press_key",
      description: "按键或快捷键，例如 Enter、cmd+a。多个按键用空格隔开。",
      input: z.object({ keys: z.string(), repeat: z.int().min(1).max(100).default(1) }),
      run: ({ keys, repeat }) => page.keys(keys, repeat),
    }),
    step({
      name: "scroll",
      description: "滚动页面。给出 ref 时滚动那个元素所在的区域。",
      input: z.object({ direction, amount, ref: ref.optional() }),
      run: ({ direction, amount, ref }) => page.scroll(direction, amount, ref ? { ref } : undefined),
    }),
    step({ name: "hover", description: "把鼠标移到一个元素上。", input: z.object({ ref }), run: ({ ref }) => page.hover({ ref }) }),
    defineTool({ name: "wait", ...WAIT }),
    step({ name: "screenshot", description: "截取页面当前可见的部分。", input: z.object({}), needsVision: true, run: async () => ({ image: await page.screenshot() }) }),
    step({
      name: "click_at",
      description: "按最近一次截图里的坐标点击。优先用 click。",
      input: z.object({ x, y, button, count, modifiers }),
      needsVision: true,
      run: ({ x, y, ...options }) => page.click({ x, y }, options),
    }),
    step({
      name: "scroll_at",
      description: "在最近一次截图里的某个坐标上滚动。",
      input: z.object({ x, y, direction, amount }),
      needsVision: true,
      run: ({ x, y, direction, amount }) => page.scroll(direction, amount, { x, y }),
    }),
  ];
}
