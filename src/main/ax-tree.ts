export interface AXNode {
  nodeId: string;
  parentId?: string;
  childIds?: string[];
  ignored: boolean;
  role?: { value?: string };
  name?: { value?: string };
  value?: { value?: unknown };
  properties?: { name: string; value: { value?: unknown } }[];
  backendDOMNodeId?: number;
}

/** 引用编号在页面跳转前保持不变，跳转后也不重复使用，这样旧引用只会报错，不会点到别的元素。 */
export class AxRefs {
  private byNode = new Map<number, string>();
  private byRef = new Map<string, number>();
  private next = 1;

  ref(node: number): string {
    let ref = this.byNode.get(node);
    if (!ref) {
      ref = `ref_${this.next++}`;
      this.byNode.set(node, ref);
      this.byRef.set(ref, node);
    }
    return ref;
  }

  node(ref: string): number | undefined {
    return this.byRef.get(ref);
  }

  clear(): void {
    this.byNode.clear();
    this.byRef.clear();
  }
}

const INTERACTIVE = new Set([
  "button", "link", "textbox", "searchbox", "combobox", "listbox", "option", "checkbox", "radio", "switch",
  "slider", "spinbutton", "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "treeitem", "PopUpButton", "DateTime",
]);
const TRANSPARENT = new Set(["none", "generic", "presentation", "InlineTextBox", "LineBreak", "RootWebArea"]);
const STATES = new Set(["checked", "selected", "expanded", "disabled", "pressed", "focused"]);

export function renderAxTree(
  nodes: AXNode[],
  refs: AxRefs,
  options: { interactiveOnly: boolean; depth: number; rootNode?: number },
): string {
  const byId = new Map(nodes.map((node) => [node.nodeId, node]));
  const root =
    options.rootNode === undefined ? nodes.find((node) => !node.parentId) : nodes.find((node) => node.backendDOMNodeId === options.rootNode);
  if (!root) return "";
  const lines: string[] = [];

  const visit = (node: AXNode, level: number, parentName: string) => {
    const role = node.role?.value ?? "";
    const name = (node.name?.value ?? "").replace(/\s+/g, " ").trim();
    let childLevel = level;
    let childParentName = parentName;

    if (!node.ignored && !TRANSPARENT.has(role)) {
      if (role === "StaticText") {
        // 按钮里的文字和按钮名字相同，不重复写
        if (name && !options.interactiveOnly && !parentName.includes(name)) lines.push(`${"  ".repeat(level)}${name}`);
        return;
      }
      if (!options.interactiveOnly || INTERACTIVE.has(role)) {
        if (level >= options.depth) return;
        lines.push(`${"  ".repeat(level)}${describe(node, role, name, refs)}`);
        childLevel = level + 1;
        childParentName = name;
      }
    }
    for (const id of node.childIds ?? []) {
      const child = byId.get(id);
      if (child) visit(child, childLevel, childParentName);
    }
  };
  visit(root, 0, "");
  return lines.join("\n");
}

function describe(node: AXNode, role: string, name: string, refs: AxRefs): string {
  let line = role;
  if (name) line += ` ${JSON.stringify(name)}`;
  if (node.backendDOMNodeId !== undefined) line += ` [${refs.ref(node.backendDOMNodeId)}]`;
  const value = node.value?.value;
  if (value !== undefined && value !== "") line += ` value=${JSON.stringify(value)}`;
  for (const { name: state, value: wrapped } of node.properties ?? []) {
    const current = wrapped.value;
    if (STATES.has(state) && current !== undefined && (state === "expanded" || (current !== false && current !== "false"))) {
      line += ` ${state}=${current}`;
    }
  }
  return line;
}
