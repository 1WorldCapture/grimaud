import { AppBridge, PostMessageTransport } from "@modelcontextprotocol/ext-apps/app-bridge";

// Only the parent frame has this channel. One pending receive sleeps until a tool is called.
const queue = [];
let wake, current;
function call({ name, arguments: args = {} }) {
  if (queue.length >= 8) return Promise.reject(new Error("请求过多，请稍后重试"));
  return new Promise((resolve, reject) => {
    queue.push({ params: { name, arguments: args }, resolve, reject });
    wake?.();
  });
}

let bridge, tool, initialized = false;
async function mount(resource, definition, version) {
  tool = definition;
  document.documentElement.lang = "zh-CN";
  document.title = "Dashboard";
  document.body.style.cssText = "margin:0;height:100vh;overflow:hidden";
  const frame = document.createElement("iframe");
  frame.title = definition.title || "Dashboard";
  frame.sandbox = "allow-scripts";
  frame.style.cssText = "width:100%;height:100%;border:0;display:block";
  document.body.replaceChildren(frame);
  bridge = new AppBridge(null, { name: "Grimaud", version }, { serverTools: {} }, {
    hostContext: { displayMode: "fullscreen", availableDisplayModes: ["fullscreen"], platform: "desktop", toolInfo: { tool } },
  });
  bridge.oncalltool = call;
  const ready = new Promise((resolve, reject) => {
    const timeout = setTimeout(() => reject(new Error("Dashboard 连接超时")), 10000);
    bridge.oninitialized = async () => {
      clearTimeout(timeout);
      try {
        await bridge.sendToolInput({ arguments: {} });
        initialized = true;
        resolve();
      } catch (error) { reject(error); }
    };
  });
  const target = frame.contentWindow;
  await bridge.connect(new PostMessageTransport(target, target));
  frame.srcdoc = resource;
  await ready;
  refresh();
}

let loading = false, dirty = false;
async function refresh() {
  if (!initialized) return;
  dirty = true;
  if (loading) return;
  loading = true;
  try {
    while (dirty) {
      dirty = false;
      const result = await call({ name: tool.name }).catch(() => ({ isError: true, content: [] }));
      await bridge.sendToolResult(result);
    }
  } finally { loading = false; }
}

window.mcpHost = {
  mount, refresh,
  async next() {
    if (!queue.length) await new Promise(resolve => { wake = resolve; });
    wake = undefined;
    current = queue.shift();
    return current.params;
  },
  reply(result, error) {
    if (error) current.reject(new Error(error));
    else current.resolve(result);
    current = undefined;
  },
};
