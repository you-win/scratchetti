//! Talking to a local model's server: llama.cpp's `llama-server`, or any server with the same
//! OpenAI-style chat API, which LM Studio, Ollama and vLLM also have.
//!
//! Requests run on threads of their own, so the window never waits on the model. What they hear
//! comes back over a channel, and each piece wakes the window to show it.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use wingine::Waker;

/// How long to wait for the server to answer at all. Long, as it reads the whole conversation
/// before it starts answering, which takes a minute or two for a long one on a laptop's GPU.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(600);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// What a reply's stream says, as it says it.
#[derive(Debug)]
pub enum Event {
    /// More of what the model is thinking, before it answers.
    Reasoning(String),
    /// More of its answer.
    Content(String),
    /// The reply is complete.
    Done(Reply),
    /// It went wrong, and why.
    Failed(String),
}

/// A model's complete reply.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Reply {
    pub content: String,
    pub reasoning: String,
    /// The tools it asked to call, in order.
    pub tool_calls: Vec<ToolCall>,
    /// Why it stopped: `stop`, `tool_calls`, or `length` when it ran out of room.
    pub finish: String,
    /// How much of the model's context the conversation took, with this reply, in tokens.
    pub tokens: Option<u64>,
    /// How fast it wrote the reply, in tokens a second.
    pub speed: Option<f64>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Its arguments, as the JSON object the model wrote.
    pub arguments: String,
}

/// What a server is running, as `/v1/models` says.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    /// The id requests name it by.
    pub id: String,
    /// How many tokens of context it has, if the server says, as llama-server does.
    pub context: Option<u64>,
}

impl Model {
    /// Its name to show: the id less any folders, file extension, and the part number of a
    /// model split across files.
    pub fn name(&self) -> &str {
        let name = self.id.rsplit(['/', '\\']).next().unwrap_or(&self.id);
        let name = name.strip_suffix(".gguf").unwrap_or(name);
        match name.rsplit_once("-of-") {
            Some((head, tail)) if tail.bytes().all(|b| b.is_ascii_digit()) => head
                .rsplit_once('-')
                .filter(|(_, part)| part.bytes().all(|b| b.is_ascii_digit()))
                .map_or(head, |(head, _)| head),
            _ => name,
        }
    }
}

/// `url` as the base of the API's paths: without a trailing `/`, or `/v1`, which people often
/// give.
pub fn base(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    url.strip_suffix("/v1").unwrap_or(url).to_owned()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(ANSWER_TIMEOUT))
        .build()
        .into()
}

/// What went wrong with a request to `url`, said for someone who may not have started the
/// server.
fn unreachable(url: &str, err: &ureq::Error) -> String {
    match err {
        ureq::Error::Io(_) | ureq::Error::ConnectionFailed | ureq::Error::HostNotFound => {
            format!("Couldn't reach a model at {url}: is llama-server running there? ({err})")
        }
        err => format!("Asking the model at {url} failed: {err}"),
    }
}

/// What a server's error response says: llama-server's JSON `error.message`, or else its text.
fn error_message(status: u16, body: &str) -> String {
    let message = serde_json::from_str::<Value>(body).ok().and_then(|value| {
        value["error"]["message"]
            .as_str()
            .or(value["error"].as_str())
            .map(str::to_owned)
    });
    let message = message.unwrap_or_else(|| body.trim().chars().take(500).collect());
    format!("The model's server answered {status}: {message}")
}

/// Asks the server at `url` what it's running, on a thread, waking `waker` with the answer.
pub fn probe(url: &str, waker: Waker) -> Receiver<Result<Model, String>> {
    let url = base(url);
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let _ = send.send(models(&url));
        waker.wake();
    });
    receive
}

