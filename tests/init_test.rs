//! Create task files by `tk --init`
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Runners, their task files, and whether the files are executable
const TASK_FILES: &[(&str, &[&str], bool)] = &[
    ("shell", &["task.sh"], true),
    ("make", &["Makefile"], false),
    ("just", &["justfile"], true),
    ("jbang", &["jbang-catalog.json"], false),
    ("vscode", &[".vscode/tasks.json"], false),
    ("pipenv", &["Pipfile"], false),
    ("deno", &["deno.json", "import_map.json"], false),
    ("argc", &["Argcfile.sh"], true),
    ("nur", &["nurfile"], false),
];

fn init(dir: &Path, runner: &str) -> Output {
    run(Command::new(env!("CARGO_BIN_EXE_tk")).args(["--init", runner]).current_dir(dir))
}

fn run(command: &mut Command) -> Output {
    command.env_remove("CLICOLOR_FORCE").stdin(Stdio::null()).output().unwrap()
}

fn assert_created(output: &Output, message: &str) {
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{message}\n"));
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// The reason is displayed on stderr, and tk doesn't panic, whose exit code is 101.
fn assert_failed(output: &Output, message: &str) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.starts_with(&format!("[tk] {message}")), "{stderr}");
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
}

#[test]
fn test_create() {
    for (runner, files, executable) in TASK_FILES {
        let dir = tempfile::tempdir().unwrap();
        assert_created(&init(dir.path(), runner), &format!("{} created", files.join(" and ")));
        for file in *files {
            let metadata = dir.path().join(file).metadata().unwrap();
            assert!(metadata.len() > 0, "{file}");
            assert_eq!(metadata.permissions().mode() & 0o100 != 0, *executable, "{file}");
        }
    }
}

#[test]
fn test_existing_files_are_kept() {
    for (runner, files, _) in TASK_FILES {
        let dir = tempfile::tempdir().unwrap();
        for file in *files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "mine").unwrap();
        }
        let verb = if files.len() == 1 { "exists" } else { "exist" };
        assert_failed(&init(dir.path(), runner), &format!("{} already {verb}\n", files.join(" and ")));
        for file in *files {
            let path = dir.path().join(file);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine", "{file}");
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o111, 0, "{file}");
        }
    }
}

/// Nothing is created if only one of the files exists
#[test]
fn test_one_of_files_exists() {
    for (existing, other) in [("deno.json", "import_map.json"), ("import_map.json", "deno.json")] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(existing), "mine").unwrap();
        assert_failed(&init(dir.path(), "deno"), &format!("{existing} already exists\n"));
        assert_eq!(std::fs::read_to_string(dir.path().join(existing)).unwrap(), "mine");
        assert!(!dir.path().join(other).exists());
    }
    // the target is not created by a broken symbolic link
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("missing.json", dir.path().join("import_map.json")).unwrap();
    assert_failed(&init(dir.path(), "deno"), "import_map.json already exists\n");
    assert!(!dir.path().join("deno.json").exists());
    assert!(!dir.path().join("missing.json").exists());
}

#[test]
fn test_vscode_directory_exists() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".vscode")).unwrap();
    std::fs::write(dir.path().join(".vscode/settings.json"), "mine").unwrap();
    assert_created(&init(dir.path(), "vscode"), ".vscode/tasks.json created");
    assert_eq!(std::fs::read_to_string(dir.path().join(".vscode/settings.json")).unwrap(), "mine");
}

#[test]
fn test_file_cannot_be_created() {
    // not a directory
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".vscode"), "mine").unwrap();
    assert_failed(&init(dir.path(), "vscode"), "failed to create .vscode/tasks.json: ");
    assert_eq!(std::fs::read_to_string(dir.path().join(".vscode")).unwrap(), "mine");

    // The current directory is deleted. Permissions of a read-only directory don't matter to root.
    for (runner, files, _) in TASK_FILES {
        let deleted = dir.path().join(runner);
        std::fs::create_dir(&deleted).unwrap();
        let mut shell = Command::new("sh");
        shell.args(["-c", r#"rmdir "$PWD" && exec "$0" --init "$1""#, env!("CARGO_BIN_EXE_tk"), runner]);
        assert_failed(&run(shell.current_dir(&deleted)), &format!("failed to create {}: ", files[0]));
    }
}

#[test]
fn test_template_of_justfile() {
    for (project_file, recipe) in [("Cargo.toml", "cargo clippy"), ("build.zig", "zig build"), ("uv.lock", "uv ")] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(project_file), "").unwrap();
        assert_created(&init(dir.path(), "just"), "justfile created");
        let justfile = std::fs::read_to_string(dir.path().join("justfile")).unwrap();
        assert!(justfile.contains(recipe), "{justfile}");
    }
}
