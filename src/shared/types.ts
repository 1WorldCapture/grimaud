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

export interface DesktopPermissions {
  accessibility: boolean;
  screenRecording: boolean;
}

export type TranscriptItem =
  | { kind: "user"; text: string }
  | { kind: "agent"; text: string }
  | { kind: "action"; text: string }
  | { kind: "error"; text: string };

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
  | { type: "window"; appId: string; window: DesktopWindow | null }
  /** agent 刚点的位置，x、y 是相对窗口的 0 到 1 */
  | { type: "pointer"; appId: string; x: number; y: number };

export interface GrimaudApi {
  listApps(): Promise<AppConfig[]>;
  addApp(app: NewApp): Promise<AppConfig>;
  removeApp(id: string): Promise<void>;
  selectApp(id: string | null): Promise<void>;
  /** 右侧面板的位置；传 null 时把网页移出画面，让界面上的弹窗不被盖住 */
  setPanelBounds(bounds: Bounds | null): Promise<void>;

  webCommand(id: string, command: "back" | "forward" | "reload" | "home"): Promise<void>;
  webNavigate(id: string, url: string): Promise<void>;

  desktopPermissions(request: boolean): Promise<DesktopPermissions>;
  openScreenRecordingSettings(): Promise<void>;
  installedApps(): Promise<InstalledApp[]>;
  openDesktopApp(id: string): Promise<DesktopWindow | null>;
  focusDesktopApp(id: string): Promise<void>;

  agentState(id: string): Promise<AgentState>;
  send(id: string, text: string): Promise<void>;
  stop(id: string): Promise<void>;
  newConversation(id: string): Promise<void>;
  answerAsk(askId: string, allow: boolean): Promise<void>;

  hasApiKey(): Promise<boolean>;
  setApiKey(key: string): Promise<void>;

  onEvent(listener: (event: MainEvent) => void): () => void;
}
