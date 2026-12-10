//! Extensions: scripts in the scratchpad that add to scratchetti's interface while they run.
//!
//! Running a script runs it in a VM of its own, wingine's editor-plugin VM ([`PluginVm`]): the
//! engine's API less what needs a running game, `require` kept to the scratchpad, and calls
//! stopped if they run too long. What the script returns decides what it is:
//!
//! - **A function** makes it an *extension*. scratchetti calls the function with `app`, the API
//!   for adding to its interface ([`api`]), and keeps the extension running: its panels, what it
//!   adds to others' panels and the toolbar, its commands and scenes show until it stops. Saving
//!   it, or a module it required, loads it again.
//! - **Anything else** makes it a plain script, which has run and is done: Output shows what it
//!   printed, and what it returned.
//!
//! An extension whose script fails, as it loads or later in a function scratchetti calls, stops,
//! and everything it added goes; it stays listed, saying why, and loads again once its file
//! changes.

pub mod api;
pub mod prompt;
pub mod scene;

use std::{
    cell::RefCell,
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
};

use wingine::{
    Context,
    gui::egui,
    lua::mlua::{FromLuaMulti, Function, IntoLuaMulti, Lua, Value},
    runtime::PluginVm,
};
use wingine_editor::docks::output::Level;

use crate::workspace::{self, LuauFiles};
use api::{ExtId, Panel, Registry, Request, Side};
use prompt::Answer;
use scene::Scenes;

/// The extensions of a scratchpad, and everything they've added.
pub struct Host {
    folder: PathBuf,
    /// The extensions running or failed, in the order they were first run, which is the order
    /// what they add shows in.
    extensions: Vec<Extension>,
    registry: Rc<RefCell<Registry>>,
    scenes: Rc<Scenes>,
    next_id: ExtId,
    /// The panels the person has hidden, by id, which stay hidden as extensions load again.
    hidden: HashSet<String>,
    /// The scratchpad's Luau files as they were last looked at.
    files: LuauFiles,
    /// The extensions last noted as running, for the next run.
    session: Vec<String>,
    messages: Vec<(Level, String)>,
    /// Files extensions asked to open in the editor.
    opened: Vec<String>,
}

/// A script running as an extension, or that was until it failed.
pub struct Extension {
    pub id: ExtId,
    /// Its path in the scratchpad.
    pub path: String,
    state: State,
}

enum State {
    Running(PluginVm),
    /// It failed, and why.
    Failed(String),
}

impl Extension {
    /// Why it stopped, if it failed.
    pub fn error(&self) -> Option<&str> {
        match &self.state {
            State::Running(_) => None,
            State::Failed(why) => Some(why),
        }
    }

    fn vm(&self) -> Option<&PluginVm> {
        match &self.state {
            State::Running(vm) => Some(vm),
            State::Failed(_) => None,
        }
    }
}

impl Host {
    /// The extensions of the scratchpad in `folder`, none of them running yet.
    pub fn new(ctx: &Context, folder: PathBuf) -> Self {
        Self {
            files: workspace::luau_files(&folder),
            session: workspace::session(&folder),
            folder,
            extensions: Vec::new(),
            registry: Rc::default(),
            scenes: Rc::new(Scenes::new(ctx.default_font().clone())),
            next_id: 1,
            hidden: HashSet::new(),
            messages: Vec::new(),
            opened: Vec::new(),
        }
    }

    /// Runs the extensions that were running as scratchetti last closed.
    pub fn restore(&mut self, ctx: &Context) {
        for path in self.session.clone() {
            if self.folder.join(&path).is_file() {
                self.run(ctx, &path);
            }
        }
    }

    pub fn extensions(&self) -> &[Extension] {
        &self.extensions
    }

    /// The extension running, or failed, from the script at `path`.
    pub fn extension(&self, path: &str) -> Option<&Extension> {
        self.extensions
            .iter()
            .find(|extension| extension.path == path)
    }

    /// The panels extensions have declared, in the order they show.
    pub fn panels(&self) -> Vec<Panel> {
        let mut panels = self.registry.borrow().panels.clone();
        panels.sort_by_key(|panel| self.order(panel.owner));
        panels
    }

    /// Whether the panel `id` is shown, if it's declared.
    pub fn is_shown(&self, id: &str) -> bool {
        !self.hidden.contains(id)
    }

