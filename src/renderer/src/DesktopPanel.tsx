import { useCallback, useEffect, useRef, useState } from "react";
import type { DesktopAppConfig, DesktopPermissions, DesktopView, DesktopWindow } from "../../shared/types";
import type { Pointer } from "./App";

const api = window.grimaud;

export function DesktopPanel({ app, view: latest, pointer, openChat }: { openChat: React.ReactNode; app: DesktopAppConfig; view: DesktopView | undefined; pointer: Pointer | undefined }) {
  const [permissions, setPermissions] = useState<DesktopPermissions | null>(null);
  const [{ current, windows }, setView] = useState<DesktopView>(latest ?? { current: null, windows: [] });
  const [problem, setProblem] = useState("");
  const [opening, setOpening] = useState(false);
  const ready = permissions?.accessibility && permissions.screenRecording;

  const open = useCallback(async () => {
    setOpening(true);
    setProblem("");
    try {
      const found = await api.openDesktopApp(app.id);
      setView(found);
      if (!found.current) setProblem(`${app.name} 没有打开的窗口`);
    } catch (error) {
      setProblem(message(error));
    } finally {
      setOpening(false);
    }
  }, [app]);

  useEffect(() => {
    void api.desktopPermissions(false).then(setPermissions);
  }, []);
  useEffect(() => {
    if (ready) void open();
  }, [ready, open]);
  useEffect(() => {
    if (latest) setView(latest);
  }, [latest]);
  // 标题会变，窗口也会开开关关，隔一会儿看一次；有变化时主进程会发事件过来
  useEffect(() => {
    if (!ready) return;
    const timer = setInterval(() => void api.refreshDesktopApp(app.id).catch(() => {}), 2000);
    return () => clearInterval(timer);
  }, [ready, app.id]);

  const choose = (windowId: string) =>
    api.switchDesktopWindow(app.id, windowId).then(
      (found) => {
        setProblem("");
        setView(found);
      },
      (error: unknown) => setProblem(message(error)),
    );

  return (
    <main className="panel">
      <div className="toolbar">
        {openChat}
        <span className="window-title">{current?.title || app.name}</span>
        {windows.length > 1 && (
          <select className="window-picker" aria-label="选择窗口" value={current?.windowId} onChange={(event) => void choose(event.target.value)}>
            {windows.map((item, index) => (
              <option key={item.windowId} value={item.windowId}>
                {index + 1}. {item.title || "没有标题"}
              </option>
            ))}
          </select>
        )}
        <button onClick={() => void open()} disabled={!ready || opening}>
          重新连接
        </button>
        <button onClick={() => void api.focusDesktopApp(app.id).catch((error: unknown) => setProblem(message(error)))} disabled={!current}>
          切到原窗口
        </button>
      </div>
      <div className="slot stage">
        {permissions && !ready ? (
          <Permissions value={permissions} onChange={setPermissions} />
        ) : problem ? (
          <p className="notice">{problem}</p>
        ) : current ? (
          <LiveWindow key={current.windowId} window={current} pointer={pointer} onProblem={setProblem} />
        ) : (
          <p className="notice">{opening ? `正在打开 ${app.name}` : ""}</p>
        )}
      </div>
    </main>
  );
}

function Permissions({ value, onChange }: { value: DesktopPermissions; onChange: (value: DesktopPermissions) => void }) {
  const [problem, setProblem] = useState("");
  // 用户在系统设置里打开后，这里自动跟上
  useEffect(() => {
    const timer = setInterval(() => void api.desktopPermissions(false).then(onChange), 1500);
    return () => clearInterval(timer);
  }, [onChange]);
  return (
    <div className="notice">
      <h3>需要两项系统授权</h3>
      <p>{value.accessibility ? "已授权" : "未授权"}：辅助功能，用来点击和输入</p>
      <p>{value.screenRecording ? "已授权" : "未授权"}：屏幕录制，用来显示窗口画面</p>
      <p>会打开系统设置，旁边有个悬浮窗，把里面的 Grimaud 图标拖进列表就行。</p>
      <div className="row">
        <button className="primary" onClick={() => api.guidePermissions().then(() => setProblem(""), (error: unknown) => setProblem(message(error)))}>
          去授权
        </button>
      </div>
      {problem && <p className="error-text">没能打开授权悬浮窗：{problem}</p>}
    </div>
  );
}

/** Chromium 的窗口捕获在 macOS 上走 ScreenCaptureKit，窗口被挡住也有画面。 */
function LiveWindow({ window: target, pointer, onProblem }: { window: DesktopWindow; pointer: Pointer | undefined; onProblem: (text: string) => void }) {
  const video = useRef<HTMLVideoElement>(null);

  useEffect(() => {
    let stream: MediaStream | null = null;
    let closed = false;
    const constraints = {
      audio: false,
      video: { mandatory: { chromeMediaSource: "desktop", chromeMediaSourceId: `window:${target.windowId}:0`, maxFrameRate: 30 } },
    } as unknown as MediaStreamConstraints;
    navigator.mediaDevices.getUserMedia(constraints).then(
      (opened) => {
        if (closed) return opened.getTracks().forEach((track) => track.stop());
        stream = opened;
        opened.getVideoTracks()[0]?.addEventListener("ended", () => onProblem("窗口关掉了，点“重新连接”再打开"));
        video.current!.srcObject = opened;
      },
      (error: unknown) => {
        if (!closed) onProblem(`拿不到窗口画面：${message(error)}`);
      },
    );
    return () => {
      closed = true;
      stream?.getTracks().forEach((track) => track.stop());
    };
  }, [target.windowId, onProblem]);

  return (
    <div className="live">
      <video ref={video} autoPlay muted playsInline />
      {pointer && <span key={pointer.at} className="pointer" style={{ left: `${pointer.x * 100}%`, top: `${pointer.y * 100}%` }} />}
    </div>
  );
}

const message = (error: unknown) => (error instanceof Error ? error.message.replace(/^Error invoking remote method '\w+': (Error: )?/, "") : String(error));
