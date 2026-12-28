export interface WebAppConfig {
  kind: "web";
  id: string;
  name: string;
  url: string;
  /** 用户额外允许这个应用的 agent 操作的主机 */
  allowedHosts: string[];
}

export interface DesktopAppConfig {
  kind: "desktop";
  id: string;
  name: string;
  bundleId?: string;
  launchPath?: string;
}

export type AppConfig = WebAppConfig | DesktopAppConfig;

export type NewApp = { kind: "web"; url: string; name?: string } | Omit<DesktopAppConfig, "id">;

export interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface WebState {
  appId: string;
  url: string;
  title: string;
  loading: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  /** 页面打不开的原因，打开了就没有 */
  failure?: { url: string; reason: string };
}

export type WebCommand = "back" | "forward" | "reload" | "home" | "zoom-in" | "zoom-out" | "zoom-reset";

/** 浮在网页上的地址栏：bar 是完整的地址栏，notice 只亮一下域名 */
export interface WebBarState {
  mode: "bar" | "notice";
  web: WebState;
  focusAddress: boolean;
}

export type WebBarCommand = { type: WebCommand } | { type: "navigate"; url: string } | { type: "close" };

export interface WebBarApi {
  onState(listener: (state: WebBarState) => void): void;
  typing(value: boolean): void;
  run(command: WebBarCommand): void;
}

export interface InstalledApp {
  name: string;
  bundleId?: string;
  launchPath?: string;
  running: boolean;
}

export interface DesktopWindow {
  /** 等于 macOS 的 CGWindowID，用字符串避免 bigint 过 JSON */
  windowId: string;
  pid: number;
  title: string;
  width: number;
  height: number;
}

/** 一个桌面应用正在操作的窗口，和它开着的所有窗口 */
export interface DesktopView {
  current: DesktopWindow | null;
  windows: DesktopWindow[];
}

export interface DesktopPermissions {
  accessibility: boolean;
  screenRecording: boolean;
}

export type TranscriptItem =
  | { kind: "user"; text: string }
  | { kind: "agent"; text: string }
  | { kind: "action"; text: string }
  | { kind: "error"; text: string };

export type PermissionKind = keyof DesktopPermissions;

export interface GuideState {
  step: PermissionKind;
  icon: string;
  /** 系统没有提示重新打开时的备用入口 */
  offerRelaunch: boolean;
}

/** 授权悬浮窗能用的接口 */
export interface GuideApi {
  onState(listener: (state: GuideState) => void): void;
  drag(): void;
  relaunch(): void;
  close(): void;
}

export type ModelApi = "openai-completions" | "anthropic-messages";

export interface ListedModel {
  id: string;
  name: string;
  /** 能不能看图；undefined 表示不知道 */
  vision?: boolean;
  contextWindow?: number;
  maxTokens?: number;
}

export interface ModelConnection {
  baseUrl: string;
  api: ModelApi;
  models: ListedModel[];
}

/** 所有应用共用的默认模型 */
export interface ModelSettings {
  baseUrl: string;
  modelId: string;
  name: string;
  vision: boolean;
  hasKey: boolean;
}

export interface ModelSettingsInput {
  baseUrl: string;
  api: ModelApi;
  key?: string;
  model: ListedModel;
  vision: boolean;
}

export interface AgentState {
  running: boolean;
  transcript: TranscriptItem[];
}

export interface PermissionAsk {
  id: string;
  appId: string;
  title: string;
  detail: string;
}

export type MainEvent =
  | { type: "apps"; apps: AppConfig[] }
  | { type: "web"; state: WebState }
  | { type: "agent"; appId: string; state: AgentState }
  | { type: "ask"; ask: PermissionAsk }
  | { type: "ask-closed"; id: string }
  | { type: "window"; appId: string; view: DesktopView }
  /** agent 刚点的位置，x、y 是相对窗口的 0 到 1 */
  | { type: "pointer"; appId: string; x: number; y: number };

export interface GrimaudApi {
  listApps(): Promise<AppConfig[]>;
  addApp(app: NewApp): Promise<AppConfig>;
  removeApp(id: string): Promise<void>;
  selectApp(id: string | null): Promise<void>;
  /** 右侧面板的位置；传 null 时把网页移出画面，让界面上的弹窗不被盖住 */
  setPanelBounds(bounds: Bounds | null): Promise<void>;

  webCommand(id: string, command: WebCommand): Promise<void>;

  desktopPermissions(request: boolean): Promise<DesktopPermissions>;
  /** 打开系统设置和授权悬浮窗 */
  guidePermissions(): Promise<void>;
  installedApps(): Promise<InstalledApp[]>;
  /** 应用没开就在后台打开它 */
  openDesktopApp(id: string): Promise<DesktopView>;
  /** 只重新看一遍有哪些窗口 */
  refreshDesktopApp(id: string): Promise<DesktopView>;
  switchDesktopWindow(id: string, windowId: string): Promise<DesktopView>;
  focusDesktopApp(id: string): Promise<void>;

  agentState(id: string): Promise<AgentState>;
  send(id: string, text: string): Promise<void>;
  stop(id: string): Promise<void>;
  newConversation(id: string): Promise<void>;
  answerAsk(askId: string, allow: boolean): Promise<void>;

  modelSettings(): Promise<ModelSettings | null>;
  /** 试着连接并拉取模型列表。不填 key 时沿用已存的 */
  listModels(input: { baseUrl: string; key?: string }): Promise<ModelConnection>;
  saveModel(input: ModelSettingsInput): Promise<void>;

  onEvent(listener: (event: MainEvent) => void): () => void;
}
