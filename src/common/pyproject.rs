use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use toml::Value;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PyProjectToml {
    pub tool: Option<Tool>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct Tool {
    #[serde(rename = "rye")]
    pub uv: Option<ToolUv>,
    pub poetry: Option<ToolPoetry>,
    pub poe: Option<PeoTasks>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct ToolUv {
    pub scripts: Option<BTreeMap<String, toml::Value>>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct PeoTasks {
    pub tasks: Option<BTreeMap<String, toml::Value>>,
}

impl ToolUv {
    pub fn get_scripts(&self) -> Option<BTreeMap<String, String>> {
       let scripts =  self.scripts.as_ref().map(|scripts| {
            scripts
                .iter()
                .map(|(key, value)| {
                    let description: String = match value {
                        toml::Value::String(value) => value.to_string(),
                        toml::Value::Table(table) => table
                            .get("cmd")
                            .map(|value| convert_toml_value(&value))
                            .unwrap_or("".to_owned()),
                        _ => "".to_owned(),
                    };
                    return (key.clone(), description);
                })
                .collect()
        });
        scripts
    }
}

fn convert_toml_value(value: &toml::Value) -> String {
    match value {
        Value::String(text) => text.to_owned().trim_matches('"').to_owned(),
        Value::Integer(num) => num.to_string(),
        Value::Float(num) => num.to_string(),
        Value::Boolean(bool_value) => bool_value.to_string(),
        Value::Datetime(datetime) => datetime.to_string(),
        Value::Array(arr) => arr
            .iter()
            .map(|v| convert_toml_value(v))
            .collect::<Vec<String>>()
            .join(" "),
        Value::Table(_) => "".to_owned(),
    }
}

impl PeoTasks {
    /// Names and descriptions of tasks. Private ones, such as `_build`, are excluded instead of hidden,
    /// because poe refuses to execute them by name. They are only for other tasks.
    pub fn get_tasks(&self) -> Option<BTreeMap<String, String>> {
        self.tasks.as_ref().map(|tasks| {
            tasks
                .iter()
                .filter(|(name, _)| !name.starts_with('_'))
                .map(|(name, task)| (name.clone(), poe_task_description(task)))
                .collect()
        })
    }
}

/// `help` of the task, or what it executes if there is no help
fn poe_task_description(task: &Value) -> String {
    task.get("help")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|help| !help.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| poe_task_content(task))
}

/// What the task executes, such as `pytest` of `{ cmd = "pytest" }`. A table has exactly one key for the task type.
fn poe_task_content(task: &Value) -> String {
    match task {
        Value::String(text) => text.trim().to_owned(),
        Value::Array(subtasks) => join_poe_subtasks(subtasks, false),
        Value::Table(table) => {
            let subtasks = |key: &str| table.get(key).and_then(Value::as_array);
            if let Some(subtasks) = subtasks("sequence") {
                join_poe_subtasks(subtasks, false)
            } else if let Some(subtasks) = subtasks("parallel") {
                join_poe_subtasks(subtasks, true)
            } else if table.contains_key("switch") {
                let control = table.get("control").map(poe_task_content).unwrap_or_default();
                format!("switch ({control})")
            } else {
                ["cmd", "script", "shell", "expr", "ref"]
                    .iter()
                    .find_map(|key| table.get(*key).and_then(Value::as_str))
                    .map(|text| text.trim().to_owned())
                    .unwrap_or_default()
            }
        }
        _ => "".to_owned(),
    }
}

/// `a && b` for a sequence, and `a & b` for parallel tasks
fn join_poe_subtasks(subtasks: &[Value], parallel: bool) -> String {
    subtasks
        .iter()
        .map(|subtask| match subtask {
            // an array in a sequence is executed in parallel, and that in parallel tasks is a sequence
            Value::Array(subtasks) => format!("({})", join_poe_subtasks(subtasks, !parallel)),
            Value::Table(table) if table.contains_key("sequence") || table.contains_key("parallel") => {
                format!("({})", poe_task_content(subtask))
            }
            _ => poe_task_content(subtask),
        })
        .collect::<Vec<String>>()
        .join(if parallel { " & " } else { " && " })
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct ToolPoetry {
    scripts: Option<BTreeMap<String, toml::Value>>,
}

impl ToolPoetry {
    pub fn get_scripts(&self) -> Option<BTreeMap<String, String>> {
        self.scripts.as_ref().map(|scripts| {
            scripts
                .iter()
                .map(|(key, value)| {
                    let description: String = match value {
                        toml::Value::String(value) => value.to_string(),
                        // `reference` is for files, such as `{ reference = "run.sh", type = "file" }`
                        toml::Value::Table(table) => table
                            .get("callable")
                            .or_else(|| table.get("reference"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        _ => "".to_owned(),
                    };
                    return (key.clone(), description);
                })
                .collect()
        })
    }
}

impl PyProjectToml {
    pub fn get_default_project() -> Result<Self, std::io::Error> {
        if let Ok(pyproject_file) = std::env::current_dir().map(|dir| dir.join("pyproject.toml")) {
            let text = std::fs::read_to_string(pyproject_file).unwrap_or("".to_owned());
            toml::from_str(&text)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        } else {
            Err(
                std::io::Error::new(std::io::ErrorKind::NotFound, "pyproject.toml not found")
                    .into(),
            )
        }
    }

    pub fn uv_available(&self) -> bool {
        self.tool
            .as_ref()
            .map(|tool| tool.uv.is_some())
            .unwrap_or(false)
    }

    pub fn poetry_available(&self) -> bool {
        self.tool
            .as_ref()
            .map(|tool| tool.poetry.is_some())
            .unwrap_or(false)
    }

    pub fn poe_available(&self) -> bool {
        self.tool
            .as_ref()
            .map(|tool| tool.poe.is_some())
            .unwrap_or(false)
    }

    pub fn get_uv_scripts(&self) -> Option<BTreeMap<String, String>> {
        self.tool
            .as_ref()
            .and_then(|tool| tool.uv.as_ref())
            .and_then(|uv| uv.get_scripts().clone())
    }

    pub fn get_uv_script(&self, script_name: &str) -> Option<toml::Value> {
        if let Some(tool) = self.tool.as_ref()
            && let Some(uv) = tool.uv.as_ref()
            && let Some(scripts) = uv.scripts.as_ref()
            && let Some(script) = scripts.get(script_name)
        {
            Some(script.clone())
        } else {
            None
        }
    }

    pub fn get_poetry_scripts(&self) -> Option<BTreeMap<String, String>> {
        self.tool
            .as_ref()
            .and_then(|tool| tool.poetry.as_ref())
            .and_then(|poetry| poetry.get_scripts().clone())
    }

    pub fn get_poe_tasks(&self) -> Option<BTreeMap<String, String>> {
        self.tool
            .as_ref()
            .and_then(|tool| tool.poe.as_ref())
            .and_then(|peo_tasks| peo_tasks.get_tasks().clone())
    }

    pub fn venv_bin_path(&self) -> PathBuf {
        let bin_dir = if cfg!(windows) { "Scripts" } else { "bin" };
        self.venv_path().join(bin_dir)
    }

    pub fn venv_python_path(&self) -> PathBuf {
        self.venv_bin_path().join(python_command())
    }

    pub fn venv_path(&self) -> PathBuf {
        std::env::current_dir().unwrap().join(".venv")
    }
}

/// Python interpreter command: Windows venvs and official installers only ship `python.exe`
pub fn python_command() -> &'static str {
    if cfg!(windows) { "python" } else { "python3" }
}

pub fn get_uv_tool_path(tool_name: &str) -> Option<String> {
    let user_home = dirs::home_dir();
    if let Some(user_home) = user_home {
        // uv installs tools as `<tool>.exe` on Windows
        let tool_file = format!("{}{}", tool_name, std::env::consts::EXE_SUFFIX);
        let tool_bin = user_home.join(".local").join("bin").join(tool_file);
        if tool_bin.exists() {
            return Some(tool_bin.to_string_lossy().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_default_project() {
        let pyproject = PyProjectToml::get_default_project().unwrap();
        println!("{:#?}", pyproject);
        // println!("{:#?}", pyproject.get_poe_tasks());
    }

    fn assert_descriptions(tasks: Option<BTreeMap<String, String>>, expected: &[(&str, &str)]) {
        let expected: Vec<(String, String)> =
            expected.iter().map(|(name, text)| (name.to_string(), text.to_string())).collect();
        assert_eq!(tasks.unwrap().into_iter().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn test_descriptions_of_poe_tasks() {
        let pyproject: PyProjectToml = toml::from_str(
            r#"
[tool.poe.tasks]
array = ["plain", "_build", { cmd = "echo inline" }, ["plain", "shell"]]
blank-help = { help = " ", cmd = "pytest" }
cmd = { cmd = "pytest -m \"not slow\"" }
expr = { expr = "1 + 1" }
help = { help = "Say \"hi\"", cmd = "echo hi" }
help-of-sequence = { help = "Run all", sequence = ["plain", "shell"] }
multi-line = { shell = """

echo a
echo b
""" }
parallel = { parallel = ["plain", { ref = "shell" }, ["cmd", "expr"]] }
plain = "echo \"plain\" 'x'"
ref = { ref = "plain --flag" }
script = { script = "demo:main('a')" }
sequence = { sequence = ["plain", { shell = "echo $HOME" }, { parallel = ["cmd", "expr"] }] }
shell = { shell = "echo a | cat" }
unknown = { unknown = "a" }
_build = "echo private"
_private = { help = "Private", cmd = "echo private" }

[tool.poe.tasks.switch]
control = { expr = "sys.platform" }
[[tool.poe.tasks.switch.switch]]
case = "linux"
cmd = "echo linux"
[[tool.poe.tasks.switch.switch]]
cmd = "echo other"
"#,
        )
        .unwrap();
        assert_descriptions(
            pyproject.get_poe_tasks(),
            &[
                ("array", "plain && _build && echo inline && (plain & shell)"),
                ("blank-help", "pytest"),
                ("cmd", "pytest -m \"not slow\""),
                ("expr", "1 + 1"),
                ("help", "Say \"hi\""),
                ("help-of-sequence", "Run all"),
                ("multi-line", "echo a\necho b"),
                ("parallel", "plain & shell & (cmd && expr)"),
                ("plain", "echo \"plain\" 'x'"),
                ("ref", "plain --flag"),
                ("script", "demo:main('a')"),
                ("sequence", "plain && echo $HOME && (cmd & expr)"),
                ("shell", "echo a | cat"),
                ("switch", "switch (sys.platform)"),
                ("unknown", ""),
            ],
        );
    }

    #[test]
    fn test_descriptions_of_poetry_scripts() {
        let pyproject: PyProjectToml = toml::from_str(
            r#"
[tool.poetry.scripts]
callable = { callable = "demo:test.run", extras = ["test"] }
extras = { extras = ["test"] }
file = { reference = "scripts/run.sh", type = "file" }
serve = "demo:main"
"#,
        )
        .unwrap();
        assert_descriptions(
            pyproject.get_poetry_scripts(),
            &[
                ("callable", "demo:test.run"),
                ("extras", ""),
                ("file", "scripts/run.sh"),
                ("serve", "demo:main"),
            ],
        );
    }
}
