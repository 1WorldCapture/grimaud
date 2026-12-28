export type Modifier = "ctrl" | "alt" | "shift" | "cmd";

export interface Chord {
  key: string;
  modifiers: Modifier[];
}

const MODIFIERS: Record<string, Modifier> = {
  ctrl: "ctrl",
  control: "ctrl",
  alt: "alt",
  option: "alt",
  opt: "alt",
  shift: "shift",
  cmd: "cmd",
  command: "cmd",
  meta: "cmd",
  super: "cmd",
  win: "cmd",
};

export function parseModifiers(text: string | null | undefined): Modifier[] {
  if (!text) return [];
  return text.split("+").map((part) => {
    const modifier = MODIFIERS[part.trim().toLowerCase()];
    if (!modifier) throw new Error(`不认识的修饰键：${part}`);
    return modifier;
  });
}

/** "ctrl+a"、"Return"、"Backspace Backspace" 这类写法拆成一串按键。 */
export function parseKeys(text: string): Chord[] {
  if (text === " ") return [{ key: "space", modifiers: [] }];
  return text
    .split(/\s+/)
    .filter(Boolean)
    .map((chord) => {
      // "ctrl++" 和单独的 "+" 指加号键本身
      const plus = chord === "+" || chord.endsWith("++");
      const parts = plus ? [...chord.slice(0, -1).split("+").filter(Boolean), "+"] : chord.split("+");
      const key = parts.pop();
      if (!key) throw new Error(`看不懂的按键：${chord}`);
      return { key, modifiers: parseModifiers(parts.join("+")) };
    });
}
