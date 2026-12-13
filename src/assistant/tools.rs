//! What the model can do in the scratchpad, through tools it calls: list, read, edit and write
//! files, and run scripts.
//!
//! The model works beside the person, on the same files:
//!
//! - It reads a file open in the editor as the person has it, unsaved changes and all.
//! - Its edits to a file open in the editor go into the editor's text as unsaved changes, which
//!   leaves the person's own changes, and their cursor, where they are.
//! - Its edits to other files go to disk, and extensions running from them load again, as when
//!   the person saves.
//! - Edits find what they replace by its text, not by line numbers, so they still land when the
//!   person has changed other parts of the file meanwhile. Text that has changed, or that appears
//!   more than once, is refused, and the model reads the file again.
//!
//! Each change can be undone the same way, by finding the text it put in.

use std::{fs, ops::Range, path::Path};

use serde_json::{Value, json};
use wingine::Context;
use wingine_editor::{
    docks::output::{Level, Output},
    project::Project,
    script_editor::ScriptEditor,
};

use crate::{host::Host, workspace};

/// The most of a file the model reads at once, in bytes.
const MAX_READ: usize = 200_000;
/// The most of what a script's run said that the model is told, in characters: the end of it.
const MAX_OUTPUT: usize = 4000;
/// The most files `list_files` lists.
const MAX_FILES: usize = 500;

/// The app's parts that tools work on, lent for a frame.
pub struct Workspace<'a> {
    pub ctx: &'a Context,
    pub folder: &'a Path,
    pub scripts: &'a mut ScriptEditor,
    pub project: &'a mut Project,
    pub host: &'a mut Host,
    pub output: &'a mut Output,
}

/// A change the model made to a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub path: String,
    /// The text it replaced, or nothing if it made the file.
    pub before: Option<String>,
    /// The text it put in.
    pub after: String,
    /// Where `after` started in the file, in characters, when it was put in.
    pub at: usize,
    /// Whether the change went to the editor's text, unsaved, rather than to disk.
    pub unsaved: bool,
}

/// What came of a tool call.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// What the model is told.
    pub result: String,
    /// What the conversation shows, in a line.
    pub summary: String,
    pub failed: bool,
    /// The file it was about, to open from the conversation.
    pub path: Option<String>,
    pub change: Option<Change>,
    /// More to show on request, as what a script's run said.
    pub detail: Option<String>,
}

impl Outcome {
    fn failed(summary: impl Into<String>, result: impl Into<String>) -> Self {
        Self {
            result: result.into(),
            summary: summary.into(),
            failed: true,
            path: None,
            change: None,
            detail: None,
        }
    }

    fn about(mut self, path: &str) -> Self {
        self.path = Some(path.to_owned());
        self
    }
}

/// The tools, as the chat API describes them to the model.
pub fn definitions() -> Value {
    let path = json!({
        "type": "string",
        "description": "Its path in the scratchpad, with / between folders, such as main.luau",
    });
    let tool = |name: &str, description: &str, properties: Value, required: &[&str]| {
        json!({
            "type": "function",
            "function": {
                "name": name,
                "description": description,
                "parameters": { "type": "object", "properties": properties, "required": required },
            },
        })
    };
    json!([
        tool(
            "list_files",
            "List the files in the scratchpad, saying which are open in the user's editor.",
            json!({}),
            &[],
        ),
        tool(
            "read_file",
            "Read a file in the scratchpad. A file open in the user's editor is read as they \
             have it, unsaved changes included.",
            json!({ "path": path }),
            &["path"],
        ),
        tool(
            "edit_file",
            "Replace text in a file. old_text must be copied exactly from the file as you last \
             read it, and appear in it once: include a nearby line or two to make it unique. A \
             file open in the user's editor takes the edit as unsaved changes.",
            json!({
                "path": path,
                "old_text": { "type": "string", "description": "The exact text to replace" },
                "new_text": { "type": "string", "description": "The text to put in its place" },
            }),
            &["path", "old_text", "new_text"],
        ),
        tool(
            "write_file",
            "Write a whole file: make a new one, with any folders it needs, or replace all of \
             one. Prefer edit_file for changing part of a file.",
            json!({
                "path": path,
                "text": { "type": "string", "description": "Everything the file is to hold" },
            }),
            &["path", "text"],
        ),
        tool(
            "run_script",
            "Save a script and run it, as the user's Run button does, and say what Output \
             showed: what it printed and returned, or why it failed. A script that returns \
             function(app) ... end starts running as an extension, or loads again if it was.",
            json!({ "path": path }),
            &["path"],
        ),
    ])
}

