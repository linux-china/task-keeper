//! Only the runner given by `--runner` is loaded, commands of other runners are never executed
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Runners that execute a command to list tasks: runner, task file, command and its output
const RUNNERS: &[(&str, &str, &str, &str)] = &[
    ("rake", "Rakefile", "rake", "rake hello  # Say hi"),
    ("jake", "jakefile.js", "jake", "jake hello  # Say hi"),
    ("gulp", "gulpfile.js", "gulp", "hello"),
    ("grunt", "Gruntfile.js", "grunt", "Available tasks\n  hello  Say hi\n"),
    ("just", "justfile", "just", r#"{"recipes": {"hello": {"name": "hello"}}}"#),
    ("xtask", "xtask/main.go", "cargo", "  hello  Say hi"),
    ("xtask-go", "xtask/main.go", "go", "  hello  Say hi"),
    ("shell", "Procfile", "task.sh", "commands: hello"),
];

fn write_script(path: &Path, name: &str, output: &str, log: &Path) {
    let script = format!("#!/bin/sh\necho {name} >> '{}'\ncat <<'END'\n{output}\nEND\n", log.display());
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A project with all runners above. Each command appends its name to `commands.log`.
fn create_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let log = root.join("commands.log");
    std::fs::create_dir(root.join("xtask")).unwrap();
    std::fs::create_dir(root.join("fake-bin")).unwrap();
    for (_, file, command, output) in RUNNERS {
        std::fs::write(root.join(file), "").unwrap();
        let script = if *command == "task.sh" { root.join(command) } else { root.join("fake-bin").join(command) };
        write_script(&script, command, output, &log);
    }
    std::fs::write(root.join("Cargo.toml"), "").unwrap();
    std::fs::write(root.join("go.mod"), "").unwrap();
    std::fs::write(root.join("Procfile"), "hello: echo hello from procfile\n").unwrap();
    // `ant` is not installed, and it's reported if the runner is loaded
    std::fs::write(root.join("build.xml"), "<project/>").unwrap();
    dir
}

/// Run tk, and return sorted names of the executed commands.
fn run_tk(dir: &Path, args: &[&str]) -> (Output, Vec<String>) {
    let log = dir.join("commands.log");
    let _ = std::fs::remove_file(&log);
    let output = Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.join("fake-bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let mut commands: Vec<String> =
        std::fs::read_to_string(&log).unwrap_or_default().lines().map(str::to_owned).collect();
    commands.sort();
    (output, commands)
}

#[test]
fn test_only_given_runner_is_loaded() {
    let dir = create_project();
    for (runner, _, command, _) in RUNNERS {
        for args in [
            &["-r", runner, "hello"][..],
            &["-r", runner],
            &["-r", runner, "--list"],
            &["-r", runner, "--list", "--json"],
            &["-r", runner, "--summary"],
        ] {
            let (output, mut commands) = run_tk(dir.path(), args);
            // the same command lists and runs the task
            commands.dedup();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{args:?} {output:?}");
            assert!(stdout.contains("hello"), "{args:?} {output:?}");
            assert!(!stdout.contains("ant("), "{args:?} {output:?}");
            assert_eq!(commands, [*command], "{args:?}");
        }
    }
}

/// `tk -r just` is the same as `tk -r just --list`
#[test]
fn test_only_given_runner_is_listed_without_tasks() {
    let dir = create_project();
    // the last two have no command to list tasks: a runner and a package manager
    for name in RUNNERS.iter().map(|(runner, ..)| *runner).chain(["procfile", "cargo"]) {
        let (output, _) = run_tk(dir.path(), &["-r", name]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let titles: Vec<&str> = stdout.lines().filter(|line| line.contains(" - http")).collect();
        assert_eq!(titles.len(), 1, "{name}: {stdout}");
        assert!(titles[0].contains(&format!("  {name}: ")), "{name}: {stdout}");
        let (listed, _) = run_tk(dir.path(), &["-r", name, "--list"]);
        assert_eq!(output, listed, "{name}");
    }
    // all runners are still listed without `--runner`
    let (output, _) = run_tk(dir.path(), &[]);
    let (listed, _) = run_tk(dir.path(), &["--list"]);
    assert_eq!(output, listed);
}

#[test]
fn test_no_command_is_executed_for_other_names() {
    let dir = create_project();
    // a runner without any command
    let (output, commands) = run_tk(dir.path(), &["-r", "procfile", "hello"]);
    assert!(String::from_utf8_lossy(&output.stdout).contains("hello from procfile"), "{output:?}");
    assert!(commands.is_empty(), "{commands:?}");
    // an unknown runner
    let (output, commands) = run_tk(dir.path(), &["-r", "unknown", "hello"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(commands.is_empty(), "{commands:?}");
    // a package manager: `cargo build` is executed without `cargo xtask --help`
    let (output, commands) = run_tk(dir.path(), &["-r", "cargo", "build"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(commands, ["cargo"]);
}

/// Only the title of package managers was printed, and the exit code was 0
#[test]
fn test_unknown_runner_is_reported() {
    let dir = create_project();
    for args in [&[][..], &["--list"], &["--list", "--json"], &["--summary"], &["hello"], &["build"]] {
        let args = [&["-r", "unknown"], args].concat();
        let (output, commands) = run_tk(dir.path(), &args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{args:?} {output:?}");
        assert!(output.stdout.is_empty(), "{args:?} {output:?}");
        assert!(stderr.starts_with("[tk] unknown runner: unknown\n"), "{args:?} {stderr}");
        // both task runners and package managers, and names of both kinds are listed only once
        let names: Vec<&str> = stderr.trim_end().rsplit(": ").next().unwrap().split(", ").collect();
        for name in ["just", "cargo", "npm", "composer", "poetry"] {
            assert_eq!(names.iter().filter(|it| **it == name).count(), 1, "{name}: {stderr}");
        }
        assert!(commands.is_empty(), "{args:?} {commands:?}");
    }
}

/// There is no title without any task below it
#[test]
fn test_runner_without_tasks_in_the_project() {
    let dir = create_project();
    // a task runner and a package manager, whose files don't exist
    for name in ["make", "maven"] {
        let (output, _) = run_tk(dir.path(), &["-r", name, "--list"]);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), format!("No tasks of {name} found!\n"));
    }
}

/// Such as `tk -r "$RUNNER"` in a script
#[test]
fn test_empty_runner_is_the_same_as_unset() {
    let dir = create_project();
    for args in [&["--list"][..], &["--list", "--json"], &["--summary"]] {
        let (output, _) = run_tk(dir.path(), &[&["-r", ""], args].concat());
        let (expected, _) = run_tk(dir.path(), args);
        assert_eq!(output, expected, "{args:?}");
    }
}

#[test]
fn test_all_runners_are_loaded_by_default() {
    let dir = create_project();
    let (output, commands) = run_tk(dir.path(), &["--list"]);
    let mut expected: Vec<&str> = RUNNERS.iter().map(|(_, _, command, _)| *command).collect();
    expected.sort();
    assert_eq!(commands, expected);
    assert!(String::from_utf8_lossy(&output.stdout).contains("ant("), "{output:?}");
}

/// Each command waits until all of them are started, so it fails if they are executed one by one.
#[test]
fn test_commands_are_executed_at_the_same_time() {
    let dir = create_project();
    let root = dir.path();
    for (_, _, command, output) in RUNNERS {
        let script = if *command == "task.sh" { root.join(command) } else { root.join("fake-bin").join(command) };
        let content = format!(
            "#!/bin/sh\ntouch started.{command}\ni=0\n\
             while [ $(ls started.* | wc -l) -lt {} ]; do\n\
             i=$((i+1)); [ $i -gt 100 ] && echo 'commands: timeout' >&2 && exit 1; sleep 0.05\ndone\n\
             cat <<'END'\n{output}\nEND\n",
            RUNNERS.len()
        );
        std::fs::write(&script, content).unwrap();
    }
    let (output, _) = run_tk(root, &["--list"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("timeout"), "{stdout}");
    for (runner, _, _, _) in RUNNERS {
        assert!(stdout.contains(&format!("  {runner}: ")), "{runner}: {stdout}");
    }
}

/// Errors are displayed in the order of runners, even if the first command is the slowest one.
#[test]
fn test_errors_are_displayed_in_order() {
    let dir = create_project();
    for (command, delay) in [("rake", "0.3"), ("jake", "0.1"), ("just", "0")] {
        let script = format!("#!/bin/sh\nsleep {delay}\necho '{command} failed' >&2\nexit 1\n");
        std::fs::write(dir.path().join("fake-bin").join(command), script).unwrap();
    }
    let (output, _) = run_tk(dir.path(), &["--list"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let positions = ["ant(", "rake failed", "jake failed", "just failed", "Available task runners"]
        .map(|text| stdout.find(text).unwrap_or_else(|| panic!("{text}: {stdout}")));
    assert!(positions.is_sorted(), "{stdout}");
}

/// Tasks are listed and executed by the same package: `./xtask` if it has several files, otherwise `xtask/main.go`,
/// which works for `//go:build ignore` too.
#[test]
fn test_go_package_of_xtask() {
    let dir = create_project();
    let root = dir.path();
    let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\necho '  hello  Say hi'\n", root.join("commands.log").display());
    std::fs::write(root.join("fake-bin/go"), script).unwrap();
    let run = || run_tk(root, &["-r", "xtask-go", "hello", "-v"]).1;
    assert_eq!(run(), ["run xtask/main.go --help", "run xtask/main.go hello -v"]);
    std::fs::write(root.join("xtask/helper.go"), "package main").unwrap();
    assert_eq!(run(), ["run ./xtask --help", "run ./xtask hello -v"]);
}
