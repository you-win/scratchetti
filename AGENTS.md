# Scratchetti

Scratchetti is a Luau scratchpad whose scripts can extend its own interface. It's a desktop app
built on the Wingine engine at `../wingine`. Its window has a file list, a Luau editor and an
Output panel. A script you run either:

- **runs once**: Output shows what it printed and what it returned; or
- **becomes an extension**, if it returns `function(app) ... end`. Scratchetti calls that function
  with `app`, the extension API. The extension keeps running and can add panels, toolbar
  controls, menu commands, 60 fps scenes, and dialogs with input fields. Other extensions can add
  to its panels too.

The **Assistant** is a local language model, served by llama.cpp's `llama-server` or a server like
it, that edits and runs the scratchpad's scripts beside the person, from a panel on the right.

`README.md` is the user-facing overview. `src/scratchetti.luau` is the full API reference.

## Layout

| Path | What it is |
| --- | --- |
| `src/main.rs` | The executable: installs the logger, prepares the folder, and runs the window. |
| `src/app.rs` | `App`, the wingine `Game`: the window's layout, menus, shortcuts, and unsaved-changes dialogs. |
| `src/workspace.rs` | The scratchpad folder on disk: seeding examples, `.scratchetti/`, `.luaurc`, the session, and file-change detection. |
| `src/host/mod.rs` | `Host`: runs, reloads, stops and fails extensions; lays out what they added. |
| `src/host/api.rs` | The `app` table given to each extension, and the shared `Registry` of what extensions added. |
| `src/host/scene.rs` | `app.scene`: layout, the `gfx` drawing object, and rendering scenes after the pass. |
| `src/host/prompt.rs` | `app.prompt`: form dialogs and their fields. |
| `src/assistant/mod.rs` | `Assistant`: the conversation, the loop of tool calls, undo, and the panel. |
| `src/assistant/client.rs` | The chat API client: streams replies on a thread, and parses llama-server's chunks. |
| `src/assistant/tools.rs` | The model's tools, `Workspace` (the app's parts they work on), and the rules for edits. |
| `src/scratchetti.luau` | The Luau types for the API, and its reference documentation. It's copied into each scratchpad as `.scratchetti/scratchetti.luau`. |
| `scratch/*.luau` | Example scripts, compiled in with `include_str!` and seeded into new scratchpads. |
| `tests/app.rs` | Headless tests of the whole app, through `wingine::headless::Simulation`. |
| `tests/types.rs` | Type-checks the examples and API types with luau-lsp. |
| `tests/assistant.rs` | Headless tests of the Assistant, against a fake model server in the test. |
| `tests/local_model.rs` | The Assistant with a real model. It's ignored unless run with `--ignored` and `SCRATCHETTI_LLM_URL`. |

## Commands

```sh
cargo run -- path/to/folder   # without a folder: $SCRATCHETTI_HOME, or ~/Scratchetti
cargo test
cargo clippy --all-targets     # keep it free of warnings
cargo fmt
```

Before finishing a change, run `cargo fmt`, `cargo clippy --all-targets` and `cargo test`.
`yio.md` has the same commands as tasks for the `yio` runner: `yio check` runs all three, and
`yio` lists the rest.

- **Headless tests:** `tests/app.rs` needs a wgpu adapter.
- **luau-lsp:** `tests/types.rs` needs `luau-lsp` on `PATH`, or `WINGINE_LUAU_LSP` pointing at it.
  Without it the test prints "skipped" and passes, so check that it actually ran. The editor uses
  the same binary to show diagnostics as you type.

## Working with Wingine

- **Leave `../wingine` alone.** It's a separate repository, and the owner chose not to change it
  for this project. Work within its public API. If a feature really needs an engine change, ask
  first.
- **The one approved change:** `ScriptEditor::edit` in `wingine-editor`, added for the Assistant.
  It edits an open script's text as though it were typed, keeping the cursor in place. Scratchetti
  needs a Wingine checkout that has it.
- **Reuse the editor's parts.** Scratchetti uses these from `wingine-editor` as they are:
  - `script_editor::ScriptEditor`: script tabs, the code editor and luau-lsp
  - `docks::filesystem::FileSystem`: the file list
  - `docks::output::{Output, Logger}`
  - `project::{Project, watch}`
  - `theme`

  Use them before writing new widgets. Their behavior and tests (for example
  `../wingine/crates/wingine-editor/tests/editor.rs`) are good examples to follow.
- **Wingine's docs:** the Lua `Ui` API that extensions lay out with is documented in
  `../wingine/docs/api/gui.md`. Engine internals are in `../wingine/src`.

## How extensions work

