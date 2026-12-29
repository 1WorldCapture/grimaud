//! Host-owned tools dispatched serially on the GPUI thread.

use async_channel::Sender;
use serde_json::{Value, json};
#[derive(Clone, Debug)]
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
    /// 要看得懂图片才有用，模型不支持图片时不提供
    pub needs_vision: bool,
}

impl ToolDef {
    pub fn new(name: &'static str, description: &'static str, properties: Value, required: &[&str]) -> Self {
        let schema = json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false });
        Self { name, description, schema, needs_vision: false }
    }

    pub fn with_vision(mut self) -> Self {
        self.needs_vision = true;
        self
    }
}

pub fn wait() -> ToolDef {
    ToolDef::new(
        "wait",
        "等几秒，让页面或软件反应过来。",
        json!({ "seconds": { "type": "integer", "minimum": 0, "maximum": 30 } }),
        &["seconds"],
    )
}

#[derive(Debug, Default, PartialEq)]
pub struct Output {
    pub text: String,
    pub image: Option<Picture>,
}

#[derive(Debug, PartialEq)]
pub struct Picture {
    /// base64
    pub data: String,
    pub mime_type: String,
}

impl From<String> for Output {
    fn from(text: String) -> Self {
        Self { text, image: None }
    }
}

/// 送到主线程的一次调用。对方不等了（任务被停止），`reply` 会关闭。
pub struct Call {
    pub name: &'static str,
    pub args: Value,
    pub reply: Sender<Result<Output, String>>,
}

pub fn text_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    args[name].as_str().ok_or_else(|| format!("缺少参数 {name}，要写文字"))
}

/// 整数参数，没写就用默认值，超出范围时报错
pub fn int_arg(args: &Value, name: &str, default: i64, range: std::ops::RangeInclusive<i64>) -> Result<i64, String> {
    let value = match &args[name] {
        Value::Null => default,
        value => value.as_f64().filter(|n| n.fract() == 0.).map(|n| n as i64).ok_or_else(|| format!("{name} 要写整数"))?,
    };
    if range.contains(&value) { Ok(value) } else { Err(format!("{name} 要在 {} 到 {} 之间", range.start(), range.end())) }
}

pub fn number_arg(args: &Value, name: &str) -> Result<f64, String> {
    args[name].as_f64().ok_or_else(|| format!("缺少参数 {name}，要写数字"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_checked_before_use() {
        assert_eq!(int_arg(&json!({}), "count", 1, 1..=3), Ok(1));
        assert_eq!(int_arg(&json!({ "count": 2.0 }), "count", 1, 1..=3), Ok(2));
        for bad in [json!(9), json!(1.5), json!("2")] {
            assert!(int_arg(&json!({ "count": bad }), "count", 1, 1..=3).is_err());
        }
    }
}
