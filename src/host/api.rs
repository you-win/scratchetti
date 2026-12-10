//! The `app` table an extension's setup function is given, and the registry its functions write
//! to: the panels extensions declare, what they add to panels and the toolbar, their commands,
//! and the dialogs they've opened.
//!
//! Each extension runs in a VM of its own, so they meet only here: panels are named by strings,
//! and anything any extension adds to a panel shows in it, whoever declared it. Each extension is
//! given an `app` of its own, so whatever it registers is its, and goes when it stops.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use wingine::lua::mlua::{self, AnyUserData, Function, Lua, Table, Value};

use super::{prompt::Prompt, scene::Scenes};

/// An extension, for as long as it's loaded: one loaded again is another.
pub type ExtId = u64;

/// Where a panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Bottom,
    Left,
    Right,
    /// A window over the rest, which can be moved and resized.
    Window,
}

impl Side {
    const NAMES: [&'static str; 4] = ["bottom", "left", "right", "window"];

    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            "right" => Self::Right,
            "window" => Self::Window,
            _ => return None,
        })
    }

    /// The size a panel on this side starts at, across it, in points.
    pub fn default_size(self) -> f32 {
        match self {
            Self::Bottom => 240.0,
            Self::Left | Self::Right => 280.0,
            Self::Window => 360.0,
        }
    }
}

/// A panel an extension declared.
#[derive(Clone)]
pub struct Panel {
    /// What names it, for extensions adding to it.
    pub id: String,
    pub title: String,
    pub side: Side,
    /// Its size across, in points, if the extension gave one.
    pub size: Option<f32>,
    pub owner: ExtId,
    /// What lays out its own contents, before what extensions add to it.
    pub gui: Option<Function>,
}

/// What an extension adds to a panel, by the panel's id, which needn't be declared yet.
#[derive(Clone)]
pub struct Contribution {
    pub panel: String,
    pub owner: ExtId,
    pub gui: Function,
}

/// A command in the Extensions menu.
#[derive(Clone)]
pub struct Command {
    pub title: String,
    pub owner: ExtId,
    pub run: Function,
}

/// A dialog an extension lays out itself, which shows until its function returns true or the
/// person dismisses it.
#[derive(Clone)]
pub struct Modal {
    pub id: u64,
    pub owner: ExtId,
    pub title: String,
    pub gui: Function,
}

/// What an extension asks of scratchetti that waits for the frame to end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Run the script at this path, or load it again if it's running.
    Run(String),
    /// Stop the extension at this path.
    Stop(String),
    /// Open the file at this path in the editor.
    Open(String),
}

/// Everything extensions have registered, which their `app` functions write and scratchetti
/// reads as it lays out its interface.
#[derive(Default)]
pub struct Registry {
    pub panels: Vec<Panel>,
    pub contributions: Vec<Contribution>,
    pub toolbar: Vec<(ExtId, Function)>,
    pub commands: Vec<Command>,
    pub prompts: Vec<Prompt>,
    pub modals: Vec<Modal>,
    pub requests: Vec<Request>,
    /// Whether an extension has asked for another frame.
    pub redraw: bool,
    /// The paths of the extensions loaded, by id, for messages naming them.
    pub paths: HashMap<ExtId, String>,
    /// Counts the dialogs opened, to tell them apart.
    next_dialog: u64,
}

impl Registry {
    /// Forgets everything `owner` registered.
    pub fn forget(&mut self, owner: ExtId) {
        self.panels.retain(|panel| panel.owner != owner);
        self.contributions.retain(|added| added.owner != owner);
        self.toolbar.retain(|(by, _)| *by != owner);
        self.commands.retain(|command| command.owner != owner);
        self.prompts.retain(|prompt| prompt.owner != owner);
        self.modals.retain(|modal| modal.owner != owner);
        self.paths.remove(&owner);
    }

    fn path(&self, owner: ExtId) -> &str {
        self.paths
            .get(&owner)
            .map_or("an extension", String::as_str)
    }

    fn next_dialog(&mut self) -> u64 {
        self.next_dialog += 1;
        self.next_dialog
    }
}

/// Fails unless every key of `table` is one of `known`, naming `what` the table is.
pub fn check_keys(table: &Table, what: &str, known: &[&str]) -> mlua::Result<()> {
    for pair in table.pairs::<Value, Value>() {
        let (key, _) = pair?;
        let name = match &key {
            Value::String(name) => name.to_str()?.to_owned(),
            _ => {
                return Err(mlua::Error::runtime(format!(
                    "{what} has only named options, not {}",
                    key.type_name()
                )));
            }
        };
        if !known.contains(&name.as_str()) {
            return Err(mlua::Error::runtime(format!(
                "{what} has no option `{name}`: it takes {}",
                known.join(", ")
            )));
        }
    }
    Ok(())
}

