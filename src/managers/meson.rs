use crate::command_utils::{run_command_line, run_command_line_with_args, CommandOutput};
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use std::path::Path;
use which::which;

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("meson.build").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("meson").is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    let build_dir = get_build_dir();
    task_command_map.insert("sync".to_string(), "meson setup builddir".to_string());
    task_command_map.insert(
        "compile".to_string(),
        format!("meson compile -C {}", &build_dir),
    );
    task_command_map.insert("build".to_string(), format!("meson dist -C {}", &build_dir));
    task_command_map.insert(
        "test".to_string(),
        format!("meson test -C {}", &build_dir),
    );
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if let Some(command_line) = get_task_command_map().get(task) {
        // if it fails, the caller reports the failure and its exit code
        let mut configured = CommandOutput::default();
        if task != "sync" {
            let build_dir = get_build_dir();
            if !is_configured(Path::new(&build_dir)) {
                configured = run_command_line(&format!("meson setup {}", build_dir), verbose)?;
            }
        }
        configured.and_then(|| run_command_line_with_args(command_line, args, verbose))
    } else {
        Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "meson".to_string()
        ).into_report())
    }
}

/// Meson writes `coredata.dat` when the setup succeeds, so the directory left by a failed setup is not configured.
fn is_configured(build_dir: &Path) -> bool {
    build_dir.join("meson-private").join("coredata.dat").exists()
}

fn get_build_dir() -> String {
    let paths = std::fs::read_dir(".").unwrap();
    for path in paths {
        let child = path.unwrap().path();
        if child.is_dir() {
            if child.join("compile_commands.json").exists() {
                return child.to_str().unwrap().to_owned();
            }
        }
    }
    "builddir".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_configured() {
        let dir = tempfile::tempdir().unwrap();
        let build_dir = dir.path().join("builddir");
        assert!(!is_configured(&build_dir));
        std::fs::create_dir_all(build_dir.join("meson-private")).unwrap();
        assert!(!is_configured(&build_dir));
        std::fs::write(build_dir.join("meson-private").join("coredata.dat"), "").unwrap();
        assert!(is_configured(&build_dir));
    }

    #[test]
    fn test_commands() {
        for (task, command_line) in get_task_command_map() {
            assert!(command_line.starts_with("meson "), "{}: {}", task, command_line);
        }
    }
}
