import { Menu, type MenuItemConstructorOptions } from "electron";
import type { WebCommand } from "../shared/types";

/** 地址栏平时藏着，后退、刷新这些靠菜单和快捷键也能用。它们只作用于右侧的网页。 */
export function setUpMenu(web: (command: WebCommand) => void, openAddress: () => void): void {
  const item = (label: string, accelerator: string, command: WebCommand): MenuItemConstructorOptions => ({
    id: command,
    label,
    accelerator,
    click: () => web(command),
  });
  Menu.setApplicationMenu(
    Menu.buildFromTemplate([
      { role: "appMenu" },
      { role: "editMenu" },
      {
        label: "网页",
        submenu: [
          { id: "address", label: "显示网址", accelerator: "CmdOrCtrl+L", click: openAddress },
          { type: "separator" },
          item("后退", "CmdOrCtrl+[", "back"),
          item("前进", "CmdOrCtrl+]", "forward"),
          item("刷新", "CmdOrCtrl+R", "reload"),
          item("回到首页", "CmdOrCtrl+Shift+H", "home"),
          { type: "separator" },
          item("放大", "CmdOrCtrl+=", "zoom-in"),
          item("缩小", "CmdOrCtrl+-", "zoom-out"),
          item("自动大小", "CmdOrCtrl+0", "zoom-reset"),
          { type: "separator" },
          { role: "togglefullscreen" },
          { role: "toggleDevTools" },
        ],
      },
      { role: "windowMenu" },
    ]),
  );
}
