import { useLayoutEffect, useRef } from "react";
import type { WebAppConfig, WebState } from "../../shared/types";

const api = window.grimaud;

/** 网页是盖在界面上的原生视图，这里只留出位置并把坐标告诉主进程。打不开时网页让开，露出这里的提示。 */
export function WebPanel({ app, state, covered }: { app: WebAppConfig; state: WebState | undefined; covered: boolean }) {
  const slot = useRef<HTMLDivElement>(null);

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
      <div ref={slot} className="slot stage">
        {state?.failure && (
          <div className="notice" role="alert">
            <h3>打不开{app.name}</h3>
            <p>{state.failure.reason}</p>
            <p className="hint">{URL.parse(state.failure.url)?.host}</p>
            <div className="row">
              <button className="primary" disabled={state.loading} onClick={() => void api.webCommand(app.id, "reload")}>
                {state.loading ? "正在重试" : "重试"}
              </button>
              <button onClick={() => void api.webCommand(app.id, "home")}>回到首页</button>
            </div>
          </div>
        )}
      </div>
    </main>
  );
}
