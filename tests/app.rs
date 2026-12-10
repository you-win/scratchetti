//! Tests of scratchetti, driven through wingine's `Simulation` as the editor's are: by clicking
//! widgets by their labels, typing, and looking at what's drawn.

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use scratchetti::{App, workspace};
use wingine::{
    Redraw, WindowConfig,
    headless::{Image, Simulation},
    input::{Key, MouseButton},
    math::Rect,
};
use wingine_editor::docks::output::Level;

/// A scratchpad of the test's own, made as scratchetti makes a new one, with the example scripts,
/// and `scripts` besides.
fn scratchpad(test: &str, scripts: &[(&str, &str)]) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("scratchpads")
        .join(test);
    let _ = fs::remove_dir_all(&folder);
    workspace::prepare(&folder).unwrap();
    for (path, source) in scripts {
        let file = folder.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, source).unwrap();
    }
    folder
}

fn open(folder: &Path) -> Simulation<App> {
    let config = WindowConfig {
        width: 1280,
        height: 800,
        redraw: Redraw::OnDemand,
        ..Default::default()
    };
    let folder = folder.to_owned();
    let mut simulation = Simulation::new(&config, |ctx| {
        App::new(ctx, folder).map_err(wingine::Error::game)
    })
    .expect("a GPU adapter is available");
    simulation.run_frames(3);
    simulation
}

/// Opens the script at `path` in the editor and runs it with Run, as a person would.
fn run(simulation: &mut Simulation<App>, path: &str) {
    simulation.game_mut().open(path);
    simulation.run_frames(2);
    let label = if simulation.game().host().extension(path).is_some() {
        "⟳ Reload"
    } else {
        "▶ Run"
    };
    simulation.click_gui(label);
    simulation.run_frames(3);
}

/// What Output says, a line each.
fn output(simulation: &Simulation<App>) -> Vec<(Level, String)> {
    let lines = simulation.game().output().lines();
    lines
        .iter()
        .map(|line| (line.level, line.text.clone()))
        .collect()
}

fn said(simulation: &Simulation<App>, text: &str) -> bool {
    output(simulation)
        .iter()
        .any(|(_, line)| line.contains(text))
}

fn errors(simulation: &Simulation<App>) -> Vec<String> {
    output(simulation)
        .into_iter()
        .filter(|(level, _)| *level == Level::Error)
        .map(|(_, line)| line)
        .collect()
}

fn running(simulation: &Simulation<App>) -> Vec<String> {
    simulation
        .game()
        .host()
        .extensions()
        .iter()
        .filter(|extension| extension.error().is_none())
        .map(|extension| extension.path.clone())
        .collect()
}

