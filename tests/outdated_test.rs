//! `tk outdated` runs all package managers, because some of them exit with 1 if there are outdated dependencies
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A project with npm, Cargo and Bundler, which are executed in this order. Scripts are those of the stubs.
fn create_project(npm: &str, cargo: &str, bundle: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"scripts": {"test": "true"}}"#).unwrap();
    std::fs::write(root.join("Cargo.toml"), "").unwrap();
    std::fs::write(root.join("Gemfile"), "").unwrap();
    std::fs::write(root.join("Procfile"), "hello: echo hello from procfile\n").unwrap();
    std::fs::create_dir(root.join("fake-bin")).unwrap();
    for (name, script) in [("npm", npm), ("cargo", cargo), ("bundle", bundle)] {
        // a script starting with `#!` is used as it is
        let script = if script.starts_with("#!") {
            script.to_owned()
        } else {
            format!("#!/bin/sh\necho {name} \"$@\" >> commands.log\n{script}\n")
        };
        let path = root.join("fake-bin").join(name);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

fn tk(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    command
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.join("fake-bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null());
    command
}

/// Commands executed by the stubs
fn executed(dir: &Path) -> Vec<String> {
    let log = std::fs::read_to_string(dir.join("commands.log")).unwrap_or_default();
    log.lines().map(str::to_owned).collect()
}

/// Run tk, and return its exit code, the executed commands and stderr.
fn run_tk(dir: &Path, args: &[&str]) -> (i32, Vec<String>, String) {
    let output = tk(dir, args).output().unwrap();
    (output.status.code().unwrap(), executed(dir), String::from_utf8(output.stderr).unwrap())
}

const ALL: [&str; 3] = ["npm outdated", "cargo outdated", "bundle outdated"];

#[test]
fn test_all_managers_are_executed() {
    // scripts of npm, cargo and bundle, and the exit code of tk, which is that of the first failure
    for (scripts, exit_code, failures) in [
        (["exit 0", "exit 0", "exit 0"], 0, vec![]),
        (["exit 1", "exit 0", "exit 0"], 1, vec!["npm exited with code 1"]),
        (["exit 0", "exit 0", "exit 1"], 1, vec!["bundle exited with code 1"]),
        (["exit 1", "exit 101", "exit 0"], 1, vec!["npm exited with code 1", "cargo exited with code 101"]),
        (["exit 0", "exit 101", "exit 1"], 101, vec!["cargo exited with code 101", "bundle exited with code 1"]),
    ] {
        let dir = create_project(scripts[0], scripts[1], scripts[2]);
        let (code, commands, stderr) = run_tk(dir.path(), &["outdated"]);
        assert_eq!(code, exit_code, "{scripts:?}: {stderr}");
        assert_eq!(commands, ALL, "{scripts:?}: {stderr}");
        let mut expected: Vec<String> =
            failures.iter().map(|failure| format!("[tk] outdated from {failure}")).collect();
        if exit_code != 0 {
            expected.push(format!("[tk] task outdated failed with exit code {exit_code}"));
        }
        assert_eq!(stderr.lines().collect::<Vec<_>>(), expected, "{scripts:?}");
    }
}

#[test]
fn test_manager_that_fails_to_start() {
    let dir = create_project("#!/no-such-interpreter\n", "exit 0", "exit 0");
    let (code, commands, stderr) = run_tk(dir.path(), &["outdated"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(commands, ALL[1..], "{stderr}");
    let reason = r#"TK-100500: failed to run tasks: "npm" "outdated": No such file or directory (os error 2)"#;
    assert_eq!(stderr, format!("[tk] outdated from npm: {reason}\n{reason}\n"));
}

#[test]
fn test_only_manager() {
    let dir = create_project("exit 1", "exit 0", "exit 0");
    let (code, commands, stderr) = run_tk(dir.path(), &["-r", "npm", "outdated"]);
    assert_eq!((code, commands), (1, vec![ALL[0].to_owned()]), "{stderr}");
    assert_eq!(stderr, "[tk] task outdated failed with exit code 1\n");
}

#[test]
fn test_tasks_after_outdated() {
    for (npm, exit_code) in [("exit 0", 0), ("exit 1", 1)] {
        let dir = create_project(npm, "exit 0", "exit 0");
        let output = tk(dir.path(), &["outdated", "hello"]).output().unwrap();
        assert_eq!(output.status.code(), Some(exit_code), "{output:?}");
        assert_eq!(executed(dir.path()), ALL, "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout.contains("hello from procfile"), exit_code == 0, "{output:?}");
    }
}

#[test]
fn test_other_tasks_stop_at_the_first_failure() {
    let dir = create_project("exit 1", "exit 0", "exit 0");
    let (code, commands, stderr) = run_tk(dir.path(), &["test"]);
    assert_eq!((code, commands), (1, vec!["npm run test".to_owned()]), "{stderr}");
}

#[test]
fn test_ctrl_c_stops_all_managers() {
    // the exit code doesn't tell that npm is interrupted
    let dir = create_project("trap 'exit 1' INT\ntouch started\nwhile :; do sleep 0.05; done", "exit 0", "exit 0");
    // the terminal sends SIGINT to tk and npm, which are in the same process group
    let mut child = tk(dir.path(), &["outdated"]).process_group(0).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !dir.path().join("started").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let group = format!("-{}", child.id());
    assert!(Command::new("kill").args(["-INT", "--", &group]).status().unwrap().success());
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = Command::new("kill").args(["-KILL", "--", &group]).status();
            panic!("tk is not stopped by Ctrl+C");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(executed(dir.path()), ALL[..1]);
    // that of npm, or of tk itself if it handles Ctrl+C after npm exited
    let exit_code = child.wait().unwrap().code();
    assert!(matches!(exit_code, Some(1 | 130)), "{exit_code:?}");
}

/// Ctrl+C is a key for interactive commands, such as `npm-check -u`, and tk gets no signal
#[test]
fn test_interactive_command_is_cancelled() {
    for npm in ["exit 130", "kill -INT $$"] {
        let dir = create_project(npm, "exit 0", "exit 0");
        let (code, commands, stderr) = run_tk(dir.path(), &["outdated"]);
        assert_eq!((code, commands), (130, vec![ALL[0].to_owned()]), "{npm}: {stderr}");
    }
}
