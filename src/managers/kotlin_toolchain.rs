use crate::command_utils::{CommandOutput, run_command_line_with_args};
use crate::common::find_file;
use crate::common::version::is_pre_release;
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use which::which;

/// The file by which the project is detected. A project with several modules may have `project.yaml` only.
pub fn find_project_file() -> Option<&'static str> {
    find_file(&["module.yaml", "project.yaml"])
}

/// `kotlin` may also be a directory of source code.
pub fn is_available() -> bool {
    std::env::current_dir().map(|dir| dir.join("kotlin").is_file()).unwrap_or(false) && find_project_file().is_some()
}

/// On Unix, `kotlin` in PATH is not used instead of the wrapper, because it may be that of the Kotlin compiler,
/// which runs classes and scripts.
pub fn is_command_available() -> bool {
    which(get_kotlin_command()).is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    let kotlin_command = get_kotlin_command();
    task_command_map.insert("compile".to_string(), format!("{} build", kotlin_command));
    task_command_map.insert("build".to_string(), format!("{} package", kotlin_command));
    task_command_map.insert("start".to_string(), format!("{} run", kotlin_command));
    task_command_map.insert("test".to_string(), format!("{} test", kotlin_command));
    task_command_map.insert("clean".to_string(), format!("{} clean", kotlin_command));
    if let Ok(wrapper_script) = std::fs::read_to_string("./kotlin") {
        task_command_map.insert(
            "self-update".to_string(),
            get_self_update_command_line(kotlin_command, &wrapper_script),
        );
    }
    task_command_map
}

/// `update` finds the latest release by itself, and does nothing if the wrapper already uses it.
/// It would downgrade a development version to the release, so `--dev` keeps such a wrapper on development versions.
fn get_self_update_command_line(kotlin_command: &str, wrapper_script: &str) -> String {
    let is_dev = wrapper_script
        .lines()
        .find_map(|line| line.strip_prefix("kotlin_cli_version="))
        .is_some_and(|version| is_pre_release(version.trim()));
    if is_dev {
        format!("{} update --dev", kotlin_command)
    } else {
        format!("{} update", kotlin_command)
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
        Err(KeeperError::ManagerTaskNotFound(task.to_owned(), "kotlin".to_string()).into_report())
    }
}

fn get_kotlin_command() -> &'static str {
    if cfg!(windows) {
        let wrapper_available = std::env::current_dir()
            .map(|dir| dir.join("kotlin.bat").is_file())
            .unwrap_or(false);
        if wrapper_available {
            ".\\kotlin.bat"
        } else {
            "kotlin.bat"
        }
    } else {
        let wrapper_available = std::env::current_dir()
            .map(|dir| dir.join("kotlin").is_file())
            .unwrap_or(false);
        if wrapper_available {
            "./kotlin"
        } else {
            "kotlin"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_self_update_never_downgrades() {
        let command_line = |version: &str| {
            let script = format!("#!/bin/sh\nset -e -u\nkotlin_cli_version={}\n", version);
            get_self_update_command_line("./kotlin", &script)
        };
        assert_eq!(command_line("0.11.0"), "./kotlin update");
        assert_eq!(command_line("0.15.0"), "./kotlin update");
        assert_eq!(command_line("0.16.0-dev-4736"), "./kotlin update --dev");
    }
}
