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
const GAP = 12;
/** 拖完这么久还没重启，多半是系统没弹提示，才给出我们自己的重开按钮 */
const RELAUNCH_AFTER = 20_000;

type Rect = { x: number; y: number; width: number; height: number };

/** 固定放在系统设置右边；放不下放左边；两边都不够才压在窗口底部。 */
export function besideSettings(target: Rect, area: Rect): { x: number; y: number } {
  const y = Math.max(area.y, Math.min(target.y + 120, area.y + area.height - SIZE.height));
  const right = target.x + target.width + GAP;
  if (right + SIZE.width <= area.x + area.width) return { x: Math.round(right), y: Math.round(y) };
  const left = target.x - GAP - SIZE.width;
  if (left >= area.x) return { x: Math.round(left), y: Math.round(y) };
  const bottom = Math.min(target.y + target.height, area.y + area.height) - SIZE.height - GAP;
  return { x: Math.round(target.x + (target.width - SIZE.width) / 2), y: Math.round(bottom) };
}

export const nextPermission = (status: DesktopPermissions): PermissionKind | null =>
  !status.accessibility ? "accessibility" : !status.screenRecording ? "screenRecording" : null;

/**
 * 授权用的悬浮窗：打开对应的系统设置页，停在它旁边，把里面的图标拖进列表就完成授权。
 * 授权好一项自动换下一项。
 */
export class PermissionGuide {
  private window: BrowserWindow | null = null;
  private timer: NodeJS.Timeout | null = null;
  private step: PermissionKind | null = null;
  private lastProblem = "";
  private openedAt = 0;
  private relaunchTimer: NodeJS.Timeout | null = null;
  private offerRelaunch = false;
  private icon: NativeImage | null = null;
  /** Grimaud.app 本身的路径 */
  private readonly bundle = resolve(process.execPath, "../../..");

  constructor(
    private readonly desktop: Desktop,
    private readonly dataDir: string,
  ) {
    ipcMain.on("guide-drag", (event) => {
      if (event.sender !== this.window?.webContents || !this.icon) return;
      event.sender.startDrag({ file: this.bundle, icon: this.icon });
      if (this.step !== "screenRecording" || this.relaunchTimer) return;
      this.relaunchTimer = setTimeout(() => {
        this.offerRelaunch = true;
        this.show();
      }, RELAUNCH_AFTER);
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
    if (this.relaunchTimer) clearTimeout(this.relaunchTimer);
    this.relaunchTimer = null;
    this.offerRelaunch = false;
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
    this.openedAt = Date.now();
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
    const state: GuideState = { step: this.step, icon: this.icon?.toDataURL() ?? "", offerRelaunch: this.offerRelaunch };
    this.window?.webContents.send("guide-state", state);
  }

  /** 跟着系统设置窗口走。先找到它再显示，免得悬浮窗出来后又跳位置；一直找不到就留在屏幕下方。 */
  private async follow(): Promise<void> {
    const target = await this.desktop.systemSettingsBounds().catch((error: unknown) => {
      // 系统设置刚打开时会短暂找不到窗口，同样的原因只记一次
      if (String(error) !== this.lastProblem) console.error("授权悬浮窗没法贴着系统设置：", error);
      this.lastProblem = String(error);
      return null;
    });
    const { window } = this;
    if (!window) return;
    if (target) {
      const { x, y } = besideSettings(target, screen.getDisplayMatching(target).workArea);
      const [currentX, currentY] = window.getPosition();
      if (currentX !== x || currentY !== y) window.setPosition(x, y);
    }
    if (!window.isVisible() && (target || Date.now() - this.openedAt > 4000)) window.showInactive();
  }
}

function fallbackPosition() {
  const { x, y, width, height } = screen.getPrimaryDisplay().workArea;
  return { x: Math.round(x + (width - SIZE.width) / 2), y: y + height - SIZE.height - 40 };
}
