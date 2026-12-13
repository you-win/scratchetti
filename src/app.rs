//! Scratchetti's window: the scratchpad's files on the left, the script being edited in the
//! middle, and Output along the bottom, built from the Wingine editor's own FileSystem dock,
//! Script screen and Output panel; and around them, whatever the extensions running add.
//!
//! The menu bar holds Run and Stop for the script shown, then the controls extensions add to the
//! toolbar. The Assistant, a local model working on the scripts too, takes the right edge when
//! it's shown. Extensions' panels take the edges of what's left once the files, Output and the
//! Assistant have theirs, and their dialogs show over everything.

use std::path::PathBuf;

use wingine::{
    Context, Game,
    graphics::Canvas,
    gui::egui::{self, Key, KeyboardShortcut, Modifiers},
    watch::Watcher,
};
use wingine_editor::{
    docks::{
        filesystem::{self, FileSystem},
        output::{Level, Output},
    },
    project::{self, Project},
    script::Script,
    script_editor::{self, ScriptEditor},
    theme,
};

use crate::{
    assistant::{Assistant, tools::Workspace},
    host::Host,
    workspace,
};

const RUN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter);
const RUN_F5: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F5);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);

/// The script opened first in a new scratchpad.
const WELCOME: &str = "welcome.luau";

pub struct App {
    folder: PathBuf,
    project: Project,
    files: FileSystem,
    scripts: ScriptEditor,
    output: Output,
    host: Host,
    assistant: Assistant,
    watcher: Watcher,
    themed: bool,
    output_open: bool,
    assistant_open: bool,
    /// The script, by its index among those open, asked to close with unsaved changes, while
    /// asking whether to save them.
    closing_script: Option<usize>,
    /// Whether the window was asked to close with unsaved scripts, while asking.
    quitting: bool,
}

/// What the Extensions dock asks for.
enum DockAction {
    Open(String),
    Reload(String),
    Stop(String),
    ReloadAll,
    StopAll,
}

impl App {
    /// Scratchetti, editing the scratchpad in `folder`, which [`workspace::prepare`] has made
    /// ready, and running the extensions that were running when it last closed.
    pub fn new(ctx: &mut Context, folder: PathBuf) -> Result<Self, String> {
        let project = Project::open(&folder)?;
        let mut scripts = ScriptEditor::new(ctx.waker());
        scripts.set_project(Some(folder.clone()));
        let mut output = Output::default();
        let mut host = Host::new(ctx, folder.clone());
        host.restore(ctx);
        let luaurc = std::fs::read_to_string(folder.join(".luaurc")).unwrap_or_default();
        if !luaurc.contains("scratchetti") {
            output.push(
                Level::Warning,
                format!(
                    "This folder's .luaurc doesn't alias \"scratchetti\": add \
                     \"scratchetti\": \"./{}\" to its aliases for require(\"@scratchetti\") to \
                     find the extension API's types.",
                    workspace::TYPES.trim_end_matches(".luau")
                ),
            );
        }
        // Something to edit: the first extension that was running, or the welcome script.
        let first = host
            .extensions()
            .first()
            .map(|extension| extension.path.clone())
            .or_else(|| folder.join(WELCOME).is_file().then(|| WELCOME.to_owned()));
        if let Some(path) = first
            && let Err(err) = scripts.open(&path)
        {
            output.push(Level::Error, err);
        }
        Ok(Self {
            watcher: project::watch(folder.clone(), ctx.waker()),
            assistant: Assistant::new(&folder),
            folder,
            project,
            files: FileSystem::default(),
            scripts,
            output,
            host,
            themed: false,
            output_open: true,
            assistant_open: false,
            closing_script: None,
            quitting: false,
        })
    }

