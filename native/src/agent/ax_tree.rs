//! 把网页的无障碍树写成给模型看的文字，每个元素带一个编号。

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Node {
    node_id: String,
    parent_id: Option<String>,
    child_ids: Vec<String>,
    ignored: bool,
    role: Wrapped,
    name: Wrapped,
    value: Wrapped,
    properties: Vec<Property>,
    #[serde(rename = "backendDOMNodeId")]
    backend_id: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Wrapped {
    value: Value,
}

#[derive(Debug, Deserialize)]
struct Property {
    name: String,
    value: Wrapped,
}

/// 引用编号在页面跳转前保持不变，跳转后也不重复使用，这样旧引用只会报错，不会点到别的元素。
#[derive(Default)]
pub struct Refs {
    by_node: HashMap<i64, String>,
    by_ref: HashMap<String, i64>,
    count: usize,
}

impl Refs {
    fn name(&mut self, node: i64) -> String {
        if let Some(name) = self.by_node.get(&node) {
            return name.clone();
        }
        self.count += 1;
        let name = format!("ref_{}", self.count);
        self.by_node.insert(node, name.clone());
        self.by_ref.insert(name.clone(), node);
        name
    }

    pub fn node(&self, name: &str) -> Option<i64> {
        self.by_ref.get(name).copied()
    }

    pub fn clear(&mut self) {
        self.by_node.clear();
        self.by_ref.clear();
    }
}

const INTERACTIVE: &[&str] = &[
    "button", "link", "textbox", "searchbox", "combobox", "listbox", "option", "checkbox", "radio", "switch", "slider",
    "spinbutton", "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "treeitem", "PopUpButton", "DateTime",
];
const TRANSPARENT: &[&str] = &["", "none", "generic", "presentation", "InlineTextBox", "LineBreak", "RootWebArea"];
const STATES: &[&str] = &["checked", "selected", "expanded", "disabled", "pressed", "focused"];

pub struct Options {
    pub interactive_only: bool,
    pub depth: usize,
    /// 只看这个元素里面
    pub root: Option<i64>,
}

pub fn render(nodes: &[Node], refs: &mut Refs, options: &Options) -> String {
    let by_id = nodes.iter().map(|node| (node.node_id.as_str(), node)).collect();
    let root = nodes.iter().find(|node| match options.root {
        Some(id) => node.backend_id == Some(id),
        None => node.parent_id.is_none(),
    });
    let mut writer = Writer { by_id, refs, options, lines: vec![] };
    if let Some(root) = root {
        writer.visit(root, 0, "", 0);
    }
    writer.lines.join("\n")
}

struct Writer<'a> {
    by_id: HashMap<&'a str, &'a Node>,
    refs: &'a mut Refs,
    options: &'a Options,
    lines: Vec<String>,
}

impl Writer<'_> {
    /// `level` 是写出来的层级，`nesting` 是实际嵌套，防止极深的页面把栈用完
    fn visit(&mut self, node: &Node, level: usize, parent_name: &str, nesting: usize) {
        if nesting > 500 {
            return;
        }
        let role = node.role.value.as_str().unwrap_or_default();
        let name = node.name.value.as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
        let (mut child_level, mut child_parent) = (level, parent_name);

        if !node.ignored && !TRANSPARENT.contains(&role) {
            if role == "StaticText" {
                // 按钮里的文字和按钮名字相同，不重复写
                if !name.is_empty() && !self.options.interactive_only && !parent_name.contains(&name) {
                    self.lines.push(format!("{}{name}", "  ".repeat(level)));
                }
                return;
            }
            if !self.options.interactive_only || INTERACTIVE.contains(&role) {
                if level >= self.options.depth {
                    return;
                }
                let line = self.describe(node, role, &name);
                self.lines.push(format!("{}{line}", "  ".repeat(level)));
                child_level = level + 1;
                child_parent = &name;
            }
        }
        for id in &node.child_ids {
            if let Some(child) = self.by_id.get(id.as_str()).copied() {
                self.visit(child, child_level, child_parent, nesting + 1);
            }
        }
    }

    fn describe(&mut self, node: &Node, role: &str, name: &str) -> String {
        let mut line = role.to_string();
        if !name.is_empty() {
            line += &format!(" {}", Value::from(name));
        }
        if let Some(id) = node.backend_id {
            line += &format!(" [{}]", self.refs.name(id));
        }
        if !node.value.value.is_null() && node.value.value != "" {
            line += &format!(" value={}", node.value.value);
        }
        for Property { name, value: Wrapped { value } } in &node.properties {
            let off = value.is_null() || ((*value == false || *value == "false") && name != "expanded");
            if STATES.contains(&name.as_str()) && !off {
                let value = value.as_str().map_or_else(|| value.to_string(), str::to_string);
                line += &format!(" {name}={value}");
            }
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tree() -> Vec<Node> {
        let node = |id: &str, role: &str, name: &str, children: &[&str]| {
            json!({ "nodeId": id, "parentId": if id == "1" { None } else { Some("1") }, "childIds": children, "ignored": false,
                "role": { "value": role }, "name": { "value": name }, "backendDOMNodeId": id.parse::<i64>().unwrap() })
        };
        let mut hidden = node("3", "generic", "", &["4"]);
        hidden["ignored"] = json!(true);
        let mut checkbox = node("5", "checkbox", "全选", &[]);
        checkbox["properties"] = json!([{ "name": "checked", "value": { "value": "true" } }]);
        serde_json::from_value(json!([
            node("1", "RootWebArea", "页面", &["2", "3", "5"]),
            node("2", "heading", "收件箱", &["6"]),
            node("6", "StaticText", "收件箱", &[]),
            hidden,
            node("4", "button", "写邮件", &[]),
            checkbox,
        ]))
        .unwrap()
    }

    #[test]
    fn skips_empty_levels_and_repeated_text() {
        let text = render(&tree(), &mut Refs::default(), &Options { interactive_only: false, depth: 15, root: None });
        assert_eq!(text, "heading \"收件箱\" [ref_1]\nbutton \"写邮件\" [ref_2]\ncheckbox \"全选\" [ref_3] checked=true");
    }

    #[test]
    fn can_show_only_controls_or_one_part() {
        let mut refs = Refs::default();
        let text = render(&tree(), &mut refs, &Options { interactive_only: true, depth: 15, root: None });
        assert_eq!(text, "button \"写邮件\" [ref_1]\ncheckbox \"全选\" [ref_2] checked=true");
        let text = render(&tree(), &mut refs, &Options { interactive_only: false, depth: 15, root: Some(4) });
        assert_eq!(text, "button \"写邮件\" [ref_1]");
    }

    #[test]
    fn old_refs_never_point_at_new_elements() {
        let mut refs = Refs::default();
        let old = refs.name(4);
        refs.clear();
        assert_eq!(refs.node(&old), None);
        assert_ne!(refs.name(9), old);
    }
}
