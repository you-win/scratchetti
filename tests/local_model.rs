//! The Assistant with a real local model, which this runs only when asked to, as models are
//! slow and big, and answer differently each time:
//!
//! ```sh
//! SCRATCHETTI_LLM_URL=http://127.0.0.1:8080 cargo test --test local_model -- --ignored --nocapture
//! ```
//!
//! It asks the model to rename a function in a script open with the person's unsaved typing,
//! checks the rename landed beside the typing, and prints the conversation. It leaves a
//! screenshot of the window in `target/tmp/local_model.png`.

use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use scratchetti::{
    App,
    assistant::{Connection, Entry, URL_VARIABLE},
    workspace,
};
use wingine::{
    Redraw, WindowConfig,
    headless::Simulation,
    input::{Key, MouseButton},
};

const FIB: &str = "local function fib(n: number): number
    if n < 2 then
        return n
    end
    return fib(n - 1) + fib(n - 2)
end

for i = 1, 5 do
    print(`fib({i}) = {fib(i)}`)
end

return fib(10)
";

#[test]
#[ignore = "needs a local model's server, named by SCRATCHETTI_LLM_URL"]
fn a_local_model_renames_a_function_beside_the_persons_typing() {
    let url = std::env::var(URL_VARIABLE)
        .unwrap_or_else(|_| panic!("set {URL_VARIABLE} to the model's server"));
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("scratchpads")
        .join("local_model");
    let _ = fs::remove_dir_all(&folder);
    workspace::prepare(&folder).unwrap();
    fs::write(folder.join("fib.luau"), FIB).unwrap();

    let config = WindowConfig {
        width: 1400,
        height: 860,
        redraw: Redraw::OnDemand,
        ..Default::default()
    };
    let opened = folder.clone();
    let mut simulation = Simulation::new(&config, |ctx| {
        App::new(ctx, opened).map_err(wingine::Error::game)
    })
    .expect("a GPU adapter is available");
    simulation.game_mut().assistant_mut().set_url(&url);
    simulation.game_mut().show_assistant(true);
    simulation.game_mut().open("fib.luau");
    simulation.run_frames(3);
    let end = FIB.chars().count();
    simulation.game_mut().scripts_mut().go_to(end);
    simulation.run_frames(2);
    simulation.type_text("-- my note, unsaved");
    simulation.run_frames(2);

    let wait = |simulation: &mut Simulation<App>,
                what: &str,
                minutes: u64,
                done: &dyn Fn(&App) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(60 * minutes);
        while !done(simulation.game()) {
            assert!(Instant::now() < deadline, "waited for {what}");
            if simulation.next_frame_in().is_some() {
                simulation.step();
            } else {
                thread::sleep(Duration::from_millis(20));
            }
        }
    };
    wait(&mut simulation, "the server", 1, &|app| {
        !matches!(
            app.assistant().connection(),
            Connection::Unknown | Connection::Checking
        )
    });
    println!("server: {:?}", simulation.game().assistant().connection());

    let field = simulation
        .gui_rect("Ask the assistant to change your scripts")
        .unwrap();
    simulation.click(MouseButton::Left, field.x + 20.0, field.y + 10.0);
    simulation.step();
    simulation.type_text(
        "Rename the function fib to fibonacci in fib.luau, everywhere it's used, then run it \
         to check it works.",
    );
    simulation.tap(Key::Enter);
    simulation.run_frames(2);
    let started = Instant::now();
    wait(&mut simulation, "the model to finish", 10, &|app| {
        !app.assistant().is_busy()
    });
    simulation.run_frames(3);
    println!("answered in {:.0?}", started.elapsed());

    for entry in simulation.game().assistant().entries() {
        match entry {
            Entry::User(text) => println!("\nYOU: {text}"),
            Entry::Model {
                reasoning, text, ..
            } => {
                if !reasoning.is_empty() {
                    let words = reasoning.split_whitespace().count();
                    println!("  (thought {words} words)");
                }
                if !text.is_empty() {
                    println!("MODEL: {text}");
                }
            }
            Entry::Tool { outcome, .. } => {
                println!(
                    "  [{}] {}",
                    outcome.summary,
                    outcome.result.lines().next().unwrap_or("")
                );
            }
            Entry::Error(why) => println!("ERROR: {why}"),
        }
    }
    let shot = Path::new(env!("CARGO_TARGET_TMPDIR")).join("local_model.png");
    simulation.screenshot().unwrap().save_png(&shot).unwrap();
    println!("\nscreenshot: {}", shot.display());

    let scripts = simulation.game().scripts().scripts();
    let text = &scripts.iter().find(|s| s.path == "fib.luau").unwrap().text;
    println!("\nfib.luau now:\n{text}");
    assert!(
        text.contains("-- my note, unsaved"),
        "the person's typing stayed"
    );
    assert!(text.contains("local function fibonacci("), "{text}");
    // Every use is renamed. The print's label is text, which it may keep.
    for renamed in [
        "fibonacci(n - 1) + fibonacci(n - 2)",
        "{fibonacci(i)}",
        "return fibonacci(10)",
    ] {
        assert!(text.contains(renamed), "{renamed}: {text}");
    }
}