    /// Shows or hides the panel `id`.
    pub fn set_shown(&mut self, id: &str, shown: bool) {
        if shown {
            self.hidden.remove(id);
        } else {
            self.hidden.insert(id.to_owned());
        }
    }

    /// How many dialogs extensions have open.
    pub fn dialogs(&self) -> usize {
        let registry = self.registry.borrow();
        registry.prompts.len() + registry.modals.len()
    }

    /// How many scenes were rendered in the last pass.
    pub fn scenes_rendered(&self) -> usize {
        self.scenes.rendered()
    }

    /// What extensions and their scripts have said since this was last called.
    pub fn take_messages(&mut self) -> Vec<(Level, String)> {
        std::mem::take(&mut self.messages)
    }

    /// The files extensions have asked to open in the editor since this was last called.
    pub fn take_opened(&mut self) -> Vec<String> {
        std::mem::take(&mut self.opened)
    }

    /// Runs the script at `path` in the scratchpad: as an extension if it returns a function,
    /// loading it again if it's running already, or else once, saying what it returned.
    pub fn run(&mut self, ctx: &Context, path: &str) {
        if !self.folder.join(path).is_file() {
            self.messages
                .push((Level::Error, format!("There's no script {path} to run.")));
            return;
        }
        let index = self.extensions.iter().position(|ext| ext.path == path);
        if let Some(index) = index {
            self.forget(self.extensions[index].id);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.registry.borrow_mut().paths.insert(id, path.to_owned());
        let outcome = match PluginVm::load(ctx, &self.folder, path) {
            Err(err) => Outcome::Failed(err.to_string()),
            Ok((vm, Value::Function(setup))) => match self.set_up(&vm, id, path, &setup) {
                Ok(()) => Outcome::Running(vm),
                Err(why) => Outcome::SetUpFailed(why),
            },
            Ok((_, returned)) => Outcome::Returned(returned),
        };
        if !matches!(outcome, Outcome::Running(_)) {
            self.forget(id);
        }
        let reloaded = index.is_some();
        let state = match outcome {
            Outcome::Running(vm) => State::Running(vm),
            Outcome::SetUpFailed(why) => State::Failed(why),
            // A script that fails before it's known to be an extension is just a script, unless
            // it was one.
            Outcome::Failed(why) if reloaded => State::Failed(why),
            Outcome::Failed(why) => {
                self.error(path, &why);
                return;
            }
            Outcome::Returned(returned) => {
                let said = match returned {
                    Value::Nil => format!("Ran {path}"),
                    returned => format!("{path} returned {}", describe(&returned)),
                };
                self.messages.push((Level::Info, said));
                // It isn't an extension, or isn't any more.
                if let Some(index) = index {
                    self.extensions.remove(index);
                    self.after_change();
                }
                return;
            }
        };
        match &state {
            State::Failed(why) => self.error(path, why),
            State::Running(_) => {
                let verb = if reloaded { "Reloaded" } else { "Running" };
                self.messages.push((Level::Info, format!("{verb} {path}")));
            }
        }
        let extension = Extension {
            id,
            path: path.to_owned(),
            state,
        };
        match index {
            Some(index) => self.extensions[index] = extension,
            None => self.extensions.push(extension),
        }
        self.after_change();
    }

    /// Asks for a frame to show what's changed of the extensions running, and notes them.
    fn after_change(&mut self) {
        self.registry.borrow_mut().redraw = true;
        self.note_session();
    }

    /// Stops the extension at `path`, taking away everything it added.
    pub fn stop(&mut self, path: &str) {
        let Some(index) = self.extensions.iter().position(|ext| ext.path == path) else {
            return;
        };
        let extension = self.extensions.remove(index);
        self.forget(extension.id);
        drop(extension);
        self.messages.push((Level::Info, format!("Stopped {path}")));
        self.after_change();
    }

    /// Stops every extension.
    pub fn stop_all(&mut self) {
        let paths: Vec<String> = self.extensions.iter().map(|ext| ext.path.clone()).collect();
        for path in paths {
            self.stop(&path);
        }
    }

    /// Loads every extension again.
    pub fn reload_all(&mut self, ctx: &Context) {
        let paths: Vec<String> = self.extensions.iter().map(|ext| ext.path.clone()).collect();
        for path in paths {
            self.run(ctx, &path);
        }
    }

    /// Looks at the scratchpad's Luau files, and loads again the extensions whose scripts have
    /// changed, or a module they required, and those that failed, in case it was that; and
    /// stops those whose scripts are gone. Returns the paths of those it loaded again.
    pub fn check_files(&mut self, ctx: &Context) -> Vec<String> {
        let now = workspace::luau_files(&self.folder);
        let changed = workspace::changed(&self.files, &now);
        self.files = now;
        if changed.is_empty() {
            return Vec::new();
        }
        let affected: Vec<String> = self
            .extensions
            .iter()
            .filter(|ext| {
                changed.contains(&ext.path)
                    || ext
                        .vm()
                        .is_none_or(|vm| changed.iter().any(|path| vm.required(path)))
            })
            .map(|ext| ext.path.clone())
            .collect();
        let mut reloaded = Vec::new();
        for path in affected {
            if self.folder.join(&path).is_file() {
                self.run(ctx, &path);
                reloaded.push(path);
            } else {
                self.stop(&path);
            }
        }
        reloaded
    }

    /// Starts a pass of the interface.
    pub fn begin_pass(&mut self) {
        self.scenes.begin_pass();
    }

    /// Ends a pass of the interface: renders the scenes drawn in it, and does what extensions
    /// asked that waited for it, asking for another frame if they asked for one.
    pub fn end_pass(&mut self, ctx: &mut Context) {
        self.scenes.render(ctx);
        let (requests, redraw) = {
            let mut registry = self.registry.borrow_mut();
            let requests = std::mem::take(&mut registry.requests);
            (requests, std::mem::take(&mut registry.redraw))
        };
        let acted = !requests.is_empty();
        for request in requests {
            match request {
                Request::Run(path) => self.run(ctx, &path),
                Request::Stop(path) => self.stop(&path),
                Request::Open(path) => self.opened.push(path),
            }
        }
        if redraw || acted {
            ctx.request_redraw();
        }
    }

    /// Lays out what extensions add to the toolbar, each after a separator.
    pub fn toolbar_ui(&mut self, ui: &mut egui::Ui) {
        let mut added = self.registry.borrow().toolbar.clone();
        added.sort_by_key(|(owner, _)| self.order(*owner));
        for (owner, gui) in added {
            ui.separator();
            self.call_gui::<()>(owner, ui, &gui);
        }
    }

    /// Lays out the Extensions menu's commands, returning whether one was chosen.
    pub fn commands_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut commands = self.registry.borrow().commands.clone();
        commands.sort_by_key(|command| self.order(command.owner));
        if commands.is_empty() {
            ui.weak("Extensions add commands here with app.command.");
        }
        for command in commands {
            let path = self.path_of(command.owner);
            if ui.button(&command.title).on_hover_text(path).clicked() {
                self.call::<()>(command.owner, &command.run, ());
                return true;
            }
        }
        false
    }

