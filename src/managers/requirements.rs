use crate::command_utils::{run_command_line_with_args, CommandOutput};
use crate::common::find_file;
use crate::errors::KeeperError;
use crate::managers::{pipenv, poetry, uv};
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use which::which;

/// `requirements.txt` is used if there is no other package manager for Python. `pyproject.toml` doesn't mean that there is
/// one, because it may only have the configuration of tools, such as `[tool.black]`.
pub fn is_available() -> bool {
    find_file(&["requirements.txt"]).is_some()
        && !pipenv::is_available()
        && !poetry::is_available()
        && !is_uv_project()
}

/// `uv sync` requires `pyproject.toml`. Without it, `uv.toml` is only the configuration of `uv pip`.
fn is_uv_project() -> bool {
    find_file(&["pyproject.toml"]).is_some() && uv::is_available()
}

pub fn is_command_available() -> bool {
    is_uv_used() || which("pip").is_ok()
}

/// `uv pip` requires a virtual environment, and `pip` may not be installed in that created by uv.
fn is_uv_used() -> bool {
    let has_venv = std::env::current_dir()
        .map(|dir| dir.join(".venv").exists())
        .unwrap_or(false);
    has_venv && which("uv").is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    let (command, deps, outdated) = if is_uv_used() {
        ("uv pip", "uv pip list", "uv pip list --outdated")
    } else {
        ("pip", "deptree", "pip list --no-python-version-warning --outdated")
    };
    task_command_map.insert("deps".to_string(), deps.to_string());
    task_command_map.insert(
        "install".to_string(),
        format!("{} install -r requirements.txt", command),
    );
    task_command_map.insert("outdated".to_string(), outdated.to_string());
    task_command_map.insert(
        "update".to_string(),
        format!("{} install -U -r requirements.txt", command),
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
        Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "pip".to_string()
        ).into_report())
    }
}
