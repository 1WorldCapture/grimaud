const SCHEME = /^[a-z][a-z0-9+.-]*:/i;

/** 按浏览器的规则解析用户或 agent 写的网址；只接受 http 和 https。 */
export function parseWebUrl(input: string): URL | null {
  const text = input.trim().replaceAll("\\", "/");
  // "localhost:3000" 看起来像 scheme，按主机加端口处理
  const hasScheme = SCHEME.test(text) && !/^[^/:]+:\d+(\/|$)/.test(text);
  const url = URL.parse(hasScheme ? text : `https://${text}`);
  if (!url || (url.protocol !== "https:" && url.protocol !== "http:")) return null;
  return url;
}

const bare = (host: string) => host.replace(/^www\./, "");

/** 一个应用的 agent 默认只能操作自己的主机（含子域名），其余主机要用户点头。 */
export function isHostAllowed(host: string, appUrl: string, allowedHosts: readonly string[]): boolean {
  const own = parseWebUrl(appUrl)?.hostname;
  if (!host || !own) return false;
  if (allowedHosts.includes(host)) return true;
  const base = bare(own);
  return bare(host) === base || host.endsWith(`.${base}`);
}