/// `path`, a script's path in the scratchpad as an extension names it, with `/` between folders
/// and `.luau` at its end, or what's wrong with it.
pub fn script_path(path: &str) -> mlua::Result<String> {
    let path = path.trim().trim_start_matches("./").replace('\\', "/");
    if path.is_empty() || path.starts_with('/') || path.split('/').any(|part| part == "..") {
        return Err(mlua::Error::runtime(format!(
            "\"{path}\" isn't a path in the scratchpad, such as \"tools/grid.luau\""
        )));
    }
    Ok(if path.ends_with(".luau") {
        path
    } else {
        format!("{path}.luau")
    })
}

/// Makes the `app` table of the extension `owner`, whose script is at `path`, in its VM.
pub fn make(
    lua: &Lua,
    registry: &Rc<RefCell<Registry>>,
    scenes: &Rc<Scenes>,
    owner: ExtId,
    path: &str,
) -> mlua::Result<Table> {
    let app = lua.create_table()?;
    app.set("path", path)?;

    let shared = Rc::clone(registry);
    let panel = move |_: &Lua, (id, options): (String, Option<Table>)| {
        let declared = read_panel(owner, id, options.as_ref())?;
        let mut registry = shared.borrow_mut();
        let other = registry
            .panels
            .iter()
            .find(|panel| panel.id == declared.id)
            .map(|panel| panel.owner);
        match other {
            Some(other) if other != owner => {
                return Err(mlua::Error::runtime(format!(
                    "{} declared a panel \"{}\" already",
                    registry.path(other),
                    declared.id
                )));
            }
            Some(_) => {
                let at = registry
                    .panels
                    .iter()
                    .position(|panel| panel.id == declared.id);
                registry.panels[at.expect("found above")] = declared;
            }
            None => registry.panels.push(declared),
        }
        registry.redraw = true;
        Ok(())
    };
    app.set("panel", lua.create_function(panel)?)?;

    let shared = Rc::clone(registry);
    let add = move |_: &Lua, (panel, gui): (String, Function)| {
        if panel.is_empty() {
            return Err(mlua::Error::runtime("app.add needs the id of a panel"));
        }
        let mut registry = shared.borrow_mut();
        registry
            .contributions
            .push(Contribution { panel, owner, gui });
        registry.redraw = true;
        Ok(())
    };
    app.set("add", lua.create_function(add)?)?;

    let shared = Rc::clone(registry);
    let toolbar = move |_: &Lua, gui: Function| {
        let mut registry = shared.borrow_mut();
        registry.toolbar.push((owner, gui));
        registry.redraw = true;
        Ok(())
    };
    app.set("toolbar", lua.create_function(toolbar)?)?;

    let shared = Rc::clone(registry);
    let command = move |_: &Lua, (title, run): (String, Function)| {
        if title.trim().is_empty() {
            return Err(mlua::Error::runtime("a command needs a title"));
        }
        let mut registry = shared.borrow_mut();
        registry.commands.push(Command { title, owner, run });
        Ok(())
    };
    app.set("command", lua.create_function(command)?)?;

    let shared = Rc::clone(registry);
    let prompt = move |_: &Lua, (options, submitted): (Table, Function)| {
        let mut registry = shared.borrow_mut();
        let id = registry.next_dialog();
        let prompt = Prompt::read(id, owner, &options, submitted)?;
        registry.prompts.push(prompt);
        registry.redraw = true;
        Ok(())
    };
    app.set("prompt", lua.create_function(prompt)?)?;

    let shared = Rc::clone(registry);
    let modal = move |_: &Lua, (title, gui): (String, Function)| {
        let mut registry = shared.borrow_mut();
        let id = registry.next_dialog();
        registry.modals.push(Modal {
            id,
            owner,
            title,
            gui,
        });
        registry.redraw = true;
        Ok(())
    };
    app.set("modal", lua.create_function(modal)?)?;

    let shared = Rc::clone(registry);
    let painter = Rc::clone(scenes);
    let scene = move |lua: &Lua, (ui, options, draw): (AnyUserData, Value, Value)| {
        let (options, draw) = match (options, draw) {
            (Value::Function(draw), Value::Nil) => (None, draw),
            (Value::Nil, Value::Function(draw)) => (None, draw),
            (Value::Table(options), Value::Function(draw)) => (Some(options), draw),
            _ => {
                return Err(mlua::Error::runtime(
                    "app.scene takes a Ui, a table of options if it has any, then a function \
                     that draws it",
                ));
            }
        };
        let (frame, animate) = painter.scene(lua, owner, &ui, options.as_ref(), &draw)?;
        if animate {
            shared.borrow_mut().redraw = true;
        }
        Ok(frame)
    };
    app.set("scene", lua.create_function(scene)?)?;

    let shared = Rc::clone(registry);
    let redraw = move |_: &Lua, ()| {
        shared.borrow_mut().redraw = true;
        Ok(())
    };
    app.set("redraw", lua.create_function(redraw)?)?;

    let shared = Rc::clone(registry);
    let run = move |_: &Lua, path: String| {
        let path = script_path(&path)?;
        shared.borrow_mut().requests.push(Request::Run(path));
        Ok(())
    };
    app.set("run", lua.create_function(run)?)?;

    let shared = Rc::clone(registry);
    let own = path.to_owned();
    let stop = move |_: &Lua, path: Option<String>| {
        let path = match path {
            Some(path) => script_path(&path)?,
            None => own.clone(),
        };
        shared.borrow_mut().requests.push(Request::Stop(path));
        Ok(())
    };
    app.set("stop", lua.create_function(stop)?)?;

    let shared = Rc::clone(registry);
    let open = move |_: &Lua, path: String| {
        let path = script_path(&path)?;
        shared.borrow_mut().requests.push(Request::Open(path));
        Ok(())
    };
    app.set("open", lua.create_function(open)?)?;

    app.set_readonly(true);
    Ok(app)
}