/// Runs frames as scratchetti's window would, until `done` is true of it: when it wants one,
/// and otherwise not until the scratchpad's watcher wakes it. Frames it wants later run at once.
///
/// # Panics
///
/// After 30 seconds.
fn wait_for(simulation: &mut Simulation<App>, what: &str, done: impl Fn(&Simulation<App>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(simulation) {
        assert!(
            Instant::now() < deadline,
            "waited for {what}: {:?}",
            output(simulation)
        );
        if simulation.next_frame_in().is_some() {
            simulation.step();
        } else {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn control(simulation: &mut Simulation<App>, key: Key) {
    simulation.key_down(Key::LeftControl);
    simulation.tap(key);
    simulation.key_up(Key::LeftControl);
    simulation.step();
}

/// The screenshot's pixel at `x`, `y`, in window pixels.
fn pixel(image: &Image, x: f32, y: f32) -> [u8; 4] {
    image.pixel(x as u32, y as u32)
}

fn near(color: [u8; 4], rgb: [u8; 3]) -> bool {
    color[..3].iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 2)
}

/// How many pixels of `rect` differ between two screenshots.
fn changed_in(before: &Image, after: &Image, rect: Rect) -> usize {
    let mut changed = 0;
    for y in rect.y as u32..(rect.y + rect.h) as u32 {
        for x in rect.x as u32..(rect.x + rect.w) as u32 {
            if before.pixel(x, y) != after.pixel(x, y) {
                changed += 1;
            }
        }
    }
    changed
}

#[test]
fn a_plain_script_runs_once_and_says_what_it_returned() {
    let folder = scratchpad("plain_script", &[]);
    let mut simulation = open(&folder);
    // A new scratchpad opens on its welcome script.
    let shown = simulation.game().scripts().script().map(|s| s.path.clone());
    assert_eq!(shown.as_deref(), Some("welcome.luau"));
    simulation.click_gui("▶ Run");
    simulation.run_frames(2);
    assert!(
        said(&simulation, "welcome.luau returned 6765"),
        "{:?}",
        output(&simulation)
    );
    assert!(
        running(&simulation).is_empty(),
        "a plain script isn't an extension"
    );
    assert!(errors(&simulation).is_empty(), "{:?}", errors(&simulation));

    // Help opens the extension API's types, kept in the scratchpad.
    simulation.click_gui("Help");
    simulation.run_frames(2);
    simulation.click_gui("Extension API");
    simulation.run_frames(2);
    let shown = simulation.game().scripts().script().map(|s| s.path.clone());
    assert_eq!(shown.as_deref(), Some(workspace::TYPES));
    assert!(errors(&simulation).is_empty(), "{:?}", errors(&simulation));
}

#[test]
fn a_luaurc_without_the_alias_is_warned_of() {
    let folder = scratchpad("own_luaurc", &[(".luaurc", "{ \"aliases\": {} }\n")]);
    let simulation = open(&folder);
    let warned = output(&simulation).into_iter().any(|(level, line)| {
        level == Level::Warning && line.contains("doesn't alias \"scratchetti\"")
    });
    assert!(warned, "{:?}", output(&simulation));
}

#[test]
fn a_script_that_fails_as_it_runs_says_where() {
    let folder = scratchpad(
        "failing_script",
        &[("oops.luau", "local x = nil\nreturn x.y\n")],
    );
    let mut simulation = open(&folder);
    run(&mut simulation, "oops.luau");
    let errors = errors(&simulation);
    assert!(
        errors
            .iter()
            .any(|line| line.starts_with("oops.luau failed") && line.contains(":2:")),
        "{errors:?}"
    );
    assert!(simulation.game().host().extensions().is_empty());
}

#[test]
fn one_script_declares_a_panel_that_another_paints_a_scene_in() {
    // The scene clears to blue, with a white square where the pointer was clicked.
    const SCENE: &str = r##"
        local clicked_at = nil
        local frames = 0
        return function(app)
            app.add("preview", function(ui)
                app.scene(ui, { label = "Test scene", resolution = { width = 100, height = 50 } }, function(gfx, frame)
                    frames += 1
                    if frame.clicked then
                        clicked_at = { frame.x, frame.y }
                    end
                    gfx:clear("#204080")
                    gfx:fill_rect(0, 0, 10, 10, "#ffffff")
                    if clicked_at then
                        gfx:fill_rect(clicked_at[1] - 3, clicked_at[2] - 3, 6, 6, "#00ff00")
                    end
                    -- Something that moves, a pixel a frame.
                    gfx:fill_rect(frames % 100, 40, 1, 10, "#ff0000")
                end)
            end)
        end
    "##;
    let folder = scratchpad("panel_and_scene", &[("scene.luau", SCENE)]);
    let mut simulation = open(&folder);
    // The scene's script runs first: what it adds waits for the panel.
    run(&mut simulation, "scene.luau");
    assert_eq!(running(&simulation), ["scene.luau"]);
    assert!(simulation.gui_rect("Test scene").is_none());
    run(&mut simulation, "preview_panel.luau");
    assert_eq!(running(&simulation), ["scene.luau", "preview_panel.luau"]);
    assert!(
        simulation.gui_rect("Preview").is_some(),
        "the panel's title"
    );
    let scene = simulation
        .gui_rect("Test scene")
        .expect("the scene is laid out");
    assert_eq!(simulation.game().host().scenes_rendered(), 1);

    // It's 100 by 50 pixels, scaled to fit its room keeping its shape, in the middle of it.
    let shot = simulation.screenshot().unwrap();
    let scale = (scene.w / 100.0).min(scene.h / 50.0);
    let left = scene.x + (scene.w - 100.0 * scale) / 2.0;
    let top = scene.y + (scene.h - 50.0 * scale) / 2.0;
    let at = |x: f32, y: f32| pixel(&shot, left + x * scale, top + y * scale);
    assert!(near(at(5.0, 5.0), [0xff, 0xff, 0xff]), "{:?}", at(5.0, 5.0));
    assert!(
        near(at(50.0, 20.0), [0x20, 0x40, 0x80]),
        "{:?}",
        at(50.0, 20.0)
    );

    // It asks for frames, and moves in each.
    assert_eq!(simulation.next_frame_in(), Some(0.0));
    simulation.step();
    let next = simulation.screenshot().unwrap();
    assert!(changed_in(&shot, &next, scene) > 0, "the scene moved");

    // A click in it reaches it, in its own pixels: it marks where.
    let (x, y) = (left + 30.5 * scale, top + 20.5 * scale);
    assert!(near(pixel(&shot, x, y), [0x20, 0x40, 0x80]));
    simulation.click(MouseButton::Left, x, y);
    simulation.run_frames(2);
    let shot = simulation.screenshot().unwrap();
    assert!(
        near(pixel(&shot, x, y), [0x00, 0xff, 0x00]),
        "{:?}",
        pixel(&shot, x, y)
    );

    // Stopping the panel's script takes the panel away, and the scene with it; the scene's
    // script runs on, and its scene comes back with the panel.
    simulation.game_mut().host_mut().stop("preview_panel.luau");
    simulation.run_frames(2);
    assert!(simulation.gui_rect("Test scene").is_none());
    assert_eq!(running(&simulation), ["scene.luau"]);
    run(&mut simulation, "preview_panel.luau");
    assert!(simulation.gui_rect("Test scene").is_some());
    assert!(errors(&simulation).is_empty(), "{:?}", errors(&simulation));
}

#[test]
fn a_still_scene_asks_for_no_frames() {
    const STILL: &str = r##"
        return function(app)
            app.panel("still", { title = "Still", gui = function(ui)
                app.scene(ui, { label = "Still scene", animate = false }, function(gfx)
                    gfx:clear("#336633")
                end)
            end })
        end
    "##;
    let folder = scratchpad("still_scene", &[("still.luau", STILL)]);
    let mut simulation = open(&folder);
    run(&mut simulation, "still.luau");
    assert!(simulation.gui_rect("Still scene").is_some());
    let mut frames = 0;
    while simulation.next_frame_in().is_some() {
        assert!(frames < 30, "it still wants frames");
        simulation.step();
        frames += 1;
    }
}

#[test]
fn a_toolbar_control_opens_a_prompt_whose_values_reach_its_extension() {
    let folder = scratchpad("stickers", &[]);
    let mut simulation = open(&folder);
    run(&mut simulation, "stickers.luau");
    assert!(simulation.gui_rect("Stickers").is_some(), "its panel");
    assert!(
        simulation
            .gui_rect("No stickers yet: press ➕ Sticker… in the toolbar.")
            .is_some()
    );

    simulation.click_gui("➕ Sticker…");
    simulation.run_frames(3);
    assert_eq!(simulation.game().host().dialogs(), 1);
    assert!(simulation.gui_rect("New Sticker").is_some());

    // Emptied, its text is refused, and the prompt says why. Its first field has the focus.
    control(&mut simulation, Key::A);
    simulation.tap(Key::Backspace);
    simulation.run_frames(1);
    simulation.click_gui("Add Sticker");
    simulation.run_frames(2);
    assert!(
        simulation
            .gui_rect("A sticker needs something to say.")
            .is_some()
    );
    assert_eq!(simulation.game().host().dialogs(), 1);

    let text = simulation.gui_rects("Text");
    let field = text.last().copied().expect("the Text field");
    simulation.click(
        MouseButton::Left,
        field.x + field.w / 2.0,
        field.y + field.h / 2.0,
    );
    simulation.run_frames(1);
    simulation.type_text("hi there");
    simulation.run_frames(1);
    simulation.click_gui("Add Sticker");
    simulation.run_frames(3);
    assert_eq!(simulation.game().host().dialogs(), 0);
    assert!(
        simulation.gui_rect("Sticker 1").is_some(),
        "the sticker's scene"
    );

    // Another, cancelled, adds nothing.
    simulation.click_gui("➕ Sticker…");
    simulation.run_frames(3);
    simulation.tap(Key::Escape);
    simulation.run_frames(3);
    assert_eq!(simulation.game().host().dialogs(), 0);
    assert!(simulation.gui_rect("Sticker 2").is_none());

    // Its command clears them.
    simulation.click_gui("Extensions");
    simulation.run_frames(2);
    simulation.click_gui("Clear Stickers");
    simulation.run_frames(3);
    assert!(simulation.gui_rect("Sticker 1").is_none());
    assert!(errors(&simulation).is_empty(), "{:?}", errors(&simulation));
}

#[test]
fn a_modal_shows_until_its_function_says_it_is_done() {
    const MODAL: &str = r#"
        return function(app)
            app.toolbar(function(ui)
                if ui:button("Ask") then
                    app.modal("A question", function(ui)
                        ui:label("Done yet?")
                        return ui:button("Done")
                    end)
                end
            end)
        end
    "#;
    let folder = scratchpad("modal", &[("modal.luau", MODAL)]);
    let mut simulation = open(&folder);
    run(&mut simulation, "modal.luau");
    simulation.click_gui("Ask");
    simulation.run_frames(3);
    assert!(simulation.gui_rect("Done yet?").is_some());
    simulation.click_gui("Done");
    simulation.run_frames(3);
    assert!(simulation.gui_rect("Done yet?").is_none());
    assert_eq!(simulation.game().host().dialogs(), 0);
}

#[test]
fn saving_an_extension_loads_it_again_and_a_failing_one_stops() {
    let folder = scratchpad(
        "reloading",
        &[(
            "tool.luau",
            "local title = \"First\"\n\
             return function(app) app.panel(\"tool\", { title = title, side = \"left\" }) end\n",
        )],
    );
    let mut simulation = open(&folder);
    run(&mut simulation, "tool.luau");
    assert!(simulation.gui_rect("First").is_some());

    // Changed and saved in the editor, it loads again.
    simulation.game_mut().scripts_mut().go_to(0);
    simulation.run_frames(2);
    simulation.type_text("local title = \"Second\" --");
    simulation.run_frames(2);
    control(&mut simulation, Key::S);
    simulation.run_frames(3);
    assert!(simulation.gui_rect("First").is_none());
    assert!(simulation.gui_rect("Second").is_some());
    assert!(
        said(&simulation, "Reloaded tool.luau"),
        "{:?}",
        output(&simulation)
    );

    // Changed on disk to fail as it lays its panel out, it stops, saying why, and stays listed.
    fs::write(
        folder.join("tool.luau"),
        r#"return function(app) app.panel("tool", { gui = function(ui) error("broken panel") end }) end"#,
    )
    .unwrap();
    wait_for(&mut simulation, "the extension to fail", |simulation| {
        let host = simulation.game().host();
        host.extension("tool.luau")
            .is_some_and(|ext| ext.error().is_some())
    });
    let host = simulation.game().host();
    let error = host
        .extension("tool.luau")
        .unwrap()
        .error()
        .unwrap_or_default();
    assert!(error.contains("broken panel"), "{error}");
    assert!(host.panels().is_empty(), "its panel went with it");
    assert!(
        errors(&simulation)
            .iter()
            .any(|line| line.contains("broken panel"))
    );

    // Put right, it runs again.
    fs::write(
        folder.join("tool.luau"),
        r#"return function(app) app.panel("tool", { title = "Third" }) end"#,
    )
    .unwrap();
    wait_for(&mut simulation, "the panel to come back", |simulation| {
        simulation.gui_rect("Third").is_some()
    });
    assert_eq!(running(&simulation), ["tool.luau"]);

    // A module it requires changing loads it again too.
    fs::write(folder.join("title.luau"), "return \"Fourth\"\n").unwrap();
    fs::write(
        folder.join("tool.luau"),
        r#"local title = require("./title") return function(app) app.panel("tool", { title = title }) end"#,
    )
    .unwrap();
    wait_for(&mut simulation, "the module's title", |simulation| {
        simulation.gui_rect("Fourth").is_some()
    });
    fs::write(folder.join("title.luau"), "return \"Fifth\"\n").unwrap();
    wait_for(&mut simulation, "the module's new title", |simulation| {
        simulation.gui_rect("Fifth").is_some()
    });
}

#[test]
fn extensions_running_as_it_closes_run_again_as_it_opens() {
    let folder = scratchpad("session", &[]);
    let mut simulation = open(&folder);
    run(&mut simulation, "demo.luau");
    simulation.run_frames(3);
    // The demo runs the others, and stops itself.
    assert_eq!(
        running(&simulation),
        ["preview_panel.luau", "bouncing_balls.luau", "stickers.luau"]
    );
    assert!(simulation.gui_rect("Bouncing balls").is_some());
    assert!(errors(&simulation).is_empty(), "{:?}", errors(&simulation));
    drop(simulation);

    let simulation = open(&folder);
    assert_eq!(
        running(&simulation),
        ["preview_panel.luau", "bouncing_balls.luau", "stickers.luau"]
    );
    assert!(simulation.gui_rect("Bouncing balls").is_some());
    // The first of them is open to edit.
    let shown = simulation.game().scripts().script().map(|s| s.path.clone());
    assert_eq!(shown.as_deref(), Some("preview_panel.luau"));
}

#[test]
fn two_extensions_cannot_declare_the_same_panel() {
    let folder = scratchpad(
        "same_panel",
        &[(
            "other.luau",
            r#"return function(app) app.panel("preview") end"#,
        )],
    );
    let mut simulation = open(&folder);
    run(&mut simulation, "preview_panel.luau");
    run(&mut simulation, "other.luau");
    let host = simulation.game().host();
    let error = host
        .extension("other.luau")
        .unwrap()
        .error()
        .unwrap_or_default();
    assert!(
        error.contains("preview_panel.luau declared a panel \"preview\" already"),
        "{error}"
    );
    assert!(
        host.extension("preview_panel.luau")
            .unwrap()
            .error()
            .is_none()
    );
}
