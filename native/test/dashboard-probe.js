// Injected only with --control. The sandbox can be in a different renderer process.
(() => {
  const $ = selector => document.querySelector(selector);
  const blocked = read => {
    try { read(); return false; } catch (error) { return error.name === "SecurityError"; }
  };
  let renders = 0;
  new MutationObserver(() => renders++).observe($("#grid"), { childList: true });
  addEventListener("message", ({ source, data, ports }) => {
    if (source !== parent || data !== "inspect-dashboard" || !ports.length) return;
    const centers = {};
    for (const selector of ["#refresh", "#search", "#reset", ".card", '[data-kind="desktop"]', '[data-kind="all"]']) {
      const rect = $(selector)?.getBoundingClientRect();
      if (rect?.width) centers[selector] = [rect.x + rect.width / 2, rect.y + rect.height / 2];
    }
    ports[0].postMessage({
      centers, renders, origin, count: $("#count").textContent,
      names: [...document.querySelectorAll("strong")].map(el => el.textContent),
      text: document.body.innerText, empty: !$("#empty").hidden,
      parentBlocked: blocked(() => parent.document.title),
      cookiesBlocked: blocked(() => document.cookie),
    });
    ports[0].close();
  });
})();
