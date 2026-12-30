//! File names and wildcard tasks of go-task
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// File names supported by go-task, in its order of precedence
const TASK_FILES: [&str; 8] = [
    "Taskfile.yml",
    "taskfile.yml",
    "Taskfile.yaml",
    "taskfile.yaml",
    "Taskfile.dist.yml",
    "taskfile.dist.yml",
    "Taskfile.dist.yaml",
    "taskfile.dist.yaml",
];

/// Lists tasks like go-task 3.55.0, or prints its arguments, such as `task[start:web]`.
const FAKE_GO_TASK: &str = "#!/bin/sh
if [ \"$1\" = --list-all ]; then
cat <<'END'
task: Available tasks for this project:
* hello:              Say hi
* start:*:            Start a service      (aliases: s:*)
END
else
printf task; for arg in \"$@\"; do printf '[%s]' \"$arg\"; done; echo
fi
";

fn create_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    for (file, content) in files {
        std::fs::write(project.path().join(file), content).unwrap();
    }
    std::fs::create_dir(project.path().join("bin")).unwrap();
    // `go-task` is preferred to `task`, which may be installed in /usr/bin
    let tool = project.path().join("bin/go-task");
    std::fs::write(&tool, FAKE_GO_TASK).unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    project
}

fn run_tk(project: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(project)
        .env("HOME", project)
        .env("PATH", format!("{}:/usr/bin:/bin", project.join("bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// Outputs of the executed tasks, without the lines printed by tk
fn task_outputs(output: &Output) -> Vec<String> {
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.lines().filter(|line| !line.contains("[tk] execute ")).map(str::to_owned).collect()
}

#[test]
fn test_file_names() {
    for file in TASK_FILES {
        let project = create_project(&[(file, "")]);
        let output = run_tk(project.path(), &["--list"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        // the file name in a case-insensitive file system may be another one
        assert!(stdout.to_lowercase().contains(&format!("task: {} - ", file.to_lowercase())), "{file}: {stdout}");
        assert_eq!(task_outputs(&run_tk(project.path(), &["hello"])), ["task[hello]"], "{file}");
    }
}

#[test]
fn test_precedence_of_file_names() {
    let project = create_project(&TASK_FILES.map(|file| (file, "")));
    for file in TASK_FILES {
        // already removed in a case-insensitive file system
        if !project.path().join(file).exists() {
            continue;
        }
        let output = run_tk(project.path(), &["--list"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains(&format!("task: {file} - ")), "{file}: {stdout}");
        std::fs::remove_file(project.path().join(file)).unwrap();
    }
}

#[test]
fn test_wildcard_tasks() {
    let project = create_project(&[("Taskfile.yml", ""), ("Procfile", "web: echo web\n")]);
    let run = |args: &[&str]| run_tk(project.path(), args);
    assert_eq!(task_outputs(&run(&["start:api"])), ["task[start:api]"]);
    // the alias is a wildcard too
    assert_eq!(task_outputs(&run(&["s:api"])), ["task[s:api]"]);
    assert_eq!(
        task_outputs(&run(&["start:api", "hello", "-", "PORT=80", "x"])),
        ["task[start:api][PORT=80][--][x]", "task[hello][PORT=80][--][x]"]
    );
    // nothing is executed for names that are not matched, or not a task name of go-task
    for name in ["start", "restart:api", "start:a=b"] {
        let output = run(&["hello", name]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("[tk] execute "), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("no tasks found: {name}")), "{output:?}");
    }
}

/// `start:web` is a script of package.json, so `start:*` isn't executed in addition to it.
#[test]
fn test_exact_name_takes_precedence() {
    let project = create_project(&[("Taskfile.yml", ""), ("package.json", r#"{"scripts": {"start:web": "vite"}}"#)]);
    let npm = project.path().join("bin/npm");
    std::fs::write(&npm, "#!/bin/sh\necho npm\n").unwrap();
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(task_outputs(&run_tk(project.path(), &["start:web"])), ["npm"]);
    assert_eq!(task_outputs(&run_tk(project.path(), &["-r", "task", "start:web"])), ["task[start:web]"]);
}
