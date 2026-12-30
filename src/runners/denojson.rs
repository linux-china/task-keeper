use crate::command_utils::{run_command, CommandOutput};
use crate::common::text::read_text;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};
use jsonc_parser::parse_to_serde_value;
use serde::Deserialize;
use std::collections::BTreeMap;
use which::which;

#[derive(Deserialize, Debug, Default)]
struct DenoJson {
    pub tasks: Option<BTreeMap<String, TaskDefinition>>,
}

#[derive(Deserialize, Debug)]
#[serde(untagged)]
enum TaskDefinition {
    Command(String),
    // Deno 2: all fields are optional, e.g. a task with `dependencies` only
    Object {
        description: Option<String>,
        command: Option<String>,
        dependencies: Option<Vec<String>>,
    },
}

impl TaskDefinition {
    fn description(self) -> String {
        match self {
            TaskDefinition::Command(command) => command,
            TaskDefinition::Object {
                description,
                command,
                dependencies,
            } => description
                .or(command)
                .or(dependencies.map(|names| format!("depends on: {}", names.join(", "))))
                .unwrap_or_default(),
        }
    }
}

/// Find the config file in the current directory, `deno.json` is preferred like Deno.
pub fn find_config_file() -> Option<&'static str> {
    let dir = std::env::current_dir().ok()?;
    ["deno.json", "deno.jsonc"]
        .into_iter()
        .find(|name| dir.join(name).exists())
}

pub fn is_available() -> bool {
    find_config_file().is_some()
}

pub fn is_command_available() -> bool {
    which("deno").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    std::env::current_dir()
        .map(|dir| dir.join(find_config_file().unwrap_or("deno.json")))
        .map(|path| read_text(path).unwrap_or("{}".to_owned()))
        .change_context(KeeperError::InvalidDenoJson)
        .and_then(|data| parse_tasks(&data))
}

/// Parse tasks from `deno.json` or `deno.jsonc`, both can contain comments and trailing commas.
fn parse_tasks(data: &str) -> Result<Vec<Task>, Report<KeeperError>> {
    // an empty file is parsed as null
    let deno_json = parse_to_serde_value::<Option<DenoJson>>(data, &Default::default())
        .change_context(KeeperError::InvalidDenoJson)?
        .unwrap_or_default();
    Ok(deno_json
        .tasks
        .unwrap_or_default()
        .into_iter()
        .map(|(name, definition)| task!(name, "deno", definition.description()))
        .collect())
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.extend(global_args);
    args.push("task");
    args.push(task);
    args.extend(task_args);
    unsafe {
        std::env::set_var("DENO_FUTURE", "1");
    }
    run_command("deno", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_tasks() {
        let data = r#"{
  // tasks of the project
  "tasks": {
    "all": {"dependencies": ["build", "lint"]},
    "build": {"command": "deno run build.ts", "dependencies": ["hello"]},
    "hello": "echo hello", /* string */
    "lint": {"description": "Lint the code", "command": "deno lint"},
  },
}"#;
        let tasks: Vec<(String, String)> = parse_tasks(data)
            .unwrap()
            .into_iter()
            .map(|task| (task.name, task.description))
            .collect();
        let expected = [
            ("all", "depends on: build, lint"),
            ("build", "deno run build.ts"),
            ("hello", "echo hello"),
            ("lint", "Lint the code"),
        ];
        assert_eq!(
            tasks,
            expected.map(|(name, description)| (name.to_owned(), description.to_owned()))
        );
    }

    #[test]
    fn test_parse_without_tasks() {
        assert!(parse_tasks("").unwrap().is_empty());
        assert!(parse_tasks(r#"{"imports": {}}"#).unwrap().is_empty());
        assert!(parse_tasks(r#"{"tasks": "#).is_err());
    }

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("first", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
