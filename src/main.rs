//! The `scratchetti` executable, which opens a scratchpad: a folder of Luau scripts.
//!
//! ```text
//! scratchetti [path/to/folder]
//! ```
//!
//! Without a folder, it opens `SCRATCHETTI_HOME`, or `Scratchetti` in the home folder, made with
//! some example scripts the first time.

use std::{path::PathBuf, process::ExitCode};

use scratchetti::{App, workspace};
use wingine::{Redraw, WindowConfig};
use wingine_editor::docks::output::Logger;

fn main() -> ExitCode {
    // What scripts print and the engine warns of goes to Output, as the editor's does.
    static LOGGER: Logger = Logger { to_panel: true };
    log::set_logger(&LOGGER).expect("nothing else sets a logger");
    log::set_max_level(log::LevelFilter::Info);

    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let folder = match args.as_slice() {
        [] => workspace::default_folder(),
        [folder] if folder != "--help" && folder != "-h" => PathBuf::from(folder),
        _ => {
            eprintln!("usage: scratchetti [folder]");
            return ExitCode::FAILURE;
        }
    };
    if let Err(err) = workspace::prepare(&folder) {
        eprintln!("error: {}: {err}", folder.display());
        return ExitCode::FAILURE;
    }
    let config = WindowConfig {
        title: "Scratchetti".into(),
        width: 1440,
        height: 880,
        redraw: Redraw::OnDemand,
        ..Default::default()
    };
    let result = wingine::run(config, |ctx| {
        App::new(ctx, folder).map_err(wingine::Error::game)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
