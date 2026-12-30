//! `cwd`, `shell` and variables of `.zed/tasks.json`
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Create a project whose path contains a space, with `where.sh` in the root directory and in `sub`,
/// which prints its directory and arguments.
fn create_project(tasks: serde_json::Value) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("my project");
    std::fs::create_dir_all(root.join(".zed")).unwrap();
    std::fs::create_dir(root.join("sub")).unwrap();
    std::fs::write(root.join(".zed/tasks.json"), tasks.to_string()).unwrap();
    for name in ["root", "sub"] {
        let script = root.join(if name == "root" { "" } else { name }).join("where.sh");
        std::fs::write(&script, format!("#!/bin/sh\necho {} \"$#\" \"$@\"\n", name)).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    (dir, root)
}

fn command(root: &Path, task: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    command
        .args(["-r", "zed", task])
        .current_dir(root)
        .env("HOME", root.join("sub"))
        // the tests may be run by tk with notifications enabled
        .env_remove("TK_TASK_ID")
        .env_remove("TK_REPORTED_TASK_ID")
        .env_remove("S3_BUCKET")
        .env_remove("NATS_URL")
        // or by a Zed task
        .env_remove("ZED_FILE")
        .env_remove("ZED_DIRNAME")
        .stdin(Stdio::null());
    command
}

/// Output of the task, without the line printed by tk
fn task_output(output: &Output, task: &str) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let title = format!("[tk] execute {} from zed\n", task);
    stdout.strip_prefix(&title).unwrap_or_else(|| panic!("{:?}", output)).to_owned()
}

#[test]
fn test_cwd() {
    let (_dir, root) = create_project(serde_json::json!([
        {"label": "default", "command": "pwd"},
        {"label": "relative", "command": "pwd", "cwd": "sub"},
        {"label": "variable", "command": "pwd", "cwd": "$ZED_WORKTREE_ROOT/sub"},
        {"label": "home", "command": "pwd", "cwd": "~"},
        {"label": "shell", "command": "pwd && true", "cwd": "sub"},
        {"label": "args", "command": "sh", "args": ["-c", "pwd"], "cwd": "sub"},
        {"label": "builtin", "command": "exec", "args": ["pwd"], "cwd": "sub"}
    ]));
    let sub = root.join("sub");
    for (task, dir) in [
        ("default", &root),
        ("relative", &sub),
        ("variable", &sub),
        ("home", &sub),
        ("shell", &sub),
        ("args", &sub),
        ("builtin", &sub),
    ] {
        let output = command(&root, task).output().unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert_eq!(task_output(&output, task), format!("{}\n", dir.display()), "{}", task);
    }
}

#[test]
fn test_program_is_relative_to_cwd() {
    let (_dir, root) = create_project(serde_json::json!([
        {"label": "command", "command": "./where.sh a", "cwd": "sub"},
        {"label": "args", "command": "./where.sh", "args": ["a  b"], "cwd": "sub"},
        {"label": "root", "command": "$ZED_WORKTREE_ROOT/where.sh", "args": ["a  b"], "cwd": "sub"}
    ]));
    let check = |expected: [(&str, &str); 3]| {
        for (task, expected) in expected {
            let output = command(&root, task).output().unwrap();
            assert!(output.status.success(), "{:?}", output);
            assert_eq!(task_output(&output, task), expected, "{}", task);
        }
    };
    let expected = [("command", "sub 1 a\n"), ("args", "sub 1 a  b\n"), ("root", "root 1 a  b\n")];
    check(expected);
    // even if it's not in the directory of tk
    std::fs::rename(root.join("where.sh"), root.join("moved.sh")).unwrap();
    check([expected[0], expected[1], expected[0]]);
}

#[test]
fn test_missing_cwd() {
    let (_dir, root) = create_project(serde_json::json!([
        {"label": "missing", "command": "touch executed", "cwd": "no-such-dir"}
    ]));
    let output = command(&root, "missing").output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{:?}", output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no-such-dir' of zed task 'missing' does not exist"), "{}", stderr);
    assert!(!root.join("executed").exists());
}

