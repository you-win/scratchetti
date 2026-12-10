# Scratchetti

Scratchetti is a Luau scratchpad whose scripts can extend its own interface. It's a desktop app
built on the Wingine engine at `../wingine`. Its window has a file list, a Luau editor and an
Output panel. A script you run either:

- **runs once**: Output shows what it printed and what it returned; or
- **becomes an extension**, if it returns `function(app) ... end`. Scratchetti calls that function
  with `app`, the extension API. The extension keeps running and can add panels, toolbar
  controls, menu commands, 60 fps scenes, and dialogs with input fields. Other extensions can add
  to its panels too.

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
| `src/scratchetti.luau` | The Luau types for the API, and its reference documentation. It's copied into each scratchpad as `.scratchetti/scratchetti.luau`. |
| `scratch/*.luau` | Example scripts, compiled in with `include_str!` and seeded into new scratchpads. |
| `tests/app.rs` | Headless tests of the whole app, through `wingine::headless::Simulation`. |
| `tests/types.rs` | Type-checks the examples and API types with luau-lsp. |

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
- **Check new glyphs.** The theme's fonts lack some symbols. "●" and the fullwidth "＋" render as
  empty boxes, while "⏺", "⛔", "➕", "⟳", "■", "▶" and "✖" work. Check any new symbol in a
  screenshot.

## Style

- Doc comments are plain sentences that say what something is or does, and why when that isn't
  obvious. Match the tone of the existing code.
- Test names are sentences that describe the behavior.
- Luau examples use `--!strict` and type `app` as `scratchetti.App`. They must type-check
  cleanly.
