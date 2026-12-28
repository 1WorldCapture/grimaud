import { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import type { WebBarApi, WebBarState } from "../../shared/types";
import "./styles.css";

const api = (window as unknown as { bar: WebBarApi }).bar;

function Bar() {
  const [state, setState] = useState<WebBarState | null>(null);
  const [address, setAddress] = useState("");
  const [editing, setEditing] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const url = state?.web.url ?? "";

  useEffect(() => api.onState(setState), []);
  useEffect(() => {
    if (!editing) setAddress(url);
  }, [url, editing]);
  useEffect(() => {
    if (state?.focusAddress) input.current?.select();
  }, [state]);

  if (!state) return null;
  const { web } = state;

  if (state.mode === "notice") {
    const { hostname, protocol } = URL.parse(url) ?? { hostname: url, protocol: "" };
    return (
      <div className="bar-notice" role="status">
        <span>现在在</span>
        {/* 太长时留住结尾：真正决定是哪个网站的是后半段 */}
        <strong title={hostname}>{hostname.length > 36 ? `…${hostname.slice(-35)}` : hostname}</strong>
        {protocol === "http:" && <span className="error-text">连接没有加密</span>}
      </div>
    );
  }

  return (
    <form
      className="toolbar bar"
      onSubmit={(event) => {
        event.preventDefault();
        input.current?.blur();
        api.run({ type: "navigate", url: address });
      }}
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        input.current?.blur();
        api.run({ type: "close" });
      }}
    >
      <button type="button" disabled={!web.canGoBack} onClick={() => api.run({ type: "back" })} aria-label="后退">
        ←
      </button>
      <button type="button" disabled={!web.canGoForward} onClick={() => api.run({ type: "forward" })} aria-label="前进">
        →
      </button>
      <button type="button" onClick={() => api.run({ type: "reload" })} aria-label="刷新">
        ↻
      </button>
      <button type="button" onClick={() => api.run({ type: "home" })}>
        首页
      </button>
      <input
        ref={input}
        value={address}
        aria-label="网址"
        spellCheck={false}
        onFocus={(event) => {
          setEditing(true);
          api.typing(true);
          event.target.select();
        }}
        onBlur={() => {
          setEditing(false);
          api.typing(false);
        }}
        onChange={(event) => setAddress(event.target.value)}
      />
      <span className={web.loading ? "loading on" : "loading"} aria-hidden />
    </form>
  );
}

createRoot(document.getElementById("root")!).render(<Bar />);
