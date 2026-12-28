import { type BrowserWindow, session, WebContentsView, type WebContents } from "electron";
import type { Bounds, MainEvent, WebAppConfig, WebCommand, WebState } from "../shared/types";
import { isHostAllowed, parseWebUrl } from "../shared/url-policy";
import { PageFit } from "./page-fit";
import { WebBar } from "./web-bar";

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

const FAILURES: [RegExp, string][] = [
  [/INTERNET_DISCONNECTED/, "电脑没有联网。"],
  [/NAME_NOT_RESOLVED/, "找不到这个网站，请检查网址或网络。"],
  [/PROXY|TUNNEL/, "代理连不上，请检查代理设置。"],
  [/CERT_/, "这个网站的安全证书有问题，为了安全没有打开。"],
  [/TIMED_OUT/, "网站太久没有回应。"],
  [/CONNECTION_|ADDRESS_/, "连不上这个网站。"],
];

export const failureReason = (name: string) => FAILURES.find(([pattern]) => pattern.test(name))?.[1] ?? `没能打开（${name}）。`;

export class WebViews {
  private readonly views = new Map<string, WebContentsView>();
  private readonly fits = new Map<string, PageFit>();
  private readonly failures = new Map<string, NonNullable<WebState["failure"]>>();
  private readonly bar: WebBar;
  private selected: WebAppConfig | null = null;
  private panel: Bounds | null = null;
  private size = { width: 1000, height: 760 };

  constructor(
    private readonly window: BrowserWindow,
    private readonly emit: (event: MainEvent) => void,
  ) {
    this.bar = new WebBar(
      window,
      (command) => {
        if (command.type === "navigate") this.navigate(command.url);
        else if (command.type !== "close") this.commandSelected(command.type);
      },
      () => this.selected && this.contents(this.selected).focus(),
    );
  }

  commandSelected(command: WebCommand): void {
    if (this.selected) this.command(this.selected, command);
  }

  command(app: WebAppConfig, command: WebCommand): void {
    const contents = this.contents(app);
    const failed = this.failures.get(app.id);
    if (command === "back") contents.navigationHistory.goBack();
    else if (command === "forward") contents.navigationHistory.goForward();
    else if (command === "reload") {
      if (failed) void contents.loadURL(failed.url).catch(() => {});
      else contents.reload();
    } else if (command === "home") void contents.loadURL(app.url).catch(() => {});
    else this.fits.get(app.id)?.zoom(command === "zoom-in" ? "in" : command === "zoom-out" ? "out" : "reset");
  }

  private navigate(input: string): void {
    const url = parseWebUrl(input);
    if (url && this.selected) void this.contents(this.selected).loadURL(url.href).catch(() => {});
  }

  openAddress(): void {
    this.bar.openAddress();
  }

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
    this.bar.raise();
    this.layout();

    const report = () => {
      const state = this.state(app);
      this.emit({ type: "web", state });
      if (this.selected?.id === app.id) this.bar.setState(state);
    };
    let lastHost = "";
    contents.on("did-navigate", (_event, url) => {
      this.setFailure(app.id, null);
      report();
      const host = parseWebUrl(url)?.hostname ?? "";
      // 离开应用自己的网站时亮一下域名，例如跳到登录页
      if (host !== lastHost && !isHostAllowed(host, app.url, []) && this.selected?.id === app.id) this.bar.notice();
      lastHost = host;
    });
    contents.on("did-fail-load", (_event, code, name, url, isMainFrame) => {
      // -3 是被新的跳转打断，不算打不开
      if (!isMainFrame || code === -3) return;
      this.setFailure(app.id, { url, reason: failureReason(name) });
      report();
    });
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
      failure: this.failures.get(app.id),
    };
  }

  select(app: WebAppConfig | null): void {
    this.selected = app;
    if (app) {
      this.ensure(app);
      this.emit({ type: "web", state: this.state(app) });
    }
    this.bar.setState(app ? this.state(app) : null);
    this.layout();
  }

  setPanel(bounds: Bounds | null): void {
    this.panel = bounds;
    const { width } = this.size;
    if (bounds) this.size = { width: Math.max(1, bounds.width), height: Math.max(1, bounds.height) };
    this.layout();
    this.bar.setPanel(bounds);
    if (this.size.width !== width) for (const fit of this.fits.values()) fit.schedule(200);
  }

  private setFailure(id: string, failure: WebState["failure"] | null): void {
    if (failure) this.failures.set(id, failure);
    else this.failures.delete(id);
    this.layout();
  }

  /** 没选中的网页移到画面外而不是隐藏：隐藏的页面不渲染，agent 就没法在后台截图。打不开的也移开，露出界面里的提示。 */
  private layout(): void {
    for (const [id, view] of this.views) {
      const origin = this.panel && id === this.selected?.id && !this.failures.has(id) ? this.panel : { x: -20_000, y: 0 };
      view.setBounds({ x: origin.x, y: origin.y, ...this.size });
    }
  }

  remove(id: string): void {
    const view = this.views.get(id);
    if (!view) return;
    this.views.delete(id);
    this.fits.delete(id);
    this.failures.delete(id);
    this.window.contentView.removeChildView(view);
    view.webContents.close();
  }
}
