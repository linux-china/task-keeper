use error_stack::Report;
use std::collections::BTreeMap;
use crate::command_utils::{run_command, CommandOutput};
use crate::common::{find_node_package_manager, get_npm_command, parse_package_json};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use which::which;

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("package.json").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    let package_json = parse_package_json().unwrap_or_default();
    let package_manager = get_npm_command(&package_json);
    which(package_manager).is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let package_json = parse_package_json()?;
    let runs_hooks = find_node_package_manager(&package_json).runs_hook_scripts();
    Ok(parse_tasks(&package_json.scripts.unwrap_or_default(), runs_hooks))
}

/// Hooks are hidden if the package manager executes them with their script, but they can be executed by name.
/// Otherwise they are normal scripts.
fn parse_tasks(scripts: &BTreeMap<String, String>, runs_hooks: bool) -> Vec<Task> {
    scripts
        .iter()
        .map(|(name, command)| {
            let mut task = task!(name, "npm", command);
            task.hidden = runs_hooks && is_hook_script(name, |n| scripts.contains_key(n));
            task
        })
        .collect()
}

/// `preX`/`postX` are npm hooks only when script `X` exists, e.g. `prebuild` for `build`,
/// while `preview`, `prettier` or `postcss` are normal scripts.
fn is_hook_script(name: &str, has_script: impl Fn(&str) -> bool) -> bool {
    ["pre", "post"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|base| !base.is_empty() && has_script(base))
    })
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let package_json = parse_package_json()?;
    let command_name = get_npm_command(&package_json);
    let args = build_args(command_name, task, task_args, global_args);
    run_command(command_name, &args, verbose)
}

fn build_args<'a>(
    command_name: &str,
    task: &'a str,
    task_args: &[&'a str],
    global_args: &[&'a str],
) -> Vec<&'a str> {
    let mut args = vec![];
    args.extend(global_args);
    args.push("run");
    args.push(task);
    // npm takes options after the script name as its own, while pnpm and yarn pass `--` to the script
    if command_name == "npm" && !task_args.is_empty() {
        args.push("--");
    }
    args.extend(task_args);
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runners::test_helper::{assert_run, describe};

    #[test]
    fn test_is_hook_script() {
        let scripts = ["build", "test", "preview", "prettier", "postcss", "prebuild", "posttest"];
        let has_script = |n: &str| scripts.contains(&n);
        assert!(is_hook_script("prebuild", has_script));
        assert!(is_hook_script("posttest", has_script));
        assert!(!is_hook_script("preview", has_script));
        assert!(!is_hook_script("prettier", has_script));
        assert!(!is_hook_script("postcss", has_script));
        assert!(!is_hook_script("prepare", has_script));
        assert!(!is_hook_script("build", has_script));
    }

    #[test]
    fn test_parse_tasks() {
        let names = ["build", "postbuild", "prebuild", "prepare", "preview"];
        let scripts = names.iter().map(|name| (name.to_string(), format!("echo {name}"))).collect();
        let parse = |runs_hooks: bool, hidden: bool| -> Vec<(String, String)> {
            parse_tasks(&scripts, runs_hooks)
                .into_iter()
                .filter(|task| task.hidden == hidden)
                .map(|task| (task.name, task.description))
                .collect()
        };
        let tasks = |names: &[&str]| -> Vec<(String, String)> {
            names.iter().map(|name| (name.to_string(), format!("echo {name}"))).collect()
        };
        assert_eq!(parse(true, false), tasks(&["build", "prepare", "preview"]));
        assert_eq!(parse(true, true), tasks(&["postbuild", "prebuild"]));
        assert_eq!(parse(false, false), tasks(&names));
        assert_eq!(parse(false, true), []);
    }

    #[test]
    fn test_build_args() {
        assert_eq!(
            build_args("npm", "hello", &["--name", "linux_china"], &["--silent"]),
            ["--silent", "run", "hello", "--", "--name", "linux_china"]
        );
        assert_eq!(build_args("npm", "hello", &[], &[]), ["run", "hello"]);
        for command_name in ["pnpm", "yarn", "bun"] {
            assert_eq!(
                build_args(command_name, "hello", &["--name", "linux_china"], &[]),
                ["run", "hello", "--name", "linux_china"]
            );
        }
    }

    #[test]
    fn test_parse() {
        let (hidden, listed): (Vec<Task>, Vec<Task>) = list_tasks().unwrap().into_iter().partition(|task| task.hidden);
        assert_eq!(describe(&listed), [("hello", "echo hello"), ("start", "echo start"), ("test", "this is a test result")]);
        assert_eq!(describe(&hidden), [("prehello", "echo prehello")]);
    }

    #[test]
    fn test_run() {
        assert_run(is_command_available(), run_task("start", &["--verbose"], &[], true));
    }
}
