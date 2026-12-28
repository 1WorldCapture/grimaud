//! 把模型写的按键（"cmd+a"、"Return"）变成 Chromium 调试接口的按键事件。

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Modifier {
    Alt = 1,
    Ctrl = 2,
    Cmd = 4,
    Shift = 8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chord {
    pub key: String,
    pub modifiers: Vec<Modifier>,
}

pub fn parse_modifiers(text: &str) -> Result<Vec<Modifier>, String> {
    if text.trim().is_empty() {
        return Ok(vec![]);
    }
    text.split('+')
        .map(|part| match part.trim().to_lowercase().as_str() {
            "ctrl" | "control" => Ok(Modifier::Ctrl),
            "alt" | "option" | "opt" => Ok(Modifier::Alt),
            "shift" => Ok(Modifier::Shift),
            "cmd" | "command" | "meta" | "super" | "win" => Ok(Modifier::Cmd),
            _ => Err(format!("不认识的修饰键：{part}")),
        })
        .collect()
}

/// "ctrl+a"、"Return"、"Backspace Backspace" 这类写法拆成一串按键。
pub fn parse_keys(text: &str) -> Result<Vec<Chord>, String> {
    if text == " " {
        return Ok(vec![Chord { key: "space".into(), modifiers: vec![] }]);
    }
    text.split_whitespace()
        .map(|chord| {
            // "ctrl++" 和单独的 "+" 指加号键本身
            let (modifiers, key) = if chord == "+" {
                ("", "+")
            } else if let Some(head) = chord.strip_suffix("++") {
                (head, "+")
            } else {
                chord.rsplit_once('+').unwrap_or(("", chord))
            };
            if key.is_empty() {
                return Err(format!("看不懂的按键：{chord}"));
            }
            Ok(Chord { key: key.into(), modifiers: parse_modifiers(modifiers)? })
        })
        .collect()
}

pub fn bits(modifiers: &[Modifier]) -> i32 {
    modifiers.iter().fold(0, |sum, modifier| sum | *modifier as i32)
}

fn named(key: &str) -> Option<(&'static str, &'static str, i32, Option<&'static str>)> {
    Some(match key {
        "enter" | "return" => ("Enter", "Enter", 13, Some("\r")),
        "tab" => ("Tab", "Tab", 9, None),
        "escape" | "esc" => ("Escape", "Escape", 27, None),
        "backspace" => ("Backspace", "Backspace", 8, None),
        "delete" => ("Delete", "Delete", 46, None),
        "space" => (" ", "Space", 32, Some(" ")),
        "arrowup" | "up" => ("ArrowUp", "ArrowUp", 38, None),
        "arrowdown" | "down" => ("ArrowDown", "ArrowDown", 40, None),
        "arrowleft" | "left" => ("ArrowLeft", "ArrowLeft", 37, None),
        "arrowright" | "right" => ("ArrowRight", "ArrowRight", 39, None),
        "home" => ("Home", "Home", 36, None),
        "end" => ("End", "End", 35, None),
        "pageup" | "page_up" => ("PageUp", "PageUp", 33, None),
        "pagedown" | "page_down" => ("PageDown", "PageDown", 34, None),
        _ => return None,
    })
}

/// 返回按下和松开两个 Input.dispatchKeyEvent 的参数。
pub fn key_events(chord: &Chord, mac: bool) -> Result<[Value; 2], String> {
    let lower = chord.key.to_lowercase();
    let mut modifiers = chord.modifiers.clone();
    let command = match (modifiers.as_slice(), lower.as_str()) {
        ([Modifier::Ctrl | Modifier::Cmd], "a") => Some("selectAll"),
        ([Modifier::Ctrl | Modifier::Cmd], "c") => Some("copy"),
        ([Modifier::Ctrl | Modifier::Cmd], "x") => Some("cut"),
        ([Modifier::Ctrl | Modifier::Cmd], "v") => Some("paste"),
        ([Modifier::Ctrl | Modifier::Cmd], "z") => Some("undo"),
        _ => None,
    };
    // agent 常写 ctrl+a。在 Mac 上按 cmd 发，并附上编辑命令，否则合成的快捷键不生效
    if command.is_some() {
        modifiers = vec![if mac { Modifier::Cmd } else { Modifier::Ctrl }];
    }
    let printable = modifiers.iter().all(|modifier| *modifier == Modifier::Shift);
    let function = lower.strip_prefix('f').and_then(|n| n.parse::<i32>().ok()).filter(|n| (1..=12).contains(n));
    let mut chars = chord.key.chars();

    let (key, code, virtual_key, text) = if let Some((key, code, virtual_key, text)) = named(&lower) {
        (key.to_string(), code.to_string(), virtual_key, text.map(str::to_string))
    } else if let Some(n) = function {
        (lower.to_uppercase(), lower.to_uppercase(), 111 + n, None)
    } else if let (Some(c), None) = (chars.next(), chars.next()) {
        let key = if modifiers.contains(&Modifier::Shift) { c.to_uppercase().to_string() } else { c.to_string() };
        let upper = c.to_ascii_uppercase();
        let (code, virtual_key) = match c {
            _ if c.is_ascii_alphabetic() => (format!("Key{upper}"), upper as i32),
            _ if c.is_ascii_digit() => (format!("Digit{c}"), c as i32),
            _ => (String::new(), 0),
        };
        (key.clone(), code, virtual_key, Some(key))
    } else {
        return Err(format!("不认识的按键：{}", chord.key));
    };
    let event = json!({ "key": key, "code": code, "windowsVirtualKeyCode": virtual_key, "modifiers": bits(&modifiers) });
    let (mut down, mut up) = (event.clone(), event);
    up["type"] = json!("keyUp");
    match text.filter(|_| printable) {
        Some(text) => {
            down["type"] = json!("keyDown");
            down["text"] = json!(text);
        }
        None => down["type"] = json!("rawKeyDown"),
    }
    if let Some(command) = command.filter(|_| mac) {
        down["commands"] = json!([command]);
    }
    Ok([down, up])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_ways_models_write_keys() {
        let keys = parse_keys("ctrl+a Return ctrl++ +").unwrap();
        assert_eq!(keys.iter().map(|chord| chord.key.as_str()).collect::<Vec<_>>(), ["a", "Return", "+", "+"]);
        assert_eq!(keys[2].modifiers, [Modifier::Ctrl]);
        assert!(parse_keys("hyper+a").is_err());
        assert_eq!(parse_keys(" ").unwrap()[0].key, "space");
    }

    #[test]
    fn shortcuts_work_the_mac_way() {
        let [down, up] = key_events(&parse_keys("ctrl+a").unwrap()[0], true).unwrap();
        assert_eq!((&down["type"], &down["modifiers"], &down["commands"][0]), (&json!("rawKeyDown"), &json!(4), &json!("selectAll")));
        assert!(down.get("text").is_none() && up["type"] == "keyUp");
        let [down, _] = key_events(&parse_keys("shift+a").unwrap()[0], true).unwrap();
        assert_eq!((&down["key"], &down["text"], &down["code"]), (&json!("A"), &json!("A"), &json!("KeyA")));
        let [down, _] = key_events(&parse_keys("F5").unwrap()[0], true).unwrap();
        assert_eq!(down["windowsVirtualKeyCode"], 116);
        assert!(key_events(&parse_keys("乱写").unwrap()[0], true).is_err());
    }
}