- **One VM each.** Every extension runs in its own `wingine::runtime::PluginVm`. That VM is
  sandboxed: `require` can't leave the scratchpad, long calls are interrupted, and memory is
  limited. Extensions can only meet through the shared `Registry`, where panels are keyed by their
  id strings. Each extension gets its own `app` table, which records which extension (`ExtId`)
  owns what it adds.
- **No game context.** A `PluginVm` never receives a wingine `Context`, so `wg.graphics`, input
  and audio don't work in extensions. Scenes get around this:
  1. While laying out, `Scenes::scene` reserves a `Shape::Noop` in the panel's painter.
  2. It draws through `Gfx` onto a `GuiCanvas`.
  3. `Host::end_pass` renders the canvas and swaps the reserved shape for the image.

  Keep that order. Don't try to give a `PluginVm` a `Context`.
- **egui can run `gui` more than once a frame.** `Host::begin_pass` and `Host::end_pass` bracket
  each pass. Anything that should happen once per pass goes in `end_pass`: rendering scenes,
  carrying out `app.run`, `app.stop` and `app.open`, and requesting a redraw.
- **Failures stop the extension.** If any function scratchetti calls into fails, `Host::fail` runs.
  It removes everything the extension added, keeps the extension listed with the error, and sends
  the error to Output. A failed extension reloads whenever any Luau file in the scratchpad
  changes, since the cause may be a module it couldn't load.
- **Frames on demand.** The window redraws only when something asks for it. Use
  `ctx.request_redraw()` or set `Registry::redraw`. Animated scenes request every frame; still
  ones (`animate = false`) request none.

## How the Assistant works

- **Requests run on threads.** `client::Stream` streams a reply over the OpenAI-style chat API.
  Each piece goes back over a channel and wakes the window. `Assistant::update` runs every frame,
  even while the panel is hidden, and takes in what arrived.
- **Tools run on the UI thread.** When a reply finishes with tool calls, the tools run through a
  `Workspace` that borrows the app's editor, project, host and Output for the frame. Their
  results are sent back, and the loop continues until the model replies without calling a tool,
  or `MAX_ROUNDS` is reached.
- **Edits work beside the person.** Edits find the text they replace, which must appear exactly
  once, rather than using line numbers. A file open in the editor is read and edited there
  (`ScriptEditor::edit`), unsaved. Other files are read and written on disk, after which
  `check_files` reloads any extensions they affect. Undo finds the text the change put in.
- **Keep the system prompt fixed.** llama-server reuses the work it did on the conversation's
  start, which would otherwise take a laptop's GPU a minute to redo. So what the person has
  open goes at the start of each user message, not in the system prompt.
- **Tool and prompt changes:** when changing a tool, update `definitions()`, `SYSTEM_PROMPT` if
  it mentions the tool, and the tests in `tests/assistant.rs`. Then try it with a real model,
  since models follow instructions loosely.

## Changing the extension API

The API has several parts that must stay in step. For any change to what `app` offers:

1. Implement it in `src/host/api.rs`, or in `scene.rs` or `prompt.rs`. Check options with
   `check_keys` so unknown keys raise errors.
2. Update the types and doc comments in `src/scratchetti.luau`.
3. Update the API table in `README.md`, and the examples if they show the feature.
4. Add a headless test in `tests/app.rs`. `tests/types.rs` checks that the examples still match
   the types.

Each scratchpad's copy of the types is refreshed when it opens. Its `.luaurc` is written only if
the folder has none.

## Tests

- **Drive the app like a person would.** Use `Simulation` to click widgets by label
  (`click_gui`), type (`type_text`, `tap`), and check screenshots pixel by pixel.
- **Widget labels come from AccessKit.** Tests can find a widget by its own text, by an
  `accessible_name`, or by its hint text. They can't find it by `labelled_by`, which only links
  to a separate label. That's why prompt fields set `accessible_name`. Give new widgets a
  findable label.
- **Use a scratchpad per test.** The `scratchpad(test, scripts)` helper makes a fresh one under
  `CARGO_TARGET_TMPDIR`.
- **Wait for file changes.** When a test changes files on disk, use `wait_for`, which waits for
  the file watcher. Don't call `Host` with a context from the test.
- **Fake the model.** `tests/assistant.rs` runs a fake llama-server that streams scripted replies
  (`say`, `call`) and records what it was sent. Use it to check what the model is told, as well as
  what the app shows.
- **Check new glyphs.** The theme's fonts lack some symbols. "●" and the fullwidth "＋" render as
  empty boxes, while "⏺", "⛔", "➕", "⟳", "■", "▶" and "✖" work. Check any new symbol in a
  screenshot.

## Style

- Doc comments are plain sentences that say what something is or does, and why when that isn't
  obvious. Match the tone of the existing code.
- Test names are sentences that describe the behavior.
- Luau examples use `--!strict` and type `app` as `scratchetti.App`. They must type-check
  cleanly.
