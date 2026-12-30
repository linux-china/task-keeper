use crate::command_utils::{run_command, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{IntoReport, Report, ResultExt};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use toml::{Table, Value};
use which::which;

/// Names of tasks and their properties. They are merged by property, so tables are used instead of a struct.
type Tasks = BTreeMap<String, Table>;

#[derive(Deserialize, Debug)]
struct MakefileToml {
    extend: Option<Extend>,
    #[serde(default)]
    tasks: Tasks,
}

/// Other makefiles whose tasks are inherited: https://github.com/sagiegurari/cargo-make#extending-external-makefiles
#[derive(Deserialize, Debug)]
#[serde(untagged)]
enum Extend {
    Path(String),
    Options(ExtendOptions),
    List(Vec<ExtendOptions>),
}

#[derive(Deserialize, Debug)]
struct ExtendOptions {
    path: String,
    #[serde(default)]
    optional: bool,
    /// `makefile` by default, `git`, `crate` or `workspace`
    relative: Option<String>,
}

impl Extend {
    fn into_list(self) -> Vec<ExtendOptions> {
        match self {
            Extend::Path(path) => vec![ExtendOptions { path, optional: false, relative: None }],
            Extend::Options(options) => vec![options],
            Extend::List(list) => list,
        }
    }
}

impl ExtendOptions {
    /// `dir` is that of the makefile with `extend`, which is also used if there is no Git repository or crate.
    fn resolve_path(&self, dir: &Path) -> PathBuf {
        let absolute_dir = std::env::current_dir().unwrap_or_default().join(dir);
        let find_root = |file: &str, from: &Path| {
            from.ancestors().find(|dir| dir.join(file).exists()).map(Path::to_owned)
        };
        let root = match self.relative.as_deref() {
            Some("git") => find_root(".git", &absolute_dir),
            Some("crate") => find_root("Cargo.toml", &absolute_dir),
            Some("workspace") => find_root("Cargo.toml", &absolute_dir).map(|crate_dir| {
                crate_dir.parent().and_then(|parent| find_root("Cargo.toml", parent)).unwrap_or(crate_dir)
            }),
            _ => None,
        };
        root.as_deref().unwrap_or(dir).join(&self.path)
    }
}

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("Makefile.toml").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("cargo-make").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    list_tasks_of(Path::new("Makefile.toml"))
}

/// cargo-make refuses to run private tasks, unless `--allow-private` is given, and does nothing for disabled ones,
/// so both are hidden.
fn list_tasks_of(makefile: &Path) -> Result<Vec<Task>, Report<KeeperError>> {
    let tasks = load_tasks(makefile, &mut vec![])?;
    Ok(tasks
        .iter()
        .map(|(name, own)| {
            let resolved = resolve_task(&tasks, name, &mut vec![]).unwrap_or_default();
            let description = get_str(own, "description").or(get_str(&resolved, "description"));
            let mut task = task!(name, "cargo-make", description.unwrap_or_default());
            task.hidden = is_true(&resolved, "private") || is_true(&resolved, "disabled");
            task
        })
        .collect())
}

/// Load tasks of a makefile and those of the makefiles extended by it, which are overridden in this order.
/// `loading` has the makefiles that lead to this one. As in cargo-make, a missing makefile is an error.
fn load_tasks(makefile: &Path, loading: &mut Vec<PathBuf>) -> Result<Tasks, Report<KeeperError>> {
    let invalid = || KeeperError::InvalidMakefileToml(makefile.display().to_string());
    let absolute_path = makefile.canonicalize().change_context_lazy(invalid)?;
    if loading.contains(&absolute_path) {
        let reason = format!("{}: it's extended by itself", makefile.display());
        return Err(KeeperError::InvalidMakefileToml(reason).into_report());
    }
    let text = std::fs::read_to_string(makefile).change_context_lazy(invalid)?;
    let makefile_toml: MakefileToml = toml::from_str(&text).change_context_lazy(invalid)?;
    let mut tasks = Tasks::new();
    loading.push(absolute_path);
    for extend in makefile_toml.extend.map(Extend::into_list).unwrap_or_default() {
        let path = extend.resolve_path(makefile.parent().unwrap_or(Path::new("")));
        if !extend.optional || path.is_file() {
            merge_tasks(&mut tasks, load_tasks(&path, loading)?);
        }
    }
    loading.pop();
    merge_tasks(&mut tasks, makefile_toml.tasks);
    Ok(tasks)
}

fn merge_tasks(tasks: &mut Tasks, overrides: Tasks) {
    for (name, task) in overrides {
        override_task(tasks.entry(name).or_default(), task);
    }
}

