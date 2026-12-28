import { randomUUID } from "node:crypto";
import type { MainEvent, PermissionAsk } from "../shared/types";

/** 需要用户点头的事，在对话里弹出来等回答。 */
export class Asks {
  private readonly open = new Map<string, { ask: PermissionAsk; answer: (allow: boolean) => void }>();

  constructor(private readonly emit: (event: MainEvent) => void) {}

  request(appId: string, title: string, detail: string, signal: AbortSignal): Promise<boolean> {
    if (signal.aborted) return Promise.resolve(false);
    return new Promise((resolve) => {
      const ask = { id: randomUUID(), appId, title, detail };
      const answer = (allow: boolean) => {
        signal.removeEventListener("abort", cancel);
        this.open.delete(ask.id);
        this.emit({ type: "ask-closed", id: ask.id });
        resolve(allow);
      };
      const cancel = () => answer(false);
      signal.addEventListener("abort", cancel);
      this.open.set(ask.id, { ask, answer });
      this.emit({ type: "ask", ask });
    });
  }

  answer(id: string, allow: boolean): void {
    this.open.get(id)?.answer(allow);
  }
}