/// `path` as a path in the scratchpad that a tool may use: relative, with `/` between names,
/// and never `..`. Writing is kept out of hidden files and folders, such as `.scratchetti`.
pub fn checked(path: &str, writing: bool) -> Result<String, String> {
    let path = path.trim().replace('\\', "/");
    let path = path.trim_start_matches("./");
    if path.is_empty() {
        return Err("The path is empty.".into());
    }
    if path.starts_with('/') || path.contains(':') {
        return Err(format!(
            "{path} isn't a path in the scratchpad: give it relative to the scratchpad's folder."
        ));
    }
    for name in path.split('/') {
        if name.is_empty() || name == "." || name == ".." {
            return Err(format!("{path} isn't a path in the scratchpad."));
        }
        if writing && name.starts_with('.') {
            return Err(format!(
                "{path} is kept by Scratchetti, so it can't be written."
            ));
        }
    }
    Ok(path.to_owned())
}

/// The byte where character `index` of `text` starts, or its length.
fn byte_of(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(byte, _)| byte)
}

impl Workspace<'_> {
    /// Calls the tool `name` with `arguments`, the JSON the model wrote.
    pub fn call(&mut self, name: &str, arguments: &str) -> Outcome {
        let arguments: Value = match serde_json::from_str(arguments.trim()) {
            Ok(Value::Object(object)) => Value::Object(object),
            Ok(_) if arguments.trim().is_empty() => json!({}),
            Ok(_) => {
                return Outcome::failed(
                    format!("Called {name} wrongly"),
                    format!("The arguments for {name} have to be a JSON object."),
                );
            }
            Err(err) => {
                return Outcome::failed(
                    format!("Called {name} wrongly"),
                    format!("The arguments for {name} aren't valid JSON: {err}"),
                );
            }
        };
        let text = |key: &str| {
            arguments[key]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{name} needs \"{key}\", a string."))
        };
        let outcome = match name {
            "list_files" => Ok(self.list_files()),
            "read_file" => text("path").map(|path| self.read_file(&path)),
            "edit_file" => match (text("path"), text("old_text"), text("new_text")) {
                (Ok(path), Ok(old), Ok(new)) => Ok(self.edit_file(&path, &old, &new)),
                (Err(why), ..) | (_, Err(why), _) | (.., Err(why)) => Err(why),
            },
            "write_file" => match (text("path"), text("text")) {
                (Ok(path), Ok(contents)) => Ok(self.write_file(&path, &contents)),
                (Err(why), _) | (_, Err(why)) => Err(why),
            },
            "run_script" => text("path").map(|path| self.run_script(&path)),
            name => {
                return Outcome::failed(
                    format!("Called {name}, which there isn't"),
                    format!(
                        "There's no tool {name}: use list_files, read_file, edit_file, \
                         write_file or run_script."
                    ),
                );
            }
        };
        outcome.unwrap_or_else(|why| Outcome::failed(format!("Called {name} wrongly"), why))
    }

    /// What the person has in front of them, to tell the model with each message.
    pub fn context(&self) -> String {
        let scripts = self.scripts.scripts();
        let mut said = match self.scripts.script() {
            Some(shown) => {
                let unsaved = if shown.is_dirty() {
                    ", with unsaved changes"
                } else {
                    ""
                };
                format!("The user is looking at {}{unsaved}.", shown.path)
            }
            None => "The user has no script open.".to_owned(),
        };
        let shown = self.scripts.script().map(|script| script.path.as_str());
        let others: Vec<&str> = scripts
            .iter()
            .map(|script| script.path.as_str())
            .filter(|path| Some(*path) != shown)
            .collect();
        if !others.is_empty() {
            said.push_str(&format!(" Also open: {}.", others.join(", ")));
        }
        let extensions = self.host.extensions();
        let running: Vec<&str> = extensions
            .iter()
            .filter(|extension| extension.error().is_none())
            .map(|extension| extension.path.as_str())
            .collect();
        let failed: Vec<&str> = extensions
            .iter()
            .filter(|extension| extension.error().is_some())
            .map(|extension| extension.path.as_str())
            .collect();
        if !running.is_empty() {
            said.push_str(&format!(" Extensions running: {}.", running.join(", ")));
        }
        if !failed.is_empty() {
            said.push_str(&format!(" Extensions failed: {}.", failed.join(", ")));
        }
        format!("[{said}]")
    }

    fn open_index(&self, path: &str) -> Option<usize> {
        self.scripts
            .scripts()
            .iter()
            .position(|script| script.path == path)
    }

    /// The text of the file at `path`: the editor's if it's open, else what's on disk, with its
    /// lines ended by `\n`.
    fn text(&self, path: &str) -> Result<String, String> {
        if let Some(index) = self.open_index(path) {
            return Ok(self.scripts.scripts()[index].text.clone());
        }
        let file = self.folder.join(path);
        if file.is_dir() {
            return Err(format!("{path} is a folder."));
        }
        let size = fs::metadata(&file).map(|meta| meta.len()).unwrap_or(0);
        if size > MAX_READ as u64 {
            return Err(format!("{path} is too big to read: {size} bytes."));
        }
        fs::read_to_string(&file)
            .map(|text| text.replace("\r\n", "\n"))
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => format!("There's no file {path}."),
                std::io::ErrorKind::InvalidData => format!("{path} isn't text."),
                _ => format!("{path} couldn't be read: {err}"),
            })
    }

    /// Replaces the characters `range` of the file at `path` with `with`: in the editor, if it's
    /// open there, or on disk. Returns whether it went to the editor.
    fn replace(&mut self, path: &str, range: Range<usize>, with: &str) -> Result<bool, String> {
        if self.scripts.edit(path, range.clone(), with) {
            return Ok(true);
        }
        let file = self.folder.join(path);
        let raw = fs::read_to_string(&file).map_err(|err| format!("{path}: {err}"))?;
        let crlf = raw.contains("\r\n");
        let mut text = raw.replace("\r\n", "\n");
        let (start, end) = (byte_of(&text, range.start), byte_of(&text, range.end));
        text.replace_range(start..end, with);
        self.write(path, &text, crlf)?;
        Ok(false)
    }

    /// Writes `text` to the file at `path`, ending its lines with `\r\n` if `crlf`, and loads
    /// again what depends on it.
    fn write(&mut self, path: &str, text: &str, crlf: bool) -> Result<(), String> {
        let file = self.folder.join(path);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(|err| format!("{path}: {err}"))?;
        }
        let text = if crlf {
            text.replace('\n', "\r\n")
        } else {
            text.to_owned()
        };
        fs::write(&file, text).map_err(|err| format!("{path}: {err}"))?;
        self.after_writing();
        Ok(())
    }

    fn after_writing(&mut self) {
        self.project.rescan();
        self.scripts.rescan();
        self.host.check_files(self.ctx);
    }

    fn list_files(&self) -> Outcome {
        let mut files = Vec::new();
        list(self.folder, "", 0, &mut files);
        let shown = files.len().min(MAX_FILES);
        let mut result = String::new();
        for path in &files[..shown] {
            result.push_str(path);
            if let Some(index) = self.open_index(path) {
                if self.scripts.scripts()[index].is_dirty() {
                    result.push_str(" (open in the editor, with unsaved changes)");
                } else {
                    result.push_str(" (open in the editor)");
                }
            }
            result.push('\n');
        }
        if files.len() > shown {
            result.push_str(&format!("...and {} more\n", files.len() - shown));
        }
        if files.is_empty() {
            result.push_str("The scratchpad has no files.\n");
        }
        result.push_str(&format!(
            "The extension API's types and docs are in {}.",
            workspace::TYPES
        ));
        Outcome {
            result,
            summary: "Listed the files".into(),
            failed: false,
            path: None,
            change: None,
            detail: None,
        }
    }

    fn read_file(&self, path: &str) -> Outcome {
        let path = match checked(path, false) {
            Ok(path) => path,
            Err(why) => return Outcome::failed(format!("Couldn't read {path}"), why),
        };
        match self.text(&path) {
            Ok(text) => Outcome {
                result: if text.is_empty() {
                    format!("{path} is empty.")
                } else {
                    text
                },
                summary: format!("Read {path}"),
                failed: false,
                path: Some(path.clone()),
                change: None,
                detail: None,
            },
            Err(why) => Outcome::failed(format!("Couldn't read {path}"), why).about(&path),
        }
    }

    fn edit_file(&mut self, path: &str, old: &str, new: &str) -> Outcome {
        let failed = |why: String| Outcome::failed(format!("Couldn't edit {path}"), why);
        let path = match checked(path, true) {
            Ok(path) => path,
            Err(why) => return failed(why),
        };
        let text = match self.text(&path) {
            Ok(text) => text,
            Err(why) => return failed(why).about(&path),
        };
        if old.is_empty() {
            return failed(
                "old_text is empty: give text from the file to replace, or write the whole \
                 file with write_file."
                    .into(),
            )
            .about(&path);
        }
        if old == new {
            return failed("old_text and new_text are the same, so nothing would change.".into())
                .about(&path);
        }
        match text.matches(old).count() {
            0 => {
                return failed(format!(
                    "old_text isn't in {path}. Read it again: the user may have changed it, or \
                     the text differs in its spaces or indentation."
                ))
                .about(&path);
            }
            1 => {}
            times => {
                return failed(format!(
                    "old_text appears {times} times in {path}: include more of the lines \
                     around it, so it appears once."
                ))
                .about(&path);
            }
        }
        let byte = text.find(old).expect("counted");
        let at = text[..byte].chars().count();
        let range = at..at + old.chars().count();
        match self.replace(&path, range, new) {
            Ok(unsaved) => Outcome {
                result: if unsaved {
                    format!("Edited {path}, which is open in the user's editor, unsaved.")
                } else {
                    format!("Edited {path}.")
                },
                summary: format!("Edited {path}"),
                failed: false,
                path: Some(path.clone()),
                change: Some(Change {
                    path,
                    before: Some(old.to_owned()),
                    after: new.to_owned(),
                    at,
                    unsaved,
                }),
                detail: None,
            },
            Err(why) => failed(why),
        }
    }

    fn write_file(&mut self, path: &str, contents: &str) -> Outcome {
        let failed = |why: String| Outcome::failed(format!("Couldn't write {path}"), why);
        let path = match checked(path, true) {
            Ok(path) => path,
            Err(why) => return failed(why),
        };
        let file = self.folder.join(&path);
        if file.is_dir() {
            return failed(format!("{path} is a folder."));
        }
        let open = self.open_index(&path).is_some();
        let before = if open || file.exists() {
            match self.text(&path) {
                Ok(text) => Some(text),
                Err(why) => return failed(why),
            }
        } else {
            None
        };
        let written = match &before {
            Some(before) if before == contents => {
                return failed(format!(
                    "{path} holds that already, so nothing would change."
                ));
            }
            Some(before) => self.replace(&path, 0..before.chars().count(), contents),
            None => self.write(&path, contents, false).map(|()| false),
        };
        match written {
            Ok(unsaved) => {
                let made = before.is_none();
                Outcome {
                    result: format!("Wrote {path}."),
                    summary: if made {
                        format!("Made {path}")
                    } else {
                        format!("Wrote {path}")
                    },
                    failed: false,
                    path: Some(path.clone()),
                    change: Some(Change {
                        path,
                        before,
                        after: contents.to_owned(),
                        at: 0,
                        unsaved,
                    }),
                    detail: None,
                }
            }
            Err(why) => failed(why),
        }
    }

    fn run_script(&mut self, path: &str) -> Outcome {
        let failed = |why: String| Outcome::failed(format!("Couldn't run {path}"), why);
        let path = match checked(path, false) {
            Ok(path) => path,
            Err(why) => return failed(why),
        };
        if !self.folder.join(&path).is_file() {
            return failed(format!("There's no script {path}."));
        }
        // What's been said already isn't the run's.
        self.take_said();
        let before = self.output.lines().len();
        let last = self.output.lines().back().map(|line| line.text.clone());
        if let Some(index) = self.open_index(&path)
            && self.scripts.scripts()[index].is_dirty()
        {
            let (level, message) = self.scripts.save(index);
            self.output.push(level, message);
            self.project.rescan();
        }
        // Saving it may have loaded it again already, as an extension running.
        let reloaded = self.host.check_files(self.ctx);
        if !reloaded.contains(&path) {
            self.output
                .push(Level::Info, format!("▶ {path} (run by the assistant)"));
            self.host.run(self.ctx, &path);
        }
        self.take_said();

        let lines = self.output.lines();
        let new = if lines.len() > before {
            lines.len() - before
        } else {
            // Output was full, and dropped as many as it took: find where its last line was.
            let at = last.and_then(|last| lines.iter().rposition(|line| line.text == last));
            at.map_or(0, |at| lines.len() - at - 1)
        };
        let said: Vec<String> = lines
            .iter()
            .skip(lines.len() - new)
            .map(|line| match line.level {
                Level::Error => format!("[error] {}", line.text),
                Level::Warning => format!("[warning] {}", line.text),
                Level::Info => line.text.clone(),
            })
            .collect();
        let mut said = said.join("\n");
        if said.chars().count() > MAX_OUTPUT {
            let skip = said.chars().count() - MAX_OUTPUT;
            said = format!("...{}", said.chars().skip(skip).collect::<String>());
        }
        let failed_run = self
            .host
            .extension(&path)
            .is_some_and(|extension| extension.error().is_some())
            || lines
                .iter()
                .skip(lines.len() - new)
                .any(|line| line.level == Level::Error);
        let status = match self.host.extension(&path) {
            Some(extension) if extension.error().is_none() => "\nIt's running as an extension now.",
            Some(_) => "\nIt's an extension, and it failed.",
            None => "",
        };
        Outcome {
            result: if said.is_empty() {
                format!("Ran {path}. Output showed nothing.{status}")
            } else {
                format!("Ran {path}. Output showed:\n{said}{status}")
            },
            summary: if failed_run {
                format!("Ran {path}, which failed")
            } else {
                format!("Ran {path}")
            },
            failed: failed_run,
            path: Some(path),
            change: None,
            detail: (!said.is_empty()).then_some(said),
        }
    }

    /// Moves what the editor and extensions have said into Output, as the app does each frame.
    fn take_said(&mut self) {
        self.output.take_logged();
        for (level, message) in self.scripts.take_messages() {
            self.output.push(level, message);
        }
        for (level, message) in self.host.take_messages() {
            self.output.push(level, message);
        }
    }

    /// Undoes `change`, if what it put in is still there to take out.
    pub fn undo(&mut self, change: &Change) -> Result<(), String> {
        let path = &change.path;
        let text = self.text(path)?;
        let Some(before) = &change.before else {
            // It made the file, which goes, unless it's been changed since.
            if text != change.after {
                return Err(format!(
                    "{path} has changed since the assistant made it, so it's left as it is."
                ));
            }
            if let Some(index) = self.open_index(path) {
                self.scripts.close(index);
            }
            fs::remove_file(self.folder.join(path)).map_err(|err| format!("{path}: {err}"))?;
            self.after_writing();
            return Ok(());
        };
        let length = change.after.chars().count();
        let in_place = text[byte_of(&text, change.at)..].starts_with(&change.after);
        let at = if in_place {
            change.at
        } else if !change.after.is_empty() && text.matches(&change.after).count() == 1 {
            let byte = text.find(&change.after).expect("counted");
            text[..byte].chars().count()
        } else {
            return Err(format!(
                "What the assistant wrote in {path} has changed since, so its edit can't be \
                 undone."
            ));
        };
        self.replace(path, at..at + length, before).map(|_| ())
    }
}

