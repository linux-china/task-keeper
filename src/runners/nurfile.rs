use crate::command_utils::{capture_command_output, run_command, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use serde::{Deserialize, Serialize};
use std::env;
use std::io::{BufRead, BufReader};
use error_stack::Report;
use which::which;

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArgcfileJson {
    pub subcommands: Vec<ArgcSubCommand>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArgcSubCommand {
    pub name: String,
    pub describe: Option<String>,
}

pub fn is_available() -> bool {
    env::current_dir()
        .map(|dir| dir.join("nurfile").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("nur").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let nur_list = capture_command_output("nur", &["--quiet", "--list"])
        .map(|output| String::from_utf8(output.stdout).unwrap_or("".to_owned()))?;
    let tasks: Vec<Task> = BufReader::new(nur_list.as_bytes())
        .lines()
        .map(|line| line.unwrap())
        .filter(|line| !line.is_empty())
        .map(|line| {
            let name = line.trim();
            let command = format!("nur {}", name);
            task!(name, "nur", command)
        })
        .collect();
    Ok(tasks)
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let args = build_args(task, task_args, global_args);
    run_command("nur", &args, verbose)
}

/// Everything after the task name is passed to the task, so options of nur itself must be placed
/// before the task name.
fn build_args<'a>(task: &'a str, task_args: &[&'a str], global_args: &[&'a str]) -> Vec<&'a str> {
    let mut args = global_args.to_vec();
    args.push("--quiet");
    args.push(task);
    args.extend(task_args);
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_build_args() {
        assert_eq!(build_args("hello", &[], &[]), vec!["--quiet", "hello"]);
        assert_eq!(
            build_args("hello", &["--name", "x"], &["--stdin"]),
            vec!["--stdin", "--quiet", "hello", "--name", "x"]
        );
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("build1", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
