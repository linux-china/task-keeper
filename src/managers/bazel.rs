use crate::command_utils::{run_command_line_with_args, CommandOutput};
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use std::path::Path;
use which::which;

/// Files of a repository root, followed by those of a package. `WORKSPACE` is no longer supported since Bazel 9.
const BUILD_FILES: &[&str] = &[
    "MODULE.bazel",
    "REPO.bazel",
    "WORKSPACE.bazel",
    "WORKSPACE",
    "BUILD.bazel",
    "BUILD",
];

pub fn is_available() -> bool {
    find_build_file(Path::new(".")).is_some()
}

/// The file by which the project is detected
pub fn get_build_file() -> &'static str {
    find_build_file(Path::new(".")).unwrap_or(BUILD_FILES[0])
}

/// `build` is often a directory, which is the same as `BUILD` on macOS and Windows.
fn find_build_file(dir: &Path) -> Option<&'static str> {
    BUILD_FILES.iter().copied().find(|file| dir.join(file).is_file())
}

pub fn is_command_available() -> bool {
    which("bazel").is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    task_command_map.insert("install".to_string(), "bazel fetch //...".to_string());
    task_command_map.insert("build".to_string(), "bazel build //...".to_string());
    task_command_map.insert(
        "deps".to_string(),
        "bazel query --notool_deps --noimplicit_deps 'deps(//...)'".to_string(),
    );
    task_command_map.insert("clean".to_string(), "bazel clean".to_string());
    task_command_map.insert("test".to_string(), "bazel test //...".to_string());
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
            "bazel".to_string()
        ).into_report())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_build_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_build_file(dir.path()), None);
        for file in BUILD_FILES {
            let path = dir.path().join(file);
            std::fs::create_dir(&path).unwrap();
            assert_eq!(find_build_file(dir.path()), None, "directory {}", file);
            std::fs::remove_dir(&path).unwrap();
            std::fs::write(&path, "").unwrap();
            assert_eq!(find_build_file(dir.path()), Some(*file));
            std::fs::remove_file(&path).unwrap();
        }
        // a repository root is also a package usually
        for file in ["BUILD.bazel", "MODULE.bazel"] {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        assert_eq!(find_build_file(dir.path()), Some("MODULE.bazel"));
    }
}
