//! Tests of the Assistant, against a fake model: a server in the test that answers as
//! llama-server does, with replies the test writes, and keeps the requests it's sent, to check
//! what the model was told.

use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use scratchetti::{
    App,
    assistant::{Connection, Entry},
    workspace,
};
use serde_json::{Value, json};
use wingine::{
    Redraw, WindowConfig,
    headless::Simulation,
    input::{Key, MouseButton},
};

const INPUT: &str = "Ask the assistant to change your scripts";
const MODEL: &str = "models/fake/Fake-Model-Q4_K_M-00001-of-00002.gguf";

const FIB: &str = "local function fib(n)
    if n < 2 then
        return n
    end
    return fib(n - 1) + fib(n - 2)
end

return fib(10)
";

/// A reply the fake model gives.
enum Reply {
    /// These chunks, streamed.
    Chunks(Vec<Value>),
    /// These chunks, and then nothing, until the test ends.
    Hang(Vec<Value>),
}

/// A reply saying `text`.
fn say(text: &str) -> Reply {
    Reply::Chunks(vec![
        json!({ "choices": [{ "delta": { "reasoning_content": "Easy." } }] }),
        json!({ "choices": [{ "delta": { "content": text } }] }),
        json!({ "choices": [{ "finish_reason": "stop", "delta": {} }] }),
        json!({ "choices": [], "usage": { "total_tokens": 1234 },
                "timings": { "predicted_per_second": 23.5 } }),
    ])
}

/// A reply calling tools: `calls` of their names and arguments.
fn call(calls: &[(&str, Value)]) -> Reply {
    let mut chunks = Vec::new();
    for (i, (name, arguments)) in calls.iter().enumerate() {
        // Arguments come in pieces.
        let arguments = arguments.to_string();
        let (first, rest) = arguments.split_at(arguments.len() / 2);
        chunks.push(json!({ "choices": [{ "delta": { "tool_calls": [{
            "index": i, "id": format!("call-{i}"), "type": "function",
            "function": { "name": name, "arguments": first },
        }] } }] }));
        chunks.push(json!({ "choices": [{ "delta": { "tool_calls": [{
            "index": i, "function": { "arguments": rest },
        }] } }] }));
    }
    chunks.push(json!({ "choices": [{ "finish_reason": "tool_calls", "delta": {} }] }));
    Reply::Chunks(chunks)
}

/// A model's server, answering with `replies` in turn.
struct FakeModel {
    url: String,
    /// The bodies of the chat requests it's had, in order.
    requests: Arc<Mutex<Vec<Value>>>,
    /// Whether the test has ended, which lets hanging replies go.
    ended: Arc<AtomicBool>,
}

impl FakeModel {
    fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(VecDeque::from(replies)));
        let ended = Arc::new(AtomicBool::new(false));
        let (heard, ending) = (Arc::clone(&requests), Arc::clone(&ended));
        thread::spawn(move || {
            for connection in listener.incoming().flatten() {
                let (heard, replies, ending) = (
                    Arc::clone(&heard),
                    Arc::clone(&replies),
                    Arc::clone(&ending),
                );
                thread::spawn(move || answer(connection, &heard, &replies, &ending));
            }
        });
        Self {
            url,
            requests,
            ended,
        }
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for FakeModel {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Relaxed);
    }
}

fn answer(
    mut connection: TcpStream,
    heard: &Mutex<Vec<Value>>,
    replies: &Mutex<VecDeque<Reply>>,
    ended: &AtomicBool,
) {
    let mut reader = BufReader::new(connection.try_clone().unwrap());
    let mut request_line = String::new();
    reader.read_line(&mut request_line).unwrap();
    let mut length = 0;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let header = header.trim();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();

    if request_line.starts_with("GET /v1/models") {
        let models = json!({ "object": "list",
            "data": [{ "id": MODEL, "object": "model", "meta": { "n_ctx": 32768 } }] })
        .to_string();
        let _ = write!(
            connection,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{models}",
            models.len()
        );
        return;
    }
    assert!(
        request_line.starts_with("POST /v1/chat/completions"),
        "{request_line}"
    );
    heard
        .lock()
        .unwrap()
        .push(serde_json::from_slice(&body).unwrap());
    let Some(reply) = replies.lock().unwrap().pop_front() else {
        let error = r#"{"error":{"code":500,"message":"the test has no more replies"}}"#;
        let _ = write!(
            connection,
            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{error}",
            error.len()
        );
        return;
    };
    let _ = write!(
        connection,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\
         Connection: close\r\n\r\n"
    );
    let mut send = |data: String| {
        let data = format!("data: {data}\n\n");
        let _ = write!(connection, "{:x}\r\n{data}\r\n", data.len());
        let _ = connection.flush();
    };
    let (chunks, hang) = match reply {
        Reply::Chunks(chunks) => (chunks, false),
        Reply::Hang(chunks) => (chunks, true),
    };
    for chunk in chunks {
        send(chunk.to_string());
    }
    if hang {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !ended.load(Ordering::Relaxed) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        return;
    }
    send("[DONE]".into());
    let _ = write!(connection, "0\r\n\r\n");
}

