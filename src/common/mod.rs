pub mod notification;
pub mod pyproject;
pub mod tool;
pub mod version;

use crate::errors::KeeperError;
use colored::Colorize;
use error_stack::{Report, ResultExt};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, sync::Once};

#[derive(Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct PackageJson {
    pub scripts: Option<BTreeMap<String, String>>,
    /// (npm|pnpm|yarn)@\d+\.\d+\.\d+(-.+)?
    pub package_manager: Option<String>,
}

pub fn parse_package_json() -> core::result::Result<PackageJson, Report<KeeperError>> {
    let content = fs::read_to_string(
        &std::env::current_dir()
            .expect("Failed to get current directory")
            .join("package.json"),
    )
    .unwrap_or_else(|_| "{}".to_owned()); // HACK: if file read fails, fallback to empty json

    serde_json::from_str::<PackageJson>(&content).change_context(KeeperError::InvalidPackageJson)
}

#[derive(Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ComposerJson {
    /// a command, or an array of commands
    pub scripts: Option<BTreeMap<String, serde_json::Value>>,
}

pub fn parse_composer_json() -> Result<ComposerJson, Report<KeeperError>> {
    std::env::current_dir()
        .map(|dir| dir.join("composer.json"))
        .map(|path| fs::read_to_string(path).unwrap_or("{}".to_owned()))
        .change_context(KeeperError::InvalidComposerJson)
        .and_then(|data| {
            serde_json::from_str::<ComposerJson>(&data).change_context(KeeperError::InvalidComposerJson)
        })
}

pub fn get_npm_command(package_json: &PackageJson) -> &'static str {
    if let Some(package_manager) = &package_json.package_manager {
        return if package_manager.starts_with("yarn") {
            "yarn"
        } else if package_manager.starts_with("pnpm") {
            "pnpm"
        } else if package_manager.starts_with("bun") {
            "bun"
        } else {
            "npm"
        };
    } else {
        if let Ok(dir) = std::env::current_dir() {
            if dir.join("bun.lockb").exists() || dir.join("bun.lock").exists() {
                return "bun";
            } else if dir.join("pnpm-lock.yaml").exists() {
                return "pnpm";
            } else if dir.join("yarn.lock").exists() {
                return "yarn";
            }
        }
    }
    "npm"
}

/// Parse tasks of an editor one by one, so that an invalid task doesn't affect the others.
///
/// The invalid ones are ignored, and their errors are returned.
pub fn parse_editor_tasks<T: DeserializeOwned>(tasks: Vec<serde_json::Value>, file: &str) -> (Vec<T>, Vec<String>) {
    let mut parsed_tasks = vec![];
    let mut errors = vec![];
    for (index, value) in tasks.into_iter().enumerate() {
        let name = match value["label"].as_str() {
            Some(label) => format!("'{}'", label),
            None => format!("#{}", index + 1),
        };
        match serde_json::from_value::<T>(value) {
            Ok(task) => parsed_tasks.push(task),
            Err(e) => errors.push(format!("task {} of {} is ignored: {}", name, file, e)),
        }
    }
    (parsed_tasks, errors)
}

/// Print warnings only once, because a file is parsed again to run a task.
pub fn warn_once(once: &Once, warnings: &[String]) {
    if !warnings.is_empty() {
        once.call_once(|| {
            for warning in warnings {
                eprintln!("{} {}", "[tk] Warning:".bold().yellow(), warning);
            }
        });
    }
}

/// Whether `tool.<tool_name>` is declared in `pyproject.toml` of the current directory.
///
/// An invalid file is ignored with a warning, which is printed only once.
pub fn pyproject_toml_has_tool(tool_name: &str) -> bool {
    match parse_pyproject_toml() {
        Ok(pyproject) => has_tool(&pyproject, tool_name),
        Err(e) => {
            static WARNING: Once = Once::new();
            WARNING.call_once(|| {
                eprintln!(
                    "{} pyproject.toml is ignored: {}",
                    "[tk] Warning:".bold().yellow(),
                    e.to_string().trim_end()
                );
            });
            false
        }
    }
}

/// `pyproject.toml` of the current directory. It's empty if the file doesn't exist.
pub fn parse_pyproject_toml() -> Result<toml::Table, toml::de::Error> {
    let content = std::env::current_dir()
        .and_then(|dir| fs::read_to_string(dir.join("pyproject.toml")))
        .unwrap_or_default();
    toml::from_str(&content)
}

fn has_tool(pyproject: &toml::Table, tool_name: &str) -> bool {
    pyproject
        .get("tool")
        .is_some_and(|tools| tools.get(tool_name).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect_tools(content: &str) -> Vec<&'static str> {
        let pyproject = toml::from_str(content).unwrap();
        ["poetry", "poe", "uv", "rye"]
            .into_iter()
            .filter(|tool_name| has_tool(&pyproject, tool_name))
            .collect()
    }

    #[test]
    fn test_has_tool() {
        for (content, tools) in [
            ("[tool.poetry]\nname = 'demo'", &["poetry"][..]),
            ("[tool.poetry.scripts]\nserve = 'demo:main'", &["poetry"]),
            ("[[tool.poetry.source]]\nname = 'demo'", &["poetry"]),
            ("[tool.poe.tasks]\nhello = 'echo hello'", &["poe"]),
            ("[ tool . \"poe\" ]", &["poe"]),
            ("[tool]\nuv.package = false\nrye = {}", &["uv", "rye"]),
            ("\u{feff}[tool.uv]\r\npackage = false\r\n", &["uv"]),
        ] {
            assert_eq!(detect_tools(content), tools, "{content}");
        }
    }

    #[test]
    fn test_has_tool_with_similar_text() {
        for content in [
            "",
            "tool = 'poetry'",
            "[project]\nname = 'poetry'",
            "[tool.poetry-dynamic-versioning]\nenable = true",
            "[tool.uv-dynamic-versioning]\nvcs = 'git'",
            "# [tool.poetry]\n#[tool.poe.tasks]",
            "[project]\ndescription = \"\"\"\n[tool.uv]\n\"\"\"",
            "[other.tool.poetry]",
        ] {
            assert!(detect_tools(content).is_empty(), "{content}");
        }
    }
}
