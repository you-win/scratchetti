//! The example scripts agree with the extension API's types, as luau-lsp checks them: in strict
//! mode, as they ask, against the engine's definitions, as the editor checks scripts.

use std::{path::Path, process::Command};

use scratchetti::workspace;
use wingine_editor::lsp;

#[test]
fn the_examples_type_check_against_the_extension_api() {
    let program = lsp::program();
    if Command::new(&program).arg("--version").output().is_err() {
        eprintln!("skipped: {} isn't installed", program.display());
        return;
    }
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("scratchpads")
        .join("type_check");
    let _ = std::fs::remove_dir_all(&folder);
    workspace::prepare(&folder).unwrap();
    let (definitions, luaurc) = lsp::support_files().unwrap();
    let mut files: Vec<&str> = workspace::EXAMPLES.iter().map(|(name, _)| *name).collect();
    files.push(workspace::TYPES);

    let output = Command::new(&program)
        .current_dir(&folder)
        .arg("analyze")
        .arg(format!("--definitions=@wingine={}", definitions.display()))
        .arg(format!("--base-luaurc={}", luaurc.display()))
        .args(&files)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
