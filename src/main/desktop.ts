import type { CuaDriverLike, ToolResult, WindowInfo } from "@trycua/cua-driver";
import { execFile } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";
import { promisify } from "node:util";
import { z } from "zod";
import { type Chord, parseKeys } from "../shared/keys";
import type { DesktopAppConfig, DesktopPermissions, DesktopView, DesktopWindow, InstalledApp } from "../shared/types";
import { type AgentTool, defineTool, ToolError, type ToolOutput, WAIT } from "./tools";

const MAX_SCREENSHOT_EDGE = 1568;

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

  /** 系统设置窗口的位置，授权悬浮窗要贴着它。 */
  async systemSettingsBounds(): Promise<{ x: number; y: number; width: number; height: number } | null> {
    if (process.platform !== "darwin") return null;
    const driver = await this.load();
    const [{ apps }, { windows }] = await Promise.all([driver.listApps({} as never), driver.listWindows({} as never)]);
    const settings = apps.filter((item) => item.bundleId === "com.apple.systempreferences");
    const names = new Set(["System Settings", "系统设置", "系統設定", ...settings.map((item) => item.name)]);
    const pids = new Set(settings.filter((item) => item.running).map((item) => item.pid));
    const mine = (window: WindowInfo) => (window.pid !== undefined && pids.has(window.pid)) || names.has(window.appName);
    const found = windows.find((window) => mine(window) && window.bounds.width > 400 && window.bounds.height > 300);
    if (!found) throw new Error(`没找到系统设置窗口：${settings.length} 个匹配的应用，${windows.filter(mine).length} 个匹配的窗口，共 ${windows.length} 个窗口`);
    const { x, y, width, height } = found.bounds;
    return { x: Math.round(x), y: Math.round(y), width: Math.round(width), height: Math.round(height) };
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
      .filter((window) => mine(window) && !window.minimized && (window.layer ?? 0) === 0 && !window.kind)
      .filter((window) => window.bounds.width >= 80 && window.bounds.height >= 60)
      .sort((a, b) => Number((b.zIndex ?? 0n) - (a.zIndex ?? 0n)) || area(b) - area(a))
      .map((window) => ({
        windowId: String(window.windowId),
        pid: window.pid as number,
        title: window.title,
        width: window.bounds.width,
        height: window.bounds.height,
      }));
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

const area = ({ bounds }: WindowInfo) => bounds.width * bounds.height;

/** 只走辅助功能接口的工具：没有前台方式，所以不收 delivery_mode 也不会抢焦点。 */
const ALWAYS_BACKGROUND = new Set(["set_value", "invoke_menu"]);

export function backgroundArgs(name: string, accepted: Set<string> | undefined): { delivery_mode?: "background" } {
  if (accepted?.has("delivery_mode")) return { delivery_mode: "background" };
  if (accepted && ALWAYS_BACKGROUND.has(name)) return {};
  throw new ToolError(`Cua Driver 的 ${name} 不能指定后台方式，为免抢走用户的焦点，没有执行`);
}

type Point = { x: number; y: number };

/**
 * 一个桌面应用当前正在看、正在操作的窗口。画面和操作都跟着它走。
 * 它可能中途换掉：用户在面板里换了，或者原来的关了。这时要重新读取才能继续操作，免得改错文稿。
 *
 * 读到的内容会发给模型服务，所以 agent 只能读用户在面板里看着的窗口，别的窗口要用户逐个同意。
 */
export class WindowSession {
  view: DesktopView = { current: null, windows: [] };
  private image = { width: 0, height: 0 };
  /** 最近一次读取或截图的窗口，操作只会发给它 */
  private readId: string | null = null;
  /** agent 可以读取和操作的窗口 */
  private readonly permitted = new Set<string>();
  private confirm: (window: DesktopWindow) => Promise<boolean> = async () => false;

  constructor(
    private readonly desktop: Pick<Desktop, "windows" | "launch" | "call" | "act">,
    private readonly app: DesktopAppConfig,
    private readonly onView: (view: DesktopView) => void,
    private readonly onPointer: PointerListener,
  ) {}

  private get session() {
    return `grimaud-${this.app.id.slice(0, 8)}`;
  }

  /** 沿用当前窗口；它关掉了就换成最前面的那个。 */
  async refresh(options: { launch: boolean }): Promise<DesktopView> {
    let windows = await this.desktop.windows(this.app);
    if (windows.length === 0 && options.launch) windows = await this.desktop.launch(this.app);
    this.show(windows, this.view.current?.windowId);
    return this.view;
  }

  private show(windows: DesktopWindow[], windowId: string | undefined): void {
    const view = { current: windows.find((window) => window.windowId === windowId) ?? windows[0] ?? null, windows };
    const changed = JSON.stringify(view) !== JSON.stringify(this.view);
    if (view.current?.windowId !== this.view.current?.windowId) this.image = { width: 0, height: 0 };
    this.view = view;
    if (changed) this.onView(view);
  }

  /** 开始一次任务。此刻面板里显示的窗口就是用户要处理的那个。 */
  async begin(confirm: (window: DesktopWindow) => Promise<boolean>): Promise<void> {
    this.confirm = confirm;
    const { current } = await this.refresh({ launch: true });
    if (current) this.permitted.add(current.windowId);
  }

  private async permit(window: DesktopWindow): Promise<void> {
    if (this.permitted.has(window.windowId)) return;
    if (!(await this.confirm(window))) throw new ToolError(`用户没有允许查看窗口「${window.title || "没有标题"}」，请不要重试`);
    this.permitted.add(window.windowId);
  }

  /** 用户在面板里选了窗口 */
  async choose(windowId: string): Promise<DesktopView> {
    const view = await this.switchTo(windowId);
    this.permitted.add(windowId);
    return view;
  }

  /** agent 想换窗口，先问用户 */
  async requestSwitch(windowId: string): Promise<void> {
    const window = (await this.desktop.windows(this.app)).find((item) => item.windowId === windowId);
    if (!window) throw new ToolError("这个窗口不存在，请重新列出窗口");
    await this.permit(window);
    await this.switchTo(windowId);
  }

  private async switchTo(windowId: string): Promise<DesktopView> {
    const windows = await this.desktop.windows(this.app);
    if (!windows.some((item) => item.windowId === windowId)) throw new ToolError("这个窗口不存在，请重新列出窗口");
    this.show(windows, windowId);
    return this.view;
  }

  private async target() {
    const { current } = await this.refresh({ launch: true });
    if (!current) throw new ToolError(`${this.app.name} 没有打开的窗口`);
    await this.permit(current);
    return { pid: current.pid, window_id: Number(current.windowId), session: this.session };
  }

  async read(options: { tree: boolean; query?: string }): Promise<Required<ToolOutput>> {
    const target = await this.target();
    const result = await this.desktop.call("get_window_state", {
      ...target,
      include_accessibility_tree: options.tree,
      include_screenshot: true,
      max_image_dimension: MAX_SCREENSHOT_EDGE,
      ...(options.query ? { query: options.query } : {}),
    });
    const image = result.images[0];
    if (!image) throw new ToolError("截不到这个窗口。请确认已给 Grimaud 屏幕录制权限，并且窗口没有最小化。");
    const data = result.structuredJson ? (JSON.parse(result.structuredJson) as Record<string, unknown>) : {};
    const width = Number(data["screenshot_width"]);
    const height = Number(data["screenshot_height"]);
    // 截图期间窗口被换掉的话，这张图不能用来操作新窗口
    if (String(target.window_id) === this.view.current?.windowId && width > 0 && height > 0) this.image = { width, height };
    this.readId = String(target.window_id);
    return { text: this.describe(target.window_id) + result.text, image: { data: image.dataBase64, mimeType: image.mimeType } };
  }

  /** 开着好几个窗口时，告诉 agent 读到的是哪一个 */
  private describe(windowId: number): string {
    const { windows } = this.view;
    const title = windows.find((window) => window.windowId === String(windowId))?.title;
    return windows.length > 1 ? `这个应用开着 ${windows.length} 个窗口，当前是「${title || "没有标题"}」。别的窗口可能是用户的私人内容，没有必要就不要看。\n` : "";
  }

  /** agent 的坐标是截图里的像素，和 Cua Driver 用的一样，只检查有没有越界。 */
  private point({ x, y }: Point): Point {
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
    if (this.readId !== String(target.window_id)) {
      throw new ToolError(`当前窗口是「${this.view.current?.title || "没有标题"}」，还没有读取过。为免改错地方，没有执行，请先用 read_window 确认`);
    }
    const result = await this.desktop.act(name, { ...target, ...args });
    // 按元素点击时坐标由驱动算出，从结果里取出来，好在画面上标出位置
    const hit = /window_point=\(([\d.]+), ([\d.]+)\)/.exec(result.text);
    if (hit && args["x"] === undefined && this.image.width > 0) {
      this.onPointer(Number(hit[1]) / this.image.width, Number(hit[2]) / this.image.height);
    }
    await sleep(200);
    return result.text.replace(/\s+/g, " ").slice(0, 600);
  }

  click(point: Point, options: { button?: "left" | "right"; count?: number } = {}) {
    return this.act("click", { ...this.point(point), button: options.button ?? "left", count: options.count ?? 1 });
  }

  clickElement(token: string) {
    return this.act("click", { element_token: token });
  }

  setElement(token: string, value: string) {
    return this.act("set_value", { element_token: token, value });
  }

  drag(from: Point, to: Point) {
    const start = this.point(from);
    const end = this.point(to);
    return this.act("drag", { from_x: start.x, from_y: start.y, to_x: end.x, to_y: end.y });
  }

  scroll(point: Point, direction: string, amount: number) {
    return this.act("scroll", { ...this.point(point), direction, amount });
  }

  type(text: string, token?: string) {
    return this.act("type_text", { text, ...(token ? { element_token: token } : {}) });
  }

  async keys(text: string, repeat: number): Promise<string> {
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

/** 操作窗口的工具。按界面元素操作比坐标可靠，后台也最稳，所以放在前面。 */
export function windowTools(window: WindowSession, approve: () => Promise<boolean>, vision: boolean): AgentTool[] {
  const gated = <S extends z.ZodObject>(options: {
    name: string;
    description: string;
    input: S;
    needsVision?: boolean;
    run(input: z.output<S>): Promise<string>;
  }) =>
    defineTool({
      ...options,
      run: async (input) => {
        if (!(await approve())) throw new ToolError("用户没有允许这次操作，请不要重试");
        return options.run(input);
      },
    });
  const element_token = z.string().describe("snapshot_id:N");
  const x = z.number().describe("截图里的横坐标，像素");
  const y = z.number().describe("截图里的纵坐标，像素");

  return [
    defineTool({
      name: "read_window",
      description:
        "读取当前窗口的界面元素树。树里第 [N] 行的 element_token 是「snapshot_id:N」。每次读取后旧的 token 失效。元素很多时用 query 只看匹配的部分。",
      input: z.object({ query: z.string().optional().describe("只返回匹配这段文字的元素") }),
      run: async ({ query }) => {
        const { text, image } = await window.read({ tree: true, query });
        return { text: text || "（没有可读取的界面元素）", image: vision ? image : undefined };
      },
    }),
    gated({
      name: "click_element",
      description: "在后台点击 read_window 返回的一个元素。",
      input: z.object({ element_token }),
      run: ({ element_token }) => window.clickElement(element_token),
    }),
    gated({
      name: "type_into_element",
      description: "让一个文本框获得焦点并输入文字。",
      input: z.object({ element_token, text: z.string() }),
      run: ({ element_token, text }) => window.type(text, element_token),
    }),
    gated({
      name: "set_element_value",
      description: "直接设置一个元素的值，适合下拉菜单、滑块，或要整段替换的文本框。",
      input: z.object({ element_token, value: z.string() }),
      run: ({ element_token, value }) => window.setElement(element_token, value),
    }),
    gated({
      name: "invoke_menu",
      description: "在后台执行应用菜单栏里的一项，例如 [\"File\", \"New\"]。菜单文字要和应用当前语言一致。",
      input: z.object({ path: z.array(z.string()).min(1).max(16) }),
      run: ({ path }) => window.menu(path),
    }),
    gated({ name: "type_text", description: "在窗口里当前有焦点的地方输入文字。", input: z.object({ text: z.string() }), run: ({ text }) => window.type(text) }),
    gated({
      name: "press_key",
      description: "按键或快捷键，例如 Enter、cmd+a。多个按键用空格隔开。",
      input: z.object({ keys: z.string(), repeat: z.int().min(1).max(100).default(1) }),
      run: ({ keys, repeat }) => window.keys(keys, repeat),
    }),
    defineTool({
      name: "list_windows",
      description: "列出这个应用打开的窗口。",
      input: z.object({}),
      run: async () => {
        const { current, windows } = await window.refresh({ launch: false });
        return JSON.stringify({ current: current?.windowId, windows });
      },
    }),
    defineTool({
      name: "switch_window",
      description: "换成这个应用的另一个窗口，会先问用户同不同意。只在任务确实需要那个窗口时用，不要为了找东西逐个查看。",
      input: z.object({ window_id: z.string() }),
      run: async ({ window_id }) => {
        await window.requestSwitch(window_id);
        return "已切换，请重新读取窗口";
      },
    }),
    defineTool({ name: "wait", ...WAIT }),
    defineTool({
      name: "screenshot",
      description: "截取当前窗口。",
      input: z.object({}),
      needsVision: true,
      run: async () => ({ image: (await window.read({ tree: false })).image }),
    }),
    gated({
      name: "click_at",
      description: "按最近一次截图里的坐标点击。优先用 click_element。",
      input: z.object({ x, y, button: z.enum(["left", "right"]).default("left"), count: z.int().min(1).max(2).default(1).describe("2 是双击") }),
      needsVision: true,
      run: ({ x, y, ...options }) => window.click({ x, y }, options),
    }),
    gated({
      name: "scroll_at",
      description: "在最近一次截图里的某个坐标上滚动。",
      input: z.object({ x, y, direction: z.enum(["up", "down", "left", "right"]), amount: z.int().min(1).max(50).default(3) }),
      needsVision: true,
      run: ({ x, y, direction, amount }) => window.scroll({ x, y }, direction, amount),
    }),
    gated({
      name: "drag",
      description: "在最近一次截图里从一个坐标拖到另一个坐标。",
      input: z.object({ from_x: x, from_y: y, to_x: x, to_y: y }),
      needsVision: true,
      run: ({ from_x, from_y, to_x, to_y }) => window.drag({ x: from_x, y: from_y }, { x: to_x, y: to_y }),
    }),
  ];
}
