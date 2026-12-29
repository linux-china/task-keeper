use crate::command_utils::{run_command, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use toml::Value;
use which::which;

#[derive(Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
struct MakefileToml {
    pub tasks: Option<BTreeMap<String, TaskToml>>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskToml {
    pub description: Option<String>,
    pub category: Option<String>,
    pub command: Option<String>,
    pub script: Option<Value>,
}

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("Makefile.toml").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("cargo-make").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    std::env::current_dir()
        .map(|dir| dir.join("Makefile.toml"))
        .map(|path| std::fs::read_to_string(path).unwrap_or("{}".to_owned()))
        .change_context(KeeperError::InvalidMakefileToml)
        .and_then(|data| {
            toml::from_str::<MakefileToml>(&data).change_context(KeeperError::InvalidMakefileToml)
        })
        .map(|makefile_toml| {
            makefile_toml
                .tasks
                .map(|tasks| {
                    tasks
                        .iter()
                        .map(|(name, task)| {
                            task!(
                                name,
                                "cargo-make",
                                task.description.clone().unwrap_or("".to_owned())
                            )
                        })
                        .collect()
                })
                .unwrap_or_else(|| vec![])
        })
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let args = build_args(task, task_args, global_args);
    run_command("cargo", &args, verbose)
}

/// The first positional argument is the task name, and everything after it is passed to the task,
/// so options of cargo-make itself must be placed before the task name.
fn build_args<'a>(task: &'a str, task_args: &[&'a str], global_args: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["make"];
    args.extend(global_args);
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
        assert_eq!(build_args("hi", &[], &[]), vec!["make", "hi"]);
        assert_eq!(
            build_args("hi", &["--name", "a1"], &["--profile", "production"]),
            vec!["make", "--profile", "production", "hi", "--name", "a1"]
        );
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("my-ip2", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