    pub fn host(&self) -> &Host {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut Host {
        &mut self.host
    }

    pub fn output(&self) -> &Output {
        &self.output
    }

    pub fn scripts(&self) -> &ScriptEditor {
        &self.scripts
    }

    pub fn scripts_mut(&mut self) -> &mut ScriptEditor {
        &mut self.scripts
    }

    pub fn assistant(&self) -> &Assistant {
        &self.assistant
    }

    pub fn assistant_mut(&mut self) -> &mut Assistant {
        &mut self.assistant
    }

    /// Shows or hides the Assistant.
    pub fn show_assistant(&mut self, shown: bool) {
        self.assistant_open = shown;
    }

    /// Asks the Assistant `text`, as typing it in its panel does.
    pub fn ask_assistant(&mut self, ctx: &Context, text: &str) {
        let mut workspace = Workspace {
            ctx,
            folder: &self.folder,
            scripts: &mut self.scripts,
            project: &mut self.project,
            host: &mut self.host,
            output: &mut self.output,
        };
        self.assistant.ask(text, &mut workspace);
    }

    /// Opens the script at `path` in the scratchpad in the editor.
    pub fn open(&mut self, path: &str) {
        if let Err(err) = self.scripts.open(path) {
            self.output.push(Level::Error, err);
        }
    }

    /// Runs the script shown, saving it first.
    pub fn run_shown(&mut self, ctx: &Context) {
        let Some(path) = self.scripts.script().map(|script| script.path.clone()) else {
            return;
        };
        if self.scripts.script().is_some_and(Script::is_dirty) && !self.save_shown(ctx) {
            return;
        }
        // Saving it may have loaded it again already, as an extension running.
        let reloaded = self.host.check_files(ctx);
        if !reloaded.contains(&path) {
            self.output.push(Level::Info, format!("▶ {path}"));
            self.host.run(ctx, &path);
        }
    }

    /// Saves the script shown, loading again the extensions that change, and says whether it
    /// saved.
    pub fn save_shown(&mut self, ctx: &Context) -> bool {
        let (level, message) = self.scripts.save_current();
        let saved = level != Level::Error;
        self.output.push(level, message);
        self.after_saving(ctx);
        saved
    }

    fn after_saving(&mut self, ctx: &Context) {
        self.project.rescan();
        self.host.check_files(ctx);
    }

    /// Moves what's been said into Output.
    fn take_messages(&mut self) {
        self.output.take_logged();
        for (level, message) in self.scripts.take_messages() {
            self.output.push(level, message);
        }
        for (level, message) in self.host.take_messages() {
            self.output.push(level, message);
        }
    }

    fn shortcuts(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let pressed =
            |ui: &mut egui::Ui, shortcut| ui.input_mut(|input| input.consume_shortcut(shortcut));
        if pressed(ui, &RUN) || pressed(ui, &RUN_F5) {
            self.run_shown(ctx);
        }
        if pressed(ui, &SAVE) && self.scripts.script().is_some() {
            self.save_shown(ctx);
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui, ctx: &mut Context) {
        egui::MenuBar::new().ui(ui, |ui| {
            let shown = self.scripts.script().map(|script| script.path.clone());
            let running = shown
                .as_deref()
                .and_then(|path| self.host.extension(path))
                .is_some();
            ui.menu_button("Run", |ui| {
                let run = egui::Button::new("Run Script").shortcut_text("Ctrl+Enter");
                if ui.add_enabled(shown.is_some(), run).clicked() {
                    self.run_shown(ctx);
                }
                if ui
                    .add_enabled(running, egui::Button::new("Stop Script"))
                    .clicked()
                    && let Some(path) = &shown
                {
                    self.host.stop(path);
                }
                ui.separator();
                let any = !self.host.extensions().is_empty();
                if ui
                    .add_enabled(any, egui::Button::new("Reload All Extensions"))
                    .clicked()
                {
                    self.host.reload_all(ctx);
                }
                if ui
                    .add_enabled(any, egui::Button::new("Stop All Extensions"))
                    .clicked()
                {
                    self.host.stop_all();
                }
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.output_open, "Output");
                ui.checkbox(&mut self.assistant_open, "Assistant");
                let panels = self.host.panels();
                if !panels.is_empty() {
                    ui.separator();
                }
                for panel in panels {
                    let mut shown = self.host.is_shown(&panel.id);
                    if ui.checkbox(&mut shown, &panel.title).changed() {
                        self.host.set_shown(&panel.id, shown);
                    }
                }
            });
            ui.menu_button("Extensions", |ui| {
                if self.host.commands_ui(ui) {
                    ui.close();
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("Extension API").clicked() {
                    self.open(workspace::TYPES);
                    ui.close();
                }
                ui.label("Ctrl+Enter or F5 runs the script shown.");
                ui.label("A script returning function(app) ... end extends scratchetti.");
            });

            ui.separator();
            let run_label = if running { "⟳ Reload" } else { "▶ Run" };
            let run_hint = if running {
                "Load the script shown again (Ctrl+Enter)"
            } else {
                "Run the script shown (Ctrl+Enter)"
            };
            if ui
                .add_enabled(shown.is_some(), egui::Button::new(run_label))
                .on_hover_text(run_hint)
                .clicked()
            {
                self.run_shown(ctx);
            }
            if ui
                .add_enabled(running, egui::Button::new("■ Stop"))
                .on_hover_text("Stop the extension shown, taking away what it added")
                .clicked()
                && let Some(path) = &shown
            {
                self.host.stop(path);
            }
            self.host.toolbar_ui(ui);
        });
    }

    /// The extensions running, or failed, each with buttons to load it again and to stop it.
    fn extensions_dock(&self, ui: &mut egui::Ui) -> Option<DockAction> {
        let mut action = None;
        let extensions = self.host.extensions();
        ui.horizontal(|ui| {
            ui.strong("Extensions");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(!extensions.is_empty(), |ui| {
                    if ui
                        .small_button("■")
                        .on_hover_text("Stop every extension")
                        .clicked()
                    {
                        action = Some(DockAction::StopAll);
                    }
                    if ui
                        .small_button("⟳")
                        .on_hover_text("Load every extension again")
                        .clicked()
                    {
                        action = Some(DockAction::ReloadAll);
                    }
                });
            });
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                if extensions.is_empty() {
                    ui.weak(
                        "None running. Run a script that returns function(app) ... end to add \
                         to scratchetti.",
                    );
                }
                for extension in extensions {
                    ui.horizontal(|ui| {
                        let (icon, color, hint) = match extension.error() {
                            Some(why) => ("⛔", theme::ERROR, why.to_owned()),
                            None => ("⏺", theme::ACCENT, "Running".to_owned()),
                        };
                        ui.colored_label(color, icon).on_hover_text(&hint);
                        let name = ui
                            .selectable_label(false, &extension.path)
                            .on_hover_text(format!("{hint}\nClick to edit it"));
                        if name.clicked() {
                            action = Some(DockAction::Open(extension.path.clone()));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("■").on_hover_text("Stop it").clicked() {
                                action = Some(DockAction::Stop(extension.path.clone()));
                            }
                            if ui
                                .small_button("⟳")
                                .on_hover_text("Load it again")
                                .clicked()
                            {
                                action = Some(DockAction::Reload(extension.path.clone()));
                            }
                        });
                    });
                }
            });
        action
    }

    /// The dialogs asking about unsaved scripts.
    fn unsaved_dialogs(&mut self, ui: &egui::Ui, ctx: &mut Context) {
        if let Some(index) = self.closing_script {
            let name = self
                .scripts
                .scripts()
                .get(index)
                .map(|script| script.name().to_owned());
            let Some(name) = name else {
                self.closing_script = None;
                return;
            };
            let mut answer = None;
            let shown =
                egui::Modal::new(egui::Id::unique("close unsaved script")).show(ui.ctx(), |ui| {
                    ui.heading(format!("Save {name} before closing it?"));
                    ui.horizontal(|ui| {
                        for (label, choice) in [
                            ("Save", Some(true)),
                            ("Don't Save", Some(false)),
                            ("Cancel", None),
                        ] {
                            if ui.button(label).clicked() {
                                answer = Some(choice);
                            }
                        }
                    });
                });
            if shown.should_close() {
                answer = Some(None);
            }
            match answer {
                Some(Some(save)) => {
                    if save {
                        let (level, message) = self.scripts.save(index);
                        self.output.push(level, message);
                        self.after_saving(ctx);
                    }
                    self.scripts.close(index);
                    self.closing_script = None;
                }
                Some(None) => self.closing_script = None,
                None => {}
            }
        }
        if self.quitting {
            let mut answer = None;
            let shown = egui::Modal::new(egui::Id::unique("quit with unsaved scripts")).show(
                ui.ctx(),
                |ui| {
                    ui.heading("Save the scripts with unsaved changes before quitting?");
                    for script in self.scripts.scripts().iter().filter(|s| s.is_dirty()) {
                        ui.label(&script.path);
                    }
                    ui.horizontal(|ui| {
                        for (label, choice) in [
                            ("Save All and Quit", Some(true)),
                            ("Quit Without Saving", Some(false)),
                            ("Cancel", None),
                        ] {
                            if ui.button(label).clicked() {
                                answer = Some(choice);
                            }
                        }
                    });
                },
            );
            if shown.should_close() {
                answer = Some(None);
            }
            match answer {
                Some(Some(save)) => {
                    if save {
                        for (level, message) in self.scripts.save_all() {
                            self.output.push(level, message);
                        }
                    }
                    self.quitting = false;
                    if !save || !self.scripts.is_dirty() {
                        ctx.quit();
                    }
                }
                Some(None) => self.quitting = false,
                None => {}
            }
        }
    }
}

