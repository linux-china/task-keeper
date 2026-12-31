pub mod notification;
pub mod pyproject;
pub mod text;
pub mod tool;
pub mod version;

use crate::common::text::read_text_or;
use crate::errors::KeeperError;
use colored::Colorize;
use error_stack::{Report, ResultExt};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Once,
};

#[derive(Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct PackageJson {
    #[serde(default, deserialize_with = "deserialize_npm_scripts")]
    pub scripts: Option<BTreeMap<String, String>>,
    /// (npm|pnpm|yarn)@\d+\.\d+\.\d+(-.+)?
    pub package_manager: Option<String>,
    /// patterns of packages, or an object with `packages`
    pub workspaces: Option<serde_json::Value>,
}

pub fn parse_package_json() -> core::result::Result<PackageJson, Report<KeeperError>> {
    read_package_json(&std::env::current_dir().expect("Failed to get current directory"))
}

fn read_package_json(dir: &Path) -> core::result::Result<PackageJson, Report<KeeperError>> {
    let content = read_text_or(dir.join("package.json"), "{}").change_context(KeeperError::InvalidPackageJson)?;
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
        .and_then(|path| read_text_or(path, "{}"))
        .change_context(KeeperError::InvalidComposerJson)
        .and_then(|data| {
            serde_json::from_str::<ComposerJson>(&data).change_context(KeeperError::InvalidComposerJson)
        })
}

/// Scripts that are not strings are ignored like npm, such as `"//": ["comment"]`. So are `scripts` if it's not an object.
fn deserialize_npm_scripts<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<BTreeMap<String, String>>, D::Error> {
    let serde_json::Value::Object(scripts) = serde_json::Value::deserialize(deserializer)? else {
        return Ok(None);
    };
    let scripts = scripts.into_iter().filter_map(|(name, script)| match script {
        serde_json::Value::String(command) => Some((name, command)),
        _ => None,
    });
    Ok(Some(scripts.collect()))
}

/// Files that tell the package manager if there is no `packageManager` in package.json, in order of precedence
const NODE_PACKAGE_MANAGER_FILES: &[(&str, &str)] = &[
    ("bun.lockb", "bun"),
    ("bun.lock", "bun"),
    ("pnpm-lock.yaml", "pnpm"),
    ("yarn.lock", "yarn"),
    ("package-lock.json", "npm"),
    ("npm-shrinkwrap.json", "npm"),
    // the lock file may not be generated yet
    ("pnpm-workspace.yaml", "pnpm"),
];

/// Package manager of a Node.js project
#[derive(Debug, Default, PartialEq)]
pub struct NodePackageManager {
    /// `npm`, `pnpm`, `yarn` or `bun`
    pub command: &'static str,
    /// `packageManager` of package.json, such as `yarn@4.9.2`, or empty if it's not declared
    pub declaration: String,
    /// Directory of that package.json, or of the lock file
    pub dir: PathBuf,
}

impl NodePackageManager {
    /// Major version of `packageManager`, or `None` if it has no version
    fn declared_major_version(&self) -> Option<u32> {
        let (_, version) = self.declaration.split_once('@')?;
        version.split('.').next()?.parse().ok()
    }

    /// Major version of Yarn from `packageManager`, such as `yarn@4.9.2`. If it has no version, the lock file
    /// tells Yarn 1 from the later ones, whose commands are different.
    pub fn yarn_major_version(&self) -> u32 {
        self.declared_major_version().unwrap_or_else(|| {
            let yarn_lock = fs::read_to_string(self.dir.join("yarn.lock")).unwrap_or_default();
            if yarn_lock.lines().any(|line| line.starts_with("__metadata:")) {
                4
            } else {
                1
            }
        })
    }

