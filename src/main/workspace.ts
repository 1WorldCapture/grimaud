import Anthropic from "@anthropic-ai/sdk";
import { ToolError } from "@anthropic-ai/sdk/helpers/beta/toolsets";
import type { BrowserWindow } from "electron";
import type { AppConfig, DesktopAppConfig, MainEvent, WebAppConfig } from "../shared/types";
import { isHostAllowed, parseWebUrl } from "../shared/url-policy";
import { Agent, type AgentTools } from "./agent";
import { Asks } from "./asks";
import { BrowserToolset, PageDriver } from "./browser-toolset";
import { Desktop, WindowSession, windowTools, WindowToolset } from "./desktop";
import type { Store } from "./store";
import { WebViews } from "./web-views";

/** 把应用、它们的 agent 和右侧面板连在一起。 */
export class Workspace {
  readonly asks: Asks;
  readonly desktop = new Desktop();
  readonly web: WebViews;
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
  }

  agent(id: string): Agent {
    let agent = this.agents.get(id);
    if (!agent) {
      const app = this.store.get(id);
      agent = new Agent(
        app,
        this.store.appDir(id),
        () => this.client(),
        (signal) => (app.kind === "web" ? this.browserTools(app, signal) : this.desktopTools(app, signal)),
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
        (window) => this.emit({ type: "window", appId: app.id, window }),
        (x, y) => this.emit({ type: "pointer", appId: app.id, x, y }),
      );
      this.windows.set(app.id, session);
    }
    return session;
  }

  private client(): Anthropic {
    const apiKey = this.store.apiKey();
    if (apiKey) return new Anthropic({ apiKey });
    try {
      // 没填密钥时用 ANTHROPIC_API_KEY 或 ant auth login 的登录
      return new Anthropic();
    } catch {
      throw new Error("还没有设置 Claude API 密钥，请点左下角的设置");
    }
  }

  private async browserTools(app: WebAppConfig, signal: AbortSignal): Promise<AgentTools> {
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
    const toolset = new BrowserToolset(page, {
      urlPolicy: async (_context, url) => {
        if (!parseWebUrl(url)) throw new ToolError("只能打开 http 或 https 网址");
        if (!(await ensureHost(url))) throw new ToolError("用户没有允许访问这个网站，请不要重试");
      },
      // 用户可能自己把页面切到了别的网站，所以每一步都看当前页面在哪
      confirm: (context) => context.member === "navigate" || context.member === "wait" || !page.url() || ensureHost(page.url()),
    });
    return { tools: [toolset], release: () => page.detach() };
  }

  private async desktopTools(app: DesktopAppConfig, signal: AbortSignal): Promise<AgentTools> {
    const permissions = await this.desktop.permissions(false);
    if (!permissions.accessibility || !permissions.screenRecording) throw new Error("请先在右侧面板完成系统授权");
    const window = this.windowSession(app);
    await window.refresh({ launch: true });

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
    const toolset = new WindowToolset(window, {
      confirm: (context) => context.member === "screenshot" || context.member === "wait" || approve(),
    });
    return { tools: [toolset, ...windowTools(window, approve)], release: () => {} };
  }

  remove(app: AppConfig): void {
    this.agents.get(app.id)?.stop();
    this.agents.delete(app.id);
    this.windows.delete(app.id);
    this.web.remove(app.id);
    this.store.remove(app.id);
  }
}