impl Game for App {
    fn gui(&mut self, ctx: &mut Context, ui: &mut egui::Ui) {
        if !self.themed {
            theme::apply(ui.ctx());
            self.themed = true;
        }
        self.host.begin_pass();
        if self.watcher.take_changed() {
            self.project.rescan();
            self.scripts.rescan();
            self.host.check_files(ctx);
        }
        self.take_messages();
        self.shortcuts(ui, ctx);

        egui::Panel::top("menu bar").show(ui, |ui| self.menu_bar(ui, ctx));

        let mut file_action = None;
        let mut dock_action = None;
        egui::Panel::left("files")
            .resizable(true)
            .default_size(250.0)
            .show(ui, |ui| {
                egui::Panel::bottom("extensions dock")
                    .resizable(true)
                    .default_size(170.0)
                    .show(ui, |ui| dock_action = self.extensions_dock(ui));
                egui::CentralPanel::default().show(ui, |ui| {
                    let no_plugins = |_: &str| None;
                    file_action =
                        self.files
                            .ui(ui, &self.project.name, self.project.files(), &no_plugins);
                });
            });
        match file_action {
            Some(
                filesystem::Action::Open(path)
                | filesystem::Action::OpenScript(path)
                | filesystem::Action::OpenSong(path)
                | filesystem::Action::OpenInPlugin(path),
            ) => self.open(&path),
            Some(filesystem::Action::Refresh) => {
                self.project.rescan();
                self.scripts.rescan();
                self.host.check_files(ctx);
            }
            Some(filesystem::Action::Instance(_)) | None => {}
        }
        match dock_action {
            Some(DockAction::Open(path)) => self.open(&path),
            Some(DockAction::Reload(path)) => self.host.run(ctx, &path),
            Some(DockAction::Stop(path)) => self.host.stop(&path),
            Some(DockAction::ReloadAll) => self.host.reload_all(ctx),
            Some(DockAction::StopAll) => self.host.stop_all(),
            None => {}
        }

        egui::Panel::bottom("status bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                let label = ui.selectable_label(self.output_open, "Output");
                if label.on_hover_text("Show or hide Output").clicked() {
                    self.output_open = !self.output_open;
                }
                let label = ui.selectable_label(self.assistant_open, "Assistant");
                if label
                    .on_hover_text(
                        "Show or hide the Assistant, a local model that works on your scripts",
                    )
                    .clicked()
                {
                    self.assistant_open = !self.assistant_open;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let running = self.host.extensions().len();
                    let failed = self
                        .host
                        .extensions()
                        .iter()
                        .filter(|extension| extension.error().is_some())
                        .count();
                    let text = match (running, failed) {
                        (0, _) => "No extensions running".to_owned(),
                        (1, 0) => "1 extension running".to_owned(),
                        (n, 0) => format!("{n} extensions running"),
                        (n, failed) => format!("{n} extensions, {failed} failed"),
                    };
                    ui.weak(text);
                });
            });
        });
        egui::Panel::bottom("output")
            .resizable(true)
            .default_size(150.0)
            .show_collapsible(ui, &mut self.output_open, |ui| {
                self.output.ui(ui);
                ui.expand_to_include_rect(ui.max_rect());
            });

        {
            let mut workspace = Workspace {
                ctx,
                folder: &self.folder,
                scripts: &mut self.scripts,
                project: &mut self.project,
                host: &mut self.host,
                output: &mut self.output,
            };
            // Its replies come in whether it's shown or not.
            self.assistant.update(&mut workspace);
            if self.assistant_open {
                egui::Panel::right("assistant")
                    .resizable(true)
                    .default_size(380.0)
                    .show(ui, |ui| self.assistant.ui(ui, &mut workspace));
            }
        }

        self.host.panels_ui(ui);

        let mut script_action = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| script_action = self.scripts.ui(ui));
        match script_action {
            Some(script_editor::Action::Close(index)) => {
                if self
                    .scripts
                    .scripts()
                    .get(index)
                    .is_some_and(Script::is_dirty)
                {
                    self.closing_script = Some(index);
                } else {
                    self.scripts.close(index);
                }
            }
            Some(script_editor::Action::Save) => {
                self.save_shown(ctx);
            }
            Some(script_editor::Action::Rescan) => {
                self.project.rescan();
                self.host.check_files(ctx);
            }
            None => {}
        }

        self.host.dialogs_ui(ui.ctx());
        self.unsaved_dialogs(ui, ctx);
        self.host.end_pass(ctx);
        for path in self.host.take_opened() {
            self.open(&path);
        }
        self.take_messages();
    }

    fn draw(&mut self, canvas: &mut Canvas) {
        // The interface covers the whole window.
        canvas.clear(wingine::graphics::Color::rgb8(0x1d, 0x22, 0x29));
    }

    fn close_requested(&mut self, _ctx: &mut Context) -> bool {
        if self.scripts.is_dirty() {
            self.quitting = true;
            return false;
        }
        true
    }
}