    /// Lays out the panels extensions have declared and the person hasn't hidden: along the
    /// edges of what's left of `ui`, and in windows.
    pub fn panels_ui(&mut self, ui: &mut egui::Ui) {
        for panel in self.panels() {
            if self.hidden.contains(&panel.id) {
                continue;
            }
            let size = panel.size.unwrap_or(panel.side.default_size());
            let id = egui::Id::unique(("scratchetti panel", &panel.id));
            let edge = match panel.side {
                Side::Bottom => egui::Panel::bottom(id),
                Side::Left => egui::Panel::left(id),
                Side::Right => egui::Panel::right(id),
                Side::Window => {
                    let mut open = true;
                    egui::Window::new(&panel.title)
                        .id(id)
                        .open(&mut open)
                        .default_size([size, size * 0.75])
                        .show(ui.ctx(), |ui| self.panel_contents(ui, &panel));
                    if !open {
                        self.hidden.insert(panel.id.clone());
                    }
                    continue;
                }
            };
            edge.resizable(true).default_size(size).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(&panel.title);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("✖")
                            .on_hover_text("Hide the panel, until View shows it again")
                            .clicked()
                        {
                            self.hidden.insert(panel.id.clone());
                        }
                    });
                });
                ui.separator();
                self.panel_contents(ui, &panel);
                // Its size stays put whatever it holds.
                ui.expand_to_include_rect(ui.max_rect());
            });
        }
    }

    /// The panel's own contents, then what extensions have added to it.
    fn panel_contents(&mut self, ui: &mut egui::Ui, panel: &Panel) {
        let mut added: Vec<_> = self
            .registry
            .borrow()
            .contributions
            .iter()
            .filter(|added| added.panel == panel.id)
            .cloned()
            .collect();
        added.sort_by_key(|added| self.order(added.owner));
        if panel.gui.is_none() && added.is_empty() {
            ui.weak(format!(
                "Nothing here yet: scripts add to this panel with app.add(\"{}\", function(ui) \
                 ... end).",
                panel.id
            ));
        }
        if let Some(gui) = &panel.gui {
            self.call_gui::<()>(panel.owner, ui, gui);
        }
        for added in added {
            self.call_gui::<()>(added.owner, ui, &added.gui);
        }
    }

    /// Shows the dialogs extensions have open, and gives their answers to them.
    pub fn dialogs_ui(&mut self, ctx: &egui::Context) {
        let modals = self.registry.borrow().modals.clone();
        for modal in modals {
            let mut done = false;
            let shown = egui::Modal::new(egui::Id::unique(("scratchetti modal", modal.id))).show(
                ctx,
                |ui| {
                    ui.set_min_width(320.0);
                    ui.heading(&modal.title);
                    ui.separator();
                    done = self.call_gui::<Option<bool>>(modal.owner, ui, &modal.gui)
                        == Some(Some(true));
                },
            );
            if done || shown.should_close() {
                let mut registry = self.registry.borrow_mut();
                registry.modals.retain(|open| open.id != modal.id);
                registry.redraw = true;
            }
        }

        let prompts: Vec<u64> = self
            .registry
            .borrow()
            .prompts
            .iter()
            .map(|prompt| prompt.id)
            .collect();
        for id in prompts {
            let answer = {
                let mut registry = self.registry.borrow_mut();
                let Some(prompt) = registry.prompts.iter_mut().find(|prompt| prompt.id == id)
                else {
                    continue;
                };
                prompt.ui(ctx)
            };
            match answer {
                Some(Answer::Submit) => self.submit(id),
                Some(Answer::Cancel) => {
                    let prompt = self.take_prompt(id);
                    if let Some(prompt) = prompt
                        && let Some(cancelled) = &prompt.cancelled
                    {
                        self.call::<()>(prompt.owner, cancelled, ());
                    }
                }
                None => {}
            }
        }
    }

    /// Checks the values of the prompt `id`, and if its extension finds nothing wrong, closes it
    /// and gives them to the extension.
    fn submit(&mut self, id: u64) {
        let found = {
            let registry = self.registry.borrow();
            registry
                .prompts
                .iter()
                .find(|prompt| prompt.id == id)
                .map(|prompt| {
                    let values = self
                        .lua_of(prompt.owner)
                        .map(|lua| prompt.values(lua).map_err(|err| err.to_string()));
                    (prompt.owner, prompt.validate.clone(), values)
                })
        };
        let Some((owner, validate, Some(values))) = found else {
            self.take_prompt(id);
            return;
        };
        let values = match values {
            Ok(values) => values,
            Err(why) => {
                self.fail(owner, why);
                return;
            }
        };
        if let Some(validate) = validate {
            match self.call::<Option<String>>(owner, &validate, values.clone()) {
                Some(Some(problem)) => {
                    let mut registry = self.registry.borrow_mut();
                    if let Some(prompt) = registry.prompts.iter_mut().find(|p| p.id == id) {
                        prompt.problem = Some(problem);
                    }
                    return;
                }
                Some(None) => {}
                // It failed, and the prompt went with it.
                None => return,
            }
        }
        if let Some(prompt) = self.take_prompt(id) {
            self.call::<()>(owner, &prompt.submitted, values);
        }
    }

    fn take_prompt(&mut self, id: u64) -> Option<prompt::Prompt> {
        let mut registry = self.registry.borrow_mut();
        let at = registry.prompts.iter().position(|prompt| prompt.id == id)?;
        registry.redraw = true;
        Some(registry.prompts.remove(at))
    }

    /// Calls `function` of the extension `owner` with `args`, returning what it returns, or
    /// nothing if it failed, as the extension then has.
    fn call<R: FromLuaMulti>(
        &mut self,
        owner: ExtId,
        function: &Function,
        args: impl IntoLuaMulti,
    ) -> Option<R> {
        let vm = self.vm_of(owner)?;
        match vm.call::<R>(function, args) {
            Ok(returned) => Some(returned),
            Err(err) => {
                self.fail(owner, err.to_string());
                None
            }
        }
    }

    /// Calls `function` of the extension `owner` with `ui`, as [`Host::call`] does.
    fn call_gui<R: FromLuaMulti>(
        &mut self,
        owner: ExtId,
        ui: &mut egui::Ui,
        function: &Function,
    ) -> Option<R> {
        let vm = self.vm_of(owner)?;
        match vm.call_gui::<R>(ui, function, ()) {
            Ok(returned) => Some(returned),
            Err(err) => {
                self.fail(owner, err.to_string());
                None
            }
        }
    }

    fn vm_of(&self, owner: ExtId) -> Option<&PluginVm> {
        self.extensions
            .iter()
            .find(|ext| ext.id == owner)
            .and_then(Extension::vm)
    }

    fn lua_of(&self, owner: ExtId) -> Option<&Lua> {
        self.vm_of(owner).map(PluginVm::lua)
    }

    fn path_of(&self, owner: ExtId) -> String {
        let registry = self.registry.borrow();
        registry.paths.get(&owner).cloned().unwrap_or_default()
    }

    /// Where `owner`'s additions show among others': by the order extensions were first run.
    fn order(&self, owner: ExtId) -> usize {
        self.extensions
            .iter()
            .position(|ext| ext.id == owner)
            .unwrap_or(usize::MAX)
    }

    /// Calls the setup function an extension's script returned with its `app`.
    fn set_up(&self, vm: &PluginVm, id: ExtId, path: &str, setup: &Function) -> Result<(), String> {
        let app = api::make(vm.lua(), &self.registry, &self.scenes, id, path)
            .map_err(|err| err.to_string())?;
        vm.call::<()>(setup, app).map_err(|err| err.to_string())
    }

    /// Stops the extension `owner`, which failed, keeping it listed with `why`.
    fn fail(&mut self, owner: ExtId, why: String) {
        let Some(index) = self.extensions.iter().position(|ext| ext.id == owner) else {
            return;
        };
        self.forget(owner);
        let path = self.extensions[index].path.clone();
        self.error(&path, &why);
        // The VM goes once nothing it made is left.
        self.extensions[index].state = State::Failed(why);
        self.registry.borrow_mut().redraw = true;
    }

    /// Forgets everything the extension `owner` added.
    fn forget(&mut self, owner: ExtId) {
        self.registry.borrow_mut().forget(owner);
        self.scenes.forget(owner);
    }

    /// Tells Output that the script at `path` failed, and why, a line at a time.
    fn error(&mut self, path: &str, why: &str) {
        let mut lines = why.lines();
        let first = lines.next().unwrap_or_default();
        self.messages
            .push((Level::Error, format!("{path} failed: {first}")));
        for line in lines {
            self.messages
                .push((Level::Error, format!("    {}", line.trim_end())));
        }
    }

    /// Notes which extensions are running, to run again next time.
    fn note_session(&mut self) {
        let paths: Vec<String> = self.extensions.iter().map(|ext| ext.path.clone()).collect();
        if paths != self.session {
            if let Err(err) = workspace::save_session(&self.folder, &paths) {
                self.messages.push((
                    Level::Warning,
                    format!("Couldn't note the extensions running: {err}"),
                ));
            }
            self.session = paths;
        }
    }

    /// The scratchpad's folder.
    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

/// What came of loading a script.
enum Outcome {
    /// It returned a function, which set it up as an extension.
    Running(PluginVm),
    /// It returned a function, which failed, and why.
    SetUpFailed(String),
    /// It failed as it loaded, and why.
    Failed(String),
    /// It returned something else, as a plain script does.
    Returned(Value),
}

/// `value` as Output shows what a script returned.
fn describe(value: &Value) -> String {
    match value {
        Value::String(text) => format!("\"{}\"", text.to_string_lossy()),
        value => value
            .to_string()
            .unwrap_or_else(|_| value.type_name().to_owned()),
    }
}
