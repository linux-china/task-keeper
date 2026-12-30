//! Commands installed in the project, such as `node_modules/.bin/gulp`, are used to list tasks and
//! to diagnose, not only to run tasks
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Runners installed in the project: runner, directory, task file, its content, command and its
/// output to list tasks
const RUNNERS: &[(&str, &str, &str, &str, &str, &str)] = &[
    ("gulp", "node_modules/.bin", "gulpfile.js", "", "gulp", "hello"),
    ("grunt", "node_modules/.bin", "Gruntfile.js", "", "grunt", "Available tasks\n  hello  Say hi\n"),
    ("jake", "node_modules/.bin", "jakefile.js", "", "jake", "jake hello  # Say hi"),
    ("poe", ".venv/bin", "pyproject.toml", "[tool.poe.tasks]\nhello = 'echo hi'\n", "poe", ""),
    (
        "invoke",
        "venv/bin",
        "tasks.py",
        "",
        "invoke",
        r#"{"name": "tasks", "help": null, "tasks": [{"name": "hello", "help": "Say hi"}]}"#,
    ),
    ("composer", "vendor/bin", "composer.json", r#"{"scripts": {"hello": "echo hi"}}"#, "composer", ""),
    ("rake", "bin", "Rakefile", "", "rake", "rake hello  # Say hi"),
    ("just", ".bin", "justfile", "", "just", r#"{"recipes": {"hello": {"name": "hello"}}}"#),
];

/// A command that prints its label to stderr and the output to stdout.
fn install_command(path: &Path, label: &str, output: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let script = format!("#!/bin/sh\necho 'executed: {label}' >&2\ncat <<'END'\n{output}\nEND\n");
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Run tk with the directory as project and home, and `fake-bin` for commands installed globally.
fn run_tk(dir: &Path, args: &[&str]) -> (Output, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.join("fake-bin").display()))
        .env_remove("NVM_DIR")
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    (output, stdout)
}

/// Names of tasks from `tk --list --json`
fn json_task_names(stdout: &str, runner: &str) -> Vec<String> {
    let json: serde_json::Value = serde_json::from_str(stdout).unwrap();
    json["runners"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["name"] == runner)
        .flat_map(|item| item["tasks"].as_array().unwrap())
        .map(|task| task["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn test_commands_in_project_are_available() {
    for (runner, bin_dir, file, content, command, tasks) in RUNNERS {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(file), content).unwrap();

        // not installed: no task, and it's reported
        let (_, stdout) = run_tk(root, &["--doctor"]);
        assert!(stdout.contains(&format!("{command}(")), "{runner}: {stdout}");
        assert!(stdout.contains("command not available"), "{runner}: {stdout}");

        install_command(&root.join(bin_dir).join(command), command, tasks);
        for args in [&[][..], &["--list"]] {
            let (output, stdout) = run_tk(root, args);
            assert!(output.status.success(), "{runner} {args:?}: {output:?}");
            assert!(stdout.contains("-- hello"), "{runner} {args:?}: {stdout}");
            assert!(!stdout.contains("not available"), "{runner} {args:?}: {stdout}");
        }
        let (_, stdout) = run_tk(root, &["--summary"]);
        assert_eq!(stdout.trim(), "hello", "{runner}");
        let (_, stdout) = run_tk(root, &["--list", "--json"]);
        assert_eq!(json_task_names(&stdout, runner), ["hello"], "{runner}: {stdout}");
        let (_, stdout) = run_tk(root, &["--doctor"]);
        assert!(stdout.contains("no problems found"), "{runner}: {stdout}");
        // the listed task can be executed
        let (output, _) = run_tk(root, &["-r", runner, "hello"]);
        assert!(output.status.success(), "{runner}: {output:?}");
    }
}

/// The command in the project is preferred to the global one, both to list and to run tasks.
#[test]
fn test_same_command_lists_and_runs_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("gulpfile.js"), "").unwrap();
    install_command(&root.join("fake-bin/gulp"), "global gulp", "from-global");
    let (_, stdout) = run_tk(root, &["--summary"]);
    assert_eq!(stdout.trim(), "from-global");
    install_command(&root.join("node_modules/.bin/gulp"), "local gulp", "from-local");
    let (_, stdout) = run_tk(root, &["--summary"]);
    assert_eq!(stdout.trim(), "from-local");
    let (output, _) = run_tk(root, &["from-local"]);
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("executed: local gulp"), "{output:?}");
}

/// Commands of the project take precedence over those of the language version to run tasks.
#[test]
fn test_project_takes_precedence_over_language_version() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let node_bin = root.join(".nvm/versions/node/v20.10.0/bin");
    std::fs::write(root.join(".node-version"), "20.10.0").unwrap();
    install_command(&node_bin.join("node"), "node", "v20.10.0");
    install_command(&node_bin.join("gulp"), "gulp of Node.js", "");
    install_command(&root.join("node_modules/.bin/gulp"), "local gulp", "");
    let (output, _) = run_tk(root, &["--", "gulp"]);
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("executed: local gulp"), "{output:?}");
    // Node.js of the version is in PATH, otherwise the precedence above is not tested
    let (output, _) = run_tk(root, &["--", "node"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("executed: node"), "{output:?}");
}

/// There are no tasks in a deleted directory, but tk should not panic.
#[test]
fn test_deleted_current_dir() {
    for (args, exit_code) in [
        ("", 0),
        ("--list", 0),
        ("--list --json", 0),
        ("--summary", 0),
        ("--doctor", 0),
        ("-- true", 0),
        ("hello", 1),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let script = format!("rmdir \"$PWD\" && exec '{}' {args}", env!("CARGO_BIN_EXE_tk"));
        let output = Command::new("sh")
            .args(["-c", &script])
            .current_dir(dir.path())
            .env("HOME", "/nonexistent")
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(exit_code), "{args}: {output:?}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"), "{args}: {output:?}");
    }
}
