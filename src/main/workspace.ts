import type { BrowserWindow } from "electron";
import type { AppConfig, DesktopAppConfig, MainEvent, WebAppConfig } from "../shared/types";
import { isHostAllowed, parseWebUrl } from "../shared/url-policy";
import { Agent, type AgentTools } from "./agent";
import { Asks } from "./asks";
import { browserTools, PageDriver } from "./browser-toolset";
import { Desktop, WindowSession, windowTools } from "./desktop";
import { Models } from "./models";
import type { Store } from "./store";
import { WebViews } from "./web-views";

/** 把应用、它们的 agent 和右侧面板连在一起。 */
export class Workspace {
  readonly asks: Asks;
  readonly desktop = new Desktop();
  readonly web: WebViews;
  readonly models: Models;
  private readonly agents = new Map<string, Agent>();
  private readonly windows = new Map<string, WindowSession>();
  /** 用户这次启动后允许操作的桌面应用 */
  private readonly approvedDesktop = new Set<string>();

  constructor(
    window: BrowserWindow,
    readonly store: Store,
    private readonly emit: (event: MainEvent) => void,
  ) {
    this.asks = new Asks(emit);
    this.web = new WebViews(window, emit);
    this.models = new Models(store);
  }

  agent(id: string): Agent {
    let agent = this.agents.get(id);
    if (!agent) {
      const app = this.store.get(id);
      agent = new Agent(
        app,
        this.store.appDir(id),
        this.models,
        (signal) => (app.kind === "web" ? this.openPage(app, signal) : this.openWindow(app, signal)),
        (state) => this.emit({ type: "agent", appId: id, state }),
      );
      this.agents.set(id, agent);
    }
    return agent;
  }

  windowSession(app: DesktopAppConfig): WindowSession {
    let session = this.windows.get(app.id);
    if (!session) {
      session = new WindowSession(
        this.desktop,
        app,
        (view) => this.emit({ type: "window", appId: app.id, view }),
        (x, y) => this.emit({ type: "pointer", appId: app.id, x, y }),
      );
      this.windows.set(app.id, session);
    }
    return session;
  }

  private async openPage(app: WebAppConfig, signal: AbortSignal): Promise<AgentTools> {
    const allowed = (host: string) => {
      const current = this.store.get(app.id) as WebAppConfig;
      return isHostAllowed(host, current.url, current.allowedHosts);
    };
    const ensureHost = async (url: string): Promise<boolean> => {
      const host = parseWebUrl(url)?.hostname;
      if (!host) return false;
      if (allowed(host)) return true;
      const granted = await this.asks.request(
        app.id,
        `允许「${app.name}」的 agent 操作 ${host} 吗？`,
        "这个网站不属于该应用。所有应用共用登录，允许后它能用你在这个网站上的账号。",
        signal,
      );
      if (granted) this.store.allowHost(app.id, host);
      return granted;
    };

    const page = new PageDriver(this.web.contents(app), allowed);
    await page.attach();
    return { tools: browserTools(page, { allow: ensureHost }), release: () => page.detach() };
  }

  private async openWindow(app: DesktopAppConfig, signal: AbortSignal): Promise<AgentTools> {
    const permissions = await this.desktop.permissions(false);
    if (!permissions.accessibility || !permissions.screenRecording) throw new Error("请先在右侧面板完成系统授权");
    const window = this.windowSession(app);
    await window.begin((target) =>
      this.asks.request(
        app.id,
        `允许 agent 查看「${app.name}」的另一个窗口吗？`,
        `窗口是「${target.title || "没有标题"}」。允许后，它的内容会发给你设置的模型服务，agent 也能操作它。`,
        signal,
      ),
    );

    const approve = async () => {
      if (this.approvedDesktop.has(app.id)) return true;
      const granted = await this.asks.request(
        app.id,
        `允许 agent 操作「${app.name}」吗？`,
        "它会在后台点击和输入，不占用你的鼠标。这次允许在退出 Grimaud 前有效。",
        signal,
      );
      if (granted) this.approvedDesktop.add(app.id);
      return granted;
    };
    return { tools: windowTools(window, approve, this.models.settings()?.vision ?? false), release: () => {} };
  }

  remove(app: AppConfig): void {
    this.agents.get(app.id)?.stop();
    this.agents.delete(app.id);
    this.windows.delete(app.id);
    this.web.remove(app.id);
    this.store.remove(app.id);
  }
}
