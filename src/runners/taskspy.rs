use crate::command_utils::{capture_task_list, run_command, CommandOutput};
use crate::common::pyproject::get_uv_tool_path;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::panic::resume_unwind;
use std::thread;
use which::which;

/// Root collection of `tasks.py`, or a nested one, which is a namespace of its tasks
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TasksPy {
    pub name: Option<String>,
    /// name of the task that is executed by the name of the collection
    pub default: Option<String>,
    pub tasks: Option<Vec<PyTask>>,
    pub collections: Option<Vec<TasksPy>>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PyTask {
    pub name: String,
    pub help: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
}

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("tasks.py").exists())
        .unwrap_or(false)
}

/// `invoke` installed by uv, whose directory may not be in PATH, or the one in PATH.
fn invoke_command() -> String {
    get_uv_tool_path("invoke").unwrap_or_else(|| "invoke".to_owned())
}

pub fn is_command_available() -> bool {
    get_uv_tool_path("invoke").is_some() || which("invoke").is_ok()
}

pub fn install() -> Result<CommandOutput, Report<KeeperError>> {
    run_command(
        "uv",
        &["tool", "install", "--python", "3.11", "invoke"],
        true,
    )
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let command_name = invoke_command();
    let list = |format: &str| capture_task_list(&command_name, &["--list", format]);
    // `tasks.py` may be slow to import, so both are executed at the same time
    let (json_text, flat_text) = thread::scope(|scope| {
        let flat_listing = scope.spawn(|| list("--list-format=flat"));
        let json_text = list("--list-format=json");
        (json_text, flat_listing.join().unwrap_or_else(|panic| resume_unwind(panic)))
    });
    // the reason of a failure, such as a syntax error, is the same for both
    parse_tasks(&json_text?, flat_text.as_deref().unwrap_or(""))
}

/// Parse the outputs of `invoke --list` in JSON and flat format.
///
/// Names are from the flat one, because JSON has the original names of tasks and collections, which can't be executed
/// if they are added by another name, e.g. `docs.add_task(build_docs, "build")` or `Collection(docs=docs_module)`.
/// Descriptions are from JSON, because the flat one wraps them.
///
/// The flat one is empty if invoke fails to print it: there is no space for descriptions in 80 columns if a name with
/// its aliases is too long.
fn parse_tasks(json_text: &str, flat_text: &str) -> Result<Vec<Task>, Report<KeeperError>> {
    let tasks_py = serde_json::from_str::<TasksPy>(json_text).change_context(KeeperError::InvalidTasksPy)?;
    let mut json_tasks = vec![];
    collect_tasks(&tasks_py, "", &mut json_tasks);
    let mut py_tasks = parse_flat_list(flat_text);
    if py_tasks.is_empty() {
        py_tasks = json_tasks;
    } else {
        let mut descriptions: HashMap<String, Option<String>> =
            json_tasks.into_iter().map(|task| (task.name, task.help)).collect();
        for task in &mut py_tasks {
            if let Some(help) = descriptions.remove(&task.name) {
                task.help = help;
            }
        }
    }
    Ok(py_tasks.iter().flat_map(to_tasks).collect())
}

/// Add tasks of the collection, then those of its nested collections, e.g. `docs.api.gen`.
fn collect_tasks(collection: &TasksPy, path: &str, py_tasks: &mut Vec<PyTask>) {
    let full_name = |name: &str| if path.is_empty() { name.to_owned() } else { format!("{path}.{name}") };
    for task in collection.tasks.iter().flatten() {
        let mut aliases: Vec<String> = task.aliases.iter().map(|alias| full_name(alias)).collect();
        if !path.is_empty() && collection.default.as_ref() == Some(&task.name) {
            aliases.push(path.to_owned());
        }
        py_tasks.push(PyTask { name: full_name(&task.name), help: task.help.clone(), aliases });
    }
    for nested in collection.collections.iter().flatten() {
        collect_tasks(nested, &full_name(nested.name.as_deref().unwrap_or("")), py_tasks);
    }
}

