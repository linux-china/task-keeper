//! `task.sh` is executed without arguments to list tasks, only if it follows the convention of tk
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn create_project(script: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let task_sh = dir.path().join("task.sh");
    std::fs::write(&task_sh, script).unwrap();
    std::fs::set_permissions(&task_sh, std::fs::Permissions::from_mode(0o755)).unwrap();
    // another runner that doesn't require any command
    std::fs::write(dir.path().join("Procfile"), "hello: echo hello from procfile\n").unwrap();
    dir
}

fn run_tk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn test_unrelated_script_is_not_executed() {
    // `commands:` in a comment is never printed
    let dir = create_project("#!/bin/sh\n# commands: deploy\ntouch deployed\n");
    for args in [&["--list"][..], &["--summary"], &["hello"], &["-r", "procfile", "hello"]] {
        let output = run_tk(dir.path(), args);
        assert!(output.status.success(), "{args:?} {output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("hello"), "{args:?} {output:?}");
        assert!(!dir.path().join("deployed").exists(), "{args:?}");
    }
}

#[test]
fn test_tasks_are_listed_and_executed() {
    // names are only available after the script is executed
    let script = "#!/bin/sh\nnames='start stop'\n[ -n \"$1\" ] && echo \"run $1\" || echo \"commands: $names\"\n";
    let dir = create_project(script);
    let output = run_tk(dir.path(), &["--summary"]);
    let summary = String::from_utf8_lossy(&output.stdout);
    assert!(summary.contains("start") && summary.contains("stop"), "{output:?}");
    let output = run_tk(dir.path(), &["stop"]);
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("run stop"), "{output:?}");
}
