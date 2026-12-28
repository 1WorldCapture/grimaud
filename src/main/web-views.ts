import { type BrowserWindow, session, WebContentsView, type WebContents } from "electron";
import type { Bounds, MainEvent, WebAppConfig, WebState } from "../shared/types";
import { parseWebUrl } from "../shared/url-policy";
import { PageFit } from "./page-fit";

/** 所有应用共用这一个 profile：登录一次 Google，处处可用。 */
export const SHARED_PARTITION = "persist:grimaud";

/**
 * 关掉通行密钥。Electron 能收到请求，但在 macOS 上没有 Apple 的浏览器授权就弹不出系统窗口，页面会一直等。
 * 关掉后网站知道这里不支持，会改用密码等方式。代价是 USB 安全密钥也不能用。
 */
const WEB_PREFERENCES = { partition: SHARED_PARTITION, sandbox: true, contextIsolation: true, disableBlinkFeatures: "WebAuth" };

const GRANTED_PERMISSIONS = new Set(["fullscreen", "clipboard-sanitized-write", "pointerLock"]);

export function setUpSharedSession(): void {
  const shared = session.fromPartition(SHARED_PARTITION);
  shared.setPermissionRequestHandler((_contents, permission, callback) => callback(GRANTED_PERMISSIONS.has(permission)));
  // 不改 user agent。伪装成别的浏览器会前后矛盾，反而更容易被 Google 拦。
}

export class WebViews {
  private readonly views = new Map<string, WebContentsView>();
  private readonly fits = new Map<string, PageFit>();
  private selected: string | null = null;
  private panel: Bounds | null = null;
  private size = { width: 1000, height: 760 };

  constructor(
    private readonly window: BrowserWindow,
    private readonly emit: (event: MainEvent) => void,
  ) {}

  contents(app: WebAppConfig): WebContents {
    return this.ensure(app).webContents;
  }

  private ensure(app: WebAppConfig): WebContentsView {
    const existing = this.views.get(app.id);
    if (existing) return existing;

    const view = new WebContentsView({
      webPreferences: { ...WEB_PREFERENCES, backgroundThrottling: false },
    });
    const contents = view.webContents;
    this.views.set(app.id, view);
    this.fits.set(app.id, new PageFit(contents, () => this.size.width));
    this.window.contentView.addChildView(view);
    this.layout();

    const report = () => this.emit({ type: "web", state: this.state(app) });
    contents.on("did-navigate", report);
    contents.on("did-navigate-in-page", report);
    contents.on("page-title-updated", report);
    contents.on("did-start-loading", report);
    contents.on("did-stop-loading", report);

    contents.setWindowOpenHandler(({ url, disposition }) => {
      const target = parseWebUrl(url);
      // 登录弹窗要保留 opener 才能把结果传回来，所以开成真的窗口（沿用同一个 profile）
      if (disposition === "new-window" && (target || url === "about:blank")) {
        return {
          action: "allow",
          overrideBrowserWindowOptions: { width: 520, height: 680, webPreferences: WEB_PREFERENCES },
        };
      }
      if (target) void contents.loadURL(target.href).catch(() => {});
      return { action: "deny" };
    });
    contents.on("will-navigate", (event) => {
      if (!parseWebUrl(event.url)) event.preventDefault();
    });

    void contents.loadURL(app.url).catch(() => {});
    return view;
  }

  state(app: WebAppConfig): WebState {
    const contents = this.contents(app);
    return {
      appId: app.id,
      url: contents.getURL(),
      title: contents.getTitle(),
      loading: contents.isLoading(),
      canGoBack: contents.navigationHistory.canGoBack(),
      canGoForward: contents.navigationHistory.canGoForward(),
    };
  }

  select(app: WebAppConfig | null): void {
    this.selected = app?.id ?? null;
    if (app) {
      this.ensure(app);
      this.emit({ type: "web", state: this.state(app) });
    }
    this.layout();
  }

  setPanel(bounds: Bounds | null): void {
    this.panel = bounds;
    const { width } = this.size;
    if (bounds) this.size = { width: Math.max(1, bounds.width), height: Math.max(1, bounds.height) };
    this.layout();
    if (this.size.width !== width) for (const fit of this.fits.values()) fit.schedule(200);
  }

  /** 没选中的网页移到画面外而不是隐藏：隐藏的页面不渲染，agent 就没法在后台截图。 */
  private layout(): void {
    for (const [id, view] of this.views) {
      const origin = this.panel && id === this.selected ? this.panel : { x: -20_000, y: 0 };
      view.setBounds({ x: origin.x, y: origin.y, ...this.size });
    }
  }

  remove(id: string): void {
    const view = this.views.get(id);
    if (!view) return;
    this.views.delete(id);
    this.fits.delete(id);
    this.window.contentView.removeChildView(view);
    view.webContents.close();
  }
}
