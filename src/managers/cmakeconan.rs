use crate::command_utils::{run_command_line, run_command_line_with_args, CommandOutput};
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use std::path::Path;
use which::which;

const DEBUG_DIR: &str = "cmake-build-debug";
const RELEASE_DIR: &str = "cmake-build-release";

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("conanfile.txt").exists() || dir.join("CMakeLists.txt").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("cmake").is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    get_task_command_map_of(
        Path::new("."),
        &get_build_dir(DEBUG_DIR),
        &get_build_dir(RELEASE_DIR),
    )
}

fn get_task_command_map_of(
    dir: &Path,
    cmake_binary_dir: &str,
    release_binary_dir: &str,
) -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    task_command_map.insert(
        "compile".to_string(),
        format!("cmake -B {} -DCMAKE_BUILD_TYPE=Debug", cmake_binary_dir),
    );
    task_command_map.insert(
        "build".to_string(),
        format!("cmake --build {}", cmake_binary_dir),
    );
    task_command_map.insert(
        "release".to_string(),
        // `--config` is for multi-config generators, such as Visual Studio and Xcode,
        // which ignore `CMAKE_BUILD_TYPE`
        format!("cmake --build {} --config Release", release_binary_dir),
    );
    task_command_map.insert(
        "clean".to_string(),
        format!("cmake --build {} --target clean", cmake_binary_dir),
    );
    if dir.join("conanfile.txt").exists() || dir.join("conanfile.py").exists() {
        task_command_map.insert(
            "install".to_string(),
            format!(
                "conan install . -s build_type=Debug --output-folder={}",
                cmake_binary_dir
            ),
        );
        task_command_map.insert("deps".to_string(), "conan graph info .".to_string());
    }
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    // if it fails, the caller reports the failure and its exit code
    let mut configured = CommandOutput::default();
    if task == "build" {
        if !std::env::current_dir()
            .map(|dir| dir.join(DEBUG_DIR).exists())
            .unwrap_or(false)
        {
            // run compile first
            configured = run_command_line(get_task_command_map().get("compile").unwrap(), verbose)?;
        }
    } else if task == "release" {
        // build type is chosen when configuring, and the directory given by CMAKE_BINARY_DIR
        // may be configured as Debug, so always configure it
        let configure = format!(
            "cmake -B {} -DCMAKE_BUILD_TYPE=Release",
            get_build_dir(RELEASE_DIR)
        );
        configured = run_command_line(&configure, verbose)?;
    }
    if let Some(command_line) = get_task_command_map().get(task) {
        configured.and_then(|| run_command_line_with_args(command_line, args, verbose))
    } else {
        Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "cmake".to_string()
        ).into_report())
    }
}

fn get_build_dir(default_dir: &str) -> String {
    std::env::var("CMAKE_BINARY_DIR").unwrap_or(default_dir.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conan_tasks_depend_on_conanfile() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("CMakeLists.txt"), "").unwrap();
        let commands = get_task_command_map_of(dir.path(), "debug", "release");
        assert!(!commands.contains_key("install"));
        assert!(!commands.contains_key("deps"));
        assert_eq!(commands["build"], "cmake --build debug");
        assert_eq!(commands["release"], "cmake --build release --config Release");
        for file in ["conanfile.txt", "conanfile.py"] {
            let conan_file = dir.path().join(file);
            std::fs::write(&conan_file, "").unwrap();
            let commands = get_task_command_map_of(dir.path(), "debug", "release");
            assert_eq!(
                commands["install"],
                "conan install . -s build_type=Debug --output-folder=debug"
            );
            assert_eq!(commands["deps"], "conan graph info .");
            std::fs::remove_file(&conan_file).unwrap();
        }
    }
}
