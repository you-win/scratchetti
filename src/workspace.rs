//! The scratchpad's folder: where it is, what scratchetti keeps in it, and which of its Luau files
//! have changed.
//!
//! Scratchetti keeps its own files in a hidden folder inside the scratchpad, [`SUPPORT`]: the
//! types of the API it gives extensions, which a `.luaurc` aliases as `@scratchetti` so luau-lsp
//! checks scripts against them, and the extensions that were running, to run again next time.

use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// The hidden folder in the scratchpad that scratchetti keeps its own files in.
pub const SUPPORT: &str = ".scratchetti";

/// The module declaring the types of the API extensions are given, by its path in the
/// scratchpad.
pub const TYPES: &str = ".scratchetti/scratchetti.luau";

/// What [`TYPES`] holds.
pub const TYPES_SOURCE: &str = include_str!("scratchetti.luau");

/// The file listing the extensions running as scratchetti last closed, one path to a line.
const SESSION: &str = ".scratchetti/session.txt";

/// The `.luaurc` a new scratchpad gets, aliasing the types of the API as `@scratchetti`.
const LUAURC: &str = r#"{ "aliases": { "scratchetti": "./.scratchetti/scratchetti" } }"#;

/// How deep into the scratchpad's folders its Luau files are looked for, as deep as the file
/// tree looks.
pub const MAX_DEPTH: usize = 8;

/// The scripts a new scratchpad starts with, by name.
pub const EXAMPLES: [(&str, &str); 5] = [
    ("welcome.luau", include_str!("../scratch/welcome.luau")),
    (
        "preview_panel.luau",
        include_str!("../scratch/preview_panel.luau"),
    ),
    (
        "bouncing_balls.luau",
        include_str!("../scratch/bouncing_balls.luau"),
    ),
    ("stickers.luau", include_str!("../scratch/stickers.luau")),
    ("demo.luau", include_str!("../scratch/demo.luau")),
];

/// The scratchpad opened when none is named: `SCRATCHETTI_HOME`, or `Scratchetti` in the home
/// folder.
pub fn default_folder() -> PathBuf {
    if let Some(folder) = env::var_os("SCRATCHETTI_HOME") {
        return folder.into();
    }
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join("Scratchetti")
}

/// Makes ready the scratchpad in `folder`: made, with the example scripts, if it isn't there, and
/// given the types of the API, and a `.luaurc` aliasing them if it has none.
pub fn prepare(folder: &Path) -> io::Result<()> {
    if !folder.exists() {
        fs::create_dir_all(folder)?;
        for (name, source) in EXAMPLES {
            fs::write(folder.join(name), source)?;
        }
    }
    if !folder.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            format!("{} isn't a folder", folder.display()),
        ));
    }
    fs::create_dir_all(folder.join(SUPPORT))?;
    // Written again only when scratchetti's API has changed, so its watcher sees nothing new.
    let types = folder.join(TYPES);
    if fs::read_to_string(&types).ok().as_deref() != Some(TYPES_SOURCE) {
        fs::write(&types, TYPES_SOURCE)?;
    }
    let luaurc = folder.join(".luaurc");
    if !luaurc.exists() {
        fs::write(luaurc, LUAURC)?;
    }
    Ok(())
}

/// The extensions that were running in the scratchpad in `folder` as scratchetti last closed.
pub fn session(folder: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(folder.join(SESSION)) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Notes that the extensions at `paths` are running in the scratchpad in `folder`.
pub fn save_session(folder: &Path, paths: &[String]) -> io::Result<()> {
    let mut text = paths.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    let file = folder.join(SESSION);
    if fs::read_to_string(&file).ok().as_deref() == Some(text.as_str()) {
        return Ok(());
    }
    fs::create_dir_all(folder.join(SUPPORT))?;
    fs::write(file, text)
}

/// The sizes and modified times of Luau files, by their paths in the scratchpad.
pub type LuauFiles = BTreeMap<String, (u64, Option<SystemTime>)>;

/// The Luau files in the scratchpad in `folder`, but those in hidden folders, scratchetti's own
/// among them.
pub fn luau_files(folder: &Path) -> LuauFiles {
    let mut files = LuauFiles::new();
    find_luau(folder, "", 0, &mut files);
    files
}

fn find_luau(root: &Path, path: &str, depth: usize, files: &mut LuauFiles) {
    let Ok(read) = fs::read_dir(root.join(path)) else {
        return;
    };
    for entry in read.filter_map(Result::ok) {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let path = if path.is_empty() {
            name.clone()
        } else {
            format!("{path}/{name}")
        };
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if depth < MAX_DEPTH {
                find_luau(root, &path, depth + 1, files);
            }
        } else if name.ends_with(".luau") {
            let meta = entry.metadata().ok();
            let len = meta.as_ref().map_or(0, fs::Metadata::len);
            let modified = meta.and_then(|meta| meta.modified().ok());
            files.insert(path, (len, modified));
        }
    }
}

/// The paths of the files that are new in `now`, changed since `before`, or gone from it.
pub fn changed(before: &LuauFiles, now: &LuauFiles) -> Vec<String> {
    let mut paths: Vec<String> = now
        .iter()
        .filter(|(path, file)| before.get(*path) != Some(*file))
        .map(|(path, _)| path.clone())
        .collect();
    paths.extend(
        before
            .keys()
            .filter(|path| !now.contains_key(*path))
            .cloned(),
    );
    paths.sort();
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(test: &str) -> PathBuf {
        let folder = env::temp_dir().join("scratchetti-tests").join(test);
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn a_new_scratchpad_gets_the_examples_and_the_types() {
        let folder = folder("new_scratchpad");
        prepare(&folder).unwrap();
        for (name, source) in EXAMPLES {
            assert_eq!(fs::read_to_string(folder.join(name)).unwrap(), source);
        }
        assert_eq!(
            fs::read_to_string(folder.join(TYPES)).unwrap(),
            TYPES_SOURCE
        );
        assert!(folder.join(".luaurc").is_file());
        // The types are Luau files of scratchetti's own, not the person's.
        let found = luau_files(&folder);
        assert_eq!(found.len(), EXAMPLES.len());
        assert!(!found.contains_key(TYPES));
    }

    #[test]
    fn an_existing_folder_keeps_its_files() {
        let folder = folder("existing_folder");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(".luaurc"), "{}").unwrap();
        prepare(&folder).unwrap();
        assert!(!folder.join("welcome.luau").exists());
        assert_eq!(fs::read_to_string(folder.join(".luaurc")).unwrap(), "{}");
        assert!(folder.join(TYPES).is_file());
    }

    #[test]
    fn the_session_is_kept_between_runs() {
        let folder = folder("session");
        fs::create_dir_all(&folder).unwrap();
        assert!(session(&folder).is_empty());
        let paths = vec!["a.luau".to_owned(), "tools/b.luau".to_owned()];
        save_session(&folder, &paths).unwrap();
        assert_eq!(session(&folder), paths);
        save_session(&folder, &[]).unwrap();
        assert!(session(&folder).is_empty());
    }

    #[test]
    fn changes_are_new_changed_and_removed_files() {
        let file = |len| (len, None);
        let before = LuauFiles::from([
            ("same.luau".into(), file(1)),
            ("edited.luau".into(), file(2)),
            ("gone.luau".into(), file(3)),
        ]);
        let now = LuauFiles::from([
            ("same.luau".into(), file(1)),
            ("edited.luau".into(), file(5)),
            ("new.luau".into(), file(4)),
        ]);
        assert_eq!(
            changed(&before, &now),
            ["edited.luau", "gone.luau", "new.luau"]
        );
    }
}
