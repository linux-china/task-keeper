//! The reader of stdout exits early, such as `tk --list | head -1`
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const SIGPIPE: i32 = 13;

/// Run the command in the directory, and nobody reads its stdout.
fn run_with_closed_stdout(command: &mut Command, dir: &Path) -> Output {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    command
        .current_dir(dir)
        .env("HOME", dir)
        .env_remove("TK_TASK_ID")
        // the tests may be run by tk with notifications enabled
        .env_remove("TK_REPORTED_TASK_ID")
        .env_remove("S3_BUCKET")
        .env_remove("NATS_URL")
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

fn assert_killed_by_sigpipe(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.signal(), Some(SIGPIPE), "{:?} {}", output.status, stderr);
    assert!(stderr.is_empty(), "{}", stderr);
}

#[test]
fn test_exit_silently() {
    let dir = tempfile::tempdir().unwrap();
    let tk = env!("CARGO_BIN_EXE_tk");
    let sq = env!("CARGO_BIN_EXE_sq");
    assert_killed_by_sigpipe(&run_with_closed_stdout(Command::new(tk).arg("--list"), dir.path()));
    assert_killed_by_sigpipe(&run_with_closed_stdout(
        Command::new(sq).args(["completion", "zsh"]),
        dir.path(),
    ));
}

#[test]
fn test_intercepted_process_finishes() {
    let dir = tempfile::tempdir().unwrap();
    // the last line has no line break, and it should not be written again when tk exits
    let script = "seq 1 100000; printf end; echo finished >&2; exit 3";
    let mut command = Command::new("env");
    // set by env, because TK_TASK_ID of the test process is removed
    command.args(["TK_TASK_ID=1", env!("CARGO_BIN_EXE_tk"), "--", "sh", "-c", script]);
    let output = run_with_closed_stdout(&mut command, dir.path());
    assert_eq!(output.status.code(), Some(3), "{:?}", output);
    assert_eq!(String::from_utf8_lossy(&output.stderr), "finished\n");
}

#[test]
fn test_background_process_prints_when_tk_exits() {
    let dir = tempfile::tempdir().unwrap();
    // output of `yes` is still printed after the task is finished, and it should not terminate tk
    let mut command = Command::new("env");
    command.args(["TK_TASK_ID=1", env!("CARGO_BIN_EXE_tk"), "--", "sh", "-c", "yes & exit 3"]);
    let output = run_with_closed_stdout(&mut command, dir.path());
    assert_eq!(output.status.code(), Some(3), "{:?}", output);
}

#[test]
fn test_stdin_closed_by_process() {
    let dir = tempfile::tempdir().unwrap();
    // `node` exits before reading the code block, which is larger than the pipe buffer
    let node = dir.path().join("node");
    std::fs::write(&node, "#!/bin/sh\nexit 3\n").unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
    let code = "console.log('hello');\n".repeat(20_000);
    std::fs::write(
        dir.path().join("README.md"),
        format!("# Demo\n\n```javascript {{#hello .node}}\n{}```\n", code),
    )
    .unwrap();
    let path = format!("{}:{}", dir.path().display(), std::env::var("PATH").unwrap());
    let output = Command::new(env!("CARGO_BIN_EXE_tk"))
        .arg("hello")
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("PATH", path)
        .env_remove("TK_TASK_ID")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3), "{:?}", output);
}
