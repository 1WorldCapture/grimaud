import { useEffect, useState } from "react";
import { Dialog } from "./AddApp";

const api = window.grimaud;

export function Settings({ onClose }: { onClose: () => void }) {
  const [key, setKey] = useState("");
  const [saved, setSaved] = useState<boolean | null>(null);
  const [error, setError] = useState("");
  useEffect(() => void api.hasApiKey().then(setSaved), []);

  return (
    <Dialog title="设置" onClose={onClose}>
      <form
        className="fields"
        onSubmit={(event) => {
          event.preventDefault();
          api.setApiKey(key).then(onClose, () => setError("没能存进系统钥匙串，可以改用 ANTHROPIC_API_KEY 环境变量"));
        }}
      >
        <label>
          Claude API 密钥
          <input type="password" value={key} onChange={(event) => setKey(event.target.value)} placeholder={saved ? "已设置，填写新的会替换" : "sk-ant-..."} autoFocus required />
        </label>
        <p className="hint">用系统钥匙串加密后存在本机。</p>
        <button className="primary">保存</button>
        {error && <p className="error-text">{error}</p>}
      </form>
    </Dialog>
  );
}
