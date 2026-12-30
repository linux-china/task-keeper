//! Arguments after the task name, such as `tk hello --name x -- --verbose`, are passed to the task,
//! or refused before anything is executed, but never ignored.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Prints its name and arguments, such as `npm[run][build]`, and then its stdin, which is code of a task.
const FAKE_TOOL: &str = "#!/bin/sh\nprintf '%s' \"${0##*/}\"\nfor arg in \"$@\"; do printf '[%s]' \"$arg\"; done\n\
                         echo\ncat\n";

/// Create a project with the file and the fake tools.
fn create_project(file: &str, content: &str) -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    let path = project.path().join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
    std::fs::create_dir(project.path().join("bin")).unwrap();
    for name in ["ant", "amber", "bun", "deno", "jbang", "node", "npm", "server"] {
        let tool = project.path().join("bin").join(name);
        std::fs::write(&tool, FAKE_TOOL).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    project
}

/// Task names may contain arguments, or be arguments by mistake
#[test]
fn test_passwords_in_task_names_are_not_printed() {
    let project = create_project("Rakefile", "");
    let rake = project.path().join("bin/rake");
    let script = "#!/bin/sh\n[ \"$1\" = -AT ] && echo 'rake greet[url]  # Greet' && exit\nexit 3\n";
    std::fs::write(&rake, script).unwrap();
    std::fs::set_permissions(&rake, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (url, redacted) in [
        ("postgres://u:s3cret@h/db", "postgres://u:***@h/db"),
        ("mysql:u:s3cret@h/db", "mysql:u:***@h/db"),
    ] {
        let task = format!("greet[Bob,{url}]");
        let output = run(project.path(), "rake", &["-v", &task]);
        assert_eq!(output.status.code(), Some(3), "{:?}", output);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let task = format!("greet[Bob,{redacted}]");
        assert_eq!(
            stdout,
            format!("[tk] execute {task} from rake\n[tk] command line:  \"rake\" \"{task}\"\n")
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(stderr, format!("[tk] task {task} failed with exit code 3\n"));

        // without `-` before the argument
        let output = run(project.path(), "rake", &["greet", url]);
        assert_eq!(output.status.code(), Some(1), "{:?}", output);
        assert_eq!(String::from_utf8_lossy(&output.stderr), format!("[tk] no tasks found: {redacted}\n"));
    }
}

fn run(project: &Path, runner: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(["-r", runner])
        .args(args)
        .current_dir(project)
        .env("HOME", project)
        .env("PATH", format!("{}:/usr/bin:/bin", project.join("bin").display()))
        // the tests may be run by tk with notifications enabled
        .env_remove("TK_TASK_ID")
        .env_remove("TK_REPORTED_TASK_ID")
        .env_remove("S3_BUCKET")
        .env_remove("NATS_URL")
        .env_remove("PORT")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// Output of the task, without the line printed by tk
fn task_output(output: &Output) -> String {
    assert!(output.status.success(), "{:?}", output);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let (title, task_output) = stdout.split_once('\n').unwrap();
    assert!(title.contains("[tk] execute "), "{:?}", output);
    task_output.to_owned()
}

fn assert_refused(output: &Output, args: &str) {
    assert_eq!(output.status.code(), Some(1), "{:?}", output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(&format!("arguments {} are not supported by", args)), "{}", stderr);
}

/// `--name 'a  b'` are arguments of the task, and `--global` is after `--`.
const ARGS: [&str; 5] = ["--name", "a  b", "$HOME;*", "--", "--global"];

#[test]
fn test_vscode() {
    let project = create_project(
        ".vscode/tasks.json",
        r#"{"tasks": [
            {"label": "process", "type": "process", "command": "server", "args": ["x"]},
            {"label": "shell", "type": "shell", "command": "server", "args": ["$PWD"], "dependsOn": "dependency"},
            {"label": "command line", "type": "shell", "command": "PORT=1 server x"},
            {"label": "dependency", "command": "server dependency"},
            {"type": "npm", "script": "build"},
            {"label": "script", "type": "shell", "command": "touch executed | cat", "dependsOn": "touch"},
            {"label": "compound", "dependsOn": "touch"},
            {"label": "touch", "command": "touch executed"}
        ]}"#,
    );
    let run = |task: &str| run(project.path(), "vscode", &[&[task], &ARGS[..]].concat());
    assert_eq!(task_output(&run("process")), "server[x][--name][a  b][$HOME;*][--global]\n");
    assert_eq!(task_output(&run("command line")), "server[x][--name][a  b][$HOME;*][--global]\n");
    assert_eq!(task_output(&run("npm: build")), "npm[run][build][--][--name][a  b][$HOME;*][--global]\n");
    // not those of the dependency
    let root = project.path().canonicalize().unwrap();
    assert_eq!(
        task_output(&run("shell")),
        format!(
            "[tk] execute dependency from vscode\nserver[dependency]\nserver[{}][--name][a  b][$HOME;*][--global]\n",
            root.display()
        )
    );
    for task in ["script", "compound"] {
        assert_refused(&run(task), r#"["--name", "a  b", "$HOME;*", "--global"]"#);
        assert!(!project.path().join("executed").exists());
    }
}

#[test]
fn test_zed() {
    let project = create_project(
        ".zed/tasks.json",
        r#"[
            {"label": "args", "command": "server", "args": ["x"]},
            {"label": "command", "command": "server"},
            {"label": "command line", "command": "server x"},
            {"label": "command line with args", "command": "server x", "args": ["y z"]},
            {"label": "variable", "command": "PORT=1 server $ZED_WORKTREE_ROOT"},
            {"label": "npm", "command": "npm run build"},
            {"label": "npm args", "command": "npm", "args": ["run", "build"]},
            {"label": "script", "command": "touch executed && server"}
        ]"#,
    );
    let root = project.path().canonicalize().unwrap();
    let run = |task: &str| run(project.path(), "zed", &[&[task], &ARGS[..]].concat());
    for (task, command) in [
        ("args", "server[x]"),
        ("command", "server"),
        ("command line", "server[x]"),
        ("command line with args", "server[x][y z]"),
        ("variable", &format!("server[{}]", root.display())),
        ("npm", "npm[run][build][--]"),
        ("npm args", "npm[run][build][--]"),
    ] {
        let expected = format!("{}[--name][a  b][$HOME;*][--global]\n", command);
        assert_eq!(task_output(&run(task)), expected, "{}", task);
    }
    assert_refused(&run("script"), r#"["--name", "a  b", "$HOME;*", "--global"]"#);
    assert!(!project.path().join("executed").exists());
}

#[test]
fn test_procfile() {
    let project = create_project(
        "Procfile",
        "web: exec server --port $PORT\nplain: server x\nnpm: npm start\nscript: touch executed; server\n",
    );
    let run = |task: &str| run(project.path(), "procfile", &[&[task], &ARGS[..]].concat());
    for (task, command) in [("web", "server[--port][8000]"), ("plain", "server[x]"), ("npm", "npm[start][--]")] {
        let expected = format!("{}[--name][a  b][$HOME;*][--global]\n", command);
        assert_eq!(task_output(&run(task)), expected, "{}", task);
    }
    assert_refused(&run("script"), r#"["--name", "a  b", "$HOME;*", "--global"]"#);
    assert!(!project.path().join("executed").exists());
}

#[test]
fn test_markdown() {
    let blocks = [
        ("node", "```javascript {#node .node}"),
        ("deno", "```typescript {#deno .deno}"),
        ("bun", "```javascript {#bun .bun}"),
        ("java", "```java {#java}"),
        ("kotlin", "```kotlin {#kotlin}"),
    ];
    let readme = blocks.map(|(name, info)| format!("{}\ncode of {}\n```\n", info, name)).concat()
        + "```shell {#sh}\nprintf '[%s]' \"$-\" \"$@\"\n```\n"
        + "```bash {#bash}\n$ args=(\"$@\")\n$ [[ -n $BASH_VERSION ]] && printf '[%s]' \"$-\" \"${args[@]}\"\n```\n";
    let project = create_project("README.md", &readme);
    let run = |task: &str, args: &[&str]| run(project.path(), "markdown", &[&[task], args].concat());
    // `--global` is an option of the engine, and others are arguments of the code
    for (task, command) in [
        ("node", "node[--global][-]"),
        ("deno", "deno[run][--global][-]"),
        ("bun", "bun[run][--global][-]"),
        ("java", "jbang[run][--global][-]"),
    ] {
        let expected = format!("{}[--name][a  b][$HOME;*]\ncode of {}", command, task);
        assert_eq!(task_output(&run(task, &ARGS)), expected);
    }
    // the file is temporary
    let output = task_output(&run("kotlin", &ARGS));
    let file = output.strip_prefix("jbang[run][--global][").unwrap();
    assert!(file.ends_with(".kt][--name][a  b][$HOME;*]\n"), "{}", output);

    for shell in ["sh", "bash"] {
        let output = task_output(&run(shell, &["--name", "a  b", "--", "-u"]));
        let (flags, args) = output[1..].split_once(']').unwrap();
        assert!(flags.contains('e') && flags.contains('u'), "{}", output);
        assert_eq!(args, "[--name][a  b]");
    }
}

#[test]
fn test_amber() {
    let project = create_project("Amberfile", "pub fun hello(name: Text) {\n}\n");
    let output = task_output(&run(project.path(), "amber", &["hello", "-", "say \"{hi}\"", "--", "--global"]));
    assert!(output.starts_with("amber[eval][--global][import {hello} from "), "{}", output);
    assert!(output.ends_with("; hello(\"say \\\"\\{hi}\\\"\")]\n"), "{}", output);
}

#[test]
fn test_bun_shell() {
    let project = create_project("Taskfile.ts", "export async function hello() {\n}\n");
    let output = task_output(&run(project.path(), "bun-shell", &[&["hello"], &ARGS[..]].concat()));
    assert!(output.starts_with("bun[--global][--no-env-file][-e]["), "{}", output);
    assert!(output.ends_with("[0][hello][--name][a  b][$HOME;*]\n"), "{}", output);
}

/// Positional arguments are those of the task in brackets, because jake takes them as names of other tasks
#[test]
fn test_jake() {
    let project = create_project("jakefile.js", "");
    let jake = project.path().join("bin/jake");
    let list = "jake greet[name,greeting]  # Say hi\njake hello  # Fix #12\n";
    let script = format!("[ \"$1\" = --tasks ] && printf '{}' && exit\n", list);
    std::fs::write(&jake, FAKE_TOOL.replacen('\n', &format!("\n{}", script), 1)).unwrap();
    std::fs::set_permissions(&jake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |args: &[&str]| run(project.path(), "jake", args);
    for (args, command) in [
        (&["greet"][..], "jake[greet]"),
        (&["greet[Bob,Hi]"], "jake[greet[Bob,Hi]]"),
        (&["greet", "-", "a  b", "$HOME;*"], "jake[greet[a  b,$HOME;*]]"),
        (&["greet", "-", "Bob", "A=1", "--quiet", "--", "-C", "."], "jake[-C][.][greet[Bob]][A=1][--quiet]"),
        (&["hello", "--quiet"], "jake[hello][--quiet]"),
    ] {
        assert_eq!(task_output(&run(args)), format!("{}\n", command));
    }
    assert_refused(&run(&["greet", "-", "Hi, Bob"]), r#"["Hi, Bob"]"#);
    // jake would execute the default task
    assert_refused(&run(&["greet[a=b]"]), r#"["a=b"]"#);
    // names are always those of tasks
    let output = run(&["greet", "Bob"]);
    assert_eq!(output.status.code(), Some(1), "{:?}", output);
    assert!(String::from_utf8_lossy(&output.stderr).contains("no tasks found: Bob"), "{:?}", output);
}

#[test]
fn test_ant() {
    let project = create_project("build.xml", r#"<project name="demo"><target name="hello"/></project>"#);
    let output = run(project.path(), "ant", &["hello", "-Dname=x", "--", "-quiet"]);
    assert_eq!(task_output(&output), "ant[-quiet][hello][-Dname=x]\n");
}
