use crate::command_utils::{run_command, CommandOutput};
use crate::common::parse_composer_json;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::Report;
use serde_json::Value;
use std::collections::BTreeMap;
use which::which;

/// Events of Composer, which executes their scripts by itself, such as `post-install-cmd` after `composer install`.
/// Other names with `pre-` or `post-`, such as `pre-commit`, are normal scripts.
const EVENTS: &[&str] = &[
    // commands
    "pre-install-cmd",
    "post-install-cmd",
    "pre-update-cmd",
    "post-update-cmd",
    "pre-status-cmd",
    "post-status-cmd",
    "pre-archive-cmd",
    "post-archive-cmd",
    "pre-autoload-dump",
    "post-autoload-dump",
    "post-root-package-install",
    "post-create-project-cmd",
    // installer and packages
    "pre-operations-exec",
    "pre-package-install",
    "post-package-install",
    "pre-package-update",
    "post-package-update",
    "pre-package-uninstall",
    "post-package-uninstall",
    // plugins
    "pre-file-download",
    "post-file-download",
    "pre-command-run",
    "pre-pool-create",
    // Composer 1 only
    "pre-dependencies-solving",
    "post-dependencies-solving",
];

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("composer.json").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("composer").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    parse_composer_json().map(|composer_json| parse_tasks(&composer_json.scripts.unwrap_or_default()))
}

fn parse_tasks(scripts: &BTreeMap<String, Value>) -> Vec<Task> {
    scripts
        .iter()
        .filter(|(name, _)| !EVENTS.contains(&name.as_str()))
        .map(|(name, command)| {
            // an array of commands is displayed as JSON
            let desc = command.as_str().map(str::to_owned).unwrap_or_else(|| command.to_string());
            task!(name, "composer", desc)
        })
        .collect()
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let args = build_args(task, task_args, global_args);
    run_command("composer", &args, verbose)
}

fn build_args<'a>(task: &'a str, task_args: &[&'a str], global_args: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![];
    args.extend(global_args);
    args.push("run-script");
    args.push(task);
    // Composer takes options after the script name as its own, and fails if they are unknown
    if !task_args.is_empty() {
        args.push("--");
    }
    args.extend(task_args);
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_tasks() {
        let json = r#"{
            "class": "MyVendor\\MyClass::run",
            "multi": ["curl --version", "@test"],
            "one": "php -r \"echo 1;\"",
            "post-install-cmd": "echo hidden",
            "quoted": "\"./my bin/run\" --all",
            "test": "phpunit"
        }"#;
        let tasks: Vec<(String, String)> = parse_tasks(&serde_json::from_str(json).unwrap())
            .into_iter()
            .map(|task| (task.name, task.description))
            .collect();
        let expected = [
            ("class", r"MyVendor\MyClass::run"),
            ("multi", r#"["curl --version","@test"]"#),
            ("one", r#"php -r "echo 1;""#),
            ("quoted", r#""./my bin/run" --all"#),
            ("test", "phpunit"),
        ];
        assert_eq!(tasks, expected.map(|(name, desc)| (name.to_owned(), desc.to_owned())));
    }

    #[test]
    fn test_build_args() {
        assert_eq!(
            build_args("test", &["--filter=Foo", "x"], &["--no-interaction"]),
            ["--no-interaction", "run-script", "test", "--", "--filter=Foo", "x"]
        );
        assert_eq!(build_args("test", &[], &[]), ["run-script", "test"]);
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("my-ip", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
