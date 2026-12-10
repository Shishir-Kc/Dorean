//! OpenCode Zen: free-model discovery and streaming chat (OpenAI-compatible).

use futures_util::StreamExt;
use serde_json::{Value, json};
use std::fmt;

const MODELS_URL: &str = "https://opencode.ai/zen/v1/models";

#[derive(Clone, PartialEq, Debug)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub base_url: String,
}

impl fmt::Display for Model {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// Models Zen lists at $0 that speak chat-completions with tool calling.
pub async fn free_models() -> Result<Vec<Model>, String> {
    let v: Value = reqwest::get(MODELS_URL)
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(parse_free(&v))
}

fn parse_free(v: &Value) -> Vec<Model> {
    v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            let c = &m["cost"]["text"];
            c["input"]["price"].as_f64() == Some(0.0)
                && c["output"]["price"].as_f64() == Some(0.0)
                && m["capabilities"]["tools"]["supported"].as_bool() == Some(true)
                && m["recommended_api"] == "chat-completions"
        })
        .filter_map(|m| {
            Some(Model {
                id: m["id"].as_str()?.into(),
                name: m["name"].as_str().unwrap_or(m["id"].as_str()?).into(),
                base_url: m["api"]["chat-completions"]["base_url"].as_str()?.into(),
            })
        })
        .collect()
}

/// One streamed assistant turn.
pub struct Turn {
    pub text: String,
    pub tool_calls: Vec<Value>,
}

/// Streams a chat completion; `on_delta` gets each text fragment as it arrives.
pub async fn chat(
    m: &Model,
    messages: &[Value],
    tools: &Value,
    mut on_delta: impl FnMut(String),
) -> Result<Turn, String> {
    let mut req = reqwest::Client::new()
        .post(format!("{}/chat/completions", m.base_url))
        .json(&json!({"model": m.id, "messages": messages, "tools": tools, "stream": true}));
    if let Ok(key) = std::env::var("OPENCODE_API_KEY") {
        req = req.bearer_auth(key);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        let status = resp.status();
        return Err(format!("{status}: {}", resp.text().await.unwrap_or_default()));
    }

    let (mut text, mut calls, mut buf) = (String::new(), Vec::<Value>::new(), Vec::<u8>::new());
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        buf.extend(chunk.map_err(|e| e.to_string())?);
        while let Some(i) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line);
            if let Some(d) = line.trim().strip_prefix("data:") {
                if let Ok(v) = serde_json::from_str::<Value>(d.trim()) {
                    apply_delta(&v["choices"][0]["delta"], &mut text, &mut calls, &mut on_delta);
                }
            }
        }
    }
    Ok(Turn { text, tool_calls: calls })
}

/// Fold one SSE delta into the turn: text appends, tool-call fragments merge by `index`.
fn apply_delta(d: &Value, text: &mut String, calls: &mut Vec<Value>, on_delta: &mut impl FnMut(String)) {
    if let Some(t) = d["content"].as_str().filter(|t| !t.is_empty()) {
        text.push_str(t);
        on_delta(t.into());
    }
    for c in d["tool_calls"].as_array().into_iter().flatten() {
        let i = c["index"].as_u64().unwrap_or(0) as usize;
        while calls.len() <= i {
            calls.push(json!({"id":"","type":"function","function":{"name":"","arguments":""}}));
        }
        let call = &mut calls[i];
        if let Some(id) = c["id"].as_str() {
            call["id"] = id.into();
        }
        for k in ["name", "arguments"] {
            if let Some(s) = c["function"][k].as_str() {
                let cur = call["function"][k].as_str().unwrap_or("").to_owned();
                call["function"][k] = format!("{cur}{s}").into();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_free_tool_models() {
        let v = json!({"data":[
          {"id":"a","name":"A","recommended_api":"chat-completions","capabilities":{"tools":{"supported":true}},
           "cost":{"text":{"input":{"price":0},"output":{"price":0}}},"api":{"chat-completions":{"base_url":"http://x"}}},
          {"id":"paid","recommended_api":"chat-completions","capabilities":{"tools":{"supported":true}},
           "cost":{"text":{"input":{"price":1},"output":{"price":0}}},"api":{"chat-completions":{"base_url":"http://x"}}},
          {"id":"msgs","recommended_api":"messages","capabilities":{"tools":{"supported":true}},
           "cost":{"text":{"input":{"price":0},"output":{"price":0}}}}]});
        let m = parse_free(&v);
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].id.as_str(), m[0].base_url.as_str()), ("a", "http://x"));
    }

    #[test]
    fn merges_streamed_tool_call_fragments() {
        let (mut t, mut calls) = (String::new(), vec![]);
        let mut sink = |_| {};
        for d in [
            json!({"content":"hi","tool_calls":[{"index":0,"id":"c1","function":{"name":"re","arguments":"{\"pa"}}]}),
            json!({"tool_calls":[{"index":0,"function":{"name":"ad","arguments":"th\":\"x\"}"}}]}),
        ] {
            apply_delta(&d, &mut t, &mut calls, &mut sink);
        }
        assert_eq!(t, "hi");
        assert_eq!(calls[0]["function"]["name"], "read");
        assert_eq!(calls[0]["function"]["arguments"], "{\"path\":\"x\"}");
        assert_eq!(calls[0]["id"], "c1");
    }
}
