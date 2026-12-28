import { app, BrowserWindow, ipcMain, type NativeImage, screen, shell } from "electron";
import { execFile } from "node:child_process";
import { statSync } from "node:fs";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import type { DesktopPermissions, GuideState, PermissionKind } from "../shared/types";
import type { Desktop } from "./desktop";
import { readJson, writeJson } from "./store";

const PANES = {
  accessibility: { service: "Accessibility", anchor: "Privacy_Accessibility" },
  screenRecording: { service: "ScreenCapture", anchor: "Privacy_ScreenCapture" },
} as const;
const SIZE = { width: 460, height: 132 };

export const nextPermission = (status: DesktopPermissions): PermissionKind | null =>
  !status.accessibility ? "accessibility" : !status.screenRecording ? "screenRecording" : null;

/**
 * 授权用的悬浮窗：打开对应的系统设置页，贴在它下边，把里面的图标拖进列表就完成授权。
 * 授权好一项自动换下一项。
 */
export class PermissionGuide {
  private window: BrowserWindow | null = null;
  private timer: NodeJS.Timeout | null = null;
  private step: PermissionKind | null = null;
  private lastProblem = "";
  private icon: NativeImage | null = null;
  /** Grimaud.app 本身的路径 */
  private readonly bundle = resolve(process.execPath, "../../..");

  constructor(
    private readonly desktop: Desktop,
    private readonly dataDir: string,
  ) {
    ipcMain.on("guide-drag", (event) => {
      if (event.sender === this.window?.webContents && this.icon) event.sender.startDrag({ file: this.bundle, icon: this.icon });
    });
    ipcMain.on("guide-ready", (event) => {
      if (event.sender === this.window?.webContents) this.show();
    });
    ipcMain.on("guide-relaunch", (event) => {
      if (event.sender !== this.window?.webContents) return;
      app.relaunch();
      app.quit();
    });
    ipcMain.on("guide-close", (event) => {
      if (event.sender === this.window?.webContents) this.close();
    });
  }

  async start(): Promise<void> {
    const status = await this.desktop.permissions(false);
    if (!nextPermission(status)) return;
    await this.clearStale(status);
    if (!this.window) await this.open();
    this.step = null;
    await this.tick();
  }

  close(): void {
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
    const { window } = this;
    this.window = null;
    if (window && !window.isDestroyed()) window.destroy();
  }

  /**
   * 重新打包后签名变了，列表里的旧条目看着是开的，其实已经失效，还会挡住新的授权。
   * 只清 Grimaud 自己的、还没生效的条目，而且每次打包后只清一次，免得把刚给的授权又清掉。
   */
  private async clearStale(status: DesktopPermissions): Promise<void> {
    if (process.platform !== "darwin" || !app.isPackaged) return;
    const path = join(this.dataDir, "permission-reset.json");
    const build = `${this.bundle}@${statSync(process.execPath).mtimeMs}`;
    if (readJson<{ build?: string }>(path, {}).build === build) return;
    for (const kind of ["accessibility", "screenRecording"] as const) {
      if (!status[kind]) await promisify(execFile)("/usr/bin/tccutil", ["reset", PANES[kind].service, "com.grimaud.app"]).catch((error: unknown) => console.error(error));
    }
    writeJson(path, { build });
  }

  private async open(): Promise<void> {
    this.icon = await app.getFileIcon(this.bundle, { size: "normal" });
    const window = new BrowserWindow({
      ...SIZE,
      ...fallbackPosition(),
      // panel：点它、从它里面拖东西都不会让系统设置失去焦点
      type: process.platform === "darwin" ? "panel" : undefined,
      frame: false,
      resizable: false,
      minimizable: false,
      fullscreenable: false,
      skipTaskbar: true,
      show: false,
      webPreferences: { preload: join(import.meta.dirname, "../preload/guide.cjs"), sandbox: true, contextIsolation: true },
    });
    this.window = window;
    window.setAlwaysOnTop(true, "floating");
    window.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true, skipTransformProcessType: true });
    window.webContents.on("will-navigate", (event) => event.preventDefault());
    window.on("closed", () => this.window === window && this.close());
    if (process.env["ELECTRON_RENDERER_URL"]) await window.loadURL(`${process.env["ELECTRON_RENDERER_URL"]}/guide.html`);
    else await window.loadFile(join(import.meta.dirname, "../renderer/guide.html"));
    window.showInactive();
    this.timer = setInterval(() => void this.tick().catch((error: unknown) => console.error(error)), 700);
  }

  private async tick(): Promise<void> {
    const next = nextPermission(await this.desktop.permissions(false));
    if (!this.window) return;
    if (!next) {
      this.close();
      for (const window of BrowserWindow.getAllWindows()) window.show();
      return;
    }
    if (next !== this.step) {
      this.step = next;
      this.show();
      if (process.platform === "darwin") await shell.openExternal(`x-apple.systempreferences:com.apple.preference.security?${PANES[next].anchor}`);
    }
    await this.follow();
  }

  private show(): void {
    if (!this.step) return;
    const state: GuideState = { step: this.step, icon: this.icon?.toDataURL() ?? "" };
    this.window?.webContents.send("guide-state", state);
  }

  /** 贴着系统设置窗口的下边走；找不到它就留在屏幕下方。 */
  private async follow(): Promise<void> {
    const target = await this.desktop.systemSettingsBounds().catch((error: unknown) => {
      // 系统设置刚打开时会短暂找不到窗口，同样的原因只记一次
      if (String(error) !== this.lastProblem) console.error("授权悬浮窗没法贴着系统设置：", error);
      this.lastProblem = String(error);
      return null;
    });
    if (!target || !this.window) return;
    const area = screen.getDisplayMatching(target).workArea;
    const x = Math.round(target.x + (target.width - SIZE.width) / 2);
    const y = Math.min(Math.round(target.y + target.height + 10), area.y + area.height - SIZE.height - 8);
    const [currentX, currentY] = this.window.getPosition();
    if (currentX !== x || currentY !== y) this.window.setPosition(x, y);
  }
}

function fallbackPosition() {
  const { x, y, width, height } = screen.getPrimaryDisplay().workArea;
  return { x: Math.round(x + (width - SIZE.width) / 2), y: y + height - SIZE.height - 40 };
}
