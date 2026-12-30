//! Dependencies and npm scripts of `.vscode/tasks.json`
#![cfg(unix)]

mod common;

use common::{interrupt, INTERRUPTED, SERVER};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Create a directory with the tasks, and a fake `npm` which prints its arguments and working directory.
fn create_project(tasks: serde_json::Value) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".vscode")).unwrap();
    let tasks_json = serde_json::json!({"version": "2.0.0", "tasks": tasks});
    std::fs::write(dir.path().join(".vscode/tasks.json"), tasks_json.to_string()).unwrap();
    std::fs::create_dir(dir.path().join("fake")).unwrap();
    let npm = dir.path().join("fake/npm");
    std::fs::write(&npm, "#!/bin/sh\necho npm \"$@\" in \"$(basename \"$PWD\")\"\n").unwrap();
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// Command with `tk` and the fake `npm` in PATH
fn command(dir: &Path, program: &str) -> Command {
    let tk_dir = Path::new(env!("CARGO_BIN_EXE_tk")).parent().unwrap();
    let mut command = Command::new(program);
    command
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:{}:/usr/bin:/bin", dir.join("fake").display(), tk_dir.display()))
        // the tests may be run by tk with notifications enabled
        .env_remove("TK_TASK_ID")
        .env_remove("TK_REPORTED_TASK_ID")
        .env_remove("S3_BUCKET")
        .env_remove("NATS_URL")
        .stdin(Stdio::null());
    command
}

