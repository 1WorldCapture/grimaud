import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { WebAppConfig, WebState } from "../../shared/types";

const api = window.grimaud;

/** 网页是盖在界面上的原生视图，这里只留出位置并把坐标告诉主进程。 */
export function WebPanel({ app, state, covered, openChat }: { app: WebAppConfig; state: WebState | undefined; covered: boolean; openChat: React.ReactNode }) {
  const slot = useRef<HTMLDivElement>(null);
  const [address, setAddress] = useState("");
  const [editing, setEditing] = useState(false);

  useEffect(() => {
    if (!editing) setAddress(state?.url ?? app.url);
  }, [state?.url, app.url, editing]);

  useLayoutEffect(() => {
    const element = slot.current!;
    const report = () => {
      const { x, y, width, height } = element.getBoundingClientRect();
      void api.setPanelBounds(
        covered ? null : { x: Math.round(x), y: Math.round(y), width: Math.round(width), height: Math.round(height) },
      );
    };
    report();
    const observer = new ResizeObserver(report);
    observer.observe(element);
    window.addEventListener("resize", report);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", report);
      void api.setPanelBounds(null);
    };
  }, [covered]);

  return (
    <main className="panel">
      <form
        className="toolbar"
        onSubmit={(event) => {
          event.preventDefault();
          setEditing(false);
          (document.activeElement as HTMLElement | null)?.blur();
          void api.webNavigate(app.id, address);
        }}
      >
        {openChat}
        <button type="button" disabled={!state?.canGoBack} onClick={() => void api.webCommand(app.id, "back")} aria-label="后退">
          ←
        </button>
        <button type="button" disabled={!state?.canGoForward} onClick={() => void api.webCommand(app.id, "forward")} aria-label="前进">
          →
        </button>
        <button type="button" onClick={() => void api.webCommand(app.id, "reload")} aria-label="刷新">
          ↻
        </button>
        <button type="button" onClick={() => void api.webCommand(app.id, "home")}>
          首页
        </button>
        <input
          value={address}
          aria-label="网址"
          spellCheck={false}
          onFocus={(event) => {
            setEditing(true);
            event.target.select();
          }}
          onBlur={() => setEditing(false)}
          onChange={(event) => setAddress(event.target.value)}
        />
        <span className={state?.loading ? "loading on" : "loading"} aria-hidden />
      </form>
      <div ref={slot} className="slot" />
    </main>
  );
}
