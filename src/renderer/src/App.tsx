import { useCallback, useEffect, useState } from "react";
import type { AgentState, AppConfig, DesktopView, PermissionAsk, WebState } from "../../shared/types";
import { AddApp } from "./AddApp";
import { Chat } from "./Chat";
import { DesktopPanel } from "./DesktopPanel";
import { Dock } from "./Dock";
import { Settings } from "./Settings";
import { WebPanel } from "./WebPanel";
import { Divider } from "./Divider";
import { useChatLayout } from "./layout";

const api = window.grimaud;
export type Pointer = { x: number; y: number; at: number };

const without = <T,>(record: Record<string, T>, key: string) => Object.fromEntries(Object.entries(record).filter(([id]) => id !== key)) as Record<string, T>;

export function App() {
  const [apps, setApps] = useState<AppConfig[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [dialog, setDialog] = useState<"add" | "settings" | null>(null);
  const [web, setWeb] = useState<Record<string, WebState>>({});
  const [agents, setAgents] = useState<Record<string, AgentState>>({});
  const [windows, setWindows] = useState<Record<string, DesktopView>>({});
  const [pointers, setPointers] = useState<Record<string, Pointer>>({});
  const [asks, setAsks] = useState<PermissionAsk[]>([]);

  const select = useCallback((id: string | null) => {
    setSelectedId(id);
    void api.selectApp(id);
    if (id) void api.agentState(id).then((state) => setAgents((all) => ({ ...all, [id]: state })));
  }, []);

  useEffect(() => {
    const off = api.onEvent((event) => {
      if (event.type === "apps") setApps(event.apps);
      else if (event.type === "web") setWeb((all) => ({ ...all, [event.state.appId]: event.state }));
      else if (event.type === "agent") setAgents((all) => ({ ...all, [event.appId]: event.state }));
      else if (event.type === "window") setWindows((all) => ({ ...all, [event.appId]: event.view }));
      else if (event.type === "pointer") setPointers((all) => ({ ...all, [event.appId]: { x: event.x, y: event.y, at: Date.now() } }));
      else if (event.type === "ask") setAsks((all) => [...all, event.ask]);
      else if (event.type === "ask-closed") setAsks((all) => all.filter((ask) => ask.id !== event.id));
    });
    void api.listApps().then((list) => {
      setApps(list);
      if (list[0]) select(list[0].id);
    });
    return off;
  }, [select]);

  const layout = useChatLayout();
  const selected = apps.find((app) => app.id === selectedId) ?? null;

  // 收起时如果 agent 有事要问，先展开，不然用户看不到
  const showChat = !layout.collapsed || asks.some((ask) => ask.appId === selectedId);
  const openChat = showChat ? null : (
    <button type="button" onClick={() => layout.collapse(false)}>
      对话
    </button>
  );

  const remove = async (app: AppConfig) => {
    if (!window.confirm(`移除「${app.name}」？它的对话、记忆和技能会一起删除，登录状态会保留。`)) return;
    await api.removeApp(app.id);
    setAgents((all) => without(all, app.id));
    select(apps.find((item) => item.id !== app.id)?.id ?? null);
  };

  return (
    <div className="shell" style={{ "--chat": `${layout.width}px` } as React.CSSProperties}>
      <Dock
        apps={apps}
        selectedId={selectedId}
        busy={(id) => agents[id]?.running ?? false}
        waiting={(id) => asks.some((ask) => ask.appId === id)}
        onSelect={select}
        onAdd={() => setDialog("add")}
        onSettings={() => setDialog("settings")}
      />
      {selected ? (
        <>
          {showChat && (
            <Chat
              key={`chat-${selected.id}`}
              app={selected}
              state={agents[selected.id] ?? { running: false, transcript: [] }}
              asks={asks.filter((ask) => ask.appId === selected.id)}
              onRemove={() => void remove(selected)}
              onCollapse={() => layout.collapse(true)}
              divider={<Divider width={layout.width} onResize={layout.resize} />}
            />
          )}
          {selected.kind === "web" ? (
            <WebPanel app={selected} state={web[selected.id]} covered={dialog !== null} openChat={openChat} />
          ) : (
            <DesktopPanel key={`panel-${selected.id}`} app={selected} view={windows[selected.id]} pointer={pointers[selected.id]} openChat={openChat} />
          )}
        </>
      ) : (
        <main className="welcome">
          <h1>把你在用的应用放进来</h1>
          <p>网页或 Mac 软件都可以。每个应用都有一个 agent，会记住你的习惯，越用越熟。</p>
          <button className="primary" onClick={() => setDialog("add")}>
            添加应用
          </button>
        </main>
      )}
      {dialog === "add" && (
        <AddApp
          onClose={() => setDialog(null)}
          onAdded={(app) => {
            setDialog(null);
            select(app.id);
            // 加 Mac 软件时缺授权就直接弹出授权悬浮窗，不用再去找按钮；授权齐了什么也不做
            if (app.kind === "desktop") void api.guidePermissions().catch((error: unknown) => console.error(error));
          }}
        />
      )}
      {dialog === "settings" && <Settings onClose={() => setDialog(null)} />}
    </div>
  );
}
