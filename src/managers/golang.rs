use crate::command_utils::{run_command_line_with_args, CommandOutput};
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use std::path::Path;
use which::which;

/// Config files accepted by GoReleaser: https://goreleaser.com/customization/
const GORELEASER_CONFIG_FILES: &[&str] = &[
    ".config/goreleaser.yml",
    ".config/goreleaser.yaml",
    ".goreleaser.yml",
    ".goreleaser.yaml",
    "goreleaser.yml",
    "goreleaser.yaml",
];

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("go.mod").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("go").is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    get_task_command_map_of(Path::new("."))
}

fn get_task_command_map_of(dir: &Path) -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    task_command_map.insert("install".to_string(), "go mod download".to_string());
    task_command_map.insert("compile".to_string(), "go build".to_string());
    task_command_map.insert("build".to_string(), "go build".to_string());
    if GORELEASER_CONFIG_FILES.iter().any(|file| dir.join(file).exists()) {
        task_command_map.insert(
            "release".to_string(),
            "goreleaser release --clean".to_string(),
        );
    } else {
        task_command_map.insert(
            "release".to_string(),
            // single quotes are not quotes on Windows
            "go build -ldflags \"-s -w\"".to_string(),
        );
    }
    if dir.join("main.go").exists() {
        task_command_map.insert("start".to_string(), "go run main.go".to_string());
    }
    task_command_map.insert("test".to_string(), "go test".to_string());
    task_command_map.insert("deps".to_string(), "go list -m all".to_string());
    task_command_map.insert("doc".to_string(), "go doc".to_string());
    task_command_map.insert("clean".to_string(), "go clean".to_string());
    task_command_map.insert("outdated".to_string(), "go list -u -m all".to_string());
    task_command_map.insert("update".to_string(), "go get -u".to_string());
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if let Some(command_line) = get_task_command_map().get(task) {
        let (command_line, args) = place_args(command_line, args);
        run_command_line_with_args(command_line, &args, verbose)
    } else {
        Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "go".to_string()
        ).into_report())
    }
}

/// `go list` stops parsing flags at the first module, so arguments are placed before `all`:
/// `go list -m all -json` fails with "module -json: not a known dependency".
fn place_args<'a>(command_line: &'a str, args: &[&'a str]) -> (&'a str, Vec<&'a str>) {
    match command_line.strip_suffix(" all") {
        Some(go_list) => (go_list, [args, &["all"]].concat()),
        None => (command_line, args.to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_release_and_start_depend_on_files() {
        let dir = tempfile::tempdir().unwrap();
        let commands = get_task_command_map_of(dir.path());
        assert_eq!(commands["release"], "go build -ldflags \"-s -w\"");
        assert!(!commands.contains_key("start"));
        std::fs::write(dir.path().join("main.go"), "package main").unwrap();
        assert_eq!(get_task_command_map_of(dir.path())["start"], "go run main.go");
        std::fs::create_dir(dir.path().join(".config")).unwrap();
        for file in GORELEASER_CONFIG_FILES {
            let config_file = dir.path().join(file);
            std::fs::write(&config_file, "version: 2").unwrap();
            let commands = get_task_command_map_of(dir.path());
            assert_eq!(commands["release"], "goreleaser release --clean", "{}", file);
            std::fs::remove_file(&config_file).unwrap();
        }
    }

    #[test]
    fn test_place_args() {
        assert_eq!(
            place_args("go list -m all", &["-json"]),
            ("go list -m", vec!["-json", "all"])
        );
        assert_eq!(
            place_args("go list -m all", &[]),
            ("go list -m", vec!["all"])
        );
        assert_eq!(
            place_args("go test", &["-run", "Foo"]),
            ("go test", vec!["-run", "Foo"])
        );
    }
}
