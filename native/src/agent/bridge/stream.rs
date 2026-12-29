//! Translate complete SSE records. Never dispatch tools until the upstream
//! has finished and the complete arguments can be parsed.
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    args: String,
    metadata: Option<Value>,
}

#[derive(Default)]
struct Output {
    text: String,
    calls: BTreeMap<u64, Call>,
    reasoning: String,
    thinking: Vec<Value>,
    done: bool,
}

impl Output {
    fn record(&mut self, api: Api, event: Value) -> Result<String> {
        ensure!(event.get("error").is_none(), "upstream error");
        let mut delta = String::new();
        match api {
            Api::Chat => {
                let choice = &event["choices"][0];
                if let Some(reason) = choice["finish_reason"].as_str() {
                    ensure!(matches!(reason, "stop" | "tool_calls" | "function_call"), "incomplete");
                    self.done = true;
                }
                let chunk = &choice["delta"];
                delta.push_str(chunk["content"].as_str().unwrap_or_default());
                self.reasoning.push_str(chunk["reasoning_content"].as_str().unwrap_or_default());
                for part in chunk["tool_calls"].as_array().into_iter().flatten() {
                    let c = self.calls.entry(part["index"].as_u64().unwrap_or(0)).or_default();
                    if let Some(id) = part["id"].as_str() {
                        c.id = id.into();
                    }
                    c.name.push_str(part["function"]["name"].as_str().unwrap_or_default());
                    c.args.push_str(part["function"]["arguments"].as_str().unwrap_or_default());
                }
            }
            Api::Messages => {
                let index = event["index"].as_u64().unwrap_or(0);
                let block = &event["content_block"];
                let chunk = &event["delta"];
                match event["type"].as_str() {
                    Some("content_block_start") => match block["type"].as_str() {
                        Some("tool_use") => {
                            let mut c = Call {
                                id: block["id"].as_str().context("id")?.into(),
                                name: block["name"].as_str().context("name")?.into(),
                                ..Default::default()
                            };
                            if block["input"].as_object().is_some_and(|m| !m.is_empty()) {
                                c.args = block["input"].to_string();
                            }
                            self.calls.insert(index, c);
                        }
                        Some("thinking" | "redacted_thinking") => self.thinking.push(block.clone()),
                        Some("text") => delta.push_str(block["text"].as_str().unwrap_or_default()),
                        _ => {}
                    },
                    Some("content_block_delta") => match chunk["type"].as_str() {
                        Some("text_delta") => delta.push_str(chunk["text"].as_str().unwrap_or_default()),
                        Some("input_json_delta") => self
                            .calls
                            .get_mut(&index)
                            .context("unknown tool")?
                            .args
                            .push_str(chunk["partial_json"].as_str().context("tool fragment")?),
                        Some("thinking_delta" | "signature_delta") => {
                            let block = self.thinking.last_mut().context("unknown thinking block")?;
                            let k = if chunk["type"] == "thinking_delta" { "thinking" } else { "signature" };
                            block[k] = json!(format!("{}{}", block[k].as_str().unwrap_or(""), chunk[k].as_str().unwrap_or("")));
                        }
                        _ => {}
                    },
                    Some("message_delta") => ensure!(
                        !matches!(chunk["stop_reason"].as_str(), Some("max_tokens" | "refusal" | "model_context_window_exceeded")),
                        "incomplete"
                    ),
                    Some("message_stop") => self.done = true,
                    _ => {}
                }
            }
            Api::Gemini => {
                let candidate = &event["candidates"][0];
                if let Some(reason) = candidate["finishReason"].as_str() {
                    ensure!(reason == "STOP", "incomplete");
                    self.done = true;
                }
                for part in candidate["content"]["parts"].as_array().into_iter().flatten() {
                    if part["thought"] == true {
                        continue;
                    }
                    if let Some(text) = part["text"].as_str() {
                        delta.push_str(text);
                    }
                    if let Some(tool) = part.get("functionCall") {
                        let id = tool["id"].as_str().map(String::from).unwrap_or_else(|| format!("call_{}", Uuid::new_v4().simple()));
                        let args = tool.get("args").map(Value::to_string).unwrap_or_else(|| "{}".into());
                        self.calls.insert(
                            self.calls.len() as u64,
                            Call { id, name: tool["name"].as_str().context("name")?.into(), args, metadata: Some(part.clone()) },
                        );
                    }
                }
            }
            _ => unreachable!(),
        }
        self.text.push_str(&delta);
        Ok(delta)
    }
}

type Order = mpsc::UnboundedSender<(String, String)>;

// Capture model order before concurrent App Server tool dispatch, including after thread/resume.
fn ordered(order: &Order, item: &Value) -> Result<()> {
    if item["type"] == "function_call" {
        order.send((item["call_id"].as_str().context("call id")?.to_owned(), item["name"].as_str().context("tool name")?.to_owned()))?;
    }
    Ok(())
}

