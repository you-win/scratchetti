# Scratchetti

A Luau scratchpad whose scripts can extend its own interface. It's built on the
[Wingine](../wingine) engine, and uses the Wingine editor's file tree, script editor and Output
panel as they are.

```sh
cargo run --release              # opens ~/Scratchetti, or $SCRATCHETTI_HOME
cargo run --release -- path/to/folder
```

A new scratchpad starts with some example scripts. Open one and press **▶ Run** (Ctrl+Enter or
F5). What it prints, and what it returns, show in Output.

## Extensions

A script that returns a function is an extension. Scratchetti calls the function with `app`
and keeps the extension running. Saving the script, or a module it requires, loads it again.

```lua
local scratchetti = require("@scratchetti")

return function(app: scratchetti.App)
    app.panel("preview", { title = "Preview", side = "bottom" })
end
```

| `app.` | What it does |
| --- | --- |
| `panel(id, options?)` | Declares a panel along the bottom, left or right edge, or in a window. |
| `add(panel, gui)` | Adds to any extension's panel, by its id. |
| `toolbar(gui)` | Adds controls to the toolbar. |
| `command(title, run)` | Adds an item to the Extensions menu. |
| `scene(ui, options?, draw)` | Lays out a scene and draws it with `gfx`. It runs at 60 fps unless `animate = false`. |
| `prompt(options, submitted)` | Opens a dialog of text, number, checkbox and choice fields, with optional validation. |
| `modal(title, gui)` | Opens a dialog that the extension lays out itself. |
| `run(path)`, `stop(path?)`, `open(path)`, `redraw()` | Runs or stops other scripts, opens a file in the editor, or asks for a frame. |

Help › Extension API opens the full reference: `.scratchetti/scratchetti.luau`, which also holds
the types that luau-lsp checks scripts against. The examples cover each case:

- `preview_panel.luau`: a bottom panel.
- `bouncing_balls.luau`: a 60 fps scene painted into that panel.
- `stickers.luau`: a toolbar button that opens a prompt, a right-hand panel of small scenes, and a command.
- `demo.luau`: runs all three.

Each extension runs in a sandboxed VM of its own: wingine's editor-plugin VM, where `require`
can't reach outside the scratchpad. An extension that fails stops, and everything it added is
removed. It stays listed with the error, and tries again when a script in the scratchpad
changes. The extensions running when Scratchetti closes start again the next time it opens.

Scenes are drawn with scratchetti's `gfx` object (`clear`, `fill_rect`, `line`, `fill_circle`,
`text`, …). Wingine's own `wg.graphics` isn't available inside extensions.

## Development

```sh
cargo test     # unit tests, headless tests of the whole app, and a luau-lsp type check
cargo clippy --all-targets
```

With [luau-lsp](https://github.com/JohnnyMorganz/luau-lsp) on `PATH`, the editor shows type
errors as you type, and `tests/types.rs` checks the examples against the API's types. Without
it, that test is skipped.

`AGENTS.md` explains how the code fits together, for contributors and coding agents.