    /// Whether `prebuild` and `postbuild` are executed with the script `build`.
    ///
    /// Yarn 2+ never does it, and pnpm does it by default since version 9. The latest pnpm is assumed if there is
    /// no version, and `enable-pre-post-scripts` of pnpm is ignored.
    pub fn runs_hook_scripts(&self) -> bool {
        match self.command {
            "yarn" => self.yarn_major_version() < 2,
            "pnpm" => self.declared_major_version().is_none_or(|version| version >= 9),
            _ => true,
        }
    }
}

pub fn get_npm_command(package_json: &PackageJson) -> &'static str {
    find_node_package_manager(package_json).command
}

/// Package manager of the project in the current directory, whose package.json is given.
pub fn find_node_package_manager(package_json: &PackageJson) -> NodePackageManager {
    find_node_package_manager_of(&std::env::current_dir().unwrap_or_default(), package_json)
}

/// A package of a monorepo has neither `packageManager` nor a lock file, so they are looked up in parent directories
/// until the root of the workspace or the Git repository. The nearest one is used, and `npm` if there is none.
fn find_node_package_manager_of(dir: &Path, package_json: &PackageJson) -> NodePackageManager {
    detect_node_package_manager(dir, package_json)
        .or_else(|| {
            // without the root, a lock file in a parent directory, such as `~/yarn.lock`, belongs to something else
            let root = dir.ancestors().find(|dir| is_project_root(dir))?;
            dir.ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(root))
                .find_map(|dir| detect_node_package_manager(dir, &read_package_json(dir).unwrap_or_default()))
        })
        .unwrap_or_else(|| NodePackageManager { command: "npm", dir: dir.to_owned(), ..Default::default() })
}

/// Package manager declared by files in the directory, without its parent directories
fn detect_node_package_manager(dir: &Path, package_json: &PackageJson) -> Option<NodePackageManager> {
    let command = match &package_json.package_manager {
        Some(declaration) => ["yarn", "pnpm", "bun"]
            .into_iter()
            .find(|command| declaration.starts_with(command))
            .unwrap_or("npm"),
        None => NODE_PACKAGE_MANAGER_FILES.iter().find(|(file, _)| dir.join(file).exists())?.1,
    };
    Some(NodePackageManager {
        command,
        declaration: package_json.package_manager.clone().unwrap_or_default(),
        dir: dir.to_owned(),
    })
}

/// Whether it's the root of a workspace or a Git repository. `.git` is a file in worktrees and submodules.
fn is_project_root(dir: &Path) -> bool {
    dir.join(".git").exists()
        || dir.join("pnpm-workspace.yaml").exists()
        || read_package_json(dir).is_ok_and(|package_json| match package_json.workspaces {
            Some(serde_json::Value::Array(_)) => true,
            // packages of Yarn 1 may have `nohoist` only
            Some(workspaces) => workspaces.get("packages").is_some(),
            None => false,
        })
}