pub(super) async fn forward(api: Api, response: &mut reqwest::Response, tx: &Sender, signatures: Signatures, order: &Order) -> Result<()> {
    let id = Uuid::new_v4().simple().to_string();
    let msg = format!("msg_{id}");
    if api != Api::Responses {
        send(tx, json!({"type":"response.created","response":{"id":id,"status":"in_progress"}})).await?;
    }
    let mut result = Output::default();
    let mut line = Vec::new();
    let mut data = String::new();
    let mut total = 0usize;
    'frames: while let Some(chunk) = response.chunk().await? {
        total += chunk.len();
        ensure!(total <= 32 * 1024 * 1024, "reply too large");
        for byte in chunk {
            if byte != b'\n' {
                line.push(byte);
                continue;
            }
            let s = std::str::from_utf8(&line)?.trim_end_matches('\r');
            if let Some(content) = s.strip_prefix("data:") {
                data.push_str(content.trim_start());
                data.push('\n');
            } else if s.is_empty() && !data.is_empty() {
                if data.trim() == "[DONE]" {
                    break 'frames;
                }
                if api == Api::Responses {
                    let event: Value = serde_json::from_str(&data)?;
                    if event["type"] == "response.output_item.done" {
                        ordered(order, &event["item"])?;
                    }
                    send(tx, event).await?;
                    data.clear();
                    line.clear();
                    continue;
                }
                let first = result.text.is_empty();
                let delta = result.record(api, serde_json::from_str(&data)?)?;
                data.clear();
                if !delta.is_empty() {
                    if first {
                        send(tx,json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","id":msg,"role":"assistant","content":[]}})).await?;
                    }
                    send(tx, json!({"type":"response.output_text.delta","item_id":msg,"output_index":0,"content_index":0,"delta":delta}))
                        .await?;
                }
            }
            line.clear();
        }
    }
    if api == Api::Responses {
        return Ok(());
    }
    ensure!(result.done, "incomplete stream");
    let mut output = Vec::new();
    if !result.text.is_empty() {
        output.push(json!({"type":"message","id":msg,"role":"assistant","content":[{"type":"output_text","text":result.text}]}));
    }
    for (i, mut call) in result.calls.into_values().enumerate() {
        ensure!(!call.id.is_empty() && !call.name.is_empty(), "invalid tool call");
        if call.args.is_empty() {
            call.args = "{}".into();
        }
        ensure!(serde_json::from_str::<Value>(&call.args)?.is_object(), "invalid arguments");
        if i == 0 {
            if !result.reasoning.is_empty() {
                call.metadata = Some(json!(result.reasoning));
            }
            if !result.thinking.is_empty() {
                call.metadata = Some(json!(result.thinking));
            }
        }
        if let Some(extra) = call.metadata {
            signatures.lock().unwrap().insert(call.id.clone(), extra);
        }
        output.push(json!({"type":"function_call","id":format!("fc_{id}_{i}"),"call_id":call.id,"name":call.name,"arguments":call.args}));
    }
    ensure!(!output.is_empty(), "empty reply");
    for (index, item) in output.iter().enumerate() {
        if item["type"] == "function_call" {
            let mut start = item.clone();
            start["arguments"] = json!("");
            send(tx, json!({"type":"response.output_item.added","output_index":index,"item":start})).await?;
            send(tx,json!({"type":"response.function_call_arguments.delta","item_id":item["id"],"output_index":index,"delta":item["arguments"]})).await?;
        }
        ordered(order, item)?;
        send(tx, json!({"type":"response.output_item.done","output_index":index,"item":item})).await?;
    }
    send(tx, json!({"type":"response.completed","response":{"id":id,"status":"completed","output":output}})).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_or_refused_output_is_never_completed() {
        for (api, data) in [
            (Api::Chat, json!({"choices":[{"finish_reason":"length"}]})),
            (Api::Gemini, json!({"candidates":[{"finishReason":"SAFETY"}]})),
            (Api::Messages, json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"}})),
        ] {
            let mut output = Output::default();
            assert!(output.record(api, data).is_err());
            assert!(!output.done);
        }
    }

    #[test]
    fn signed_thinking_is_retained_without_displaying_it() {
        let mut output = Output::default();
        for event in [
            json!({"type":"content_block_start","content_block":{"type":"thinking","thinking":""}}),
            json!({"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"private"}}),
            json!({"type":"content_block_delta","delta":{"type":"signature_delta","signature":"sig"}}),
        ] {
            assert!(output.record(Api::Messages, event).unwrap().is_empty());
        }
        assert_eq!(output.thinking, [json!({"type":"thinking","thinking":"private","signature":"sig"})]);
        assert!(output.text.is_empty());
    }
}