/// Parse lines such as `  docs.gen (docs, docs.g)   Generate docs`. The name of a collection is an alias of its
/// default task. The description is at least 3 spaces after the names, and may be continued in the next lines.
fn parse_flat_list(flat_text: &str) -> Vec<PyTask> {
    let task_re = Regex::new(r"^ {2}(\S.*?)(?: \(([^)]+)\))?(?: {3,}(.+))?$").unwrap();
    let mut py_tasks: Vec<PyTask> = vec![];
    for line in flat_text.lines().map(str::trim_end) {
        if let Some(captures) = task_re.captures(line) {
            py_tasks.push(PyTask {
                name: captures[1].to_owned(),
                help: captures.get(3).map(|help| help.as_str().to_owned()),
                aliases: captures
                    .get(2)
                    .map(|aliases| aliases.as_str().split(", ").map(str::to_owned).collect())
                    .unwrap_or_default(),
            });
        } else if line.starts_with("   ")
            && let Some(help) = py_tasks.last_mut().and_then(|task| task.help.as_mut())
        {
            help.push(' ');
            help.push_str(line.trim_start());
        }
    }
    py_tasks
}

/// The task and its aliases, which are hidden, but can be executed by name.
fn to_tasks(py_task: &PyTask) -> Vec<Task> {
    let mut tasks = vec![task!(py_task.name, "invoke", py_task.help.as_deref().unwrap_or(""))];
    for alias in &py_task.aliases {
        let mut task = task!(alias, "invoke", format!("Alias for {}", py_task.name));
        task.hidden = true;
        tasks.push(task);
    }
    tasks
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command(&invoke_command(), &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names and descriptions of tasks
    type Pairs = Vec<(String, String)>;

    /// Listed tasks, and hidden ones, which are aliases
    fn parse(json_text: &str, flat_text: &str) -> (Pairs, Pairs) {
        let (hidden, listed): (Vec<Task>, Vec<Task>) =
            parse_tasks(json_text, flat_text).unwrap().into_iter().partition(|task| task.hidden);
        let pairs = |tasks: Vec<Task>| tasks.into_iter().map(|task| (task.name, task.description)).collect();
        (pairs(listed), pairs(hidden))
    }

    fn pairs(tasks: &[(&str, &str)]) -> Pairs {
        tasks.iter().map(|(name, description)| (name.to_string(), description.to_string())).collect()
    }

    // outputs of invoke 3.0.4 for the same `tasks.py`, whose collection `api` is the module `api_docs`
    const JSON_LIST: &str = r#"{"name": "tasks", "help": null, "default": "build-all", "tasks": [
        {"name": "build-all", "help": "Build (all): the auto-generated docs, and   everything else", "aliases": ["bb", "b-2"]},
        {"name": "hello", "help": null, "aliases": []}], "collections": [
        {"name": "docs", "help": null, "default": "gen", "tasks": [
            {"name": "build-docs", "help": "Build docs, whose name is `build` in the collection", "aliases": []},
            {"name": "gen", "help": "Generate docs", "aliases": ["g"]}], "collections": [
            {"name": "api-docs", "help": null, "default": "html", "tasks": [
                {"name": "html", "help": null, "aliases": []}], "collections": []}]}]}"#;
    const FLAT_LIST: &str = "\
Available tasks:

  build-all (b-2, bb)        Build (all): the auto-generated docs, and
                             everything else
  hello
  docs.build                 Build docs, whose name is `build` in the
                             collection
  docs.gen (docs, docs.g)    Generate docs
  docs.api.html (docs.api)

Default task: build-all

";

    #[test]
    fn test_parse_namespaces_and_aliases() {
        let (listed, hidden) = parse(JSON_LIST, FLAT_LIST);
        assert_eq!(
            listed,
            pairs(&[
                ("build-all", "Build (all): the auto-generated docs, and   everything else"),
                ("hello", ""),
                // not `docs.build-docs`, which can't be executed
                ("docs.build", "Build docs, whose name is `build` in the collection"),
                ("docs.gen", "Generate docs"),
                ("docs.api.html", ""),
            ])
        );
        assert_eq!(
            hidden,
            pairs(&[
                ("b-2", "Alias for build-all"),
                ("bb", "Alias for build-all"),
                ("docs", "Alias for docs.gen"),
                ("docs.g", "Alias for docs.gen"),
                ("docs.api", "Alias for docs.api.html"),
            ])
        );
        // line breaks of Windows
        assert_eq!(parse(JSON_LIST, &FLAT_LIST.replace('\n', "\r\n")), (listed, hidden));
    }

    #[test]
    fn test_parse_only_json() {
        let (listed, hidden) = parse(JSON_LIST, "");
        let names = |tasks: Pairs| tasks.into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        assert_eq!(names(listed), ["build-all", "hello", "docs.build-docs", "docs.gen", "docs.api-docs.html"]);
        assert_eq!(names(hidden), ["bb", "b-2", "docs.g", "docs", "docs.api-docs"]);
        assert!(parse_tasks("Traceback", FLAT_LIST).is_err());
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("build", &["--verbose"], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