/// Properties that are not given are inherited, unless `clear` is true.
fn override_task(task: &mut Table, overrides: Table) {
    if is_true(&overrides, "clear") {
        task.clear();
    }
    task.extend(overrides);
}

/// Properties used by cargo-make on this platform: those of the task given by `alias`, overridden by the platform,
/// such as `[tasks.hello.linux]`, and inherited from the task given by `extend`.
///
/// `None` if the task is not in makefiles, such as a built-in one, or it refers to itself.
fn resolve_task<'a>(tasks: &'a Tasks, name: &'a str, resolving: &mut Vec<&'a str>) -> Option<Table> {
    if resolving.contains(&name) {
        return None;
    }
    resolving.push(name);
    let own = tasks.get(name)?;
    let platform = match std::env::consts::OS {
        "macos" | "ios" => "mac",
        os @ ("windows" | "freebsd" | "openbsd" | "netbsd" | "dragonfly") => os,
        _ => "linux",
    };
    if let Some(alias) = get_str(own, &format!("{}_alias", platform)).or(get_str(own, "alias")) {
        return resolve_task(tasks, alias, resolving);
    }
    let mut task = own.clone();
    if let Some(Value::Table(overrides)) = task.remove(platform) {
        override_task(&mut task, overrides);
    }
    // the parent may be private: tasks extending it are private too, unless they have `private = false`
    let parent = get_str(own, "extend").and_then(|parent| resolve_task(tasks, parent, resolving));
    Some(match parent {
        Some(mut parent) => {
            // `clear` is only for the same task in other makefiles
            parent.extend(task);
            parent
        }
        None => task,
    })
}

fn get_str<'a>(task: &'a Table, property: &str) -> Option<&'a str> {
    task.get(property)?.as_str()
}

fn is_true(task: &Table, property: &str) -> bool {
    task.get(property).and_then(Value::as_bool).unwrap_or(false)
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let args = build_args(task, task_args, global_args);
    run_command("cargo", &args, verbose)
}

