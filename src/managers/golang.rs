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

/// Flags of `go test` and `go build` without value. The others take the next argument, such as `-run TestFoo`.
const GO_TEST_SWITCHES: &[&str] = &[
    "a", "artifacts", "asan", "benchmem", "buildvcs", "c", "cover", "failfast", "fullpath", "json", "linkshared",
    "modcacherw", "msan", "n", "race", "short", "trimpath", "v", "work", "x",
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
        task_command_map.insert("start".to_string(), "go run .".to_string());
    }
    task_command_map.insert("test".to_string(), "go test ./...".to_string());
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
/// All packages are tested by default, but only those given by users, such as `go test ./pkg -v`.
fn place_args<'a>(command_line: &'a str, args: &[&'a str]) -> (&'a str, Vec<&'a str>) {
    if let Some(go_list) = command_line.strip_suffix(" all") {
        return (go_list, [args, &["all"]].concat());
    }
    match command_line.strip_suffix(" ./...") {
        Some(go_test) if has_packages(args) => (go_test, args.to_vec()),
        _ => (command_line, args.to_vec()),
    }
}

/// Whether packages are given in arguments of `go test`, which may be placed after flags: `-run TestFoo ./pkg`.
fn has_packages(args: &[&str]) -> bool {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(flag) = arg.strip_prefix('-') else {
            return true;
        };
        let flag = flag.strip_prefix('-').unwrap_or(flag);
        if flag == "args" {
            // the rest is passed to the test binary
            return false;
        }
        let name = flag.strip_prefix("test.").unwrap_or(flag);
        if !flag.contains('=') && !GO_TEST_SWITCHES.contains(&name) {
            args.next();
        }
    }
    false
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
        assert_eq!(get_task_command_map_of(dir.path())["start"], "go run .");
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
        assert_eq!(place_args("go run .", &["./a"]), ("go run .", vec!["./a"]));
    }

    #[test]
    fn test_place_args_of_test() {
        let test_command = &get_task_command_map_of(Path::new("."))["test"];
        for (args, all_packages) in [
            (&[][..], true),
            (&["-v"], true),
            (&["-run", "Foo"], true),
            (&["-run=Foo", "--count", "1", "-test.v"], true),
            (&["-coverprofile", "./cover.out"], true),
            (&["-v", "-args", "./data"], true),
            (&["./pkg"], false),
            (&[".", "-fuzz", "FuzzFoo"], false),
            (&["-v", "./pkg"], false),
            (&["-test.v", "--race", "./pkg"], false),
            (&["-run", "Foo", "example.com/a/pkg"], false),
            (&["-run=Foo", "./pkg", "-args", "x"], false),
        ] {
            let command_line = if all_packages { "go test ./..." } else { "go test" };
            assert_eq!(place_args(test_command, args), (command_line, args.to_vec()), "{:?}", args);
        }
    }
}
