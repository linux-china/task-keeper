//! The command to list tasks fails, such as for an invalid task file, and the reason is displayed.
//! Exit codes and outputs of the stubs are those of the real tools.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const GRUNT_HELP: &str = "Grunt: The JavaScript Task Runner (v1.6.3)\n\nAvailable tasks\n(no tasks found)\n\n";
const MAKE_DATABASE: &str = "# GNU Make 4.3\n# Files\n";
/// Not supported by the parser of tk, so tasks are listed by `make`
const MAKEFILE: &str = "hello\n\techo hi\nfoo bar\n";

fn write_script(path: &Path, stdout: &str, stderr: &str, exit_code: i32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let script = format!("#!/bin/sh\ncat <<'END'\n{stdout}\nEND\ncat >&2 <<'END'\n{stderr}\nEND\nexit {exit_code}\n");
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A project with the task file, the stub of the command, and another runner without any command.
fn create_project(files: &[(&str, &str)], command: &str, stdout: &str, stderr: &str, exit_code: i32) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (file, content) in files {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    std::fs::write(dir.path().join("Procfile"), "hello: echo hello from procfile\n").unwrap();
    write_script(&dir.path().join(command), stdout, stderr, exit_code);
    dir
}

fn run_tk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.join("fake-bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn list_tasks(dir: &Path) -> String {
    let output = run_tk(dir, &["--list"]);
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn test_reason_is_displayed() {
    let rake = "rake aborted!\nSyntaxError: Rakefile:2: syntax error, unexpected end-of-input";
    let just = "error: expected '*', but found '='\n ——▶ justfile:1:5";
    let grunt = format!("Loading \"Gruntfile.js\" tasks...ERROR\n>> SyntaxError: Unexpected end of input\n{GRUNT_HELP}");
    let xtask = &[("Cargo.toml", ""), ("xtask/main.rs", "")][..];
    let xtask_go = &[("go.mod", ""), ("xtask/main.go", "")][..];
    // task files, command, stdout, stderr, exit code, and the expected reason
    let cases = [
        (&[("Rakefile", "")][..], "rake", "", rake, 1, rake),
        (&[("justfile", "")], "just", "", just, 1, just),
        (&[("jakefile.js", "")], "jake", "", "jake aborted.", 1, "jake aborted."),
        (&[("gulpfile.js", "")], "gulp", "", "SyntaxError: gulp", 1, "SyntaxError: gulp"),
        (&[("Gruntfile.js", "")], "grunt", &grunt, "", 0, ">> SyntaxError: Unexpected end of input"),
        (&[("Gruntfile.js", "")], "grunt", "grunt hasn't been installed locally", "", 0, "grunt hasn't been installed"),
        (&[("tasks.py", "")], "invoke", "", "No module named 'nope'", 1, "No module named 'nope'"),
        (&[("Taskfile.yml", "")], "go-task", "", "err: \x1b[33mtasks\x1b[0m: bad", 102, "err: tasks: bad"),
        (&[("Argcfile.sh", "")], "argc", "", "syntax error at line 2", 1, "syntax error at line 2"),
        (&[("nurfile", "")], "nur", "", "x Unclosed delimiter.", 1, "x Unclosed delimiter."),
        (&[("Makefile", MAKEFILE)], "make", MAKE_DATABASE, "Makefile:1: *** missing separator.", 2, "*** missing separator."),
        (xtask, "cargo", "", "error: no such command: `xtask`", 101, "error: no such command: `xtask`"),
        (xtask_go, "go", "", "undefined: foo", 1, "undefined: foo"),
    ];
    for (files, command, stdout, stderr, exit_code, reason) in cases {
        let dir = create_project(files, &format!("fake-bin/{command}"), stdout, stderr, exit_code);
        let text = list_tasks(dir.path());
        assert!(text.contains("TK-100503: failed to list tasks by "), "{command}: {text}");
        assert!(text.contains(reason), "{command}: {text}");
        assert_eq!(text.contains(&format!(", exit code {exit_code}:")), exit_code != 0, "{command}: {text}");
        // other runners are still available
        assert!(text.contains("procfile: Procfile"), "{command}: {text}");
        let output = run_tk(dir.path(), &["hello"]);
        assert!(output.status.success(), "{command}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("hello from procfile"), "{command}: {output:?}");
        // and machine-readable outputs are not changed
        let output = run_tk(dir.path(), &["--summary"]);
        assert_eq!(String::from_utf8_lossy(&output.stdout), "hello\n", "{command}");
        let output = run_tk(dir.path(), &["--list", "--json"]);
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap();
    }
}

#[test]
fn test_non_zero_exit_code_is_not_always_a_failure() {
    let xtask = &[("Cargo.toml", ""), ("xtask/main.rs", "")][..];
    let xtask_go = &[("go.mod", ""), ("xtask/main.go", "")][..];
    // task files, command, stdout, stderr, exit code, and the expected task
    let cases = [
        // `make -q`: the default target is not up to date, or its prerequisite is missing
        (&[("Makefile", MAKEFILE)][..], "fake-bin/make", "build:\n", "", 1, "build"),
        (&[("Makefile", MAKEFILE)], "fake-bin/make", "build:\n", "No rule to make target 'x'", 2, "build"),
        (&[("Makefile", MAKEFILE)], "fake-bin/make", MAKE_DATABASE, "", 1, ""),
        (&[("Taskfile.yml", "")], "fake-bin/go-task", "task: No tasks available", "", 1, ""),
        (&[("Gruntfile.js", "")], "fake-bin/grunt", GRUNT_HELP, "", 0, ""),
        // usage of scripts
        (&[], "task.sh", "commands: build", "", 1, "build"),
        (xtask, "fake-bin/cargo", "Tasks:\n  build  Build it", "", 1, "build"),
        (xtask_go, "fake-bin/go", "Tasks:\n  build  Build it", "exit status 1", 1, "build"),
    ];
    for (files, command, stdout, stderr, exit_code, task) in cases {
        let dir = create_project(files, command, stdout, stderr, exit_code);
        let text = list_tasks(dir.path());
        assert!(!text.contains("[tk]"), "{command}: {text}");
        let output = run_tk(dir.path(), &["--summary"]);
        let summary = [task, "hello"].join(" ");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), summary.trim(), "{command}");
    }
}

#[test]
fn test_task_shell_without_tasks() {
    let dir = create_project(&[], "task.sh", "", "commands: syntax error", 2);
    let text = list_tasks(dir.path());
    assert!(text.contains("failed to list tasks by \"./task.sh\", exit code 2:\ncommands: syntax error"), "{text}");
}

/// Gulp prints nothing if it's not installed in the project
#[test]
fn test_failure_without_output() {
    let dir = create_project(&[("gulpfile.js", "")], "fake-bin/gulp", "", "", 1);
    let text = list_tasks(dir.path());
    assert!(text.contains("\"--tasks-simple\", exit code 1\n"), "{text}");
}
