--!strict
-- The API scratchetti gives the scripts it runs as extensions. scratchetti keeps this file in
-- the scratchpad's `.scratchetti` folder, which the scratchpad's `.luaurc` aliases as
-- `@scratchetti`, so luau-lsp checks scripts against it:
--
--     local scratchetti = require("@scratchetti")
--
--     return function(app: scratchetti.App)
--         app.panel("notes", { title = "Notes", side = "right" })
--     end
--
-- Running a script runs it in a sandbox of its own, with the engine's API (`require("@wingine")`)
-- less what needs a running game, and `require` kept to the scratchpad. A script that returns a
-- function is an extension: scratchetti calls the function with `app`, and what the extension
-- adds shows until it stops. Saving it loads it again. Any other script runs once, and Output
-- shows what it printed and returned.
--
-- Each extension runs in a sandbox of its own, so extensions meet only through scratchetti:
-- panels are named by strings, and what any extension adds to a panel shows in it, whoever
-- declared it. Functions given to `app` are called each frame they're shown, with a `Ui` to lay
-- out with, as a game's `gui(ui)` is (see wingine's docs/api/gui.md). A function that fails
-- stops its extension, and Output says why.
--
-- At run time this module holds nothing: it's here for its types.

-- A color, as wingine takes them: "#rrggbb", "#rrggbbaa", a number 0xRRGGBBAA, or a table.
export type ColorValue = string | number | { r: number, g: number, b: number, a: number? }

-- Where a panel shows: along an edge of the window, or in a window of its own.
export type Side = "bottom" | "left" | "right" | "window"

export type PanelOptions = {
	-- What its header says. By default, its id.
	title: string?,
	-- By default, "bottom".
	side: Side?,
	-- Its size across, in points, as it starts.
	size: number?,
	-- Lays out its own contents, before what extensions add to it.
	gui: ((ui: Ui) -> ())?,
}

export type SceneOptions = {
	-- What tells it apart from the extension's other scenes, and what tests find it by. By
	-- default, "Scene".
	label: string?,
	-- The room it takes, in points. By default, all the room left, so add it last.
	width: number?,
	height: number?,
	-- Its own size in pixels, scaled to fit its room keeping its shape, as for pixel art. By
	-- default, a pixel to a point of its room.
	resolution: { width: number, height: number }?,
	-- Whether it asks for the next frame each time it's drawn, so it moves 60 frames a second.
	-- By default, true; a still scene is drawn again only when something else changes.
	animate: boolean?,
}

-- What a scene's function is told about the frame being drawn, in the scene's pixels.
export type SceneFrame = {
	width: number,
	height: number,
	-- Seconds since the scene first showed, and since it was last drawn.
	time: number,
	dt: number,
	-- Whether the pointer is over it, and where, while it is or while it's dragged.
	hovered: boolean,
	x: number?,
	y: number?,
	-- Whether the primary button is held down on it, or clicked it this frame.
	down: boolean,
	clicked: boolean,
	-- How far it was dragged, and the wheel scrolled over it, this frame.
	dragged_x: number,
	dragged_y: number,
	scrolled_x: number,
	scrolled_y: number,
}

-- What a scene is drawn with, during its function: wingine's canvas. Positions are in the
-- scene's pixels from its top-left corner; it starts each frame black.
export type Gfx = {
	size: (self: Gfx) -> (number, number),
	clear: (self: Gfx, color: ColorValue) -> (),
	fill_rect: (self: Gfx, x: number, y: number, width: number, height: number, color: ColorValue) -> (),
	outline_rect: (
		self: Gfx,
		x: number,
		y: number,
		width: number,
		height: number,
		color: ColorValue,
		thickness: number?
	) -> (),
	line: (self: Gfx, x1: number, y1: number, x2: number, y2: number, color: ColorValue, thickness: number?) -> (),
	fill_circle: (self: Gfx, x: number, y: number, radius: number, color: ColorValue) -> (),
	outline_circle: (self: Gfx, x: number, y: number, radius: number, color: ColorValue, thickness: number?) -> (),
	-- Text in the engine's pixel font, its top-left corner at `x`, `y`, `scale` times as large
	-- (whole numbers keep it crisp). White by default.
	text: (self: Gfx, text: string, x: number, y: number, color: ColorValue?, scale: number?) -> (),
	measure: (self: Gfx, text: string, scale: number?) -> (number, number),
	-- How what's drawn next mixes with what's under it: "normal", "add", "multiply" or "screen".
	set_blend: (self: Gfx, blend: "normal" | "add" | "multiply" | "screen") -> (),
}

