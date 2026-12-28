import { contextBridge, ipcRenderer } from "electron";
import type { WebBarApi, WebBarState } from "../shared/types";

const api: WebBarApi = {
  onState: (listener) => {
    ipcRenderer.on("bar-state", (_event, state: WebBarState) => listener(state));
    ipcRenderer.send("bar-ready");
  },
  typing: (value) => ipcRenderer.send("bar-typing", value),
  run: (command) => ipcRenderer.send("bar-command", command),
};
contextBridge.exposeInMainWorld("bar", api);
