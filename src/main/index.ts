import { app, BrowserWindow, ipcMain, nativeImage, net, shell } from "electron";
import { join } from "node:path";
import type { Bounds, DesktopAppConfig, GrimaudApi, MainEvent, NewApp, WebAppConfig } from "../shared/types";
import { parseWebUrl } from "../shared/url-policy";
import { PermissionGuide } from "./permission-guide";
import { Store } from "./store";
import { setUpSharedSession } from "./web-views";
import { Workspace } from "./workspace";

// 测试时换一个数据目录，不碰用户自己的登录和记忆
if (process.env["GRIMAUD_DATA_DIR"]) app.setPath("userData", process.env["GRIMAUD_DATA_DIR"]);

// Node 自带的 fetch 不走系统代理，换成 Chromium 的网络层，模型请求才能和浏览器一样连得上
globalThis.fetch = ((input: Parameters<typeof fetch>[0], init?: RequestInit) =>
  net.fetch(input instanceof URL ? input.href : (input as string), init as Parameters<typeof net.fetch>[1])) as typeof fetch;

// 窗口被挡住时网页也要继续渲染，agent 才能在后台干活
app.commandLine.appendSwitch("disable-backgrounding-occluded-windows");
app.commandLine.appendSwitch("disable-renderer-backgrounding");

function createWindow(): void {
  const window = new BrowserWindow({
    width: 1440,
    height: 900,
    minWidth: 980,
    minHeight: 600,
    titleBarStyle: "hiddenInset",
    webPreferences: { preload: join(import.meta.dirname, "../preload/index.cjs"), sandbox: true, contextIsolation: true },
  });
  const emit = (event: MainEvent) => {
    if (!window.isDestroyed()) window.webContents.send("event", event);
  };
  const store = new Store(app.getPath("userData"));
  const workspace = new Workspace(window, store, emit);
  registerIpc(window, workspace, emit);

  // 界面自己不允许跳转，也不开新窗口
  window.webContents.on("will-navigate", (event) => event.preventDefault());
  window.webContents.setWindowOpenHandler(({ url }) => {
    if (parseWebUrl(url)) void shell.openExternal(url);
    return { action: "deny" };
  });
  // 窗口截图流只给我们自己的界面用
  window.webContents.session.setPermissionRequestHandler((contents, permission, callback) =>
    callback(contents === window.webContents && permission === "display-capture"),
  );

  if (process.env["ELECTRON_RENDERER_URL"]) void window.loadURL(process.env["ELECTRON_RENDERER_URL"]);
  else void window.loadFile(join(import.meta.dirname, "../renderer/index.html"));

  app.once("before-quit", () => void workspace.desktop.shutdown().catch(() => {}));
}

type Handlers = {
  [K in Exclude<keyof GrimaudApi, "onEvent">]: (...args: Parameters<GrimaudApi[K]>) => Awaited<ReturnType<GrimaudApi[K]>> | ReturnType<GrimaudApi[K]>;
};

function registerIpc(window: BrowserWindow, workspace: Workspace, emit: (event: MainEvent) => void): void {
  const { store, web, desktop, asks, models } = workspace;
  const guide = new PermissionGuide(desktop, app.getPath("userData"));
  // 悬浮窗不能单独留着，否则关掉主窗口后应用不退出
  window.on("closed", () => guide.close());
  const webApp = (id: string): WebAppConfig => {
    const found = store.get(id);
    if (found.kind !== "web") throw new Error("这不是网页应用");
    return found;
  };
  const desktopApp = (id: string): DesktopAppConfig => {
    const found = store.get(id);
    if (found.kind !== "desktop") throw new Error("这不是桌面应用");
    return found;
  };

  const handlers: Handlers = {
    listApps: () => store.list(),
    addApp: (input: NewApp) => {
      const added = store.add(input);
      emit({ type: "apps", apps: store.list() });
      return added;
    },
    removeApp: (id) => {
      workspace.remove(store.get(id));
      emit({ type: "apps", apps: store.list() });
    },
    selectApp: (id) => {
      const selected = id ? store.get(id) : null;
      web.select(selected?.kind === "web" ? selected : null);
    },
    setPanelBounds: (bounds: Bounds | null) => web.setPanel(bounds),

    webCommand: (id, command) => {
      const target = webApp(id);
      const contents = web.contents(target);
      if (command === "back") contents.navigationHistory.goBack();
      else if (command === "forward") contents.navigationHistory.goForward();
      else if (command === "reload") contents.reload();
      else void contents.loadURL(target.url).catch(() => {});
    },
    webNavigate: (id, input) => {
      const url = parseWebUrl(input);
      if (!url) throw new Error("只支持 http 或 https 网址");
      void web.contents(webApp(id)).loadURL(url.href).catch(() => {});
    },

    desktopPermissions: (request) => desktop.permissions(request),
    guidePermissions: () => guide.start(),
    installedApps: () => desktop.installedApps(),
    openDesktopApp: (id) => workspace.windowSession(desktopApp(id)).refresh({ launch: true }),
    refreshDesktopApp: (id) => workspace.windowSession(desktopApp(id)).refresh({ launch: false }),
    switchDesktopWindow: (id, windowId) => workspace.windowSession(desktopApp(id)).choose(windowId),
    focusDesktopApp: (id) => {
      const target = desktopApp(id);
      return desktop.focus(target, workspace.windowSession(target).view.current);
    },

    agentState: (id) => workspace.agent(id).state(),
    send: (id, text) => {
      // 任务会跑很久，不让界面等着；进展通过事件送过去
      void workspace.agent(id).send(text).catch((error: unknown) => console.error(error));
    },
    stop: (id) => workspace.agent(id).stop(),
    newConversation: (id) => workspace.agent(id).reset(),
    answerAsk: (askId, allow) => asks.answer(askId, allow),

    modelSettings: () => models.settings(),
    listModels: (input) => models.list(input),
    saveModel: (input) => models.save(input),
  };

  for (const [name, handler] of Object.entries(handlers)) {
    ipcMain.handle(name, (event, ...args) => {
      if (event.senderFrame !== window.webContents.mainFrame) throw new Error("拒绝来自网页的调用");
      return (handler as (...args: unknown[]) => unknown)(...args);
    });
  }
}

if (app.requestSingleInstanceLock()) {
  app.on("second-instance", () => {
    const [window] = BrowserWindow.getAllWindows();
    window?.show();
  });
  // 不能在顶层 await：Electron 要等入口模块执行完才会触发 ready
  void app.whenReady().then(() => {
    // 开发时的包可能还是旧图标，运行时再设一次
    const icon = nativeImage.createFromPath(join(import.meta.dirname, "../../build/icon.png"));
    if (!icon.isEmpty()) app.dock?.setIcon(icon);
    setUpSharedSession();
    createWindow();
  });
  app.on("window-all-closed", () => app.quit());
} else {
  app.quit();
}