export type FieldKind = "text" | "multiline" | "number" | "checkbox" | "choice"

-- A field of a prompt. Its kind follows from its value unless it says: a string is text, a
-- number a number, a boolean a checkbox, and a field with `choices` a choice.
export type Field = {
	-- Names its value among the values the prompt gives.
	key: string,
	-- What it's labelled. By default, its key.
	label: string?,
	kind: FieldKind?,
	-- What it starts at: for a choice, one of its choices, by default the first.
	value: (string | number | boolean)?,
	-- Text shown greyed out in an empty text field.
	hint: string?,
	-- What a number field is kept between, and how much dragging it a point changes it. A whole
	-- step keeps it whole.
	min: number?,
	max: number?,
	step: number?,
	choices: { string }?,
}

export type Values = { [string]: any }

export type PromptOptions = {
	title: string,
	-- Text under the title.
	message: string?,
	fields: { Field }?,
	-- The labels of its buttons. By default, "OK" and "Cancel".
	submit: string?,
	cancel: string?,
	-- Says what's wrong with the values, or nil if nothing is, before they're submitted: the
	-- prompt stays open, saying so, until it's put right.
	validate: ((values: Values) -> string?)?,
	-- Called if the person cancels: by its button, Escape, or a click outside it.
	cancelled: (() -> ())?,
}

export type App = {
	-- The extension's script, by its path in the scratchpad.
	path: string,

	-- Declares a panel named `id`, which any extension can add to with `app.add`. The person can
	-- hide it, and show it again from View.
	panel: (id: string, options: PanelOptions?) -> (),
	-- Adds what `gui` lays out to the panel named `panel`, whichever extension declares it, under
	-- what's there already. It shows once the panel is declared.
	add: (panel: string, gui: (ui: Ui) -> ()) -> (),
	-- Adds what `gui` lays out to the toolbar, along the top: buttons, mostly.
	toolbar: (gui: (ui: Ui) -> ()) -> (),
	-- Adds a command to the Extensions menu.
	command: (title: string, run: () -> ()) -> (),

	-- Lays out a scene in `ui` and draws it with `draw`, which is called as the scene is laid
	-- out, each frame. Returns what `draw` was told.
	scene: ((ui: Ui, draw: (gfx: Gfx, frame: SceneFrame) -> ()) -> SceneFrame)
		& ((ui: Ui, options: SceneOptions, draw: (gfx: Gfx, frame: SceneFrame) -> ()) -> SceneFrame),

	-- Opens a dialog of fields over everything, and gives `submitted` their values, by their
	-- keys, once the person submits them.
	prompt: (options: PromptOptions, submitted: (values: Values) -> ()) -> (),
	-- Opens a dialog that `gui` lays out each frame, until it returns true or the person
	-- dismisses it.
	modal: (title: string, gui: (ui: Ui) -> boolean?) -> (),

	-- Asks for another frame, as scratchetti draws only when something changes.
	redraw: () -> (),
	-- Runs the script at `path` in the scratchpad, as Run does, once this frame is done: loading
	-- it again if it's running.
	run: (path: string) -> (),
	-- Stops the extension at `path`, or this one, once this frame is done.
	stop: (path: string?) -> (),
	-- Opens the file at `path` in the editor.
	open: (path: string) -> (),
}

return {}
