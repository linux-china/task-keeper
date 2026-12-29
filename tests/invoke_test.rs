//! `invoke` installed by `uv tool install` is in `~/.local/bin`, which may not be in PATH
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// A fake `invoke` in the directory: it lists the task `hello`, or prints its label and arguments.
fn install_invoke(bin_dir: &Path, label: &str) {
    std::fs::create_dir_all(bin_dir).unwrap();
    let path = bin_dir.join("invoke");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = --list ]; then
  echo '{{"name": "tasks", "help": null, "tasks": [{{"name": "hello", "help": "from {label}"}}]}}'
else
  echo "{label}: $*"
fi
"#
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Run tk with the directory as project and home. `~/.local/bin` is not in PATH, but `fake-bin` is.
fn run_tk(dir: &Path, args: &[&str]) -> (Output, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.join("fake-bin").display()))
        .env("MY_FAKE_SECRET", "secret-value")
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output, text)
}

/// Tasks are listed and executed by the `invoke` with the label.
fn assert_invoke_is_used(dir: &Path, label: &str) {
    std::fs::write(dir.join("tasks.py"), "").unwrap();
    let (output, text) = run_tk(dir, &["--list"]);
    assert!(output.status.success(), "{text}");
    assert!(text.contains(&format!("from {label}")), "{text}");
    assert!(!text.contains("secret-value"), "{text}");
    let (output, text) = run_tk(dir, &["hello", "--name", "tk"]);
    assert!(output.status.success(), "{text}");
    assert!(text.contains(&format!("{label}: hello --name tk")), "{text}");
}

#[test]
fn test_invoke_only_in_uv_tool_dir() {
    let dir = tempfile::tempdir().unwrap();
    install_invoke(&dir.path().join(".local/bin"), "uv-invoke");
    assert_invoke_is_used(dir.path(), "uv-invoke");
}

#[test]
fn test_invoke_only_in_path() {
    let dir = tempfile::tempdir().unwrap();
    install_invoke(&dir.path().join("fake-bin"), "path-invoke");
    assert_invoke_is_used(dir.path(), "path-invoke");
}

#[test]
fn test_same_invoke_lists_and_runs_tasks() {
    let dir = tempfile::tempdir().unwrap();
    install_invoke(&dir.path().join(".local/bin"), "uv-invoke");
    install_invoke(&dir.path().join("fake-bin"), "path-invoke");
    assert_invoke_is_used(dir.path(), "uv-invoke");
}
