import type { AppConfig } from "../../shared/types";

const HUES = [12, 38, 88, 152, 192, 222, 262, 322];

function hue(text: string): number {
  let hash = 0;
  for (const char of text) hash = (hash * 31 + char.codePointAt(0)!) >>> 0;
  return HUES[hash % HUES.length]!;
}

export function AppIcon({ name }: { name: string }) {
  return (
    <span className="icon" style={{ "--hue": hue(name) } as React.CSSProperties}>
      {[...name][0]?.toUpperCase()}
    </span>
  );
}

export function Dock(props: {
  apps: AppConfig[];
  selectedId: string | null;
  busy: (id: string) => boolean;
  waiting: (id: string) => boolean;
  onSelect: (id: string) => void;
  onAdd: () => void;
  onSettings: () => void;
  /** 对话栏收起时，从这里打开 */
  onChat: (() => void) | null;
}) {
  return (
    <nav className="dock" aria-label="应用">
      <div className="dock-apps">
        {props.apps.map((app) => {
          const status = props.waiting(app.id) ? "等你回答" : props.busy(app.id) ? "正在工作" : "";
          return (
            <button
              key={app.id}
              className="dock-app"
              aria-current={app.id === props.selectedId}
              title={status ? `${app.name}（${status}）` : app.name}
              onClick={() => props.onSelect(app.id)}
            >
              <AppIcon name={app.name} />
              <span className="dock-name">{app.name}</span>
              {status && <span className={props.waiting(app.id) ? "badge waiting" : "badge"} aria-label={status} />}
            </button>
          );
        })}
        <button className="dock-app dock-add" onClick={props.onAdd} title="添加应用">
          <span className="icon">+</span>
          <span className="dock-name">添加</span>
        </button>
      </div>
      <div className="dock-bottom">
        {props.onChat && <button onClick={props.onChat}>对话</button>}
        <button className="dock-settings" onClick={props.onSettings}>
          设置
        </button>
      </div>
    </nav>
  );
}