fn models(url: &str) -> Result<Model, String> {
    let response = agent()
        .get(format!("{url}/v1/models"))
        .call()
        .map_err(|err| unreachable(url, &err))?;
    let status = response.status().as_u16();
    let body = response
        .into_body()
        .read_to_string()
        .map_err(|err| unreachable(url, &err))?;
    if status != 200 {
        return Err(error_message(status, &body));
    }
    let value: Value = serde_json::from_str(&body)
        .map_err(|err| format!("{url}/v1/models didn't answer with JSON: {err}"))?;
    let model = &value["data"][0];
    let id = model["id"]
        .as_str()
        .ok_or_else(|| format!("{url} isn't running a model"))?;
    Ok(Model {
        id: id.to_owned(),
        context: model["meta"]["n_ctx"].as_u64(),
    })
}

/// A reply being streamed from the model, on a thread of its own.
pub struct Stream {
    events: Receiver<Event>,
    cancelled: Arc<AtomicBool>,
}

impl Stream {
    /// Sends `request`, a chat completion's body without `stream`, to the server at `url`.
    pub fn start(url: &str, mut request: Value, waker: Waker) -> Self {
        request["stream"] = json!(true);
        request["stream_options"] = json!({ "include_usage": true });
        let url = base(url);
        let (send, events) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        thread::spawn(move || {
            if let Err(why) = stream(&url, &request, &send, &waker, &stop)
                && !stop.load(Ordering::Relaxed)
            {
                let _ = send.send(Event::Failed(why));
            }
            waker.wake();
        });
        Self { events, cancelled }
    }

    /// What's been heard since this was last called.
    pub fn poll(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// Stops listening. The thread lets the connection go as the next piece arrives, which
    /// stops the server writing the reply.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn stream(
    url: &str,
    request: &Value,
    send: &Sender<Event>,
    waker: &Waker,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let response = agent()
        .post(format!("{url}/v1/chat/completions"))
        .content_type("application/json")
        .send(request.to_string())
        .map_err(|err| unreachable(url, &err))?;
    let status = response.status().as_u16();
    if status != 200 {
        let body = response.into_body().read_to_string().unwrap_or_default();
        return Err(error_message(status, &body));
    }
    let mut assembler = Assembler::default();
    let reader = BufReader::new(response.into_body().into_reader());
    for line in reader.lines() {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let line = line.map_err(|err| format!("The model's reply broke off: {err}"))?;
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data == "[DONE]" {
            break;
        }
        let chunk: Value = serde_json::from_str(data)
            .map_err(|err| format!("The model's server sent something that isn't JSON: {err}"))?;
        for event in assembler.chunk(&chunk)? {
            if send.send(event).is_err() {
                return Ok(());
            }
            waker.wake();
        }
    }
    let _ = send.send(Event::Done(assembler.finish()));
    Ok(())
}

/// Puts a reply together from the chunks it's streamed in.
#[derive(Default)]
pub struct Assembler {
    reply: Reply,
    /// The tool calls so far, by their index in the reply.
    calls: BTreeMap<u64, ToolCall>,
}

impl Assembler {
    /// Takes in a chunk, returning what it adds to show.
    pub fn chunk(&mut self, chunk: &Value) -> Result<Vec<Event>, String> {
        if let Some(error) = chunk.get("error") {
            let message = error["message"].as_str().unwrap_or("it didn't say why");
            return Err(format!("The model failed: {message}"));
        }
        let mut events = Vec::new();
        if let Some(choice) = chunk["choices"].get(0) {
            let delta = &choice["delta"];
            if let Some(text) = delta["reasoning_content"]
                .as_str()
                .filter(|t| !t.is_empty())
            {
                self.reply.reasoning.push_str(text);
                events.push(Event::Reasoning(text.to_owned()));
            }
            if let Some(text) = delta["content"].as_str().filter(|t| !t.is_empty()) {
                self.reply.content.push_str(text);
                events.push(Event::Content(text.to_owned()));
            }
            for (i, call) in delta["tool_calls"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let index = call["index"].as_u64().unwrap_or(i as u64);
                let entry = self.calls.entry(index).or_default();
                if let Some(id) = call["id"].as_str() {
                    entry.id = id.to_owned();
                }
                let function = &call["function"];
                if let Some(name) = function["name"].as_str() {
                    entry.name.push_str(name);
                }
                if let Some(arguments) = function["arguments"].as_str() {
                    entry.arguments.push_str(arguments);
                }
            }
            if let Some(finish) = choice["finish_reason"].as_str() {
                self.reply.finish = finish.to_owned();
            }
        }
        if let Some(tokens) = chunk["usage"]["total_tokens"].as_u64() {
            self.reply.tokens = Some(tokens);
        }
        if let Some(speed) = chunk["timings"]["predicted_per_second"].as_f64() {
            self.reply.speed = Some(speed);
        }
        Ok(events)
    }

