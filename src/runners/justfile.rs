use crate::command_utils::{capture_task_list, run_command, CommandOutput};
use crate::common::find_file_ignore_case;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use which::which;

/// File names supported by just. Their case is ignored.
const TASK_FILES: &[&str] = &["justfile", ".justfile"];

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JustfileJson {
    pub recipes: BTreeMap<String, JustRecipe>,
    #[serde(default)]
    pub aliases: BTreeMap<String, JustAlias>,
    pub modules: Option<BTreeMap<String, JustfileJson>>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JustRecipe {
    pub name: String,
    pub doc: Option<String>,
    /// `[private]`, or the name starts with `_`
    #[serde(default)]
    pub private: bool,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JustAlias {
    /// name of the recipe without its module, e.g. `deep` for `alias d := a::c::deep`
    pub target: String,
    /// names, or objects for attributes with arguments
    #[serde(default)]
    pub attributes: Vec<serde_json::Value>,
}

/// Find the task file in the current directory. Just refuses to run if there are several ones.
pub fn find_task_file() -> Option<String> {
    find_file_ignore_case(TASK_FILES)
}

pub fn is_available() -> bool {
    find_task_file().is_some()
}

pub fn is_command_available() -> bool {
    which("just").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let json_text = capture_task_list("just", &["--unstable", "--dump", "--dump-format=json"])?;
    parse_tasks(&json_text)
}

/// Parse the output of `just --dump --dump-format=json`.
fn parse_tasks(json_text: &str) -> Result<Vec<Task>, Report<KeeperError>> {
    let justfile_json =
        serde_json::from_str::<JustfileJson>(json_text).change_context(KeeperError::InvalidJustfile)?;
    let mut tasks = vec![];
    collect_tasks(&justfile_json, "", &mut tasks);
    Ok(tasks)
}

/// Add recipes and aliases of the module, then those of its submodules, e.g. `a::c::deep`.
/// Private ones are hidden as in `just --list`, but just can execute them by name.
fn collect_tasks(justfile_json: &JustfileJson, module_path: &str, tasks: &mut Vec<Task>) {
    for (name, recipe) in &justfile_json.recipes {
        let mut task = task!(
            format!("{}{}", module_path, name),
            "just",
            recipe.doc.as_deref().unwrap_or("")
        );
        task.hidden = recipe.private;
        tasks.push(task);
    }
    for (name, alias) in &justfile_json.aliases {
        // the recipe may be in a submodule, but the module is unknown
        let recipe = justfile_json.recipes.get(&alias.target);
        let target_path = if recipe.is_some() { module_path } else { "" };
        let mut task = task!(
            format!("{}{}", module_path, name),
            "just",
            format!("Alias for {}{}", target_path, alias.target)
        );
        task.hidden = name.starts_with('_')
            || alias.attributes.iter().any(|attribute| attribute == "private")
            || recipe.is_some_and(|recipe| recipe.private);
        tasks.push(task);
    }
    for (name, module) in justfile_json.modules.iter().flatten() {
        collect_tasks(module, &format!("{}{}::", module_path, name), tasks);
    }
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.push("--unstable");
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command("just", &args, verbose)
}

/// Content of `justfile` created by `tk --init just`, depending on the project in the current directory
pub fn template() -> &'static str {
    let has_file = |name: &str| Path::new(name).exists();
    if has_file("build.zig") {
        include_str!("../templates/just/zig.just")
    } else if has_file("Cargo.toml") {
        include_str!("../templates/just/cargo.just")
    } else if has_file("uv.lock") {
        include_str!("../templates/just/uv.just")
    } else if has_file("requirements.txt") {
        include_str!("../templates/just/python-venv.just")
    } else {
        include_str!("../templates/just/justfile")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runners::test_helper::{assert_run, describe};

    /// Names and descriptions of tasks, which are listed or hidden
    fn parse(json_text: &str, hidden: bool) -> Vec<(String, String)> {
        parse_tasks(json_text)
            .unwrap()
            .into_iter()
            .filter(|task| task.hidden == hidden)
            .map(|task| (task.name, task.description))
            .collect()
    }

    fn pairs(tasks: &[(&str, &str)]) -> Vec<(String, String)> {
        tasks
            .iter()
            .map(|(name, description)| (name.to_string(), description.to_string()))
            .collect()
    }

    #[test]
    fn test_parse_tasks() {
        // output of just 1.59.0, without the fields that are not used
        let json_text = r#"{
          "aliases": {
            "_ub": {"attributes": [], "name": "_ub", "target": "build"},
            "ad": {"attributes": [], "name": "ad", "target": "deep"},
            "b": {"attributes": [], "name": "b", "target": "build"},
            "h": {"attributes": [], "name": "h", "target": "_hidden"},
            "pb": {"attributes": ["private"], "name": "pb", "target": "build"}
          },
          "recipes": {
            "_hidden": {"attributes": [], "doc": null, "name": "_hidden", "private": true},
            "build": {"attributes": [{"group": "g"}, "linux"], "doc": "Build it", "name": "build", "private": false},
            "priv": {"attributes": ["private"], "doc": null, "name": "priv", "private": true}
          },
          "modules": {
            "a": {
              "aliases": {"x": {"attributes": [], "name": "x", "target": "foo"}},
              "recipes": {
                "_u": {"attributes": [], "doc": null, "name": "_u", "private": true},
                "foo": {"attributes": [], "doc": "Foo doc", "name": "foo", "private": false}
              },
              "modules": {
                "c": {
                  "aliases": {"dd": {"attributes": [], "name": "dd", "target": "deep"}},
                  "recipes": {"deep": {"attributes": [], "doc": "Deep doc", "name": "deep", "private": false}},
                  "modules": {}
                }
              }
            }
          }
        }"#;
        assert_eq!(
            parse(json_text, false),
            pairs(&[
                ("build", "Build it"),
                // `alias ad := a::c::deep`
                ("ad", "Alias for deep"),
                ("b", "Alias for build"),
                ("a::foo", "Foo doc"),
                ("a::x", "Alias for a::foo"),
                ("a::c::deep", "Deep doc"),
                ("a::c::dd", "Alias for a::c::deep"),
            ])
        );
        assert_eq!(
            parse(json_text, true),
            pairs(&[
                ("_hidden", ""),
                ("priv", ""),
                ("_ub", "Alias for build"),
                ("h", "Alias for _hidden"),
                ("pb", "Alias for build"),
                ("a::_u", ""),
            ])
        );
    }

    #[test]
    fn test_parse_tasks_of_old_versions() {
        // no modules, and no attributes of aliases
        let json_text = r#"{
          "aliases": {"b": {"name": "b", "target": "build"}},
          "recipes": {"build": {"doc": null, "name": "build", "private": false}}
        }"#;
        assert_eq!(parse(json_text, false), pairs(&[("build", ""), ("b", "Alias for build")]));
        assert_eq!(parse(r#"{"recipes": {}}"#, false), []);
        assert!(parse_tasks("").is_err());
    }

    #[test]
    fn test_parse() {
        match list_tasks() {
            Ok(tasks) => {
                let tasks = describe(&tasks);
                // other recipes are for the development of this project, and may be changed
                for task in [("help", "display help"), ("hello", ""), ("hello2", "")] {
                    assert!(tasks.contains(&task), "{:?} is not in {:?}", task, tasks);
                }
            }
            Err(err) => assert!(!is_command_available(), "{:?}", err),
        }
    }

    #[test]
    fn test_run() {
        assert_run(is_command_available(), run_task("hello", &[], &[], true));
    }
}
