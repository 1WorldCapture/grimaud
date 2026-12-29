//! Convert Responses input items into provider-native messages.
use super::*;

fn blocks(content: &Value, api: Api) -> Vec<Value> {
    if let Some(text) = content.as_str() {
        return vec![text_part(api, text)];
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            if let Some(text) = item["text"].as_str() {
                return Some(text_part(api, text));
            }
            let url = item["image_url"].as_str()?;
            if api == Api::Chat {
                return Some(json!({"type":"image_url","image_url":{"url":url}}));
            }
            let (mime, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
            if api == Api::Gemini {
                Some(json!({"inlineData":{"mimeType":mime,"data":data}}))
            } else {
                Some(json!({"type":"image","source":{"type":"base64","media_type":mime,"data":data}}))
            }
        })
        .collect()
}
fn text_part(api: Api, text: &str) -> Value {
    if api == Api::Gemini { json!({"text":text}) } else { json!({"type":"text","text":text}) }
}

fn append(rows: &mut Vec<Value>, api: Api, role: &str, mut parts: Vec<Value>) {
    if parts.is_empty() {
        return;
    }
    let field = if api == Api::Gemini { "parts" } else { "content" };
    let role = if api == Api::Gemini && role == "assistant" { "model" } else { role };
    if api != Api::Chat
        && let Some(last) = rows.last_mut().filter(|r| r["role"] == role)
    {
        last[field].as_array_mut().unwrap().append(&mut parts);
    } else {
        rows.push(json!({"role":role,(field):parts}));
    }
}

