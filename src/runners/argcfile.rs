use crate::command_utils::{capture_task_list, run_command, CommandOutput};
use crate::common::find_file;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};
use serde::{Deserialize, Serialize};
use which::which;

const ARGC_SCRIPT_NAMES: [&str; 6] = [
    "Argcfile.sh",
    "Argcfile",
    "argcfile.sh",
    "argcfile",
    "ARGCFILE.sh",
    "ARGCFILE",
];

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArgcfileJson {
    pub subcommands: Vec<ArgcSubCommand>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArgcSubCommand {
    pub name: String,
    pub describe: Option<String>,
}

/// Find the task file in the current directory, which is the one used by argc.
pub fn find_task_file() -> Option<&'static str> {
    find_file(&ARGC_SCRIPT_NAMES)
}

pub fn is_available() -> bool {
    find_task_file().is_some()
}

pub fn is_command_available() -> bool {
    which("argc").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let current_dir = std::env::current_dir().unwrap();
    let argc_file = find_task_file()
        .map(|name| current_dir.join(name).to_str().unwrap_or("").to_owned())
        .unwrap_or("".to_owned());
    let json_text = capture_task_list("argc", &["--argc-export", &argc_file])?;
    serde_json::from_str::<ArgcfileJson>(&json_text)
        .map(|argc_file_json| {
            let mut tasks: Vec<Task> = vec![];
            // sub tasks
            let sub_tasks: Vec<Task> = argc_file_json
                .subcommands
                .iter()
                .map(|sub_command| {
                    task!(
                        sub_command.name.clone(),
                        "argc",
                        &sub_command.describe.clone().unwrap_or("".to_owned())
                    )
                })
                .collect();
            tasks.extend(sub_tasks);
            tasks
        })
        .change_context(KeeperError::InvalidArgcFile)
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command("argc", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runners::test_helper::{assert_listed, assert_run};

    #[test]
    fn test_parse() {
        let expected = [("build1", "a simple build1"), ("test1", "a simple test1")];
        assert_listed(is_command_available(), list_tasks(), &expected);
    }

    #[test]
    fn test_run() {
        assert_run(is_command_available(), run_task("build1", &[], &[], true));
    }
}
