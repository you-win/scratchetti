//! The Assistant: a local model, run by llama.cpp's `llama-server` or a server like it, that
//! works on the scratchpad's scripts beside the person, in a panel on the right.
//!
//! The person asks for something; the model answers, calling tools ([`tools`]) to read, edit and
//! run scripts as it goes, until it has done what was asked. Its edits show at once: in the
//! editor, as unsaved changes, for scripts open there, and on disk for others. Each can be
//! undone from the conversation.
//!
//! Each message tells the model what the person has open, after a system prompt that stays the
//! same, so the server can keep the conversation's start worked out between requests, as
//! llama-server does: reading it all again takes a laptop's GPU a while.

pub mod client;
pub mod tools;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::Receiver,
};

use serde_json::{Value, json};
use wingine::gui::egui::{self, Color32, Key, Modifiers, RichText};
use wingine_editor::theme;

use client::{Event, Model, Reply, Stream};
use tools::{Change, Workspace};

/// Where the server is, unless the person has said elsewhere: llama-server's own address.
pub const DEFAULT_URL: &str = "http://127.0.0.1:8080";
/// The variable that names another default.
pub const URL_VARIABLE: &str = "SCRATCHETTI_LLM_URL";
/// Where a scratchpad keeps the assistant's settings.
const SETTINGS: &str = ".scratchetti/assistant.json";
/// The most rounds of tool calls the model makes for a message before it's stopped.
const MAX_ROUNDS: usize = 30;
/// The most lines of a change shown when the pointer's over it.
const MAX_DIFF_LINES: usize = 40;
const ADDED: Color32 = Color32::from_rgb(0x7b, 0xc9, 0x50);

const SYSTEM_PROMPT: &str = "\
You are the assistant in Scratchetti, a scratchpad app for Luau scripts. You work on the \
scripts in the user's scratchpad together with the user, who may be editing the same files \
while you work.

Luau is Roblox's typed dialect of Lua 5.1: type annotations (`local n: number = 1`), compound \
assignment (`+=`), `continue`, string interpolation in backticks, and `for k, v in t do`. \
Scripts run in a sandbox: `require` finds only the scratchpad's modules, by relative paths such \
as `require(\"./util\")`.

A script that returns a value, or nothing, runs once, and Output shows what it printed and \
returned. A script that returns `function(app) ... end` is an extension: it keeps running, and \
adds to Scratchetti's interface through `app`: panels, toolbar controls, menu commands, scenes \
drawn at 60 frames a second, and dialogs with fields. The extension API's types and docs are in \
`.scratchetti/scratchetti.luau`: read them before writing an extension. The scratchpad's \
examples show it in use.

Working with files:
- Read a file before you edit it, and edit with edit_file. Copy old_text exactly from the file \
as you last read it, with a line or two around what you change so it appears once. Keep each \
edit small.
- The user may type in a file while you work on it. If an edit fails because the text has \
changed, read the file again and retry. Never undo the user's changes.
- Files open in the user's editor take your edits as unsaved changes; run_script saves them.
- Use write_file to make a file, or to replace a short one entirely.
- Use run_script to check that what you wrote works, and fix what fails.
- Change only what the user asked for.

Each message from the user starts with what they have open, in brackets. Reply briefly, in \
plain text, not Markdown: say what you did. The user sees your edits in the editor, and can \
undo each.";

/// How the server is, as last asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Connection {
    Unknown,
    Checking,
    Connected(Model),
    Failed(String),
}

/// A part of the conversation, as the panel shows it.
#[derive(Debug, Clone)]
pub enum Entry {
    /// What the person asked.
    User(String),
    /// What the model said, and thought first.
    Model {
        reasoning: String,
        text: String,
        stopped: bool,
    },
    /// A tool the model called.
    Tool {
        outcome: tools::Outcome,
        undone: bool,
    },
    Error(String),
}

