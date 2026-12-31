//! Dependencies, options and npm scripts of `.vscode/tasks.json`
#![cfg(unix)]

mod common;

use common::{interrupt, INTERRUPTED, SERVER};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Create a directory with the tasks, and a fake `npm` which prints its arguments and working directory.
fn create_project(tasks: serde_json::Value) -> tempfile::TempDir {
    create_project_with_options(serde_json::json!({}), tasks)
}

fn create_project_with_options(options: serde_json::Value, tasks: serde_json::Value) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".vscode")).unwrap();
    let tasks_json = serde_json::json!({"version": "2.0.0", "options": options, "tasks": tasks});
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

/// `command` was executed as a program, so `cargo test` of rust-analyzer ran `/usr/bin/test --all`, which succeeds.
#[test]
fn test_cargo_tasks() {
    let project = create_project(serde_json::json!([
        {"label": "rust: cargo build", "type": "cargo", "command": "build", "problemMatcher": ["$rustc"]},
        {"label": "rust: cargo test", "type": "cargo", "command": "test", "args": ["--all"], "env": {"NAME": "env"}},
        {"label": "all", "type": "shell", "command": "echo done", "dependsOn": ["rust: cargo build"]}
    ]));
    let dir = project.path();
    let cargo = dir.join("fake/cargo");
    std::fs::write(&cargo, "#!/bin/sh\necho cargo \"$@\" $NAME\n").unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (args, expected) in [
        (&["rust: cargo build"][..], "cargo build\n"),
        (&["rust: cargo test"], "cargo test --all env\n"),
        (&["rust: cargo test", "-", "a b"], "cargo test --all a b env\n"),
        (&["all"], "[tk] execute rust: cargo build from vscode\ncargo build\ndone\n"),
    ] {
        assert_eq!(task_output(&run(dir, args)), expected, "{args:?}");
    }
}

/// It's unknown whether `command` is a program, and the package manager should not be used instead.
#[test]
fn test_unsupported_type_is_refused() {
    let project = create_project(serde_json::json!([
        {"label": "build", "type": "unknown", "command": "touch", "args": ["executed"]},
        {"label": "all", "dependsOn": ["first", "build"], "dependsOrder": "sequence"},
        {"label": "first", "type": "shell", "command": "touch executed"}
    ]));
    let dir = project.path();
    std::fs::write(dir.join("Cargo.toml"), "").unwrap();
    let cargo = dir.join("fake/cargo");
    std::fs::write(&cargo, "#!/bin/sh\ntouch executed\n").unwrap();
    std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(listed_names(&run(dir, &["--list", "--json"])), ["all", "first"]);
    for args in [&["build"][..], &["-r", "vscode", "build"], &["-r", "vscode", "all"]] {
        let output = command(dir, env!("CARGO_BIN_EXE_tk")).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        let message = "type 'unknown' of vscode task 'build' is not supported";
        assert!(stderr(&output).contains(message), "{args:?}: {output:?}");
        assert!(!dir.join("executed").exists(), "{args:?}: {output:?}");
    }
}

/// Task names in the output of `--list --json`
fn listed_names(output: &Output) -> Vec<String> {
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let tasks = json["runners"][0]["tasks"].as_array().unwrap();
    tasks.iter().map(|task| task["name"].as_str().unwrap().to_owned()).collect()
}

/// Output of the task, without the line printed by tk
fn task_output(output: &Output) -> String {
    assert!(output.status.success(), "{:?}", output);
    stdout(output).split_once('\n').unwrap().1.to_owned()
}

#[test]
fn test_global_options() {
    let project = create_project_with_options(
        serde_json::json!({"cwd": "web", "env": {"NAME": "global"}}),
        serde_json::json!([
            {"label": "default", "type": "shell", "command": "echo $NAME in $(basename \"$PWD\")"},
            {"label": "process", "command": "printenv", "args": ["NAME"]},
            {"label": "own", "type": "shell", "command": "echo $NAME in $(basename \"$PWD\")",
                "options": {"cwd": "${workspaceFolder}/api", "env": {"NAME": "own"}}},
            {"label": "npm", "type": "npm", "script": "build"}
        ]),
    );
    let dir = project.path();
    std::fs::create_dir(dir.join("web")).unwrap();
    std::fs::create_dir(dir.join("api")).unwrap();
    let root = dir.file_name().unwrap().to_str().unwrap();
    for (task, expected) in [
        ("default", "global in web"),
        ("process", "global"),
        ("own", "own in api"),
        ("npm", &format!("npm run build in {root}")),
    ] {
        assert_eq!(task_output(&run(dir, &[task])), format!("{expected}\n"), "{task}");
    }
}

