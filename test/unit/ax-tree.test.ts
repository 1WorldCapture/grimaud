import { expect, it } from "vitest";
import { type AXNode, AxRefs, renderAxTree } from "../../src/main/ax-tree";

const node = (nodeId: string, role: string, name: string, childIds: string[] = [], extra: Partial<AXNode> = {}): AXNode => ({
  nodeId,
  childIds,
  ignored: false,
  role: { value: role },
  name: { value: name },
  backendDOMNodeId: Number(nodeId),
  ...(nodeId === "1" ? {} : { parentId: "1" }),
  ...extra,
});

const tree = [
  node("1", "RootWebArea", "页面", ["2", "3", "5"]),
  node("2", "heading", "收件箱", ["6"]),
  node("6", "StaticText", "收件箱"),
  node("3", "generic", "", ["4"], { ignored: true }),
  node("4", "button", "写邮件"),
  node("5", "checkbox", "全选", [], { properties: [{ name: "checked", value: { value: "true" } }] }),
];

it("跳过无意义的层级，不重复按钮文字", () => {
  expect(renderAxTree(tree, new AxRefs(), { interactiveOnly: false, depth: 15 })).toBe(
    'heading "收件箱" [ref_1]\nbutton "写邮件" [ref_2]\ncheckbox "全选" [ref_3] checked=true',
  );
});

it("只看可操作的元素，也能只看一个子树", () => {
  const refs = new AxRefs();
  expect(renderAxTree(tree, refs, { interactiveOnly: true, depth: 15 })).toBe('button "写邮件" [ref_1]\ncheckbox "全选" [ref_2] checked=true');
  expect(renderAxTree(tree, refs, { interactiveOnly: false, depth: 15, rootNode: 4 })).toBe('button "写邮件" [ref_1]');
});

it("页面跳转后旧引用失效，编号不重复使用", () => {
  const refs = new AxRefs();
  const old = refs.ref(4);
  refs.clear();
  expect(refs.node(old)).toBeUndefined();
  expect(refs.ref(9)).not.toBe(old);
});