    /// The reply, once its last chunk is in. Tool calls the server gave no id get one.
    pub fn finish(mut self) -> Reply {
        self.reply.tool_calls = self
            .calls
            .into_values()
            .enumerate()
            .map(|(i, mut call)| {
                if call.id.is_empty() {
                    call.id = format!("call_{i}");
                }
                call
            })
            .collect();
        self.reply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_put_together_from_their_chunks() {
        let chunks = [
            json!({ "choices": [{ "delta": { "role": "assistant", "content": null } }] }),
            json!({ "choices": [{ "delta": { "reasoning_content": "Rename " } }] }),
            json!({ "choices": [{ "delta": { "reasoning_content": "it." } }] }),
            json!({ "choices": [{ "delta": { "content": "On it" } }] }),
            json!({ "choices": [{ "delta": { "tool_calls": [{
                "index": 0, "id": "abc", "type": "function",
                "function": { "name": "edit_file", "arguments": "{\"path\":" }
            }] } }] }),
            json!({ "choices": [{ "delta": { "tool_calls": [{
                "index": 0, "function": { "arguments": "\"fib.luau\"}" }
            }] } }] }),
            json!({ "choices": [{ "delta": { "tool_calls": [{
                "index": 1, "function": { "name": "run_script", "arguments": "{}" }
            }] } }] }),
            json!({ "choices": [{ "finish_reason": "tool_calls", "delta": {} }] }),
            json!({ "choices": [], "usage": { "total_tokens": 634 },
                    "timings": { "predicted_per_second": 22.4 } }),
        ];
        let mut assembler = Assembler::default();
        let mut shown = Vec::new();
        for chunk in &chunks {
            shown.extend(assembler.chunk(chunk).unwrap());
        }
        assert_eq!(shown.len(), 3, "{shown:?}");
        assert_eq!(
            assembler.finish(),
            Reply {
                content: "On it".into(),
                reasoning: "Rename it.".into(),
                tool_calls: vec![
                    ToolCall {
                        id: "abc".into(),
                        name: "edit_file".into(),
                        arguments: "{\"path\":\"fib.luau\"}".into(),
                    },
                    ToolCall {
                        id: "call_1".into(),
                        name: "run_script".into(),
                        arguments: "{}".into(),
                    },
                ],
                finish: "tool_calls".into(),
                tokens: Some(634),
                speed: Some(22.4),
            }
        );
    }

    #[test]
    fn errors_in_the_stream_say_what_went_wrong() {
        let mut assembler = Assembler::default();
        let error = json!({ "error": { "message": "the request exceeds the context size" } });
        let why = assembler.chunk(&error).unwrap_err();
        assert!(why.contains("exceeds the context size"), "{why}");
        assert_eq!(
            error_message(400, r#"{"error":{"code":400,"message":"bad"}}"#),
            "The model's server answered 400: bad"
        );
    }

    #[test]
    fn urls_and_names_are_tidied() {
        assert_eq!(base("http://127.0.0.1:9931/v1/ "), "http://127.0.0.1:9931");
        assert_eq!(base("http://localhost:8080"), "http://localhost:8080");
        let model = |id: &str| Model {
            id: id.into(),
            context: None,
        };
        assert_eq!(
            model("models/unbound/Qwen4-35B-A3B-Unbound-Q4_K_M-00001-of-00002.gguf").name(),
            "Qwen4-35B-A3B-Unbound-Q4_K_M"
        );
        assert_eq!(model("qwen4:35b").name(), "qwen4:35b");
    }
}
