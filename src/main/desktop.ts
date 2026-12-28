import {
  BetaAbstractComputerToolset20260801,
  type BetaComputerToolsetOptions,
  type BetaScreenshotResult,
  type BetaToolsetCallContext,
  ToolError,
} from "@anthropic-ai/sdk/helpers/beta/toolsets";
import { betaZodTool } from "@anthropic-ai/sdk/helpers/beta/zod";
import type {
  BetaComputerDoubleClickInput,
  BetaComputerKeyInput,
  BetaComputerLeftClickDragInput,
  BetaComputerLeftClickInput,
  BetaComputerRightClickInput,
  BetaComputerScrollInput,
  BetaComputerTypeInput,
  BetaComputerWaitInput,
} from "@anthropic-ai/sdk/resources/beta";
import type { CuaDriverLike, ToolResult, WindowInfo } from "@trycua/cua-driver";
import { execFile } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";
import { promisify } from "node:util";
import { z } from "zod";
import { type Chord, parseKeys } from "../shared/keys";
import type { DesktopAppConfig, DesktopPermissions, DesktopWindow, InstalledApp } from "../shared/types";

type Ctx = BetaToolsetCallContext;

// Cua Driver 默认上报匿名使用数据。这几个开关要在加载它之前设好。
process.env["DO_NOT_TRACK"] = "1";
process.env["CUA_TELEMETRY"] = "0";
process.env["CUA_DRIVER_RS_TELEMETRY_ENABLED"] = "false";

export type PointerListener = (x: number, y: number) => void;

/** 整个进程只能有一个 Cua Driver 运行时，所有桌面应用共用。 */
export class Desktop {
  private driver: Promise<CuaDriverLike> | null = null;
  private accepted: Promise<Map<string, Set<string>>> | null = null;

  private load(): Promise<CuaDriverLike> {
    this.driver ??= import("@trycua/cua-driver").then(({ CuaDriver }) =>
      // embedded：在我们的进程里运行，沿用 Grimaud 自己拿到的系统权限，不需要另装 CuaDriver.app
      CuaDriver.create({ embedded: true, claudeCodeCompatibility: false } as Parameters<typeof CuaDriver.create>[0]),
    );
    return this.driver;
  }

  async permissions(request: boolean): Promise<DesktopPermissions> {
    if (process.platform !== "darwin") return { accessibility: true, screenRecording: true };
    const cua = await import("@trycua/cua-driver");
    const status = request ? cua.requestMacOsPermissions() : cua.currentMacOsPermissionStatus();
    return { accessibility: status.accessibility, screenRecording: status.screenRecording };
  }

  async openScreenRecordingSettings(): Promise<void> {
    (await import("@trycua/cua-driver")).openMacOsScreenRecordingSettings();
  }

  async installedApps(): Promise<InstalledApp[]> {
    const { apps } = await (await this.load()).listApps({} as never);
    const seen = new Set<string>();
    return apps
      .filter((app) => {
        const key = app.bundleId ?? app.launchPath ?? app.name;
        return app.name && !seen.has(key) && seen.add(key);
      })
      .map(({ name, bundleId, launchPath, running }) => ({ name, bundleId, launchPath, running }))
      .sort((a, b) => Number(b.running) - Number(a.running) || a.name.localeCompare(b.name));
  }

  async windows(app: DesktopAppConfig): Promise<DesktopWindow[]> {
    const driver = await this.load();
    const [{ apps }, { windows }] = await Promise.all([driver.listApps({} as never), driver.listWindows({} as never)]);
    const pids = new Set(
      apps
        .filter((item) => item.running && (app.bundleId ? item.bundleId === app.bundleId : item.name === app.name))
        .map((item) => item.pid),
    );
    const mine = (window: WindowInfo) =>
      window.pid !== undefined && (pids.has(window.pid) || (!app.bundleId && window.appName === app.name));
    return windows
      .filter((window) => mine(window) && !window.minimized && (window.layer ?? 0) === 0)
      .filter((window) => window.bounds.width >= 80 && window.bounds.height >= 60)
      .map((window) => ({
        windowId: String(window.windowId),
        pid: window.pid as number,
        title: window.title,
        width: window.bounds.width,
        height: window.bounds.height,
      }))
      .sort((a, b) => b.width * b.height - a.width * a.height);
  }

  /** 在后台打开应用，等它的窗口出现。 */
  async launch(app: DesktopAppConfig): Promise<DesktopWindow[]> {
    const args = app.bundleId && process.platform === "darwin" ? { bundle_id: app.bundleId } : { launch_path: app.launchPath, name: app.name };
    await this.call("launch_app", args);
    for (let i = 0; i < 20; i++) {
      const windows = await this.windows(app);
      if (windows.length > 0) return windows;
      await sleep(500);
    }
    return [];
  }

