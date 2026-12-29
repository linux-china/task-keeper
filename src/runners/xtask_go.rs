use crate::command_utils::{list_tasks_from_usage, run_command, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use std::io::{BufRead, BufReader};
use error_stack::Report;

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("go.mod").exists() && dir.join("xtask/main.go").exists())
        .unwrap_or(false)
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    list_tasks_from_usage("go", &["run", "xtask/main.go", "--help"], parse_tasks)
}

fn parse_tasks(tasks_text: &str) -> Vec<Task> {
    BufReader::new(tasks_text.as_bytes())
        .lines()
        .filter(|line| line.is_ok() && line.as_ref().unwrap().starts_with("  "))
        .map(|line| line.unwrap().trim().to_string())
        .map(|line| {
            let offset = line.find(' ').unwrap_or(0);
            if offset > 0 {
                let task_name = line[..offset].trim();
                let mut description = line[offset + 1..].trim();
                if description.starts_with('-') {
                    description = description[1..].trim();
                }
                task!(task_name, "xtask-go", description)
            } else {
                task!(line, "xtask-go")
            }
        })
        .collect()
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.push("run");
    args.push("xtask/main.go");
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command("go", &args, verbose)
}
