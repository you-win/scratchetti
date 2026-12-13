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

## The Assistant

The Assistant is a local language model that works on your scripts beside you, in a panel on
the right. Show it with **Assistant** in the status bar, or from the View menu. Ask it for a
change, or for a new script. It reads and edits the scratchpad's files, and runs scripts to
check its work, until it's done what you asked:

- **Files you have open:** its edits go into the editor as unsaved changes, beside yours. Your
  own unsaved changes and your cursor stay where they are.
- **Other files:** its edits go to disk, and extensions running from them load again.
- **Running scripts:** it saves a script before running it, as **▶ Run** does, unsaved changes
  of yours to that script included.
- **Undo:** each edit is listed in the conversation with an **Undo** button. Hover over the edit
  to see what it changed, or click it to open the file. The model is told when you undo
  something.

It needs a server with an OpenAI-style chat API that supports tool calls, such as llama.cpp's
`llama-server` run with `--jinja`:

```sh
llama-server -m model.gguf -c 32768 --jinja
```

Scratchetti looks for it at `http://127.0.0.1:8080`, or at `$SCRATCHETTI_LLM_URL`. **Server**
in the panel sets another address, which the scratchpad remembers in
`.scratchetti/assistant.json`. LM Studio, Ollama and vLLM have the same API.

## Development

```sh
cargo test     # unit tests, headless tests of the whole app, and a luau-lsp type check
cargo clippy --all-targets
```

The Assistant's tests use a fake model server, so they need no model. To try a real one:

```sh
SCRATCHETTI_LLM_URL=http://127.0.0.1:8080 cargo test --test local_model -- --ignored --nocapture
```

With [luau-lsp](https://github.com/JohnnyMorganz/luau-lsp) on `PATH`, the editor shows type
errors as you type, and `tests/types.rs` checks the examples against the API's types. Without
it, that test is skipped.

`AGENTS.md` explains how the code fits together, for contributors and coding agents.