pub(super) fn convert(r: &Ready, mut input: Value, signatures: &Signatures) -> Result<(String, Value)> {
    let id = &r.model.id;
    let api = r.api;
    let base = r.base_url.trim_end_matches('/');
    if api == Api::Responses {
        if let Some(e) = &r.effort {
            input["reasoning"]["effort"] = json!(e);
        }
        input["model"] = json!(id);
        return Ok((format!("{base}/responses"), input));
    }
    let mut system = input["instructions"].as_str().unwrap_or_default().to_string();
    let mut rows = Vec::<Value>::new();
    let mut names = HashMap::new();
    let mut chat_images = Vec::new();
    for item in input["input"].as_array().context("input")? {
        if item["type"] != "function_call_output" && !chat_images.is_empty() {
            append(&mut rows, api, "user", std::mem::take(&mut chat_images));
        }
        let call = item["call_id"].as_str().unwrap_or_default();
        match item["type"].as_str().unwrap_or("message") {
            "message" => {
                let role = item["role"].as_str().unwrap_or("user");
                let content = blocks(&item["content"], api);
                if matches!(role, "system" | "developer") {
                    for b in content {
                        system.push('\n');
                        system.push_str(b["text"].as_str().unwrap_or(""));
                    }
                } else {
                    append(&mut rows, api, role, content);
                }
            }
            "function_call" => {
                let name = item["name"].as_str().context("tool")?;
                names.insert(call, name);
                let args = item["arguments"].as_str().context("arguments")?;
                let args_value: Value = serde_json::from_str(args)?;
                let stored = signatures.lock().unwrap().get(call).cloned();
                match api {
                    Api::Chat => {
                        if !rows.last().is_some_and(|row| row["tool_calls"].is_array()) {
                            let mut row = json!({"role":"assistant","content":null,"tool_calls":[]});
                            if let Some(v) = stored {
                                row["reasoning_content"] = v;
                            }
                            rows.push(row);
                        }
                        rows.last_mut().unwrap()["tool_calls"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"id":call,"type":"function","function":{"name":name,"arguments":args}}));
                    }
                    Api::Messages => {
                        let mut parts = stored.and_then(|v| v.as_array().cloned()).unwrap_or_default();
                        parts.push(json!({"type":"tool_use","id":call,"name":name,"input":args_value}));
                        append(&mut rows, api, "assistant", parts);
                    }
                    Api::Gemini => {
                        let part = stored.unwrap_or_else(|| json!({"functionCall":{"name":name,"args":args_value}}));
                        append(&mut rows, api, "assistant", vec![part]);
                    }
                    _ => unreachable!(),
                }
            }
            "function_call_output" => {
                let output = blocks(&item["output"], api);
                let text = output.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n");
                match api {
                    Api::Messages => {
                        append(&mut rows, api, "user", vec![json!({"type":"tool_result","tool_use_id":call,"content":output})])
                    }
                    Api::Gemini => {
                        let name = names.get(call).context("missing call")?;
                        let mut part = json!({"functionResponse":{"name":name,"response":{"result":text}}});
                        if let Some(orig) = signatures.lock().unwrap().get(call)
                            && let Some(id) = orig["functionCall"]["id"].as_str()
                        {
                            part["functionResponse"]["id"] = json!(id);
                        }
                        let mut parts = vec![part];
                        parts.extend(output.into_iter().filter(|b| b.get("inlineData").is_some()));
                        append(&mut rows, api, "user", parts);
                    }
                    Api::Chat => {
                        rows.push(json!({"role":"tool","tool_call_id":call,"content":text}));
                        chat_images.extend(output.into_iter().filter(|b| b["type"] == "image_url"));
                    }
                    _ => unreachable!(),
                }
            }
            _ => {}
        }
    }
    append(&mut rows, api, "user", chat_images);
    let tools: Vec<_> = input["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["type"] == "function")
        .map(|t| {
            let mut def = json!({"name":t["name"],"description":t["description"]});
            let schema = match api {
                Api::Messages => "input_schema",
                Api::Gemini => "parametersJsonSchema",
                _ => "parameters",
            };
            def[schema] = t["parameters"].clone();
            if api == Api::Chat { json!({"type":"function","function":def}) } else { def }
        })
        .collect();
    let (path, mut payload) = match api {
        Api::Chat => {
            if !system.is_empty() {
                rows.insert(0, json!({"role":"system","content":system}));
            }
            ("chat/completions", json!({"model":id,"messages":rows,"stream":true}))
        }
        Api::Messages => (
            "messages",
            json!({"model":id,"system":system,"messages":rows,"stream":true,"max_tokens":r.model.max_tokens.unwrap_or(8192).min(16384)}),
        ),
        Api::Gemini => {
            ensure!(!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)), "model");
            let mut body = json!({"contents":rows,"systemInstruction":{"parts":[{"text":system}]}});
            if !tools.is_empty() {
                body["tools"] = json!([{"functionDeclarations":tools}]);
            }
            if let Some(e) = &r.effort {
                let config = if id.starts_with("gemini-2.5") {
                    json!({"thinkingBudget":match e.as_str(){"none"=>0,"minimal"=>128,"low"=>1024,"medium"=>8192,_=>16384}})
                } else {
                    json!({"thinkingLevel":e.to_uppercase()})
                };
                body["generationConfig"] = json!({"thinkingConfig":config});
            }
            return Ok((format!("{base}/models/{id}:streamGenerateContent?alt=sse"), body));
        }
        _ => unreachable!(),
    };
    if !tools.is_empty() {
        payload["tools"] = Value::Array(tools);
    }
    if let Some(e) = &r.effort {
        if api == Api::Chat && matches!(e.as_str(), "enabled" | "disabled") {
            payload["thinking"] = json!({"type":e});
        } else if api == Api::Chat {
            payload["reasoning_effort"] = json!(e);
        } else {
            payload["output_config"] = json!({"effort":e});
        }
    }
    Ok((format!("{base}/{path}"), payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::models::Listed;

    fn ready(api: Api, effort: &str) -> Ready {
        Ready {
            model: Listed::manual("glm-4.7"),
            base_url: "https://example.test/v1".into(),
            scope: "account".into(),
            api,
            effort: Some(effort.into()),
            key: "private-key".into(),
        }
    }

    #[test]
    fn toggle_and_parallel_screenshots_keep_tool_results_together() {
        let request = json!({"input":[
            {"type":"function_call","name":"screenshot","call_id":"a","arguments":"{}"},
            {"type":"function_call","name":"read","call_id":"b","arguments":"{}"},
            {"type":"function_call_output","call_id":"a","output":[{"type":"input_image","image_url":"data:image/png;base64,AAA="}]},
            {"type":"function_call_output","call_id":"b","output":"ok"}
        ]});
        let (_, body) = convert(&ready(Api::Chat, "disabled"), request.clone(), &Default::default()).unwrap();
        assert_eq!(body["thinking"]["type"], "disabled");
        assert!(body.get("reasoning_effort").is_none());
        assert_eq!(body["messages"][0]["tool_calls"].as_array().unwrap().len(), 2);
        assert_eq!(body["messages"][1]["tool_call_id"], "a");
        assert_eq!(body["messages"][2]["tool_call_id"], "b");
        assert_eq!(body["messages"][3]["content"][0]["image_url"]["url"], "data:image/png;base64,AAA=");
        let (_, body) = convert(&ready(Api::Messages, "high"), request.clone(), &Default::default()).unwrap();
        assert_eq!(body["messages"][1]["content"][0]["content"][0]["source"]["data"], "AAA=");
        let (_, body) = convert(&ready(Api::Gemini, "high"), request, &Default::default()).unwrap();
        assert_eq!(body["contents"][1]["parts"][1]["inlineData"]["mimeType"], "image/png");
    }
}
