use crate::command_utils::{run_command, unsupported_args, CommandOutput};
use crate::common::{find_file, pyproject_toml_has_build_backend, pyproject_toml_has_tool};
use crate::errors::KeeperError;
use crate::managers::{pipenv, uv};
use crate::runners;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use std::io::ErrorKind;

/// Default output directory of `poetry build`
const DIST_DIR: &str = "dist";

/// Poetry has no command to clean build artifacts only: `poetry cache clear` is for the cache shared by all projects
/// of the user, and `poetry build --clean` builds the project again. The command is only displayed, see `clean`.
const CLEAN_COMMAND: &str = if cfg!(windows) { "rmdir /s /q dist" } else { "rm -rf dist" };

/// `build-backend` of projects created by Poetry
const BUILD_BACKEND: &str = "poetry.core.masonry.api";

pub fn is_available() -> bool {
    pyproject_toml_has_tool("poetry") || is_project_without_tool()
}

/// Projects of Poetry 2 may have `[project]` only, without `[tool.poetry]`.
///
/// Other tools can build with `poetry-core` too, such as `uv init --build-backend poetry`, and `poetry.lock` may be left
/// after the migration to them, so Poetry is not used if the project has files of these tools.
fn is_project_without_tool() -> bool {
    find_file(&["pyproject.toml"]).is_some()
        && (find_file(&["poetry.lock"]).is_some() || pyproject_toml_has_build_backend(BUILD_BACKEND))
        && !uv::is_available()
        && !pipenv::is_available()
}

pub fn is_command_available() -> bool {
    runners::poetry::is_command_available()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    task_command_map.insert("install".to_string(), "poetry install".to_string());
    task_command_map.insert("build".to_string(), "poetry build".to_string());
    task_command_map.insert("deps".to_string(), "poetry show --tree".to_string());
    task_command_map.insert("clean".to_string(), CLEAN_COMMAND.to_string());
    task_command_map.insert("outdated".to_string(), "poetry show --outdated".to_string());
    task_command_map.insert("update".to_string(), "poetry update".to_string());
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if task == "clean" {
        return if args.is_empty() { clean() } else { Err(unsupported_args(args, CLEAN_COMMAND)) };
    }
    if let Some(command_line) = get_task_command_map().get(task) {
        // all other commands start with `poetry`, which is replaced by the one of the runner
        let command_args: Vec<&str> = command_line.split_whitespace().skip(1).collect();
        run_command(&runners::poetry::poetry_command(), &[&command_args, args].concat(), verbose)
    } else {
        Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "poetry".to_string()
        ).into_report())
    }
}

/// Remove the whole directory, as `poetry build --clean` does. If it's a symbolic link, only the link is removed.
fn clean() -> Result<CommandOutput, Report<KeeperError>> {
    match std::fs::remove_dir_all(DIST_DIR) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {
            println!("[tk] nothing to clean: {} doesn't exist", DIST_DIR);
        }
        Err(err) => {
            let message = format!("{} can't be removed: {}", DIST_DIR, err);
            return Err(KeeperError::FailedToRunTasks(message).into_report());
        }
    }
    Ok(CommandOutput::default())
}
