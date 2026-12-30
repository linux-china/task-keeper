use crate::command_utils::{run_command_line_with_args, CommandOutput};
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use which::which;

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("xmake.lua").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("xmake").is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    task_command_map.insert("build".to_string(), "xmake build".to_string());
    task_command_map.insert("clean".to_string(), "xmake clean".to_string());
    // `xmake install` copies build artifacts to the system, such as `/usr/local`
    task_command_map.insert("install".to_string(), "xmake require".to_string());
    // installed packages are kept without `--upgrade`, even if there are newer versions
    task_command_map.insert("update".to_string(), "xmake require --upgrade".to_string());
    // `xmake update` updates xmake itself, not packages
    task_command_map.insert("self-update".to_string(), "xmake update".to_string());
    task_command_map.insert("test".to_string(), "xmake test".to_string());
    task_command_map.insert("start".to_string(), "xmake run".to_string());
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
        Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "xmake".to_string()
        ).into_report())
    }
}
