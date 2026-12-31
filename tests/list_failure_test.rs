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
        (xtask, "cargo", "", "error: could not compile `xtask`", 101, "error: could not compile `xtask`"),
        // the alias is defined, but it's wrong
        (xtask, "cargo", "", "error: no such command: `rnu`", 101, "error: no such command: `rnu`"),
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
        // and machine-readable outputs are not changed, because the reason is on stderr
        let summary = run_tk(dir.path(), &["--summary"]);
        assert_eq!(String::from_utf8_lossy(&summary.stdout), "hello\n", "{command}");
        let json = run_tk(dir.path(), &["--list", "--json"]);
        serde_json::from_slice::<serde_json::Value>(&json.stdout).unwrap();
        for output in [summary, json] {
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{command}: {output:?}");
            assert_eq!(stderr.matches("TK-100503: failed to list tasks by ").count(), 1, "{command}: {stderr}");
            assert!(stderr.contains(reason), "{command}: {stderr}");
        }
    }
}

/// `--list` displays it on stdout, and `--summary` and `--json` ignored it
#[test]
fn test_missing_command_is_displayed_on_stderr() {
    // `ant` is not installed
    let dir = create_project(&[("build.xml", "<project/>")], "fake-bin/just", "", "", 0);
    for args in [&["--summary"][..], &["--list", "--json"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_tk"))
            .args(args)
            .current_dir(dir.path())
            .env("HOME", dir.path())
            .env("PATH", dir.path().join("fake-bin"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?} {output:?}");
        assert!(stderr.contains("ant(https://ant.apache.org/) command not available for build.xml"), "{args:?} {stderr}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("[tk]"), "{args:?} {output:?}");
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

/// `clean` may be in the invalid file, so `cargo clean` is not executed unless the package manager is given.
#[test]
fn test_package_managers_are_not_executed_after_failures() {
    let just = "error: expected '*', but found '='\n ——▶ justfile:4:5";
    // make stops at the invalid line, and prints targets before it
    let makefile = "build:\n\techo b\nfoo bar\nclean:\n\techo custom\n";
    let make = "Makefile:3: *** missing separator.  Stop.";
    let poe = "[tool.poe.tasks]\nclean = 'echo\n";
    // task files, command, stdout, stderr, exit code, the name in the message, and the displayed reason
    for (files, command, stdout, stderr, exit_code, name, reason) in [
        (&[("justfile", "")][..], "just", "", just, 1, "just", just),
        (&[("Makefile", makefile)], "make", "build:\n", make, 2, "make", make),
        (&[(".vscode/tasks.json", "{")], "just", "", "", 0, "vscode", "failed to parse .vscode/tasks.json"),
        (&[("pyproject.toml", poe)], "just", "", "", 0, "pyproject.toml", "pyproject.toml is ignored"),
    ] {
        let dir = create_project(files, &format!("fake-bin/{command}"), stdout, stderr, exit_code);
        std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        write_script(&dir.path().join("fake-bin/cargo"), "cargo executed", "", 0);
        // no task is executed, even if it's before `clean`
        for args in [&["clean"][..], &["hello", "clean"]] {
            let output = run_tk(dir.path(), args);
            let text = [&output.stdout[..], &output.stderr[..]].map(String::from_utf8_lossy).concat();
            assert_eq!(output.status.code(), Some(1), "{name}: {text}");
            assert!(!text.contains("[tk] execute") && !text.contains("cargo executed"), "{name}: {text}");
            assert!(text.contains(reason), "{name}: {text}");
            assert!(text.contains(&format!("tasks of {name} can't be listed, and `clean` may be")), "{name}: {text}");
            assert!(text.contains("`tk -r cargo clean`"), "{name}: {text}");
        }
        let output = run_tk(dir.path(), &["-r", "cargo", "clean"]);
        assert!(output.status.success(), "{name}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("cargo executed"), "{name}: {output:?}");
        // tasks of other runners are not affected
        let output = run_tk(dir.path(), &["hello"]);
        assert!(output.status.success(), "{name}: {output:?}");
    }
}

/// npm accepts package.json with an invalid character, so it's not obvious that the file is the reason. Files that can't be
/// read were the same as empty ones, and `tk clean` executed `cargo clean` instead of the task.
#[test]
fn test_package_managers_are_not_executed_if_task_files_are_not_readable() {
    // `?` is replaced by `é` in ISO-8859-1
    let cases = [
        ("package.json", r#"{"author": "Ren?", "scripts": {"clean": "x"}}"#, "npm", "TK-202001: failed to parse package.json: "),
        ("composer.json", r#"{"name": "Ren?", "scripts": {"clean": "x"}}"#, "composer", "TK-207001: failed to parse composer.json: "),
        ("deno.json", r#"{"name": "Ren?", "tasks": {"clean": "x"}}"#, "deno", "TK-203001: failed to parse deno.json: "),
        (
            "jbang-catalog.json",
            r#"{"aliases": {"clean": {"script-ref": "Ren?.java"}}}"#,
            "jbang",
            "TK-209001: failed to parse jbang-catalog.json: ",
        ),
        (
            ".vscode/tasks.json",
            r#"{"tasks": [{"label": "clean", "command": "echo Ren?"}]}"#,
            "vscode",
            "TK-205001: failed to parse .vscode/tasks.json: ",
        ),
        (".zed/tasks.json", r#"[{"label": "clean", "command": "echo Ren?"}]"#, "zed", "TK-205002: failed to parse .zed/tasks.json: "),
        ("pyproject.toml", "# Ren?\n[tool.poe.tasks]\nclean = 'x'\n", "pyproject.toml", "pyproject.toml is ignored: "),
    ];
    for (file, content, name, reason) in cases {
        let latin1: Vec<u8> = content.bytes().map(|byte| if byte == b'?' { 0xE9 } else { byte }).collect();
        // a directory can't be read even by root, unlike a file without permission
        for (content, cause) in [(Some(latin1), "stream did not contain valid UTF-8"), (None, "Is a directory")] {
            let dir = create_project(&[("Cargo.toml", "")], "fake-bin/cargo", "cargo executed", "", 0);
            for command in ["npm", "composer", "deno", "jbang", "poe"] {
                write_script(&dir.path().join("fake-bin").join(command), "runner executed", "", 0);
            }
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            match content {
                Some(content) => std::fs::write(&path, content).unwrap(),
                None => std::fs::create_dir(&path).unwrap(),
            }
            let run = |args: &[&str]| {
                let output = run_tk(dir.path(), args);
                let text = [&output.stdout[..], &output.stderr[..]].map(String::from_utf8_lossy).concat();
                (output.status.code(), text)
            };
            let (code, text) = run(&["clean"]);
            assert_eq!(code, Some(1), "{file}: {text}");
            assert!(!text.contains("executed"), "{file}: {text}");
            assert_eq!(text.matches(&format!("{reason}{cause}")).count(), 1, "{file}: {text}");
            assert!(text.contains(&format!("tasks of {name} can't be listed, and `clean` may be")), "{file}: {text}");
            // the package manager can still be given, and other runners are not affected
            let (code, text) = run(&["-r", "cargo", "clean"]);
            assert!(code == Some(0) && text.contains("cargo executed"), "{file}: {text}");
            let (code, text) = run(&["hello"]);
            assert!(code == Some(0) && text.contains("hello from procfile"), "{file}: {text}");
            // the reason is displayed, but not on stdout, which is read by scripts
            let summary = run_tk(dir.path(), &["--summary"]);
            assert_eq!(String::from_utf8_lossy(&summary.stdout), "hello\n", "{file}");
            assert!(String::from_utf8_lossy(&summary.stderr).contains(cause), "{file}: {summary:?}");
        }
    }
}

/// It's not a failure of the file if the command is not installed, which is usual for projects with several runners.
#[test]
fn test_package_managers_are_executed_if_a_runner_is_not_installed() {
    // `ant` is not installed
    let dir = create_project(&[("build.xml", "<project/>"), ("Cargo.toml", "")], "fake-bin/cargo", "cargo executed", "", 0);
    let output = Command::new(env!("CARGO_BIN_EXE_tk"))
        .arg("clean")
        .current_dir(dir.path())
        .env("HOME", dir.path())
        // `cat` of the stub is from /bin
        .env("PATH", format!("{}:/bin", dir.path().join("fake-bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout.contains("ant(") && stdout.contains("cargo executed"), "{output:?}");
}

/// `xtask/` is not for `cargo xtask` if there is no such alias, so `cargo build` is not refused.
#[test]
fn test_xtask_without_alias() {
    let dir = create_project(&[("Cargo.toml", ""), ("xtask/README.md", "")], "fake-bin/cargo", "", "", 0);
    // the output of cargo, whose colors are enabled by `CARGO_TERM_COLOR=always`
    let script = "#!/bin/sh\nif [ \"$2\" = xtask ]; then\n\
        printf '\\033[1m\\033[91merror\\033[0m: no such command: `xtask`\\n\\nhelp: a command with a similar name exists: `test`\\n' >&2\n\
        exit 101\nfi\necho \"cargo executed: $*\"\n";
    std::fs::write(dir.path().join("fake-bin/cargo"), script).unwrap();
    for task in ["build", "test"] {
        let output = run_tk(dir.path(), &[task]);
        let text = [&output.stdout[..], &output.stderr[..]].map(String::from_utf8_lossy).concat();
        assert!(output.status.success(), "{text}");
        assert!(text.contains(&format!("cargo executed: {task}")) && !text.contains("xtask"), "{text}");
    }
    let text = list_tasks(dir.path());
    assert!(!text.contains("xtask") && text.contains("procfile: Procfile"), "{text}");
}

/// README.md is a document: its encoding doesn't matter for package managers and other code blocks.
#[test]
fn test_readme_not_utf8() {
    // `项目` as the title, and `你好` in the last code block
    let gbk = b"# \xCF\xEE\xC4\xBF\n\n```shell {#greet}\necho hi from readme\n```\n\n```shell {#zh}\necho \xC4\xE3\xBA\xC3\n```\n";
    let text = "# 项目\n\n```shell {#greet}\necho hi from readme\n```\n\n```shell {#zh}\necho 你好\n```\n";
    let utf16: Vec<u8> = format!("\u{FEFF}{text}").encode_utf16().flat_map(u16::to_le_bytes).collect();
    for (encoding, readme) in [("GBK", &gbk[..]), ("UTF-16", &utf16)] {
        let dir = create_project(&[("Cargo.toml", "")], "fake-bin/cargo", "cargo executed", "", 0);
        std::fs::write(dir.path().join("README.md"), readme).unwrap();
        let run = |task: &str| {
            let output = run_tk(dir.path(), &[task]);
            let text = [&output.stdout[..], &output.stderr[..]].map(String::from_utf8_lossy).concat();
            (output.status.code(), text)
        };
        let (code, text) = run("build");
        assert_eq!(code, Some(0), "{encoding}: {text}");
        assert!(text.contains("cargo executed") && !text.contains("README.md"), "{encoding}: {text}");
        let (code, text) = run("greet");
        assert_eq!(code, Some(0), "{encoding}: {text}");
        assert!(text.contains("hi from readme"), "{encoding}: {text}");
        let summary = run_tk(dir.path(), &["--summary"]);
        let names = String::from_utf8_lossy(&summary.stdout).into_owned();
        assert!(names.contains("greet") && names.contains("zh"), "{encoding}: {names}");
        // the code is not executed if its characters are lost
        let (code, text) = run("zh");
        if encoding == "GBK" {
            assert_eq!(code, Some(1), "{encoding}: {text}");
            assert!(text.contains("code block of zh has characters that can't be decoded"), "{encoding}: {text}");
        } else {
            assert_eq!(code, Some(0), "{encoding}: {text}");
            assert!(text.contains("你好"), "{encoding}: {text}");
        }
    }
}

/// npm ignores scripts that are not strings, which are used as comments, and other scripts work as usual.
#[test]
fn test_package_json_with_comments_in_scripts() {
    let package_json = r#"{"scripts": {"//": ["Scripts of the project"], "greet": "echo hi"}}"#;
    let files = &[("package.json", package_json), ("Cargo.toml", "")];
    let dir = create_project(files, "fake-bin/npm", "", "", 0);
    for command in ["npm", "cargo"] {
        let script = format!("#!/bin/sh\necho \"{command} executed: $*\"\n");
        let path = dir.path().join("fake-bin").join(command);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    for (task, expected) in [("greet", "npm executed: run greet"), ("build", "cargo executed: build")] {
        let output = run_tk(dir.path(), &[task]);
        let text = [&output.stdout[..], &output.stderr[..]].map(String::from_utf8_lossy).concat();
        assert!(output.status.success(), "{text}");
        assert!(text.contains(expected), "{text}");
    }
    let text = list_tasks(dir.path());
    assert!(!text.contains("TK-202001") && !text.contains("-- //"), "{text}");
    let summary = run_tk(dir.path(), &["--summary"]);
    assert_eq!(String::from_utf8_lossy(&summary.stdout), "greet hello\n");
}

/// Editors on Windows may write a BOM. It's not a syntax error, and the first task is not lost, otherwise `tk build` would
/// run `cargo build` instead of the task.
#[test]
fn test_task_files_with_bom() {
    let npm_task = r#"{"tasks": [{"label": "build", "type": "npm", "script": "compile"}]}"#;
    // task files, the stub of the command if there is one besides cargo, and the expected output of `tk build`
    let cases = [
        (&[("package.json", r#"{"scripts": {"build": "vite build"}}"#)][..], "npm", "npm executed: run build"),
        (&[("composer.json", r#"{"scripts": {"build": "x"}}"#)], "composer", "composer executed: run-script build"),
        (&[("deno.json", r#"{"tasks": {"build": "x"}}"#)], "deno", "deno executed: task build"),
        (&[("jbang-catalog.json", r#"{"aliases": {"build": {"script-ref": "a.java"}}}"#)], "jbang", "jbang executed: run build"),
        (&[(".vscode/tasks.json", r#"{"tasks": [{"label": "build", "command": "echo hi"}]}"#)], "cargo", "hi"),
        (&[(".vscode/tasks.json", npm_task), ("package.json", r#"{"scripts": {"compile": "x"}}"#)], "npm", "npm executed: run compile"),
        (&[(".zed/tasks.json", r#"[{"label": "build", "command": "echo hi"}]"#)], "cargo", "hi"),
        (&[("Procfile", "build: echo hi\nweb: echo web\n")], "cargo", "hi"),
        (&[("queries.sql", "-- QUERY build\nselect 1;\n-- QUERY other\nselect 2;\n-- DSN_URL=sqlite:a\n")], "usql", "select 1;"),
        (&[("queries.sql", "-- DSN_URL=sqlite:a\n-- QUERY build\nselect 1;\n")], "usql", "sqlite:a"),
        (&[("Taskfile.ts", "export function build() {}\nexport function other() {}\n")], "bun", "0 build"),
        (&[("Amberfile", "pub fun build() {\n}\npub fun other() {\n}\n")], "amber", "build()"),
        (&[("README.md", "```shell {#build}\necho hi\n```\n")], "cargo", "hi"),
        (&[("Makefile", "build:\n\techo hi\nother:\n\techo other\n")], "make", "make executed: build"),
        (&[("Makefile.toml", "[tasks.build]\ncommand = \"x\"\n")], "cargo-make", "cargo executed: make build"),
        (&[("build.xml", r#"<?xml version="1.0"?><project><target name="build"/></project>"#)], "ant", "ant executed: build"),
        (&[("pyproject.toml", "[tool.rye.scripts]\nbuild = \"echo hi\"\n")], "uv", "hi"),
    ];
    for (files, command, expected) in cases {
        let file = files[0].0;
        let dir = tempfile::tempdir().unwrap();
        for (file, content) in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("\u{FEFF}{content}")).unwrap();
        }
        std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        let bin = dir.path().join("fake-bin");
        std::fs::create_dir(&bin).unwrap();
        for command in [command, "cargo"] {
            std::fs::write(bin.join(command), format!("#!/bin/sh\necho \"{command} executed: $*\"\n")).unwrap();
            std::fs::set_permissions(bin.join(command), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let summary = run_tk(dir.path(), &["--summary"]);
        let names = String::from_utf8_lossy(&summary.stdout).into_owned();
        assert!(names.split_whitespace().any(|name| name == "build"), "{file}: {summary:?}");
        assert!(!names.contains('\u{FEFF}') && summary.stderr.is_empty(), "{file}: {summary:?}");
        let output = run_tk(dir.path(), &["build"]);
        let text = [&output.stdout[..], &output.stderr[..]].map(String::from_utf8_lossy).concat();
        assert!(output.status.success(), "{file}: {text}");
        assert!(text.contains(expected) && !text.contains("cargo executed: build"), "{file}: {text}");
    }
}