/// Adds the paths of the files in `folder`, which is `prefix` in the scratchpad, to `files`,
/// leaving out hidden ones, sorted.
fn list(folder: &Path, prefix: &str, depth: usize, files: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || files.len() > MAX_FILES {
            continue;
        }
        let path = format!("{prefix}{name}");
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && depth < workspace::MAX_DEPTH => {
                list(&entry.path(), &format!("{path}/"), depth + 1, files);
            }
            Ok(kind) if kind.is_file() => files.push(path),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_keep_to_the_scratchpad() {
        assert_eq!(checked("./lib/util.luau", true).unwrap(), "lib/util.luau");
        assert_eq!(checked("lib\\util.luau", false).unwrap(), "lib/util.luau");
        for path in [
            "",
            "/etc/passwd",
            "../outside.luau",
            "a/../../b.luau",
            "C:/x.luau",
        ] {
            assert!(checked(path, false).is_err(), "{path}");
        }
        // The API's types can be read, but nothing hidden written.
        assert!(checked(workspace::TYPES, false).is_ok());
        assert!(checked(workspace::TYPES, true).is_err());
        assert!(checked(".luaurc", true).is_err());
    }

    #[test]
    fn every_tool_is_described() {
        let names: Vec<String> = definitions()
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                "list_files",
                "read_file",
                "edit_file",
                "write_file",
                "run_script"
            ]
        );
    }
}