#[test]
fn test_shell() {
    let bash = serde_json::json!({"program": "bash"});
    let login = serde_json::json!({"with_arguments": {"program": "bash", "args": ["--login"]}});
    let (_dir, root) = create_project(serde_json::json!([
        {"label": "bash", "command": "[[ abc == a* ]] && echo $GREETING", "shell": bash, "env": {"GREETING": "hi"}},
        {"label": "args", "command": "printf", "args": ["%s,", "a b", "$HOME"], "shell": bash},
        {"label": "program", "command": "$ZED_WORKTREE_ROOT/where.sh", "args": ["a  b"], "shell": bash, "cwd": "sub"},
        // a function of `.bash_profile` in the home directory
        {"label": "login", "command": "greet", "args": ["$HOME"], "shell": login},
        {"label": "system", "command": "echo $0", "shell": "system"},
        {"label": "missing", "command": "echo hi", "shell": {"program": "tk-no-such-shell"}},
        {"label": "invalid", "command": "echo hi", "shell": "bash"}
    ]));
    std::fs::write(root.join("sub/.bash_profile"), "greet() { echo hello \"$#\" \"$@\"; }\n").unwrap();
    for (task, args, expected) in [
        ("bash", &[][..], "hi\n"),
        ("args", &[], "a b,$HOME,"),
        ("program", &[], "root 1 a  b\n"),
        ("program", &["-", "it's"], "root 2 a  b it's\n"),
        ("login", &[], "hello 1 $HOME\n"),
        ("login", &["-", "x y"], "hello 2 $HOME x y\n"),
        ("system", &[], "sh\n"),
    ] {
        let output = command(&root, task).args(args).output().unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert_eq!(task_output(&output, task), expected, "{} {:?}", task, args);
    }
    for (task, message) in [
        ("missing", "tk-no-such-shell"),
        ("invalid", "task 'invalid' of .zed/tasks.json is ignored: "),
    ] {
        let output = command(&root, task).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{:?}", output);
        assert!(String::from_utf8_lossy(&output.stderr).contains(message), "{:?}", output);
    }
}

#[test]
fn test_worktree_root() {
    let (_dir, root) = create_project(serde_json::json!([
        {"label": "command", "command": "echo \"$ZED_WORKTREE_ROOT/a\""},
        {"label": "args", "command": "echo", "args": ["${ZED_WORKTREE_ROOT}/a"]},
        {"label": "env", "command": "sh", "args": ["-c", "echo $OUT"], "env": {"OUT": "$ZED_WORKTREE_ROOT/a"}},
        // for scripts, which are not visible to tk
        {"label": "script", "command": "printenv ZED_WORKTREE_ROOT"}
    ]));
    for (task, suffix) in [("command", "/a"), ("args", "/a"), ("env", "/a"), ("script", "")] {
        let output = command(&root, task).output().unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert_eq!(task_output(&output, task), format!("{}{}\n", root.display(), suffix), "{}", task);
    }
}

#[test]
fn test_variables_of_editor() {
    let (_dir, root) = create_project(serde_json::json!([
        {"label": "command", "command": "touch executed; echo $ZED_DIRNAME/out"},
        {"label": "args", "command": "echo", "args": ["$ZED_DIRNAME/out"]},
        {"label": "default", "command": "echo ${ZED_DIRNAME:src}/out"}
    ]));
    for task in ["command", "args"] {
        for value in [None, Some("")] {
            let output = command(&root, task).envs(value.map(|value| ("ZED_DIRNAME", value))).output().unwrap();
            assert_eq!(output.status.code(), Some(1), "{:?}", output);
            assert_eq!(task_output(&output, task), "");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(&format!("zed task '{}': variable ZED_DIRNAME", task)), "{}", stderr);
        }
    }
    assert!(!root.join("executed").exists());
    let output = command(&root, "default").output().unwrap();
    assert_eq!(task_output(&output, "default"), "src/out\n");
    // set by Zed if tk is executed by a Zed task
    for task in ["command", "args", "default"] {
        let output = command(&root, task).env("ZED_DIRNAME", "/project/lib").output().unwrap();
        assert_eq!(task_output(&output, task), "/project/lib/out\n", "{}", task);
    }
}

#[test]
fn test_invalid_task_does_not_affect_others() {
    let (_dir, root) = create_project(serde_json::json!([
        {"label": "invalid", "command": "echo", "args": "x"},
        {"label": "valid", "command": "echo hello"}
    ]));
    let warning = "[tk] Warning: task 'invalid' of .zed/tasks.json is ignored: ";
    let output = command(&root, "valid").output().unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(task_output(&output, "valid"), "hello\n");
    // only once, although the file is parsed to find the task and to run it
    assert_eq!(String::from_utf8_lossy(&output.stderr).matches(warning).count(), 1, "{:?}", output);
    let output = command(&root, "--list").output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("valid") && !stdout.contains("invalid"), "{}", stdout);
    // the reason is displayed if the invalid one is executed
    let output = command(&root, "invalid").output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{:?}", output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(warning) && stderr.contains("no tasks found: invalid"), "{}", stderr);
}
