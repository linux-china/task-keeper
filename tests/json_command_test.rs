//! README suggests executing `command` of `tk --list --json` by `sh`, and task names are from project files
#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Run the program in the directory, and `tk` is available in PATH.
fn run(dir: &Path, program: &str, args: &[&str]) -> Output {
    let tk_dir = Path::new(env!("CARGO_BIN_EXE_tk")).parent().unwrap();
    Command::new(program)
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", tk_dir.display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// Commands of VS Code tasks with these names. Each task prints `task-<index>`.
fn list_commands(dir: &Path, names: &[&str]) -> Vec<String> {
    let tasks: Vec<serde_json::Value> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            serde_json::json!({
                "label": name, "type": "process", "command": "echo", "args": [format!("task-{index}")],
            })
        })
        .collect();
    let tasks_json = serde_json::json!({"version": "2.0.0", "tasks": tasks});
    std::fs::create_dir(dir.join(".vscode")).unwrap();
    std::fs::write(dir.join(".vscode/tasks.json"), tasks_json.to_string()).unwrap();
    let output = run(dir, env!("CARGO_BIN_EXE_tk"), &["-r", "vscode", "--list", "--json"]);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    json["runners"][0]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["command"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn test_simple_names_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        list_commands(dir.path(), &["build", "my-task_2.x"]),
        ["tk -r vscode build", "tk -r vscode my-task_2.x"]
    );
}

#[test]
fn test_commands_run_the_task_only() {
    let names = [
        "Run Tests",
        "Run",
        "test:unit",
        "a; touch pwned",
        "$(touch pwned)",
        "`touch pwned`",
        "it's & touch pwned",
        "a\ntouch pwned",
        "say \"hi\" > pwned",
        "*",
        "构建",
        // not options of tk
        "--init=make",
        "-l",
    ];
    let dir = tempfile::tempdir().unwrap();
    let commands = list_commands(dir.path(), &names);
    assert_eq!(commands.len(), names.len());
    for (index, (name, command)) in names.iter().zip(&commands).enumerate() {
        let output = run(dir.path(), "sh", &["-c", command]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{command}: {stdout}");
        assert_eq!(
            stdout,
            format!("[tk] execute {name} from vscode\ntask-{index}\n"),
            "{command}"
        );
    }
    assert!(!dir.path().join("pwned").exists());
    assert!(!dir.path().join("Makefile").exists());
}

/// Run the pipeline in README with the last candidate selected, as fzf is interactive.
fn select_last_task(dir: &Path) -> String {
    let readme = include_str!("../README.md");
    let pipeline = readme.lines().find(|line| line.contains("| fzf |")).unwrap();
    let output = run(dir, "sh", &["-c", &pipeline.replace("| fzf |", "| tail -n 1 |")]);
    String::from_utf8(output.stdout).unwrap()
}

/// Each line is a candidate of fzf, and it's executed by `sh`, so there should be only one for each task.
#[test]
fn test_readme_pipeline_runs_the_whole_task() {
    if !Command::new("jq").arg("--version").output().is_ok_and(|output| output.status.success()) {
        eprintln!("skipped: jq is not installed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let readme = "```shell {#deploy}\necho step1\necho step2 | tee deployed\n```\n";
    std::fs::write(dir.path().join("README.md"), readme).unwrap();
    let stdout = select_last_task(dir.path());
    assert!(stdout.contains("step1\nstep2\n"), "{stdout}");

    // the name has line breaks too: it can't be selected, but its lines are never executed
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(list_commands(dir.path(), &["a\ntouch pwned\ntouch pwned #"]).len(), 1);
    assert_eq!(select_last_task(dir.path()), "");
    assert!(!dir.path().join("pwned").exists());
}