/// The panel `id` that `owner` declares with `options`.
fn read_panel(owner: ExtId, id: String, options: Option<&Table>) -> mlua::Result<Panel> {
    if id.is_empty() {
        return Err(mlua::Error::runtime("a panel needs an id"));
    }
    let mut panel = Panel {
        title: id.clone(),
        id,
        side: Side::Bottom,
        size: None,
        owner,
        gui: None,
    };
    let Some(options) = options else {
        return Ok(panel);
    };
    check_keys(options, "a panel", &["title", "side", "size", "gui"])?;
    if let Some(title) = options.get::<Option<String>>("title")? {
        panel.title = title;
    }
    if let Some(side) = options.get::<Option<String>>("side")? {
        panel.side = Side::from_name(&side).ok_or_else(|| {
            mlua::Error::runtime(format!(
                "a panel's side is one of {}, not \"{side}\"",
                Side::NAMES.join(", ")
            ))
        })?;
    }
    if let Some(size) = options.get::<Option<f32>>("size")? {
        if !(size.is_finite() && size > 0.0) {
            return Err(mlua::Error::runtime(format!(
                "a panel's size is a positive number of points, not {size}"
            )));
        }
        panel.size = Some(size);
    }
    panel.gui = options.get("gui")?;
    Ok(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_paths_stay_in_the_scratchpad() {
        assert_eq!(script_path("tools/grid").unwrap(), "tools/grid.luau");
        assert_eq!(script_path("./a.luau").unwrap(), "a.luau");
        assert!(script_path("../elsewhere.luau").is_err());
        assert!(script_path("/etc/passwd").is_err());
        assert!(script_path("").is_err());
    }

    #[test]
    fn panels_take_only_the_options_they_know() {
        let lua = Lua::new();
        let options: Table = lua
            .load(r#"{ title = "Preview", side = "right", size = 200 }"#)
            .eval()
            .unwrap();
        let panel = read_panel(1, "preview".into(), Some(&options)).unwrap();
        assert_eq!(panel.title, "Preview");
        assert_eq!(panel.side, Side::Right);
        assert_eq!(panel.size, Some(200.0));

        let wrong: Table = lua.load(r#"{ sied = "left" }"#).eval().unwrap();
        let err = read_panel(1, "x".into(), Some(&wrong)).err().unwrap();
        assert!(err.to_string().contains("no option `sied`"), "{err}");
        let wrong: Table = lua.load(r#"{ side = "top" }"#).eval().unwrap();
        let err = read_panel(1, "x".into(), Some(&wrong)).err().unwrap();
        assert!(err.to_string().contains("not \"top\""), "{err}");
    }
}
