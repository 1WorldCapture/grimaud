import { app, type BrowserWindow, ipcMain, type Rectangle, screen, WebContentsView } from "electron";
import { join } from "node:path";
import type { WebBarCommand, WebBarState, WebState } from "../shared/types";

type Point = { x: number; y: number };

const BAR_HEIGHT = 58;
const NOTICE = { width: 460, height: 54 };
const NOTICE_MS = 5000;

/**
 * 光标在顶端停够时间才算想看地址栏，路过不算；离开一小会儿才收起，免得手抖就没了。
 * 坐标都是相对面板左上角的。
 */
export class HoverReveal {
  open = false;
  private since: number | null = null;

  constructor(
    private readonly edge = 8,
    private readonly showAfter = 500,
    private readonly hideAfter = 400,
  ) {}

  update(point: Point, width: number, now: number): boolean {
    const depth = this.open ? BAR_HEIGHT : this.edge;
    const inside = point.x >= 0 && point.x < width && point.y >= 0 && point.y < depth;
    if (inside === this.open) {
      this.since = null;
      return this.open;
    }
    this.since ??= now;
    if (now - this.since >= (this.open ? this.hideAfter : this.showAfter)) this.set(!this.open);
    return this.open;
  }

  set(open: boolean): void {
    this.open = open;
    this.since = null;
  }
}

/**
 * 浮在网页上面的地址栏。网页是原生视图，会盖住界面，所以地址栏也得是一个叠在它上面的原生视图。
 * 平时不显示；光标停在顶端、按 Cmd+L，或者网页跳到了别的网站时才出来。
 */
export class WebBar {
  private readonly view: WebContentsView;
  private readonly hover = new HoverReveal();
  private panel: Rectangle | null = null;
  private state: WebState | null = null;
  private mode: WebBarState["mode"] | null = null;
  private focusAddress = false;
  /** 正在输入网址，这时光标移开也不收起 */
  private typing = false;
  private noticeUntil = 0;

  constructor(
    private readonly window: BrowserWindow,
    private readonly run: (command: WebBarCommand) => void,
    private readonly focusPage: () => void,
  ) {
    this.view = new WebContentsView({
      webPreferences: { preload: join(import.meta.dirname, "../preload/bar.cjs"), sandbox: true, contextIsolation: true },
    });
    this.view.setBackgroundColor("#00000000");
    this.view.setVisible(false);
    const { webContents } = this.view;
    webContents.on("will-navigate", (event) => event.preventDefault());
    webContents.setWindowOpenHandler(() => ({ action: "deny" }));
    if (process.env["ELECTRON_RENDERER_URL"]) void webContents.loadURL(`${process.env["ELECTRON_RENDERER_URL"]}/bar.html`);
    else void webContents.loadFile(join(import.meta.dirname, "../renderer/bar.html"));

    const mine = <T>(listener: (value: T) => void) => (event: Electron.IpcMainEvent, value: T) => {
      if (event.sender === webContents) listener(value);
    };
    ipcMain.on("bar-ready", mine(() => this.push()));
    ipcMain.on("bar-typing", mine((typing: boolean) => (this.typing = typing)));
    ipcMain.on("bar-command", mine((command: WebBarCommand) => {
      if (command.type === "close" || command.type === "navigate") this.hide();
      if (command.type !== "close") this.run(command);
    }));
    const timer = setInterval(() => this.tick(), 100);
    window.once("closed", () => clearInterval(timer));
    // 切到别的应用时收起
    app.on("browser-window-blur", () => this.mode === "bar" && this.hide());
  }

  setPanel(panel: Rectangle | null): void {
    this.panel = panel;
    if (!panel) this.hide(false);
    else this.layout();
  }

  setState(state: WebState | null): void {
    if (state?.appId !== this.state?.appId) this.hide(false);
    this.state = state;
    if (this.mode) this.push();
  }

  /** Cmd+L：显示并选中网址 */
  openAddress(): void {
    if (!this.panel || !this.state) return;
    this.focusAddress = true;
    this.hover.set(true);
    this.show("bar");
    this.view.webContents.focus();
  }

  /** 网页到了别的网站，亮一下域名，让用户能看出是不是假网站 */
  notice(): void {
    if (!this.panel || this.mode === "bar") return;
    this.noticeUntil = Date.now() + NOTICE_MS;
    this.show("notice");
  }

  /** 新网页加进来后会盖在上面，重新放到最上层 */
  raise(): void {
    this.window.contentView.addChildView(this.view);
  }

  private tick(): void {
    const now = Date.now();
    if (this.mode === "notice" && now > this.noticeUntil) this.hide(false);
    if (!this.panel || !this.window.isFocused()) return;
    if (this.typing && this.mode === "bar") return;
    const cursor = screen.getCursorScreenPoint();
    const content = this.window.getContentBounds();
    const point = { x: cursor.x - content.x - this.panel.x, y: cursor.y - content.y - this.panel.y };
    const open = this.hover.update(point, this.panel.width, now);
    if (open && this.mode !== "bar") this.show("bar");
    if (!open && this.mode === "bar") this.hide();
  }

  private show(mode: WebBarState["mode"]): void {
    this.mode = mode;
    this.layout();
    this.raise();
    this.view.setVisible(true);
    this.push();
  }

  private hide(refocus = true): void {
    const focused = this.view.webContents.isFocused();
    this.mode = null;
    this.typing = false;
    this.hover.set(false);
    this.view.setVisible(false);
    if (refocus && focused) this.focusPage();
  }

  private layout(): void {
    if (!this.panel || !this.mode) return;
    const { x, y, width } = this.panel;
    const wide = this.mode === "bar" ? width : Math.min(width, NOTICE.width);
    this.view.setBounds({ x: Math.round(x + (width - wide) / 2), y, width: wide, height: this.mode === "bar" ? BAR_HEIGHT : NOTICE.height });
  }

  private push(): void {
    if (!this.mode || !this.state) return;
    const state: WebBarState = { mode: this.mode, web: this.state, focusAddress: this.focusAddress };
    this.focusAddress = false;
    this.view.webContents.send("bar-state", state);
  }
}