/// The assistant's conversation and panel.
pub struct Assistant {
    folder: PathBuf,
    url: String,
    /// The address being typed in the panel.
    url_field: String,
    connection: Connection,
    probe: Option<Receiver<Result<Model, String>>>,
    /// The conversation as the chat API has it.
    messages: Vec<Value>,
    entries: Vec<Entry>,
    stream: Option<Stream>,
    /// Rounds of tool calls since the person last asked.
    rounds: usize,
    input: String,
    /// What to tell the model with the next message, about what the person did meanwhile.
    notes: Vec<String>,
    /// How much of the model's context the conversation takes, in tokens.
    tokens: Option<u64>,
    /// How fast the model wrote its last reply, in tokens a second.
    speed: Option<f64>,
    settings_open: bool,
}

impl Assistant {
    /// The assistant of the scratchpad in `folder`, using the server its settings name, or else
    /// `SCRATCHETTI_LLM_URL`, or llama-server's own address.
    pub fn new(folder: &Path) -> Self {
        let saved = fs::read_to_string(folder.join(SETTINGS))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|settings| settings["url"].as_str().map(str::to_owned));
        let url = saved
            .or_else(|| std::env::var(URL_VARIABLE).ok())
            .unwrap_or_else(|| DEFAULT_URL.to_owned());
        Self {
            folder: folder.to_owned(),
            url_field: url.clone(),
            url,
            connection: Connection::Unknown,
            probe: None,
            messages: Vec::new(),
            entries: Vec::new(),
            stream: None,
            rounds: 0,
            input: String::new(),
            notes: Vec::new(),
            tokens: None,
            speed: None,
            settings_open: false,
        }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Uses the server at `url`, noting it in the scratchpad's settings, and asks it what it's
    /// running when the panel next shows.
    pub fn set_url(&mut self, url: &str) {
        self.url = client::base(url);
        self.url_field = self.url.clone();
        self.connection = Connection::Unknown;
        self.probe = None;
        let settings = json!({ "url": self.url });
        let _ = fs::write(
            self.folder.join(SETTINGS),
            serde_json::to_string_pretty(&settings).unwrap_or_default(),
        );
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Whether the model is answering.
    pub fn is_busy(&self) -> bool {
        self.stream.is_some()
    }

    /// Asks the server what it's running.
    fn check(&mut self, ws: &Workspace) {
        self.connection = Connection::Checking;
        self.probe = Some(client::probe(&self.url, ws.ctx.waker()));
    }

    /// Asks the model `text`, telling it what the person has open.
    pub fn ask(&mut self, text: &str, ws: &mut Workspace) {
        let text = text.trim();
        if text.is_empty() || self.is_busy() {
            return;
        }
        if self.messages.is_empty() {
            self.messages
                .push(json!({ "role": "system", "content": SYSTEM_PROMPT }));
        }
        let mut content = String::new();
        for note in self.notes.drain(..) {
            content.push_str(&note);
            content.push('\n');
        }
        content.push_str(&ws.context());
        content.push_str("\n\n");
        content.push_str(text);
        self.messages
            .push(json!({ "role": "user", "content": content }));
        self.entries.push(Entry::User(text.to_owned()));
        self.rounds = 0;
        self.send(ws);
    }

    /// Sends the conversation, for the model's next reply.
    fn send(&mut self, ws: &Workspace) {
        let model = match &self.connection {
            Connection::Connected(model) => model.id.clone(),
            _ => "local".to_owned(),
        };
        let request = json!({
            "model": model,
            "messages": self.messages,
            "tools": tools::definitions(),
        });
        self.entries.push(Entry::Model {
            reasoning: String::new(),
            text: String::new(),
            stopped: false,
        });
        self.stream = Some(Stream::start(&self.url, request, ws.ctx.waker()));
    }

    /// Stops the model's reply, keeping what it's said.
    pub fn stop(&mut self) {
        let Some(stream) = self.stream.take() else {
            return;
        };
        stream.cancel();
        if let Some(Entry::Model { text, stopped, .. }) = self.entries.last_mut() {
            *stopped = true;
            if !text.is_empty() {
                self.messages
                    .push(json!({ "role": "assistant", "content": text.clone() }));
            }
        }
    }

    /// Forgets the conversation.
    pub fn new_chat(&mut self) {
        self.stream = None;
        self.messages.clear();
        self.entries.clear();
        self.notes.clear();
        self.tokens = None;
        self.speed = None;
        self.rounds = 0;
    }

    /// Takes in what the server has said since the last frame, calling the tools the model asks
    /// for as its replies finish.
    pub fn update(&mut self, ws: &mut Workspace) {
        if let Some(probe) = &self.probe
            && let Ok(answer) = probe.try_recv()
        {
            self.connection = match answer {
                Ok(model) => Connection::Connected(model),
                Err(why) => Connection::Failed(why),
            };
            self.probe = None;
        }
        let Some(stream) = &self.stream else {
            return;
        };
        for event in stream.poll() {
            match event {
                Event::Reasoning(more) => {
                    if let Some(Entry::Model { reasoning, .. }) = self.entries.last_mut() {
                        reasoning.push_str(&more);
                    }
                }
                Event::Content(more) => {
                    if let Some(Entry::Model { text, .. }) = self.entries.last_mut() {
                        text.push_str(&more);
                    }
                }
                Event::Done(reply) => {
                    self.stream = None;
                    self.finished(reply, ws);
                    return;
                }
                Event::Failed(why) => {
                    self.stream = None;
                    if let Some(Entry::Model {
                        reasoning, text, ..
                    }) = self.entries.last()
                        && reasoning.is_empty()
                        && text.is_empty()
                    {
                        self.entries.pop();
                    }
                    if matches!(self.connection, Connection::Connected(_))
                        && why.starts_with("Couldn't reach")
                    {
                        self.connection = Connection::Failed(why.clone());
                    }
                    self.entries.push(Entry::Error(why));
                    return;
                }
            }
        }
    }

    /// Takes in a reply the model has finished, calling the tools it asks for and sending what
    /// they did back to it.
    fn finished(&mut self, reply: Reply, ws: &mut Workspace) {
        self.tokens = reply.tokens.or(self.tokens);
        self.speed = reply.speed.or(self.speed);
        let content = reply.content.trim().to_owned();
        if let Some(Entry::Model {
            reasoning, text, ..
        }) = self.entries.last_mut()
        {
            *reasoning = reply.reasoning.trim().to_owned();
            *text = content.clone();
            if reasoning.is_empty() && text.is_empty() {
                self.entries.pop();
            }
        }
        let mut message = json!({ "role": "assistant", "content": reply.content });
        if !reply.tool_calls.is_empty() {
            message["tool_calls"] = reply
                .tool_calls
                .iter()
                .map(|call| {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": { "name": call.name, "arguments": call.arguments },
                    })
                })
                .collect();
        }
        self.messages.push(message);
        if reply.tool_calls.is_empty() {
            if reply.finish == "length" {
                self.entries.push(Entry::Error(
                    "The reply was cut off, as the model ran out of room. Start a new chat to \
                     give it more."
                        .into(),
                ));
            } else if content.is_empty() {
                self.entries.push(Entry::Error(
                    "The model finished without saying anything.".into(),
                ));
            }
            return;
        }
        for call in &reply.tool_calls {
            let outcome = ws.call(&call.name, &call.arguments);
            self.messages.push(json!({
                "role": "tool",
                "tool_call_id": call.id,
                "content": outcome.result,
            }));
            self.entries.push(Entry::Tool {
                outcome,
                undone: false,
            });
        }
        self.rounds += 1;
        if self.rounds >= MAX_ROUNDS {
            self.entries.push(Entry::Error(format!(
                "Stopped the model after {MAX_ROUNDS} rounds of tools without an answer."
            )));
            return;
        }
        self.send(ws);
    }

    /// Undoes the change of the entry at `index`, telling the model with the next message.
    pub fn undo(&mut self, index: usize, ws: &mut Workspace) {
        let Some(Entry::Tool {
            outcome:
                tools::Outcome {
                    change: Some(change),
                    ..
                },
            undone,
        }) = self.entries.get_mut(index)
        else {
            return;
        };
        if *undone {
            return;
        }
        let change: Change = change.clone();
        match ws.undo(&change) {
            Ok(()) => {
                *undone = true;
                let what = if change.before.is_some() {
                    "an edit you made to"
                } else {
                    "your making"
                };
                self.notes
                    .push(format!("[The user undid {what} {}.]", change.path));
            }
            Err(why) => self.entries.push(Entry::Error(why)),
        }
    }

    /// Lays out the panel's contents.
    pub fn ui(&mut self, ui: &mut egui::Ui, ws: &mut Workspace) {
        if self.connection == Connection::Unknown {
            self.check(ws);
        }
        self.header_ui(ui, ws);
        ui.separator();

        let mut undo = None;
        let mut open = None;
        egui::Panel::bottom("assistant input")
            .show_separator_line(false)
            .show(ui, |ui| self.input_ui(ui, ws));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .stick_to_bottom(true)
                    .show(ui, |ui| self.conversation_ui(ui, &mut undo, &mut open));
            });
        if let Some(index) = undo {
            self.undo(index, ws);
        }
        if let Some(path) = open
            && let Err(err) = ws.scripts.open(&path)
        {
            self.entries.push(Entry::Error(err));
        }
    }

    fn header_ui(&mut self, ui: &mut egui::Ui, ws: &Workspace) {
        ui.horizontal(|ui| {
            ui.strong("Assistant");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!self.entries.is_empty(), egui::Button::new("New chat"))
                    .on_hover_text("Forget this conversation, and start another")
                    .clicked()
                {
                    self.new_chat();
                }
                ui.toggle_value(&mut self.settings_open, "Server")
                    .on_hover_text("Choose the model's server");
            });
        });
        ui.horizontal_wrapped(|ui| {
            let (color, text, hint) = match &self.connection {
                Connection::Unknown | Connection::Checking => (
                    theme::LINE_NUMBER,
                    "Connecting…".to_owned(),
                    self.url.clone(),
                ),
                Connection::Connected(model) => (
                    theme::ACCENT,
                    model.name().to_owned(),
                    format!("{}\n{}", model.id, self.url),
                ),
                Connection::Failed(why) => (theme::ERROR, "Not connected".to_owned(), why.clone()),
            };
            ui.colored_label(color, "⏺").on_hover_text(&hint);
            ui.label(text).on_hover_text(&hint);
            if let Some(tokens) = self.tokens {
                let context = match &self.connection {
                    Connection::Connected(Model {
                        context: Some(context),
                        ..
                    }) => format!(" of {}", thousands(*context)),
                    _ => String::new(),
                };
                ui.weak(format!("· {} tokens{context}", thousands(tokens)));
            }
            if let Some(speed) = self.speed {
                ui.weak(format!("· {speed:.0}/s"))
                    .on_hover_text("How fast the model wrote its last reply, in tokens a second");
            }
        });
        if let Connection::Failed(why) = &self.connection {
            ui.colored_label(theme::ERROR, why);
        }
        if self.settings_open || matches!(self.connection, Connection::Failed(_)) {
            ui.horizontal(|ui| {
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.url_field)
                        .hint_text("Server address")
                        .desired_width(ui.available_width() - 80.0),
                );
                let entered = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                if ui.button("Connect").clicked() || entered {
                    let url = self.url_field.clone();
                    self.set_url(&url);
                    self.check(ws);
                    self.settings_open = false;
                }
            });
            ui.weak(format!(
                "llama-server's address, such as {DEFAULT_URL}, or another server's with the \
                 same chat API."
            ));
        }
    }

    fn input_ui(&mut self, ui: &mut egui::Ui, ws: &mut Workspace) {
        ui.add_space(4.0);
        let id = egui::Id::unique("scratchetti assistant input");
        let focused = ui.memory(|memory| memory.has_focus(id));
        let busy = self.is_busy();
        let entered = focused
            && !busy
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
        ui.add(
            egui::TextEdit::multiline(&mut self.input)
                .id(id)
                .hint_text("Ask the assistant to change your scripts")
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            if busy {
                if ui
                    .button("Stop")
                    .on_hover_text("Stop the model's reply")
                    .clicked()
                {
                    self.stop();
                }
                ui.spinner();
                ui.weak(self.activity());
            } else {
                let send = ui
                    .add_enabled(!self.input.trim().is_empty(), egui::Button::new("Send"))
                    .on_hover_text("Enter sends; Shift+Enter starts a new line");
                if send.clicked() || entered {
                    let text = std::mem::take(&mut self.input);
                    self.ask(&text, ws);
                }
            }
        });
        ui.add_space(2.0);
    }

    /// What the model is doing, in a word or two.
    fn activity(&self) -> &'static str {
        match self.entries.last() {
            Some(Entry::Model { text, .. }) if !text.is_empty() => "Writing…",
            Some(Entry::Model { reasoning, .. }) if !reasoning.is_empty() => "Thinking…",
            _ => "Reading…",
        }
    }

    fn conversation_ui(
        &self,
        ui: &mut egui::Ui,
        undo: &mut Option<usize>,
        open: &mut Option<String>,
    ) {
        if self.entries.is_empty() {
            ui.weak(
                "Ask for a change to your scripts, or for a new one. The model reads and edits \
                 the scratchpad's files, and runs scripts to check them, beside you: its edits \
                 to scripts you have open land there unsaved.",
            );
        }
        let last = self.entries.len().saturating_sub(1);
        for (i, entry) in self.entries.iter().enumerate() {
            match entry {
                Entry::User(text) => {
                    egui::Frame::NONE
                        .fill(theme::WIDGET)
                        .inner_margin(6.0)
                        .corner_radius(4.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(text);
                        });
                }
                Entry::Model {
                    reasoning,
                    text,
                    stopped,
                } => {
                    let streaming = self.is_busy() && i == last;
                    if !reasoning.is_empty() {
                        let title = if streaming && text.is_empty() {
                            "Thinking…"
                        } else {
                            "Thought"
                        };
                        egui::CollapsingHeader::new(RichText::new(title).weak())
                            .id_salt(("assistant thought", i))
                            .show(ui, |ui| {
                                ui.label(RichText::new(reasoning).weak().small());
                            });
                    }
                    if !text.is_empty() {
                        ui.label(text);
                    }
                    if *stopped {
                        ui.weak("(stopped)");
                    }
                }
                Entry::Tool { outcome, undone } => {
                    ui.horizontal_wrapped(|ui| {
                        let color = if outcome.failed {
                            theme::WARNING
                        } else {
                            theme::LINE_NUMBER
                        };
                        let summary = ui.add(
                            egui::Label::new(RichText::new(&outcome.summary).color(color))
                                .sense(egui::Sense::click()),
                        );
                        let summary = match &outcome.change {
                            Some(change) if !undone => {
                                summary.on_hover_ui(|ui| diff_ui(ui, change))
                            }
                            _ if outcome.failed => summary.on_hover_text(&outcome.result),
                            _ => summary,
                        };
                        if summary.clicked() {
                            *open = outcome.path.clone();
                        }
                        if outcome.change.is_some() {
                            if *undone {
                                ui.weak("(undone)");
                            } else if ui
                                .small_button("Undo")
                                .on_hover_text("Undo this change")
                                .clicked()
                            {
                                *undo = Some(i);
                            }
                        }
                    });
                    if let Some(detail) = &outcome.detail {
                        egui::CollapsingHeader::new(RichText::new("Output").weak().small())
                            .id_salt(("assistant output", i))
                            .show(ui, |ui| {
                                ui.label(RichText::new(detail).monospace().small());
                            });
                    }
                }
                Entry::Error(why) => {
                    ui.colored_label(theme::ERROR, why);
                }
            }
            ui.add_space(6.0);
        }
    }
}

/// What a change took out and put in, a line at a time.
fn diff_ui(ui: &mut egui::Ui, change: &Change) {
    ui.set_max_width(520.0);
    let lines = |text: &str, sign: &str, color: Color32, ui: &mut egui::Ui| {
        let total = text.lines().count();
        for line in text.lines().take(MAX_DIFF_LINES) {
            ui.label(
                RichText::new(format!("{sign} {line}"))
                    .monospace()
                    .color(color),
            );
        }
        if total > MAX_DIFF_LINES {
            ui.weak(format!("…and {} more lines", total - MAX_DIFF_LINES));
        }
    };
    match &change.before {
        Some(before) => lines(before, "-", theme::ERROR, ui),
        None => {
            ui.weak(format!("Made {}", change.path));
        }
    }
    lines(&change.after, "+", ADDED, ui);
    if change.unsaved {
        ui.weak("In the editor, unsaved.");
    }
}

/// `count` in thousands, as `12.3k`, once it's that many.
fn thousands(count: u64) -> String {
    if count < 1000 {
        count.to_string()
    } else {
        format!("{:.1}k", count as f64 / 1000.0)
    }
}