  /** 把真正的窗口叫到前台，让用户自己动手。 */
  async focus(app: DesktopAppConfig, window: DesktopWindow | null): Promise<void> {
    if (process.platform === "darwin" && app.bundleId) await promisify(execFile)("/usr/bin/open", ["-b", app.bundleId]);
    else if (window) await this.call("bring_to_front", { pid: window.pid, window_id: Number(window.windowId) });
  }

  /**
   * 在后台执行一个操作。各平台、各工具接受的参数不一样（Mac 的 set_value 就不收 delivery_mode），
   * 所以先查驱动自己公布的参数表。
   */
  async act(name: string, args: Record<string, unknown>): Promise<ToolResult> {
    this.accepted ??= this.load().then(async (driver) => {
      const { tools } = JSON.parse(await driver.listToolsJson()) as { tools: { name: string; inputSchema?: { properties?: object } }[] };
      return new Map(tools.map((tool) => [tool.name, new Set(Object.keys(tool.inputSchema?.properties ?? {}))]));
    });
    return this.call(name, { ...args, ...backgroundArgs(name, (await this.accepted).get(name)) });
  }

  async call(name: string, args: Record<string, unknown>): Promise<ToolResult> {
    const result = await (await this.load()).callTool(name, JSON.stringify(args));
    if (result.isError) throw new ToolError(result.text || result.errorCode || `${name} 失败`);
    return result;
  }

  async shutdown(): Promise<void> {
    await (await this.driver)?.shutdown();
  }
}

/** 只走辅助功能接口的工具：没有前台方式，所以不收 delivery_mode 也不会抢焦点。 */
const ALWAYS_BACKGROUND = new Set(["set_value", "invoke_menu"]);

export function backgroundArgs(name: string, accepted: Set<string> | undefined): { delivery_mode?: "background" } {
  if (accepted?.has("delivery_mode")) return { delivery_mode: "background" };
  if (accepted && ALWAYS_BACKGROUND.has(name)) return {};
  throw new ToolError(`Cua Driver 的 ${name} 不能指定后台方式，为免抢走用户的焦点，没有执行`);
}

/** 一个桌面应用当前正在看、正在操作的窗口。画面和操作都跟着它走。 */
export class WindowSession {
  current: DesktopWindow | null = null;
  private image = { width: 0, height: 0 };

  constructor(
    private readonly desktop: Desktop,
    private readonly app: DesktopAppConfig,
    private readonly onWindow: (window: DesktopWindow | null) => void,
    private readonly onPointer: PointerListener,
  ) {}

  private get session() {
    return `grimaud-${this.app.id.slice(0, 8)}`;
  }

  async windows(): Promise<DesktopWindow[]> {
    return this.desktop.windows(this.app);
  }

  /** 沿用当前窗口；它关掉了就换成最大的那个。 */
  async refresh(options: { launch: boolean }): Promise<DesktopWindow | null> {
    let windows = await this.windows();
    if (windows.length === 0 && options.launch) windows = await this.desktop.launch(this.app);
    this.use(windows.find((window) => window.windowId === this.current?.windowId) ?? windows[0] ?? null);
    return this.current;
  }

  private use(window: DesktopWindow | null): void {
    if (window?.windowId !== this.current?.windowId) {
      this.image = { width: 0, height: 0 };
      this.onWindow(window);
    }
    this.current = window;
  }

  async switchTo(windowId: string): Promise<void> {
    const window = (await this.windows()).find((item) => item.windowId === windowId);
    if (!window) throw new ToolError("这个窗口不存在，请重新列出窗口");
    this.use(window);
  }

  private async target() {
    const window = await this.refresh({ launch: true });
    if (!window) throw new ToolError(`${this.app.name} 没有打开的窗口`);
    return { pid: window.pid, window_id: Number(window.windowId), session: this.session };
  }

  async read(options: { tree: boolean; query?: string }): Promise<{ text: string; image: string; mediaType: string }> {
    const result = await this.desktop.call("get_window_state", {
      ...(await this.target()),
      include_accessibility_tree: options.tree,
      include_screenshot: true,
      ...(options.query ? { query: options.query } : {}),
    });
    const image = result.images[0];
    if (!image) throw new ToolError("截不到这个窗口。请确认已给 Grimaud 屏幕录制权限，并且窗口没有最小化。");
    const data = result.structuredJson ? (JSON.parse(result.structuredJson) as Record<string, unknown>) : {};
    const width = Number(data["screenshot_width"]);
    const height = Number(data["screenshot_height"]);
    if (width > 0 && height > 0) this.image = { width, height };
    return { text: result.text, image: image.dataBase64, mediaType: image.mimeType };
  }

