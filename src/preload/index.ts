import { contextBridge, ipcRenderer } from "electron";
import type { GrimaudApi, MainEvent } from "../shared/types";

const METHODS = [
  "listApps", "addApp", "removeApp", "selectApp", "setPanelBounds",
  "webCommand", "webNavigate",
  "desktopPermissions", "guidePermissions", "installedApps", "openDesktopApp", "refreshDesktopApp", "switchDesktopWindow", "focusDesktopApp",
  "agentState", "send", "stop", "newConversation", "answerAsk",
  "modelSettings", "listModels", "saveModel",
] as const satisfies readonly Exclude<keyof GrimaudApi, "onEvent">[];

const calls = Object.fromEntries(METHODS.map((name) => [name, (...args: unknown[]) => ipcRenderer.invoke(name, ...args)]));

contextBridge.exposeInMainWorld("grimaud", {
  ...calls,
  onEvent(listener: (event: MainEvent) => void) {
    const forward = (_event: unknown, payload: MainEvent) => listener(payload);
    ipcRenderer.on("event", forward);
    return () => ipcRenderer.off("event", forward);
  },
});