/// Find the first of the names that exists in the current directory.
pub fn find_file(names: &[&'static str]) -> Option<&'static str> {
    let dir = std::env::current_dir().ok()?;
    names.iter().copied().find(|name| dir.join(name).exists())
}

/// Find the first of the names that exists in the current directory, ignoring case of ASCII letters.
///
/// The name of the file is returned, such as `JUSTFILE` for `justfile`, so that it can be opened.
pub fn find_file_ignore_case(names: &[&str]) -> Option<String> {
    find_file_ignore_case_in(&std::env::current_dir().ok()?, names)
}

/// If only the case of several files is different, the one with the given name is preferred.
fn find_file_ignore_case_in(dir: &Path, names: &[&str]) -> Option<String> {
    let mut files: Vec<String> =
        fs::read_dir(dir).ok()?.filter_map(|entry| entry.ok()?.file_name().into_string().ok()).collect();
    // the order of `read_dir` is not defined
    files.sort();
    names.iter().find_map(|name| {
        let same_case = files.iter().find(|file| file == name);
        same_case.or_else(|| files.iter().find(|file| file.eq_ignore_ascii_case(name))).cloned()
    })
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
pub fn pyproject_toml_has_tool(tool_name: &str) -> bool {
    read_valid_pyproject_toml().is_some_and(|pyproject| has_tool(&pyproject, tool_name))
}

/// Whether `build-backend` of `[build-system]` in `pyproject.toml` of the current directory is the given one.
pub fn pyproject_toml_has_build_backend(build_backend: &str) -> bool {
    read_valid_pyproject_toml().is_some_and(|pyproject| has_build_backend(&pyproject, build_backend))
}

/// An invalid file is ignored with a warning, which is printed only once.
fn read_valid_pyproject_toml() -> Option<toml::Table> {
    match parse_pyproject_toml() {
        Ok(pyproject) => Some(pyproject),
        Err(e) => {
            static WARNING: Once = Once::new();
            WARNING.call_once(|| {
                eprintln!(
                    "{} pyproject.toml is ignored: {}",
                    "[tk] Warning:".bold().yellow(),
                    e.to_string().trim_end()
                );
            });
            None
        }
    }
}

/// `pyproject.toml` of the current directory. It's empty if the file doesn't exist.
///
/// It's called for all projects, so the path is relative: `current_dir` fails if the directory has been deleted.
pub fn parse_pyproject_toml<T: DeserializeOwned>() -> io::Result<T> {
    let content = read_text_or("pyproject.toml", "")?;
    toml::from_str(&content).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn has_tool(pyproject: &toml::Table, tool_name: &str) -> bool {
    pyproject
        .get("tool")
        .is_some_and(|tools| tools.get(tool_name).is_some())
}

fn has_build_backend(pyproject: &toml::Table, build_backend: &str) -> bool {
    pyproject
        .get("build-system")
        .and_then(|build_system| build_system.get("build-backend"))
        .and_then(toml::Value::as_str)
        == Some(build_backend)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Create files, and detect the package manager in the directory. The result has the relative path of its directory.
    fn detect_package_manager(files: &[(&str, &str)], dir: &str) -> (&'static str, String) {
        let project = tempfile::tempdir().unwrap();
        for (file, content) in files {
            let path = project.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        let dir = project.path().join(dir);
        fs::create_dir_all(&dir).unwrap();
        let found = find_node_package_manager_of(&dir, &read_package_json(&dir).unwrap_or_default());
        let found_dir = found.dir.strip_prefix(project.path()).unwrap();
        (found.command, found_dir.to_string_lossy().replace('\\', "/"))
    }

    #[test]
    fn test_npm_scripts() {
        let parse = |content: &str| {
            let package_json: PackageJson = serde_json::from_str(content).unwrap();
            assert_eq!(package_json.package_manager.as_deref(), Some("pnpm@9.0.0"), "{content}");
            package_json.scripts.map(|scripts| scripts.into_iter().collect::<Vec<_>>())
        };
        let build = ("build".to_owned(), "vite build".to_owned());
        for (scripts, expected) in [
            (r#"{"build": "vite build"}"#, Some(vec![build.clone()])),
            (r#"{"//": ["a", "b"], "x": null, "y": 1, "z": {"a": "b"}, "build": "vite build"}"#, Some(vec![build])),
            (r#"{"//": []}"#, Some(vec![])),
            ("{}", Some(vec![])),
            ("null", None),
            (r#"["build"]"#, None),
            (r#""build""#, None),
        ] {
            assert_eq!(parse(&format!(r#"{{"scripts": {scripts}, "packageManager": "pnpm@9.0.0"}}"#)), expected, "{scripts}");
        }
        assert_eq!(parse(r#"{"packageManager": "pnpm@9.0.0"}"#), None);
        assert!(serde_json::from_str::<PackageJson>(r#"{"scripts": {"build": }}"#).is_err());
    }

    #[test]
    fn test_node_package_manager() {
        for (files, command) in [
            (&[][..], "npm"),
            (&[("package.json", "{}")], "npm"),
            (&[("package.json", "invalid"), ("yarn.lock", "")], "yarn"),
            (&[("package.json", r#"{"packageManager": "pnpm@9.0.0"}"#)], "pnpm"),
            (&[("package.json", r#"{"packageManager": "yarn@4.9.2"}"#)], "yarn"),
            (&[("package.json", r#"{"packageManager": "bun@1.3.0"}"#)], "bun"),
            (&[("package.json", r#"{"packageManager": "npm@11.0.0"}"#), ("yarn.lock", "")], "npm"),
            (&[("bun.lockb", "")], "bun"),
            (&[("bun.lock", ""), ("pnpm-lock.yaml", "")], "bun"),
            (&[("pnpm-lock.yaml", ""), ("yarn.lock", "")], "pnpm"),
            (&[("yarn.lock", ""), ("package-lock.json", "")], "yarn"),
            (&[("package-lock.json", ""), ("pnpm-workspace.yaml", "")], "npm"),
            (&[("npm-shrinkwrap.json", "")], "npm"),
            (&[("pnpm-workspace.yaml", "")], "pnpm"),
        ] {
            assert_eq!(detect_package_manager(files, ""), (command, "".to_owned()), "{files:?}");
        }
    }

    #[test]
    fn test_node_package_manager_in_parent_directories() {
        let workspaces = ("package.json", r#"{"workspaces": ["packages/*"]}"#);
        let pnpm = ("package.json", r#"{"packageManager": "pnpm@9.0.0"}"#);
        let member = ("packages/a/package.json", "{}");
        for (files, command, dir) in [
            // root of a workspace
            (&[("pnpm-workspace.yaml", ""), ("pnpm-lock.yaml", ""), member][..], "pnpm", ""),
            (&[("pnpm-workspace.yaml", ""), member], "pnpm", ""),
            (&[workspaces, ("yarn.lock", ""), member], "yarn", ""),
            (&[("package.json", r#"{"workspaces": {"packages": ["packages/*"]}}"#), ("bun.lock", ""), member], "bun", ""),
            (&[("package.json", r#"{"workspaces": [], "packageManager": "yarn@4.9.2"}"#), member], "yarn", ""),
            // root of a Git repository, or its worktree
            (&[(".git/HEAD", ""), ("pnpm-lock.yaml", ""), member], "pnpm", ""),
            (&[(".git", "gitdir: x"), pnpm, member], "pnpm", ""),
            // the nearest one
            (&[(".git/HEAD", ""), ("yarn.lock", ""), ("packages/pnpm-lock.yaml", ""), member], "pnpm", "packages"),
            (&[(".git/HEAD", ""), pnpm, ("packages/a/package-lock.json", "")], "npm", "packages/a"),
            (&[(".git/HEAD", ""), pnpm, ("packages/a/package.json", r#"{"packageManager": "npm@11.0.0"}"#)], "npm", "packages/a"),
            // `workspaces` of the package isn't the root of a workspace
            (
                &[workspaces, ("yarn.lock", ""), ("packages/a/package.json", r#"{"workspaces": {"nohoist": ["x"]}}"#)],
                "yarn",
                "",
            ),
            // not beyond the root
            (&[("yarn.lock", ""), ("packages/a/.git", "gitdir: x"), member], "npm", "packages/a"),
            (&[(".git/HEAD", ""), pnpm, ("packages/package.json", r#"{"workspaces": ["*"]}"#), member], "npm", "packages/a"),
            // no root at all
            (&[("yarn.lock", ""), ("package.json", "{}"), member], "npm", "packages/a"),
        ] {
            assert_eq!(detect_package_manager(files, "packages/a"), (command, dir.to_owned()), "{files:?}");
        }
    }

    #[test]
    fn test_versions_of_node_package_manager() {
        let classic_lock = "# yarn lockfile v1\n\n\nms@2.0.0:\n  version \"2.0.0\"\n";
        let berry_lock = "# This file is generated\n\n__metadata:\n  version: 8\n";
        let create = |command: &'static str, declaration: &str, yarn_lock: &str| {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("yarn.lock"), yarn_lock).unwrap();
            let package_manager =
                NodePackageManager { command, declaration: declaration.to_owned(), dir: dir.path().to_owned() };
            (dir, package_manager)
        };
        for (declaration, yarn_lock, version) in [
            ("yarn@1.22.22", "", 1),
            ("yarn@3.8.7+sha256.abc", "", 3),
            ("yarn@4.9.2", classic_lock, 4),
            ("yarn@10.0.0", "", 10),
            // no version in package.json
            ("", classic_lock, 1),
            ("", berry_lock, 4),
            ("yarn", berry_lock, 4),
            ("", "", 1),
        ] {
            let (_dir, yarn) = create("yarn", declaration, yarn_lock);
            assert_eq!(yarn.yarn_major_version(), version, "{declaration} {yarn_lock}");
            assert_eq!(yarn.runs_hook_scripts(), version == 1, "{declaration} {yarn_lock}");
        }
        for (command, declaration, runs_hooks) in [
            ("npm", "", true),
            ("npm", "npm@8.19.4", true),
            ("bun", "bun@1.3.0", true),
            ("pnpm", "pnpm@8.15.9", false),
            ("pnpm", "pnpm@9.0.0", true),
            ("pnpm", "pnpm@10.18.0+sha512.abc", true),
            ("pnpm", "pnpm", true),
            ("pnpm", "", true),
        ] {
            assert_eq!(create(command, declaration, "").1.runs_hook_scripts(), runs_hooks, "{command} {declaration}");
        }
    }

    #[test]
    fn test_find_file_ignore_case() {
        let names = ["justfile", ".justfile"];
        // case of the names can't be different on other file systems
        for (files, expected) in [
            (&[][..], None),
            (&["justfile.md", "my-justfile"], None),
            (&["justfile"], Some("justfile")),
            (&["JUSTFILE"], Some("JUSTFILE")),
            (&[".JustFile"], Some(".JustFile")),
            // in the order of the names
            (&[".justfile", "Justfile"], Some("Justfile")),
        ] {
            let dir = tempfile::tempdir().unwrap();
            for file in files {
                fs::write(dir.path().join(file), "").unwrap();
            }
            assert_eq!(find_file_ignore_case_in(dir.path(), &names).as_deref(), expected, "{files:?}");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn test_find_file_with_the_same_case() {
        let dir = tempfile::tempdir().unwrap();
        for (file, expected) in [("Justfile", "Justfile"), ("JUSTFILE", "JUSTFILE"), ("justfile", "justfile")] {
            fs::write(dir.path().join(file), "").unwrap();
            assert_eq!(find_file_ignore_case_in(dir.path(), &["justfile"]).as_deref(), Some(expected));
        }
    }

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

    #[test]
    fn test_has_build_backend() {
        for (content, expected) in [
            ("[build-system]\nrequires = ['poetry-core']\nbuild-backend = 'poetry.core.masonry.api'", true),
            ("build-system.build-backend = \"poetry.core.masonry.api\"", true),
            ("[build-system]\nrequires = ['poetry-core']", false),
            ("[build-system]\nbuild-backend = 'hatchling.build'", false),
            ("[build-system]\nbuild-backend = ['poetry.core.masonry.api']", false),
            ("# [build-system]\n# build-backend = 'poetry.core.masonry.api'", false),
            ("build-backend = 'poetry.core.masonry.api'", false),
            ("build-system = 'poetry.core.masonry.api'", false),
            ("", false),
        ] {
            let pyproject = toml::from_str(content).unwrap();
            assert_eq!(has_build_backend(&pyproject, "poetry.core.masonry.api"), expected, "{content}");
        }
    }
}
