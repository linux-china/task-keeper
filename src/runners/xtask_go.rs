use crate::command_utils::{list_tasks_from_usage, run_command, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::runners::xtask::parse_tasks;
use error_stack::Report;

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("go.mod").exists() && dir.join("xtask/main.go").exists())
        .unwrap_or(false)
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    list_tasks_from_usage("go", &["run", "xtask/main.go", "--help"], |usage| parse_tasks(usage, "xtask-go"))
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