  /** agent 的坐标是截图里的像素，和 Cua Driver 用的一样，只检查有没有越界。 */
  private point(coordinate: readonly number[] | null | undefined): { x: number; y: number } {
    const [x, y] = coordinate ?? [];
    if (x === undefined || y === undefined) throw new ToolError("请给出坐标：后台操作没有鼠标位置可用");
    const { width, height } = this.image;
    if (width === 0) throw new ToolError("请先截图或读取窗口，再用坐标操作");
    if (x < 0 || y < 0 || x >= width || y >= height) throw new ToolError(`[${x}, ${y}] 在 ${width}x${height} 的截图之外`);
    this.onPointer(x / width, y / height);
    return { x, y };
  }

  /**
   * 只用后台方式。做不到时把原因告诉 agent，不自动改成前台，免得抢走用户的焦点。
   */
  private async act(name: string, args: Record<string, unknown>): Promise<string> {
    const target = await this.target();
    const result = await this.desktop.act(name, { ...target, ...args });
    // 按元素点击时坐标由驱动算出，从结果里取出来，好在画面上标出位置
    const hit = /window_point=\(([\d.]+), ([\d.]+)\)/.exec(result.text);
    if (hit && args["x"] === undefined && this.image.width > 0) {
      this.onPointer(Number(hit[1]) / this.image.width, Number(hit[2]) / this.image.height);
    }
    await sleep(200);
    return result.text.replace(/\s+/g, " ").slice(0, 600);
  }

  click(coordinate: readonly number[] | null | undefined, options: { button?: "left" | "right"; count?: number } = {}) {
    return this.act("click", { ...this.point(coordinate), button: options.button ?? "left", count: options.count ?? 1 });
  }

  clickElement(token: string) {
    return this.act("click", { element_token: token });
  }

  setElement(token: string, value: string) {
    return this.act("set_value", { element_token: token, value });
  }

  drag(from: readonly number[], to: readonly number[]) {
    const start = this.point(from);
    const end = this.point(to);
    return this.act("drag", { from_x: start.x, from_y: start.y, to_x: end.x, to_y: end.y });
  }

  scroll(input: BetaComputerScrollInput) {
    if (input.scroll_amount < 1 || input.scroll_amount > 50) throw new ToolError("scroll_amount 要在 1 到 50 之间");
    return this.act("scroll", { ...this.point(input.coordinate), direction: input.scroll_direction, amount: input.scroll_amount });
  }

  type(text: string, token?: string) {
    return this.act("type_text", { text, ...(token ? { element_token: token } : {}) });
  }

  async keys(text: string, repeat: number): Promise<string> {
    if (repeat < 1 || repeat > 100) throw new ToolError("repeat 要在 1 到 100 之间");
    let last = "";
    for (let i = 0; i < repeat; i++) {
      for (const chord of parseKeys(text)) last = await this.act("press_key", toDriverKey(chord));
    }
    return last;
  }

  menu(path: string[]) {
    return this.act("invoke_menu", { path });
  }
}

const KEY_ALIASES: Record<string, string> = {
  enter: "return",
  esc: "escape",
  page_up: "pageup",
  page_down: "pagedown",
  arrowup: "up",
  arrowdown: "down",
  arrowleft: "left",
  arrowright: "right",
  backspace: "delete",
  delete: "forwarddelete",
};

/** Cua Driver 按 macOS 的叫法：delete 是退格，forwarddelete 才是向后删。 */
export function toDriverKey(chord: Chord, mac = process.platform === "darwin"): { key: string; modifiers: string[] } {
  const lower = chord.key.toLowerCase();
  const alias = KEY_ALIASES[lower];
  const macOnly = lower === "backspace" || lower === "delete";
  return { key: alias && (mac || !macOnly) ? alias : lower, modifiers: chord.modifiers };
}

/** 按坐标操作窗口的一组标准工具。 */
export class WindowToolset extends BetaAbstractComputerToolset20260801 {
  constructor(
    private readonly window: WindowSession,
    options: BetaComputerToolsetOptions,
  ) {
    super(options);
  }

