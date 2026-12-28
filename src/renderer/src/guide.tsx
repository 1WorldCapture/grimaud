import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import type { GuideApi, GuideState } from "../../shared/types";
import "./styles.css";

const api = (window as unknown as { guide: GuideApi }).guide;

function Guide() {
  const [state, setState] = useState<GuideState | null>(null);
  useEffect(() => api.onState(setState), []);
  if (!state) return null;
  const recording = state.step === "screenRecording";
  return (
    <div className="guide">
      <button
        className="guide-icon"
        draggable
        aria-label="Grimaud，拖进上面的列表"
        onDragStart={(event) => {
          event.preventDefault();
          api.drag();
        }}
      >
        <img src={state.icon} alt="" draggable={false} />
        Grimaud
      </button>
      <div>
        <h2>{recording ? "2/2　屏幕录制" : "1/2　辅助功能"}</h2>
        <p>把左边的图标拖进系统设置的列表里。{recording ? "系统提示“退出并重新打开”时，点它就完成了。" : "拖好后会自动到下一步。"}</p>
        <div className="row">
          {state.offerRelaunch && (
            <button onClick={api.relaunch}>
              系统没提示？重新打开
            </button>
          )}
          <button onClick={api.close}>以后再说</button>
        </div>
      </div>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(<Guide />);