#[test]
fn test_shell() {
    let bash = serde_json::json!({"shell": {"executable": "bash", "args": ["-c"]}});
    let project = create_project(serde_json::json!([
        {"label": "bash", "type": "shell", "command": "[[ abc == a* ]] && echo ok", "options": bash},
        {"label": "args", "type": "shell", "command": "printf", "args": ["%s,", "a b"], "options": bash},
        {"label": "variable", "type": "shell", "command": "echo hi",
            "options": {"shell": {"executable": "${workspaceFolder}/fake/shell", "args": ["${workspaceFolder}"]}}},
        {"label": "options", "type": "shell", "command": "echo $-", "options": {"shell": {"args": ["-e"]}}},
        // a script file, because there is no `-c`
        {"label": "script", "type": "shell", "command": "script.sh", "options": {"shell": {"executable": "bash"}}},
        {"label": "npm", "type": "npm", "script": "build",
            "options": {"shell": {"executable": "bash", "args": ["-c", "echo from bash; eval \"$0\""]}}},
        {"label": "missing", "type": "shell", "command": "echo hi",
            "options": {"shell": {"executable": "tk-no-such-shell", "args": ["-c"]}}},
        // the shell is not used
        {"label": "process", "command": "echo", "args": ["$HOME"],
            "options": {"shell": {"executable": "tk-no-such-shell"}}}
    ]));
    let dir = project.path();
    let shell = dir.join("fake/shell");
    std::fs::write(&shell, "#!/bin/sh\necho \"$(basename \"$1\"): $2\"\n").unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.join("script.sh"), "[[ a == a ]] && echo script\n").unwrap();
    let root = dir.file_name().unwrap().to_str().unwrap();
    for (args, expected) in [
        (&["bash"][..], "ok\n"),
        (&["args"], "a b,"),
        (&["args", "-", "it's $HOME"], "a b,it's $HOME,"),
        (&["variable"], &format!("{root}: echo hi\n")),
        (&["script"], "script\n"),
        (&["npm"], &format!("from bash\nnpm run build in {root}\n")),
        (&["process"], "$HOME\n"),
    ] {
        assert_eq!(task_output(&run(dir, args)), expected, "{args:?}");
    }
    assert!(task_output(&run(dir, &["options"])).contains('e'));
    // arguments are refused as for the default shell
    let output = run(dir, &["bash", "-", "x"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr(&output).contains("not supported"), "{output:?}");
    let output = run(dir, &["missing"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr(&output).contains("tk-no-such-shell"), "{output:?}");
}

/// VS Code takes `command` of a process as a single program.
#[test]
fn test_process_with_spaces_in_path() {
    let project = create_project(serde_json::json!([
        {"label": "process", "type": "process", "command": "${workspaceFolder}/my app/run", "args": ["a b"]},
        {"label": "default type", "command": "./my app/run"},
        {"label": "cppbuild", "type": "cppbuild", "command": "${workspaceFolder}/my app/run", "args": ["-g"]},
        {"label": "relative", "type": "process", "command": "../my app/run", "options": {"cwd": "fake"}},
        {"label": "quote", "type": "process", "command": "./it's my app/run"},
        {"label": "in PATH", "type": "process", "command": "my tool"},
        {"label": "npm", "type": "process", "command": "./my app/npm", "args": ["run", "build"]},
        // the program doesn't exist until the dependency is executed
        {"label": "built", "type": "process", "command": "./my out/run", "args": ["x"], "dependsOn": "build"},
        {"label": "build", "type": "shell", "command": "cp -r 'my app' 'my out'"},
        {"label": "not executable", "type": "process", "command": "./my app/data"},
        // command lines are still supported, even if a file has the same name
        {"label": "command line", "type": "process", "command": "echo hi", "args": ["a  b"]},
        {"label": "quoted path", "type": "process", "command": "'./my app/run' x"},
        {"label": "invalid", "type": "process", "command": "echo it's", "dependsOn": "build"}
    ]));
    let script = "#!/bin/sh\nprintf '%s' \"${0##*/}\"\nprintf '[%s]' \"$@\"\n";
    for (path, mode) in [
        ("my app/run", 0o755),
        ("my app/npm", 0o755),
        ("my app/data", 0o644),
        ("it's my app/run", 0o755),
        ("fake/my tool", 0o755),
        ("echo hi", 0o755),
    ] {
        let path = project.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    let run = |args: &[&str]| run(project.path(), args);
    for (args, expected) in [
        (&["process"][..], "run[a b]"),
        (&["process", "--name", "c d"], "run[a b][--name][c d]"),
        (&["default type"], "run[]"),
        (&["cppbuild"], "run[-g]"),
        (&["relative"], "run[]"),
        (&["quote"], "run[]"),
        (&["in PATH"], "my tool[]"),
        (&["npm", "--watch"], "npm[run][build][--][--watch]"),
        (&["command line", "-", "c"], "hi a  b c\n"),
        (&["quoted path", "-", "y"], "run[x][y]"),
    ] {
        let output = run(args);
        assert!(output.status.success(), "{:?} {:?}", args, output);
        assert_eq!(task_output(&output), expected, "{:?}", args);
    }

    let output = run(&["not executable"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).ends_with("\"./my app/data\": Permission denied (os error 13)\n"), "{:?}", output);
    // refused before the dependency is executed
    let output = run(&["invalid"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("invalid command line: 'echo it's'"), "{:?}", output);
    assert!(!project.path().join("my out").exists());

    let output = run(&["built"]);
    assert!(output.status.success(), "{:?}", output);
    assert!(task_output(&output).ends_with("run[x]"), "{:?}", output);
}

#[test]
fn test_hidden_task() {
    let project = create_project(serde_json::json!([
        {"label": "build", "type": "shell", "command": "echo build", "dependsOn": ["prepare"]},
        {"label": "prepare", "type": "shell", "command": "echo prepare", "hide": true},
        {"label": "shown", "type": "shell", "command": "echo shown", "hide": false}
    ]));
    let output = run(project.path(), &["--list"]);
    assert!(stdout(&output).contains("shown") && !stdout(&output).contains("prepare"), "{output:?}");
    assert_eq!(task_output(&run(project.path(), &["prepare"])), "prepare\n");
    assert!(task_output(&run(project.path(), &["build"])).ends_with("prepare\nbuild\n"));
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
    assert_eq!(listed_names(&output), ["all", "a", "npm: build"]);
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
