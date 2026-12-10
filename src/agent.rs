//! The agent loop: chat, run requested tools, feed results back, until the model stops calling tools.

use crate::{tools, zen};
use futures_util::{SinkExt, Stream};
use serde_json::{Value, json};
use std::path::PathBuf;

const MAX_STEPS: usize = 30;

#[derive(Clone, Debug)]
pub enum Event {
    /// A live text fragment of the assistant turn in progress.
    Delta(String),
    /// A finished message (assistant or tool) to append to the history.
    Msg(Value),
    Done,
    Error(String),
}

pub fn run(model: zen::Model, mut history: Vec<Value>, cwd: PathBuf) -> impl Stream<Item = Event> {
    iced::stream::channel(64, async move |mut out| {
        let specs = tools::specs();
        for _ in 0..MAX_STEPS {
            let mut live = out.clone();
            // A full channel only delays the live preview; the final `Msg` carries the whole text.
            let turn = zen::chat(&model, &history, &specs, |d| {
                let _ = live.try_send(Event::Delta(d));
            })
            .await;
            let turn = match turn {
                Ok(t) => t,
                Err(e) => return drop(out.send(Event::Error(e)).await),
            };

            let mut msg = json!({"role":"assistant","content":turn.text});
            if !turn.tool_calls.is_empty() {
                msg["tool_calls"] = turn.tool_calls.clone().into();
            }
            history.push(msg.clone());
            let _ = out.send(Event::Msg(msg)).await;
            if turn.tool_calls.is_empty() {
                break;
            }

            for call in &turn.tool_calls {
                let (name, raw) = (call["function"]["name"].as_str().unwrap_or(""), &call["function"]["arguments"]);
                let output = match serde_json::from_str(raw.as_str().unwrap_or("{}")) {
                    Ok(args) => tools::run(&cwd, name, &args).await,
                    Err(e) => format!("error: invalid JSON arguments: {e}"),
                };
                let msg = json!({"role":"tool","tool_call_id":call["id"],"content":output});
                history.push(msg.clone());
                let _ = out.send(Event::Msg(msg)).await;
            }
        }
        let _ = out.send(Event::Done).await;
    })
}