/// A scratchpad of the test's own, with the example scripts and `scripts`.
fn scratchpad(test: &str, scripts: &[(&str, &str)]) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("scratchpads")
        .join(format!("assistant_{test}"));
    let _ = fs::remove_dir_all(&folder);
    workspace::prepare(&folder).unwrap();
    for (path, source) in scripts {
        fs::write(folder.join(path), source).unwrap();
    }
    folder
}

/// Scratchetti on `folder`, with the Assistant shown and talking to `model`.
fn open(folder: &Path, model: &FakeModel) -> Simulation<App> {
    let config = WindowConfig {
        width: 1400,
        height: 860,
        redraw: Redraw::OnDemand,
        ..Default::default()
    };
    let folder = folder.to_owned();
    let mut simulation = Simulation::new(&config, |ctx| {
        App::new(ctx, folder).map_err(wingine::Error::game)
    })
    .expect("a GPU adapter is available");
    simulation.game_mut().assistant_mut().set_url(&model.url);
    simulation.game_mut().show_assistant(true);
    simulation.run_frames(3);
    simulation
}

/// Runs frames as the window would until `done`, waking for the model as it answers.
fn wait_for(simulation: &mut Simulation<App>, what: &str, done: impl Fn(&Simulation<App>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(simulation) {
        assert!(
            Instant::now() < deadline,
            "waited for {what}: {:#?}",
            simulation.game().assistant().entries()
        );
        if simulation.next_frame_in().is_some() {
            simulation.step();
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Types `text` in the Assistant's field and sends it with Enter, then waits for the answer.
fn ask(simulation: &mut Simulation<App>, text: &str) {
    let field = simulation.gui_rect(INPUT).expect("the Assistant's field");
    simulation.click(
        MouseButton::Left,
        field.x + field.w / 2.0,
        field.y + field.h / 2.0,
    );
    simulation.step();
    simulation.type_text(text);
    simulation.step();
    simulation.tap(Key::Enter);
    simulation.run_frames(2);
    wait_for(simulation, "the model's answer", |simulation| {
        !simulation.game().assistant().is_busy()
    });
    simulation.run_frames(2);
}

fn script_text(simulation: &Simulation<App>, path: &str) -> String {
    let scripts = simulation.game().scripts().scripts();
    let script = scripts.iter().find(|script| script.path == path);
    script.expect("the script is open").text.clone()
}

/// What the conversation shows of the tools called, a summary each.
fn tools_called(simulation: &Simulation<App>) -> Vec<String> {
    simulation
        .game()
        .assistant()
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Tool { outcome, .. } => Some(outcome.summary.clone()),
            _ => None,
        })
        .collect()
}

/// What the request tells the model last: its last message's text.
fn last_message(request: &Value) -> String {
    let messages = request["messages"].as_array().unwrap();
    messages.last().unwrap()["content"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn edits_land_in_open_scripts_beside_unsaved_changes_and_can_be_undone() {
    let model = FakeModel::start(vec![
        call(&[("read_file", json!({ "path": "fib.luau" }))]),
        call(&[(
            "edit_file",
            json!({
                "path": "fib.luau",
                "old_text": "local function fib(n)",
                "new_text": "local function fibonacci(n)",
            }),
        )]),
        say("Renamed it."),
        say("You're welcome."),
    ]);
    let folder = scratchpad("open_script", &[("fib.luau", FIB)]);
    let mut simulation = open(&folder, &model);
    assert_eq!(
        *simulation.game().assistant().connection(),
        Connection::Connected(scratchetti::assistant::client::Model {
            id: MODEL.into(),
            context: Some(32768),
        })
    );
    assert!(simulation.gui_rect("Fake-Model-Q4_K_M").is_some());

    // The person's typing, unsaved, at the end.
    simulation.game_mut().open("fib.luau");
    simulation.run_frames(2);
    let end = FIB.chars().count();
    simulation.game_mut().scripts_mut().go_to(end);
    simulation.run_frames(2);
    simulation.type_text("-- mine");
    simulation.run_frames(2);

    ask(&mut simulation, "Rename fib to fibonacci");
    assert_eq!(
        tools_called(&simulation),
        ["Read fib.luau", "Edited fib.luau"]
    );
    assert!(simulation.gui_rect("Renamed it.").is_some());
    let text = script_text(&simulation, "fib.luau");
    assert!(text.starts_with("local function fibonacci(n)\n"), "{text}");
    assert!(text.ends_with("return fib(10)\n-- mine"), "{text}");
    let disk = fs::read_to_string(folder.join("fib.luau")).unwrap();
    assert_eq!(disk, FIB, "the edit is unsaved, as the person's typing is");

    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    // The model is told what the person has open, after a system prompt that doesn't change.
    let asked = last_message(&requests[0]);
    assert!(
        asked.starts_with("[The user is looking at fib.luau, with unsaved changes.")
            && asked.ends_with("\n\nRename fib to fibonacci"),
        "{asked}"
    );
    assert_eq!(requests[0]["model"], MODEL);
    assert_eq!(requests[0]["tools"].as_array().unwrap().len(), 5);
    assert_eq!(requests[1]["messages"][0], requests[0]["messages"][0]);
    // It reads the script as the person has it, and hears where its edit went.
    assert!(last_message(&requests[1]).ends_with("-- mine"));
    assert_eq!(
        last_message(&requests[2]),
        "Edited fib.luau, which is open in the user's editor, unsaved."
    );
    assert_eq!(
        requests[2]["messages"][2]["tool_calls"][0]["function"]["name"],
        "read_file"
    );

    // Undone, the edit goes, and the person's typing stays.
    simulation.click_gui("Undo");
    simulation.run_frames(2);
    let text = script_text(&simulation, "fib.luau");
    assert!(text.starts_with("local function fib(n)\n"), "{text}");
    assert!(text.ends_with("-- mine"), "{text}");
    assert!(simulation.gui_rect("(undone)").is_some());

    // The model hears of it with the next message.
    ask(&mut simulation, "Thanks");
    let asked = last_message(&model.requests()[3]);
    assert!(
        asked.starts_with("[The user undid an edit you made to fib.luau.]\n[The user"),
        "{asked}"
    );
}

#[test]
fn edits_to_scripts_not_open_go_to_disk_and_reload_their_extensions() {
    let model = FakeModel::start(vec![
        call(&[(
            "edit_file",
            json!({ "path": "tool.luau", "old_text": "\"First\"", "new_text": "\"Second\"" }),
        )]),
        say("Done."),
    ]);
    let folder = scratchpad(
        "disk",
        &[(
            "tool.luau",
            r#"return function(app) app.panel("tool", { title = "First", side = "left" }) end"#,
        )],
    );
    let mut simulation = open(&folder, &model);
    simulation.game_mut().open("tool.luau");
    simulation.run_frames(2);
    simulation.click_gui("▶ Run");
    simulation.run_frames(3);
    assert!(simulation.gui_rect("First").is_some());
    simulation.game_mut().scripts_mut().close(1);
    simulation.run_frames(2);

    ask(&mut simulation, "Call the tool's panel Second");
    assert_eq!(tools_called(&simulation), ["Edited tool.luau"]);
    assert_eq!(last_message(&model.requests()[1]), "Edited tool.luau.");
    let disk = fs::read_to_string(folder.join("tool.luau")).unwrap();
    assert!(disk.contains("\"Second\""), "{disk}");
    assert!(
        simulation.gui_rect("Second").is_some(),
        "the extension loaded again"
    );
    assert!(simulation.gui_rect("First").is_none());

    simulation.click_gui("Undo");
    simulation.run_frames(3);
    let disk = fs::read_to_string(folder.join("tool.luau")).unwrap();
    assert!(disk.contains("\"First\""), "{disk}");
    assert!(simulation.gui_rect("First").is_some());
}

#[test]
fn edits_that_cannot_land_are_explained_to_the_model() {
    let model = FakeModel::start(vec![
        call(&[
            (
                "edit_file",
                json!({ "path": "twice.luau", "old_text": "local x = 1", "new_text": "local y = 2" }),
            ),
            (
                "edit_file",
                json!({ "path": "twice.luau", "old_text": "local z", "new_text": "local w" }),
            ),
            (
                "edit_file",
                json!({ "path": "../outside.luau", "old_text": "a", "new_text": "b" }),
            ),
            ("delete_everything", json!({})),
        ]),
        say("I couldn't."),
    ]);
    let twice = "local x = 1\nlocal x = 1\n";
    let folder = scratchpad("refused", &[("twice.luau", twice)]);
    let mut simulation = open(&folder, &model);
    ask(&mut simulation, "Change x");

    let told: Vec<String> = model.requests()[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| message["content"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(told.len(), 4, "{told:#?}");
    assert!(
        told[0].contains("appears 2 times in twice.luau"),
        "{}",
        told[0]
    );
    assert!(told[1].contains("isn't in twice.luau"), "{}", told[1]);
    assert!(
        told[2].contains("isn't a path in the scratchpad"),
        "{}",
        told[2]
    );
    assert!(
        told[3].contains("There's no tool delete_everything"),
        "{}",
        told[3]
    );
    assert_eq!(
        fs::read_to_string(folder.join("twice.luau")).unwrap(),
        twice
    );
    assert!(simulation.gui_rect("I couldn't.").is_some());

    // A server that fails says so.
    ask(&mut simulation, "Try again");
    let last = simulation.game().assistant().entries().last().cloned();
    assert!(
        matches!(&last, Some(Entry::Error(why)) if why.contains("the test has no more replies")),
        "{last:?}"
    );
}

#[test]
fn the_model_runs_scripts_saving_them_first_and_hears_what_output_showed() {
    let model = FakeModel::start(vec![
        call(&[("run_script", json!({ "path": "welcome.luau" }))]),
        say("It returns 6765."),
    ]);
    let folder = scratchpad("run", &[]);
    let mut simulation = open(&folder, &model);
    // Welcome is open; the person has typed in it.
    let end = simulation
        .game()
        .scripts()
        .script()
        .unwrap()
        .text
        .chars()
        .count();
    simulation.game_mut().scripts_mut().go_to(end);
    simulation.run_frames(2);
    simulation.type_text("-- unsaved");
    simulation.run_frames(2);

    ask(&mut simulation, "What does welcome return?");
    assert_eq!(tools_called(&simulation), ["Ran welcome.luau"]);
    let told = last_message(&model.requests()[1]);
    assert!(told.contains("welcome.luau returned 6765"), "{told}");
    assert!(!simulation.game().scripts().script().unwrap().is_dirty());
    let disk = fs::read_to_string(folder.join("welcome.luau")).unwrap();
    assert!(disk.ends_with("-- unsaved"));
}

#[test]
fn the_model_makes_scripts_which_undo_takes_away() {
    let model = FakeModel::start(vec![
        call(&[(
            "write_file",
            json!({ "path": "lib/answer.luau", "text": "return 42\n" }),
        )]),
        say("Made it."),
    ]);
    let folder = scratchpad("make", &[]);
    let mut simulation = open(&folder, &model);
    ask(&mut simulation, "Make a module that returns 42");
    assert_eq!(tools_called(&simulation), ["Made lib/answer.luau"]);
    let file = folder.join("lib/answer.luau");
    assert_eq!(fs::read_to_string(&file).unwrap(), "return 42\n");

    simulation.click_gui("Undo");
    simulation.run_frames(2);
    assert!(!file.exists());
}

#[test]
fn a_reply_can_be_stopped_keeping_what_it_said() {
    let model = FakeModel::start(vec![Reply::Hang(vec![
        json!({ "choices": [{ "delta": { "content": "Partial answer" } }] }),
    ])]);
    let folder = scratchpad("stop", &[]);
    let mut simulation = open(&folder, &model);
    let field = simulation.gui_rect(INPUT).unwrap();
    simulation.click(MouseButton::Left, field.x + 10.0, field.y + 10.0);
    simulation.type_text("Write me an essay");
    simulation.tap(Key::Enter);
    wait_for(&mut simulation, "the reply to start", |simulation| {
        simulation.gui_rect("Partial answer").is_some()
    });
    assert!(simulation.game().assistant().is_busy());
    simulation.click_gui("Stop");
    simulation.run_frames(2);
    assert!(!simulation.game().assistant().is_busy());
    assert!(simulation.gui_rect("Partial answer").is_some());
    assert!(simulation.gui_rect("(stopped)").is_some());
    assert!(simulation.gui_rect("Send").is_some());
}

#[test]
fn a_server_that_is_not_there_is_said_to_be_missing() {
    // A port nothing listens on.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let folder = scratchpad("missing", &[]);
    let model = FakeModel::start(Vec::new());
    let mut simulation = open(&folder, &model);
    simulation
        .game_mut()
        .assistant_mut()
        .set_url(&format!("http://127.0.0.1:{port}/v1/"));
    wait_for(&mut simulation, "the server to be missed", |simulation| {
        matches!(
            simulation.game().assistant().connection(),
            Connection::Failed(_)
        )
    });
    simulation.run_frames(2);
    assert!(simulation.gui_rect("Not connected").is_some());
    assert!(simulation.gui_rect("Connect").is_some());
    let Connection::Failed(why) = simulation.game().assistant().connection() else {
        unreachable!()
    };
    assert!(
        why.starts_with(&format!(
            "Couldn't reach a model at http://127.0.0.1:{port}:"
        )),
        "{why}"
    );
    // The address was tidied, and noted in the scratchpad's settings.
    let settings = fs::read_to_string(folder.join(".scratchetti/assistant.json")).unwrap();
    assert!(
        settings.contains(&format!("\"http://127.0.0.1:{port}\"")),
        "{settings}"
    );
}