  protected override async screenshot(): Promise<BetaScreenshotResult> {
    const { image, mediaType } = await this.window.read({ tree: false });
    return { data: image, mediaType: mediaType as BetaScreenshotResult["mediaType"] };
  }
  protected override left_click(_ctx: Ctx, input: BetaComputerLeftClickInput) {
    refuseModifier(input.text);
    return this.window.click(input.coordinate);
  }
  protected override right_click(_ctx: Ctx, input: BetaComputerRightClickInput) {
    refuseModifier(input.text);
    return this.window.click(input.coordinate, { button: "right" });
  }
  protected override double_click(_ctx: Ctx, input: BetaComputerDoubleClickInput) {
    refuseModifier(input.text);
    return this.window.click(input.coordinate, { count: 2 });
  }
  protected override left_click_drag(_ctx: Ctx, input: BetaComputerLeftClickDragInput) {
    refuseModifier(input.text);
    return this.window.drag(input.start_coordinate, input.coordinate);
  }
  protected override scroll(_ctx: Ctx, input: BetaComputerScrollInput) {
    refuseModifier(input.text);
    return this.window.scroll(input);
  }
  protected override type_(_ctx: Ctx, input: BetaComputerTypeInput) {
    return this.window.type(input.text);
  }
  protected override key(_ctx: Ctx, input: BetaComputerKeyInput) {
    return this.window.keys(input.text, input.repeat ?? 1);
  }
  protected override async wait(ctx: Ctx, input: BetaComputerWaitInput) {
    if (input.duration < 0 || input.duration > 30) throw new ToolError("最多等 30 秒");
    await sleep(input.duration * 1000, undefined, { signal: ctx.signal ?? undefined });
  }
}

function refuseModifier(text: string | null | undefined): void {
  if (text) throw new ToolError("后台点击不支持同时按住修饰键");
}

/** 按界面元素操作的工具。比坐标可靠，后台也最稳，所以让 agent 优先用。 */
export function windowTools(window: WindowSession, approve: () => Promise<boolean>) {
  const gated = async (action: () => Promise<string>) => {
    if (!(await approve())) throw new ToolError("用户没有允许这次操作，请不要重试");
    return (await action()) || "完成";
  };
  return [
    betaZodTool({
      name: "read_window",
      description:
        "读取当前窗口的界面元素树和截图。树里第 [N] 行的 element_token 是「snapshot_id:N」。每次读取后旧的 token 失效。元素很多时用 query 只看匹配的部分。",
      inputSchema: z.object({ query: z.string().optional().describe("只返回匹配这段文字的元素") }),
      run: async ({ query }) => {
        const { text, image, mediaType } = await window.read({ tree: true, query });
        return [
          { type: "text" as const, text: text || "（没有可读取的界面元素，请看截图）" },
          { type: "image" as const, source: { type: "base64" as const, media_type: mediaType as "image/png" | "image/jpeg", data: image } },
        ];
      },
    }),
    betaZodTool({
      name: "click_element",
      description: "在后台点击 read_window 返回的一个元素。优先用它，而不是按坐标点击。",
      inputSchema: z.object({ element_token: z.string() }),
      run: ({ element_token }) => gated(() => window.clickElement(element_token)),
    }),
    betaZodTool({
      name: "type_into_element",
      description: "让一个文本框获得焦点并输入文字。",
      inputSchema: z.object({ element_token: z.string(), text: z.string() }),
      run: ({ element_token, text }) => gated(() => window.type(text, element_token)),
    }),
    betaZodTool({
      name: "set_element_value",
      description: "直接设置一个元素的值，适合下拉菜单、滑块，或要整段替换的文本框。",
      inputSchema: z.object({ element_token: z.string(), value: z.string() }),
      run: ({ element_token, value }) => gated(() => window.setElement(element_token, value)),
    }),
    betaZodTool({
      name: "invoke_menu",
      description: "在后台执行应用菜单栏里的一项，例如 [\"File\", \"New\"]。菜单文字要和应用当前语言一致。",
      inputSchema: z.object({ path: z.array(z.string()).min(1).max(16) }),
      run: ({ path }) => gated(() => window.menu(path)),
    }),
    betaZodTool({
      name: "list_windows",
      description: "列出这个应用打开的窗口。",
      inputSchema: z.object({}),
      run: async () => JSON.stringify({ current: window.current?.windowId, windows: await window.windows() }),
    }),
    betaZodTool({
      name: "switch_window",
      description: "换成操作这个应用的另一个窗口。",
      inputSchema: z.object({ window_id: z.string() }),
      run: async ({ window_id }) => {
        await window.switchTo(window_id);
        return "已切换";
      },
    }),
  ];
}
