import { safeStorage } from "electron";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import type { AppConfig, NewApp } from "../shared/types";
import { parseWebUrl } from "../shared/url-policy";

export function readJson<T>(path: string, fallback: T): T {
  if (!existsSync(path)) return fallback;
  return JSON.parse(readFileSync(path, "utf8")) as T;
}

export function writeJson(path: string, value: unknown): void {
  mkdirSync(dirname(path), { recursive: true });
  // 先写临时文件再改名，中途退出不会留下半个文件
  writeFileSync(`${path}.tmp`, JSON.stringify(value));
  renameSync(`${path}.tmp`, path);
}

export class Store {
  private apps: AppConfig[];

  constructor(private readonly root: string) {
    this.apps = readJson<AppConfig[]>(this.appsPath, []);
  }

  private get appsPath() {
    return join(this.root, "apps.json");
  }

  private get keyPath() {
    return join(this.root, "api-key.bin");
  }

  list(): AppConfig[] {
    return this.apps;
  }

  get(id: string): AppConfig {
    const app = this.apps.find((item) => item.id === id);
    if (!app) throw new Error("应用不存在");
    return app;
  }

  /** 每个应用自己的目录：对话、记忆和技能都在里面 */
  appDir(id: string): string {
    return join(this.root, "apps", id);
  }

  add(input: NewApp): AppConfig {
    let app: AppConfig;
    if (input.kind === "web") {
      const url = parseWebUrl(input.url);
      if (!url) throw new Error("只支持 http 或 https 网址");
      const name = input.name?.trim() || url.hostname.replace(/^www\./, "");
      app = { kind: "web", id: randomUUID(), name, url: url.href, allowedHosts: [] };
    } else {
      app = { ...input, id: randomUUID() };
    }
    this.apps = [...this.apps, app];
    this.save();
    return app;
  }

  remove(id: string): void {
    const { id: known } = this.get(id);
    this.apps = this.apps.filter((app) => app.id !== known);
    this.save();
    rmSync(this.appDir(known), { recursive: true, force: true });
  }

  allowHost(id: string, host: string): void {
    this.apps = this.apps.map((app) =>
      app.id === id && app.kind === "web" ? { ...app, allowedHosts: [...app.allowedHosts, host] } : app,
    );
    this.save();
  }

  private save() {
    writeJson(this.appsPath, this.apps);
  }

  apiKey(): string | undefined {
    if (!existsSync(this.keyPath)) return undefined;
    return safeStorage.decryptString(readFileSync(this.keyPath));
  }

  setApiKey(key: string): void {
    if (!safeStorage.isEncryptionAvailable()) throw new Error("系统钥匙串不可用，请改用 ANTHROPIC_API_KEY 环境变量");
    mkdirSync(this.root, { recursive: true });
    writeFileSync(this.keyPath, safeStorage.encryptString(key.trim()), { mode: 0o600 });
  }
}
