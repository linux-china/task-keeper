use crate::command_utils::{CommandOutput, run_command_line_with_args};
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use which::which;

/// `bld` is also a usual name of the build directory.
/// The script by which the project is detected. `bld` may also be a directory.
pub fn find_project_file() -> Option<&'static str> {
    let dir = std::env::current_dir().ok()?;
    ["bld", "bld.bat"].into_iter().find(|name| dir.join(name).is_file())
}

pub fn is_available() -> bool {
    find_project_file().is_some()
}

/// `bld` in PATH can't be used instead, because the class to build the project is given by the script of the project.
pub fn is_command_available() -> bool {
    which(if cfg!(windows) { "./bld.bat" } else { "./bld" }).is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let bld_command = get_bld_command();
    let mut task_command_map = HashMap::new();
    task_command_map.insert(
        "install".to_string(),
        format!("{} download", bld_command).to_owned(),
    );
    task_command_map.insert(
        "compile".to_string(),
        format!("{} compile", bld_command).to_owned(),
    );
    task_command_map.insert(
        "build".to_string(),
        format!("{} jar", bld_command).to_owned(),
    );
    task_command_map.insert(
        "release".to_string(),
        format!("{} uberjar", bld_command).to_owned(),
    );
    task_command_map.insert(
        "start".to_string(),
        format!("{} run", bld_command).to_owned(),
    );
    task_command_map.insert(
        "test".to_string(),
        format!("{} test", bld_command).to_owned(),
    );
    task_command_map.insert(
        "deps".to_string(),
        format!("{} dependency-tree", bld_command).to_owned(),
    );
    task_command_map.insert(
        "outdated".to_string(),
        format!("{} updates", bld_command).to_owned(),
    );
    task_command_map.insert(
        "clean".to_string(),
        format!("{} clean", bld_command).to_owned(),
    );
    task_command_map
}

fn get_bld_command() -> &'static str {
    if cfg!(windows) {
        let wrapper_available = std::env::current_dir()
            .map(|dir| dir.join("bld.bat").is_file())
            .unwrap_or(false);
        if wrapper_available {
            ".\\bld.bat"
        } else {
            "bld.bat"
        }
    } else {
        let wrapper_available = std::env::current_dir()
            .map(|dir| dir.join("bld").is_file())
            .unwrap_or(false);
        if wrapper_available { "./bld" } else { "bld" }
    }
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if let Some(command_line) = get_task_command_map().get(task) {
        run_command_line_with_args(command_line, args, verbose)
    } else {
        Err(KeeperError::ManagerTaskNotFound(task.to_owned(), "bld".to_string()).into_report())
    }
}
