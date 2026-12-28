import { contextBridge, ipcRenderer } from "electron";
import type { GuideApi, GuideState } from "../shared/types";

const api: GuideApi = {
  onState: (listener) => {
    ipcRenderer.on("guide-state", (_event, state: GuideState) => listener(state));
    ipcRenderer.send("guide-ready");
  },
  drag: () => ipcRenderer.send("guide-drag"),
  relaunch: () => ipcRenderer.send("guide-relaunch"),
  close: () => ipcRenderer.send("guide-close"),
};
contextBridge.exposeInMainWorld("guide", api);
