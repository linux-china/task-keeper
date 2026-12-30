use crate::command_utils::{list_tasks_from_usage, run_command, CommandOutput};
use crate::common::text::read_text;
use crate::errors::KeeperError;
use crate::managers::golang::is_go_file;
use crate::models::Task;
use crate::runners::xtask::parse_tasks;
use error_stack::Report;
use std::path::Path;

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("go.mod").exists() && dir.join("xtask/main.go").exists())
        .unwrap_or(false)
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    list_tasks_from_usage("go", &["run", get_package(Path::new("xtask")), "--help"], |usage| parse_tasks(usage, "xtask-go"))
}

/// Package for `go run`. Only `./xtask` compiles the other files of the package, such as `xtask/helper.go`.
///
/// `xtask/main.go` is used if there are no such files, because it also works if `./xtask` doesn't: `main.go` is excluded
/// from the package by `//go:build ignore`, or `xtask` is another module with its own `go.mod`.
fn get_package(xtask_dir: &Path) -> &'static str {
    let has_other_files = std::fs::read_dir(xtask_dir)
        .is_ok_and(|entries| entries.flatten().any(|entry| entry.file_name() != "main.go" && is_go_file(&entry)));
    if has_other_files && !is_ignored(&xtask_dir.join("main.go")) { "./xtask" } else { "xtask/main.go" }
}

/// Whether the file is a standalone script with `//go:build ignore`, which must be before `package`.
fn is_ignored(file: &Path) -> bool {
    read_text(file).is_ok_and(|code| {
        code.lines()
            .map(str::trim)
            .take_while(|line| !line.starts_with("package "))
            .any(|line| line.strip_prefix("//go:build ").is_some_and(|constraint| constraint.trim() == "ignore"))
    })
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.push("run");
    args.push(get_package(Path::new("xtask")));
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command("go", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_package() {
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, code: &str| std::fs::write(dir.path().join(file), code).unwrap();
        write("main.go", "package main\n");
        // not compiled as a part of the package
        for file in ["go.mod", "main_test.go", "_old.go", ".old.go"] {
            write(file, "");
        }
        assert_eq!(get_package(dir.path()), "xtask/main.go");
        write("helper.go", "package main\n");
        assert_eq!(get_package(dir.path()), "./xtask");
        for (code, package) in [
            ("//go:build ignore\n\npackage main\n", "xtask/main.go"),
            ("// Tasks\r\n\r\n//go:build ignore\r\n\r\npackage main\r\n", "xtask/main.go"),
            ("\u{FEFF}//go:build ignore\n\npackage main\n", "xtask/main.go"),
            ("//go:build !windows\n\npackage main\n", "./xtask"),
            ("package main\n\n//go:build ignore\n", "./xtask"),
        ] {
            write("main.go", code);
            assert_eq!(get_package(dir.path()), package, "{code}");
        }
    }
}
