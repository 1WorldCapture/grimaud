import { useEffect, useRef, useState } from "react";
import type { AppConfig, InstalledApp, NewApp } from "../../shared/types";
import { AppIcon } from "./Dock";

const api = window.grimaud;
const SUGGESTED = [
  { name: "Gmail", url: "https://mail.google.com/" },
  { name: "Google 日历", url: "https://calendar.google.com/" },
  { name: "Notion", url: "https://www.notion.so/" },
  { name: "GitHub", url: "https://github.com/" },
];

export function Dialog({ title, onClose, children }: { title: string; onClose: () => void; children: React.ReactNode }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => dialog.current?.showModal(), []);
  return (
    <dialog ref={dialog} onClose={onClose} aria-label={title}>
      <header>
        <h2>{title}</h2>
        <button onClick={onClose}>关闭</button>
      </header>
      {children}
    </dialog>
  );
}

export function AddApp({ onClose, onAdded }: { onClose: () => void; onAdded: (app: AppConfig) => void }) {
  const [kind, setKind] = useState<"web" | "desktop">("web");
  const [url, setUrl] = useState("");
  const [name, setName] = useState("");
  const [query, setQuery] = useState("");
  const [installed, setInstalled] = useState<InstalledApp[] | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    if (kind !== "desktop" || installed) return;
    api.installedApps().then(setInstalled, () => setError("读不到已安装的软件列表"));
  }, [kind, installed]);

  const add = async (app: NewApp) => {
    try {
      onAdded(await api.addApp(app));
    } catch {
      setError("网址不对，只支持 http 或 https");
    }
  };
  const matches = installed?.filter((app) => app.name.toLowerCase().includes(query.toLowerCase())).slice(0, 60);

  return (
    <Dialog title="添加应用" onClose={onClose}>
      <div className="tabs" role="tablist">
        <button role="tab" aria-selected={kind === "web"} onClick={() => setKind("web")}>
          网页
        </button>
        <button role="tab" aria-selected={kind === "desktop"} onClick={() => setKind("desktop")}>
          Mac 软件
        </button>
      </div>
      {kind === "web" ? (
        <form
          className="fields"
          onSubmit={(event) => {
            event.preventDefault();
            void add({ kind: "web", url, name });
          }}
        >
          <label>
            网址
            <input value={url} onChange={(event) => setUrl(event.target.value)} placeholder="mail.google.com" autoFocus required />
          </label>
          <label>
            名称（可不填）
            <input value={name} onChange={(event) => setName(event.target.value)} />
          </label>
          <button className="primary">添加</button>
          <div className="suggested">
            {SUGGESTED.map((item) => (
              <button type="button" key={item.url} onClick={() => void add({ kind: "web", ...item })}>
                <AppIcon name={item.name} />
                {item.name}
              </button>
            ))}
          </div>
        </form>
      ) : (
        <div className="fields">
          <input value={query} onChange={(event) => setQuery(event.target.value)} placeholder="搜索软件" aria-label="搜索软件" autoFocus />
          <ul className="installed">
            {matches?.map((app) => (
              <li key={app.bundleId ?? app.launchPath ?? app.name}>
                <button onClick={() => void add({ kind: "desktop", name: app.name, bundleId: app.bundleId, launchPath: app.launchPath })}>
                  <AppIcon name={app.name} />
                  <span>{app.name}</span>
                  {app.running && <small>已打开</small>}
                </button>
              </li>
            ))}
          </ul>
          {!installed && !error && <p className="hint">正在读取软件列表</p>}
        </div>
      )}
      {error && <p className="error-text">{error}</p>}
    </Dialog>
  );
}