/// The first positional argument is the task name, and everything after it is passed to the task,
/// so options of cargo-make itself must be placed before the task name.
fn build_args<'a>(task: &'a str, task_args: &[&'a str], global_args: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["make"];
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names and descriptions of tasks, whose files are written to a crate in a Git repository.
    fn list(files: &[(&str, &str)], hidden: bool) -> Result<Vec<(String, String)>, String> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        for (file, content) in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let tasks = list_tasks_of(&dir.path().join("crates/app/Makefile.toml"));
        tasks
            .map(|tasks| {
                let tasks = tasks.into_iter().filter(|task| task.hidden == hidden);
                tasks.map(|task| (task.name, task.description)).collect()
            })
            .map_err(|err| format!("{:#}", err).replace(&*dir.path().to_string_lossy(), ""))
    }

    fn names(files: &[(&str, &str)], hidden: bool) -> Vec<String> {
        list(files, hidden).unwrap().into_iter().map(|(name, _)| name).collect()
    }

    /// Results are those of cargo-make 0.38.0: `cargo make --list-all-steps`, and running each task.
    #[test]
    fn test_private_and_disabled_tasks() {
        let makefile = r#"
            [tasks.build]
            description = "Build it"
            command = "cargo"
            args = ["build"]
            [tasks.private]
            private = true
            description = "Private"
            [tasks.disabled]
            disabled = true
            [tasks.extends-private]
            extend = "private"
            clear = true
            [tasks.extends-public]
            extend = "private"
            private = false
            [tasks.extends-built-in]
            extend = "test"
            [tasks.alias-private]
            alias = "private"
            [tasks.alias-public]
            alias = "build"
            [tasks.alias-built-in]
            alias = "test"
            [tasks.not-private]
            private = false
            disabled = false
        "#;
        let files = [("crates/app/Makefile.toml", makefile)];
        let visible = [
            ("alias-built-in", ""),
            ("alias-public", "Build it"),
            ("build", "Build it"),
            ("extends-built-in", ""),
            ("extends-public", "Private"),
            ("not-private", ""),
        ];
        assert_eq!(list(&files, false).unwrap(), visible.map(|(name, text)| (name.to_owned(), text.to_owned())));
        assert_eq!(names(&files, true), ["alias-private", "disabled", "extends-private", "private"]);
    }

    #[test]
    fn test_platform_overrides() {
        let platform = match std::env::consts::OS {
            "macos" => "mac",
            os => os,
        };
        let makefile = format!(
            "[tasks.a.{platform}]\nprivate = true\n[tasks.b]\ndisabled = true\n[tasks.b.{platform}]\ndisabled = false\n\
             [tasks.c]\nprivate = true\n[tasks.c.{platform}]\nclear = true\n[tasks.d.dragonfly]\nprivate = true\n\
             [tasks.e]\nalias = \"b\"\n{platform}_alias = \"a\"\n"
        );
        let files = [("crates/app/Makefile.toml", makefile.as_str())];
        assert_eq!(names(&files, false), ["b", "c", "d"]);
        assert_eq!(names(&files, true), ["a", "e"]);
    }

    /// Invalid for cargo-make, but it should not be an endless recursion.
    #[test]
    fn test_circular_tasks() {
        let makefile = "[tasks.a]\nalias = \"b\"\n[tasks.b]\nalias = \"a\"\n[tasks.c]\nextend = \"c\"\n";
        assert_eq!(names(&[("crates/app/Makefile.toml", makefile)], false), ["a", "b", "c"]);
    }

    #[test]
    fn test_extended_makefiles() {
        let clean = "[tasks.clean]\n";
        // `extend` and the file of `clean`
        for (extend, file) in [
            ("\"common.toml\"", "crates/app/common.toml"),
            ("\"../common.toml\"", "crates/common.toml"),
            ("{ path = \"common.toml\" }", "crates/app/common.toml"),
            ("{ path = \"common.toml\", relative = \"makefile\" }", "crates/app/common.toml"),
            ("{ path = \"make/common.toml\", relative = \"git\" }", "make/common.toml"),
            ("{ path = \"common.toml\", relative = \"crate\" }", "crates/app/common.toml"),
            ("{ path = \"common.toml\", relative = \"workspace\" }", "common.toml"),
            ("[{ path = \"none.toml\", optional = true }, { path = \"common.toml\" }]", "crates/app/common.toml"),
        ] {
            let makefile = format!("extend = {extend}\n[tasks.hello]\n");
            let files = [
                ("Cargo.toml", ""),
                ("crates/app/Cargo.toml", ""),
                ("crates/app/Makefile.toml", makefile.as_str()),
                (file, clean),
            ];
            assert_eq!(names(&files, false), ["clean", "hello"], "{extend}");
        }
    }

    #[test]
    fn test_overridden_tasks_of_extended_makefiles() {
        let files = [
            (
                "crates/app/Makefile.toml",
                "extend = [{ path = \"a.toml\" }, { path = \"b.toml\" }]\n\
                 [tasks.inherited]\n[tasks.cleared]\nclear = true\n[tasks.public]\nprivate = false\n",
            ),
            ("crates/app/a.toml", "extend = \"base.toml\"\n[tasks.both]\ndescription = \"a\"\nprivate = true\n"),
            // the same file can be extended twice
            ("crates/app/b.toml", "extend = \"base.toml\"\n[tasks.both]\ndescription = \"b\"\n"),
            (
                "crates/app/base.toml",
                "[tasks.inherited]\nprivate = true\n[tasks.cleared]\nprivate = true\ndescription = \"base\"\n\
                 [tasks.public]\nprivate = true\ndescription = \"base\"\n",
            ),
        ];
        let visible = [("cleared", ""), ("public", "base")];
        assert_eq!(list(&files, false).unwrap(), visible.map(|(name, text)| (name.to_owned(), text.to_owned())));
        let hidden = [("both", "b"), ("inherited", "")];
        assert_eq!(list(&files, true).unwrap(), hidden.map(|(name, text)| (name.to_owned(), text.to_owned())));
    }

    /// cargo-make fails to run any task in these cases.
    #[test]
    fn test_invalid_makefiles() {
        let main = "crates/app/Makefile.toml";
        let other = "crates/app/other.toml";
        for (files, error) in [
            (&[(main, "extend = \"none.toml\"")][..], "none.toml: "),
            (&[(main, "extend = \"other.toml\""), (other, "[tasks")], "other.toml: "),
            (&[(main, "extend = [\"other.toml\"]"), (other, "")], "Makefile.toml: "),
            (&[(main, "extend = \"other.toml\""), (other, "extend = \"Makefile.toml\"")], "Makefile.toml: it's extended by itself"),
        ] {
            let message = list(files, false).unwrap_err();
            assert!(message.starts_with(&format!("TK-206001: failed to parse /crates/app/{error}")), "{message}");
        }
    }

    #[test]
    fn test_build_args() {
        assert_eq!(build_args("hi", &[], &[]), vec!["make", "hi"]);
        assert_eq!(
            build_args("hi", &["--name", "a1"], &["--profile", "production"]),
            vec!["make", "--profile", "production", "hi", "--name", "a1"]
        );
    }
}
