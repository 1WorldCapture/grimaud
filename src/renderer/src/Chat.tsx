import { useEffect, useRef, useState } from "react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { AgentState, AppConfig, PermissionAsk, TranscriptItem } from "../../shared/types";

const api = window.grimaud;

/** 连续的操作收成一组，默认只看最后一步 */
function group(items: TranscriptItem[]) {
  const groups: (TranscriptItem | { kind: "actions"; steps: string[] })[] = [];
  for (const item of items) {
    const last = groups.at(-1);
    if (item.kind !== "action") groups.push(item);
    else if (last?.kind === "actions") last.steps.push(item.text);
    else groups.push({ kind: "actions", steps: [item.text] });
  }
  return groups;
}

/** 回复是 Markdown。不显示图片，链接在系统浏览器里打开 */
function Reply({ text }: { text: string }) {
  return (
    <Markdown
      remarkPlugins={[remarkGfm]}
      disallowedElements={["img"]}
      components={{
        a: ({ href, children }) => (
          <a href={href} title={href} target="_blank" rel="noreferrer">
            {children}
          </a>
        ),
      }}
    >
      {text}
    </Markdown>
  );
}

export function Chat({ app, state, asks, onRemove, onCollapse, divider }: {
  app: AppConfig;
  state: AgentState;
  asks: PermissionAsk[];
  onRemove: () => void;
  onCollapse: () => void;
  divider: React.ReactNode;
}) {
  const [draft, setDraft] = useState("");
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // 新版 Chromium 里 scrollIntoView 返回 Promise，不能当成 effect 的清理函数
    void end.current?.scrollIntoView({ block: "end" });
  }, [state.transcript.length, asks.length]);

  const send = () => {
    const text = draft.trim();
    if (!text || state.running) return;
    setDraft("");
    void api.send(app.id, text);
  };

  return (
    <section className="chat" aria-label={`和 ${app.name} 的 agent 对话`}>
      <header>
        <h2>{app.name}</h2>
        <button onClick={() => void api.newConversation(app.id)} disabled={state.running} title="清空对话，保留记忆和技能">
          新对话
        </button>
        <button onClick={onRemove} disabled={state.running}>
          移除
        </button>
        <button onClick={onCollapse} title="收起对话栏，给应用腾地方">
          收起
        </button>
      </header>
      <div className="messages">
        {state.transcript.length === 0 && (
          <p className="hint">
            {app.kind === "web" ? "先在右侧登录，然后告诉它要做什么。" : "它会在后台操作这个软件，右侧是实时画面。告诉它要做什么。"}
          </p>
        )}
        {group(state.transcript).map((item, index) =>
          item.kind === "actions" ? (
            <details key={index} className="actions">
              <summary>
                <span className="step">{item.steps.at(-1)}</span>
                {item.steps.length > 1 && <span className="count">{item.steps.length} 步</span>}
              </summary>
              <ol>
                {item.steps.map((step, n) => (
                  <li key={n}>{step}</li>
                ))}
              </ol>
            </details>
          ) : (
            <div key={index} className={`message ${item.kind}`}>
              {item.kind === "agent" ? <Reply text={item.text} /> : item.text}
            </div>
          ),
        )}
        {asks.map((ask) => (
          <div key={ask.id} className="ask" role="alertdialog" aria-label={ask.title}>
            <strong>{ask.title}</strong>
            <p>{ask.detail}</p>
            <div>
              <button className="primary" onClick={() => void api.answerAsk(ask.id, true)}>
                允许
              </button>
              <button onClick={() => void api.answerAsk(ask.id, false)}>不允许</button>
            </div>
          </div>
        ))}
        {state.running && asks.length === 0 && <p className="working">正在工作</p>}
        <div ref={end} />
      </div>
      <form
        className="composer"
        onSubmit={(event) => {
          event.preventDefault();
          send();
        }}
      >
        <textarea
          value={draft}
          rows={3}
          placeholder={`让 ${app.name} 的 agent 做点什么`}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => {
            // 输入法选字时的回车不发送
            if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
              event.preventDefault();
              send();
            }
          }}
        />
        {state.running ? (
          <button type="button" onClick={() => void api.stop(app.id)}>
            停止
          </button>
        ) : (
          <button type="submit" className="primary" disabled={!draft.trim()}>
            发送
          </button>
        )}
      </form>
      {divider}
    </section>
  );
}
