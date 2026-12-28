import { useEffect, useState } from "react";
import type { ModelConnection, ModelSettings } from "../../shared/types";
import { Dialog } from "./AddApp";

const api = window.grimaud;

/** 主进程抛出的错误前面带着一段英文，去掉它 */
const reason = (error: unknown) => (error instanceof Error ? error.message : String(error)).replace(/^Error invoking remote method '\w+': (Error: )?/, "");

export function Settings({ onClose }: { onClose: () => void }) {
  const [saved, setSaved] = useState<ModelSettings | null>(null);
  const [baseUrl, setBaseUrl] = useState("");
  const [key, setKey] = useState("");
  const [connection, setConnection] = useState<ModelConnection | null>(null);
  const [filter, setFilter] = useState("");
  const [modelId, setModelId] = useState("");
  const [vision, setVision] = useState(false);
  const [busy, setBusy] = useState<"connect" | "save" | null>(null);
  const [error, setError] = useState("");

  useEffect(
    () =>
      void api.modelSettings().then((settings) => {
        if (!settings) return;
        setSaved(settings);
        setBaseUrl(settings.baseUrl);
      }),
    [],
  );

  const choose = (id: string, from: ModelConnection) => {
    setModelId(id);
    setVision(id === saved?.modelId ? saved.vision : (from.models.find((model) => model.id === id)?.vision ?? false));
  };

  const attempt = async (kind: "connect" | "save", action: () => Promise<void>) => {
    setBusy(kind);
    setError("");
    try {
      await action();
    } catch (failure) {
      setError(reason(failure));
    } finally {
      setBusy(null);
    }
  };

  const connect = () =>
    attempt("connect", async () => {
      const found = await api.listModels({ baseUrl, key });
      setConnection(found);
      setFilter("");
      choose(found.models.some((model) => model.id === saved?.modelId) ? (saved as ModelSettings).modelId : "", found);
    });

  const save = () =>
    attempt("save", async () => {
      const model = connection?.models.find((item) => item.id === modelId);
      if (!connection || !model) return;
      await api.saveModel({ baseUrl: connection.baseUrl, api: connection.api, key, model, vision });
      onClose();
    });

  const change = (set: (value: string) => void) => (event: { target: { value: string } }) => {
    set(event.target.value);
    setConnection(null);
  };

  const shown = connection?.models.filter((model) => model.id === modelId || `${model.id} ${model.name}`.toLowerCase().includes(filter.trim().toLowerCase())) ?? [];
  const known = connection?.models.find((model) => model.id === modelId)?.vision !== undefined;

  return (
    <Dialog title="模型设置" onClose={onClose}>
      <form
        className="fields"
        onSubmit={(event) => {
          event.preventDefault();
          void (connection ? save() : connect());
        }}
      >
        <p className="hint">{saved ? `现在用的是 ${saved.name}。所有应用共用这一个模型。` : "填一个兼容 OpenAI 或 Anthropic 接口的服务。所有应用共用这一个模型。"}</p>
        <label>
          Base URL
          <input value={baseUrl} onChange={change(setBaseUrl)} placeholder="https://api.example.com/v1" spellCheck={false} autoFocus required />
        </label>
        <label>
          API key
          <input type="password" value={key} onChange={change(setKey)} placeholder={saved?.hasKey ? "已保存，换服务时要重新填" : "本机服务可以不填"} />
        </label>
        {connection && (
          <>
            {connection.models.length > 12 && (
              <label>
                搜索模型
                <input type="search" value={filter} onChange={(event) => setFilter(event.target.value)} />
              </label>
            )}
            <label>
              默认模型（共 {connection.models.length} 个）
              <select value={modelId} onChange={(event) => choose(event.target.value, connection)} required>
                <option value="" disabled>
                  请选择
                </option>
                {shown.map((model) => (
                  <option key={model.id} value={model.id}>
                    {model.name === model.id ? model.id : `${model.name}（${model.id}）`}
                  </option>
                ))}
              </select>
            </label>
            {modelId && (
              <label className="check">
                <input type="checkbox" checked={vision} onChange={(event) => setVision(event.target.checked)} />
                <span>
                  这个模型能看图
                  <small>{known ? "能看图才会给它截图和按坐标点击的工具。" : "没查到，请自己确认。能看图才会给它截图和按坐标点击的工具。"}</small>
                </span>
              </label>
            )}
          </>
        )}
        <p className="hint">API key 用系统钥匙串加密后存在本机，只发给上面这个地址。</p>
        {error && (
          <p className="error-text" role="alert">
            {error}
          </p>
        )}
        <div className="row">
          {connection ? (
            <button className="primary" disabled={busy !== null || !modelId}>
              {busy === "save" ? "正在试用这个模型…" : "试用并保存"}
            </button>
          ) : (
            <button className="primary" disabled={busy !== null}>
              {busy === "connect" ? "正在连接…" : "连接并拉取模型"}
            </button>
          )}
        </div>
      </form>
    </Dialog>
  );
}
