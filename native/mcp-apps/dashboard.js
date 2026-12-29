import { App } from "@modelcontextprotocol/ext-apps";

const app = new App({ name: "Grimaud Dashboard", version: "1.0.0" }, {}, { autoResize: false });
const $ = selector => document.querySelector(selector);
const refresh = $("#refresh");
const search = $("#search");
const grid = $("#grid");
const filters = [...document.querySelectorAll("[data-kind]")];
let apps = [], icons = {}, kind = "all", opening = false;

function render() {
  const query = search.value.trim().toLocaleLowerCase();
  const visible = apps.filter(item => (kind === "all" || item.kind === kind)
    && [item.name, item.host].some(text => text?.toLocaleLowerCase().includes(query)));
  $("#count").textContent = apps.length;
  $("#empty").hidden = !!apps.length;
  $("#toolbar").hidden = !apps.length;
  $("#no-match").hidden = !apps.length || !!visible.length;
  grid.replaceChildren();
  for (const item of visible) {
    const card = $("#tile").content.firstElementChild.cloneNode(true);
    card.querySelector("strong").textContent = item.name;
    card.title = item.name;
    card.querySelector("small").textContent = item.kind === "desktop" ? "Mac 软件" : item.host || "网页";
    const icon = card.querySelector(".icon");
    icon.textContent = [...item.name][0]?.toUpperCase() || "·";
    const png = icons[item.id];
    if (png) {
      const image = new Image();
      image.alt = "";
      image.onload = () => icon.replaceChildren(image);
      image.src = "data:image/png;base64," + png;
    }
    card.onclick = async () => {
      if (opening) return;
      opening = true;
      $("#error").hidden = true;
      try {
        const result = await app.callServerTool({ name: "open_app", arguments: { id: item.id } });
        if (result.isError) throw new Error();
      } catch {
        showError("未能打开应用，请刷新列表后重试。");
      } finally { opening = false; }
    };
    grid.append(card);
  }
}

function showError(message) {
  $("#error").textContent = message;
  $("#error").hidden = false;
  $("#loading").hidden = true;
}

function receive(result) {
  if (result.isError || !Array.isArray(result.structuredContent?.apps)) {
    showError("未能读取应用，请重试。");
    return;
  }
  $("#loading").hidden = $("#error").hidden = true;
  apps = result.structuredContent.apps;
  icons = result._meta?.icons ?? {};
  if (!apps.length) reset();
  else render();
}

function filter(value) {
  kind = value;
  for (const button of filters) button.setAttribute("aria-pressed", String(button.dataset.kind === kind));
  render();
}
function reset() { search.value = ""; filter("all"); }
for (const button of filters) button.onclick = () => filter(button.dataset.kind);
search.oninput = render;
document.addEventListener("keydown", event => {
  if (event.key !== "Escape" || event.defaultPrevented || event.isComposing
    || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  if (!search.value && kind === "all") return;
  event.preventDefault();
  if (event.repeat) return;
  if (search.value) {
    search.value = "";
    render();
  } else {
    filter("all");
  }
});
$("#reset").onclick = reset;
refresh.onclick = async () => {
  refresh.disabled = true;
  try {
    receive(await app.callServerTool({ name: "list_apps", arguments: {} }));
  } catch {
    showError("未能读取应用，请重试。");
  } finally { refresh.disabled = false; }
};
app.ontoolresult = receive;
app.connect().catch(() => showError("首页连接失败，请重新打开。"));
