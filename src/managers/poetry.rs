use crate::command_utils::{run_command, CommandOutput};
use crate::common::pyproject_toml_has_tool;
use crate::errors::KeeperError;
use crate::runners;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;

pub fn is_available() -> bool {
    pyproject_toml_has_tool("poetry")
}

pub fn is_command_available() -> bool {
    runners::poetry::is_command_available()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    task_command_map.insert("install".to_string(), "poetry install".to_string());
    task_command_map.insert("build".to_string(), "poetry build".to_string());
    task_command_map.insert("deps".to_string(), "poetry show --tree".to_string());
    task_command_map.insert(
        "clean".to_string(),
        "poetry cache clear --all .".to_string(),
    );
    task_command_map.insert("outdated".to_string(), "poetry show --outdated".to_string());
    task_command_map.insert("update".to_string(), "poetry update".to_string());
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if let Some(command_line) = get_task_command_map().get(task) {
        // all commands start with `poetry`, which is replaced by the one of the runner
        let command_args: Vec<&str> = command_line.split_whitespace().skip(1).collect();
        run_command(&runners::poetry::poetry_command(), &[&command_args, args].concat(), verbose)
    } else {
        Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "poetry".to_string()
        ).into_report())
    }
}
