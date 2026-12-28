import { useCallback, useEffect, useRef, useState } from "react";
import type { DesktopAppConfig, DesktopPermissions, DesktopWindow } from "../../shared/types";
import type { Pointer } from "./App";

const api = window.grimaud;

export function DesktopPanel({ app, window: shown, pointer }: { app: DesktopAppConfig; window: DesktopWindow | null; pointer: Pointer | undefined }) {
  const [permissions, setPermissions] = useState<DesktopPermissions | null>(null);
  const [current, setCurrent] = useState<DesktopWindow | null>(shown);
  const [problem, setProblem] = useState("");
  const [opening, setOpening] = useState(false);
  const ready = permissions?.accessibility && permissions.screenRecording;

  const open = useCallback(async () => {
    setOpening(true);
    setProblem("");
    try {
      const found = await api.openDesktopApp(app.id);
      setCurrent(found);
      if (!found) setProblem(`${app.name} 没有打开的窗口`);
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
    if (shown) setCurrent(shown);
  }, [shown]);

  return (
    <main className="panel">
      <div className="toolbar">
        <span className="window-title">{current?.title || app.name}</span>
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
  return (
    <div className="notice">
      <h3>需要两项系统授权</h3>
      <p>{value.accessibility ? "已授权" : "未授权"}：辅助功能，用来点击和输入</p>
      <p>{value.screenRecording ? "已授权" : "未授权"}：屏幕录制，用来显示窗口画面</p>
      <p>授权屏幕录制后，macOS 可能要求重新打开 Grimaud。</p>
      <div className="row">
        <button className="primary" onClick={() => void api.desktopPermissions(true).then(onChange)}>
          请求授权
        </button>
        <button onClick={() => void api.openScreenRecordingSettings()}>打开屏幕录制设置</button>
        <button onClick={() => void api.desktopPermissions(false).then(onChange)}>重新检查</button>
      </div>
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