fn run(dir: &Path, args: &[&str]) -> Output {
    command(dir, env!("CARGO_BIN_EXE_tk"))
        .args(["-r", "vscode"])
        .args(args)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

/// Shell command which succeeds only if `other` is started before it ends.
fn meet(name: &str, other: &str) -> String {
    format!(
        "touch {name}; for i in $(seq 500); do [ -e {other} ] && echo {name} && exit 0; sleep 0.02; done; exit 9"
    )
}

#[test]
fn test_dependencies_run_before_the_task() {
    let project = create_project(serde_json::json!([
        // no `type`, and the directory is created by a dependency
        {"label": "build", "command": "cat code.txt", "options": {"cwd": "out"}, "dependsOn": ["gen", "lint"],
            "dependsOrder": "sequence"},
        {"label": "gen", "type": "shell", "command": "echo CODE > out/code.txt", "dependsOn": "mkdir"},
        {"label": "lint", "type": "shell", "command": "echo LINT", "dependsOn": ["mkdir"]},
        {"label": "mkdir", "type": "process", "command": "mkdir", "args": [{"value": "out", "quoting": "strong"}]}
    ]));
    let output = run(project.path(), &["build"]);
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(
        stdout(&output),
        "[tk] execute build from vscode\n\
         [tk] execute mkdir from vscode\n\
         [tk] execute gen from vscode\n\
         [tk] execute lint from vscode\nLINT\n\
         CODE\n"
    );
}

#[test]
fn test_dependencies_run_in_parallel_by_default() {
    let project = create_project(serde_json::json!([
        {"label": "dev", "dependsOn": ["server", "client"]},
        {"label": "server", "type": "shell", "command": meet("server", "client"), "dependsOn": ["setup"]},
        {"label": "client", "type": "shell", "command": meet("client", "server"), "dependsOn": ["setup"]},
        {"label": "setup", "type": "shell", "command": "sleep 0.1; echo setup >> setup.txt"}
    ]));
    let output = run(project.path(), &["dev"]);
    assert!(output.status.success(), "{:?}", output);
    // shared dependency is executed only once
    assert_eq!(std::fs::read_to_string(project.path().join("setup.txt")).unwrap(), "setup\n");
}

#[test]
fn test_failed_dependency_stops_the_task() {
    let project = create_project(serde_json::json!([
        {"label": "sequence", "type": "shell", "command": "touch built", "dependsOn": ["fail", "next"],
            "dependsOrder": "sequence"},
        {"label": "parallel", "type": "shell", "command": "touch built", "dependsOn": ["fail", "slow"]},
        {"label": "invalid", "type": "shell", "command": "touch built", "dependsOn": ["no-dir"]},
        {"label": "fail", "type": "shell", "command": "exit 3"},
        {"label": "next", "type": "shell", "command": "touch next"},
        {"label": "slow", "type": "shell", "command": "sleep 0.2; touch slow"},
        {"label": "no-dir", "type": "shell", "command": "echo", "options": {"cwd": "no-dir"}}
    ]));
    let dir = project.path();
    let output = run(dir, &["sequence"]);
    assert_eq!(output.status.code(), Some(3), "{:?}", output);
    assert!(stderr(&output).contains("dependency fail failed with exit code 3"), "{:?}", output);
    assert!(!dir.join("next").exists());
    // other dependencies are not interrupted
    let output = run(dir, &["parallel"]);
    assert_eq!(output.status.code(), Some(3), "{:?}", output);
    assert!(dir.join("slow").exists());
    let output = run(dir, &["invalid"]);
    assert_eq!(output.status.code(), Some(1), "{:?}", output);
    assert!(stderr(&output).contains("no-dir' does not exist"), "{:?}", output);
    assert!(!dir.join("built").exists());
}

#[test]
fn test_ctrl_c_stops_the_task() {
    for (task, code, message) in [
        ("task", 130, INTERRUPTED),
        ("sequence", 130, INTERRUPTED),
        // the dependency `after server` is not finished
        ("parallel", 130, INTERRUPTED),
        // nothing is skipped, so the exit code is that of the last dependency
        ("last", 0, ""),
    ] {
        let project = create_project(serde_json::json!([
            {"label": "task", "type": "shell", "command": "touch executed", "dependsOn": ["server"]},
            {"label": "sequence", "dependsOn": ["server", "next"], "dependsOrder": "sequence"},
            {"label": "parallel", "dependsOn": ["other", "after server"]},
            {"label": "last", "dependsOn": ["other", "server"], "dependsOrder": "sequence"},
            {"label": "after server", "type": "shell", "command": "touch executed", "dependsOn": ["server"]},
            {"label": "server", "type": "shell", "command": SERVER},
            {"label": "next", "type": "shell", "command": "touch executed"},
            {"label": "other", "type": "shell", "command": "echo other"}
        ]));
        let dir = project.path();
        let output = interrupt(dir, command(dir, env!("CARGO_BIN_EXE_tk")).args(["-r", "vscode", task]));
        assert_eq!(output.status.code(), Some(code), "{task}: {output:?}");
        assert_eq!(stderr(&output), message, "{task}");
        assert!(!dir.join("executed").exists(), "{task}: {output:?}");
        assert!(!stdout(&output).contains("execute next"), "{task}: {output:?}");
    }
}

#[test]
fn test_nothing_is_executed_if_dependencies_are_invalid() {
    let project = create_project(serde_json::json!([
        {"label": "cycle", "type": "shell", "command": "touch executed", "dependsOn": ["first", "back"]},
        {"label": "back", "type": "shell", "command": "touch executed", "dependsOn": ["cycle"]},
        {"label": "missing", "type": "shell", "command": "touch executed", "dependsOn": ["first", "typo"]},
        {"label": "variable", "type": "shell", "command": "echo ${file}", "dependsOn": ["first"]},
        {"label": "first", "type": "shell", "command": "touch executed"}
    ]));
    for (name, message) in [
        ("cycle", "cycle -> back -> cycle"),
        ("missing", "dependency 'typo' of vscode task 'missing' is not found"),
        ("variable", "${file}"),
    ] {
        let output = run(project.path(), &[name]);
        assert_eq!(output.status.code(), Some(1), "{:?}", output);
        assert!(stderr(&output).contains(message), "{:?}", output);
        assert!(!project.path().join("executed").exists(), "{}", name);
    }
}

#[test]
fn test_npm_scripts() {
    let project = create_project(serde_json::json!([
        {"type": "npm", "script": "build", "path": "web"},
        {"label": "setup", "type": "npm", "script": "install"},
        {"label": "all", "dependsOn": ["setup", "npm: lint", "npm: build - web"], "dependsOrder": "sequence"}
    ]));
    let dir = project.path();
    std::fs::write(dir.join("package.json"), r#"{"scripts": {"lint": "eslint"}}"#).unwrap();
    std::fs::create_dir(dir.join("web")).unwrap();
    let root = dir.file_name().unwrap().to_str().unwrap();
    let output = run(dir, &["npm: build - web"]);
    assert_eq!(stdout(&output), "[tk] execute npm: build - web from vscode\nnpm run build in web\n");
    let output = run(dir, &["all"]);
    assert!(output.status.success(), "{:?}", output);
    let lines: Vec<String> = stdout(&output)
        .lines()
        .filter(|line| line.starts_with("npm "))
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines,
        [
            format!("npm install in {root}"),
            format!("npm run lint in {root}"),
            "npm run build in web".to_owned()
        ]
    );
}

#[test]
fn test_list_with_unsupported_task() {
    let project = create_project(serde_json::json!([
        {"label": "all", "dependsOn": ["a"]},
        {"label": "a", "command": "echo a"},
        {"label": "bad", "command": "echo", "args": [1]},
        {"type": "npm", "script": "build"}
    ]));
    let output = run(project.path(), &["--list", "--json"]);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let names: Vec<&str> = json["runners"][0]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["all", "a", "npm: build"]);
    assert_eq!(stderr(&output).matches("task 'bad' of .vscode/tasks.json is ignored").count(), 1, "{:?}", output);
}

#[test]
fn test_parallel_dependencies_with_closed_stdout() {
    let project = create_project(serde_json::json!([
        {"label": "all", "type": "shell", "command": "touch all", "dependsOn": ["a", "b"]},
        {"label": "a", "type": "shell", "command": "sleep 0.1; touch a", "dependsOn": ["c", "d"]},
        {"label": "b", "type": "shell", "command": "touch b"},
        {"label": "c", "type": "shell", "command": "sleep 0.2"},
        {"label": "d", "type": "shell", "command": "true"}
    ]));
    // the reader exits after the first line, while the dependencies are running
    let output = command(project.path(), "sh")
        .args(["-c", "tk -v -r vscode all | head -1"])
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{:?}", output);
    for name in ["a", "b"] {
        assert!(project.path().join(name).exists(), "{} {:?}", name, output);
    }
}
