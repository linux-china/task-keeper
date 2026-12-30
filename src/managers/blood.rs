use crate::command_utils::{CommandOutput, run_command_line_with_args};
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use which::which;

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("package.blood").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("blood").is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    task_command_map.insert("install".to_string(), "blood pkg fetch".to_string());
    task_command_map.insert("compile".to_string(), "blood build --dev".to_string());
    task_command_map.insert("build".to_string(), "blood build --dev".to_string());
    task_command_map.insert("release".to_string(), "blood build --release".to_string());
    task_command_map.insert("test".to_string(), "blood test".to_string());
    task_command_map.insert("deps".to_string(), "blood map --deps".to_string());
    task_command_map.insert("update".to_string(), "blood pkg update".to_string());
    let cargo_bin = std::env::current_dir()
        .map(|dir| dir.join("main.blood").exists())
        .unwrap_or(false);
    if cargo_bin {
        task_command_map.insert("start".to_string(), "blood run".to_string());
    }
    task_command_map.insert(
        "self-update".to_string(),
        "blood toolchain install 0.0.27".to_string(),
    );
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if let Some(command_line) = get_task_command_map().get(task) {
        run_command_line_with_args(command_line, args, verbose)
    } else {
        Err(KeeperError::ManagerTaskNotFound(task.to_owned(), "blood".to_string()).into_report())
    }
}
