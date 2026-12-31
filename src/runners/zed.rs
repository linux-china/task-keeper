use crate::command_utils::{
    append_args, append_args_for_shell, find_program, join_args, place_args, run_command_by_custom_shell,
    run_command_with_env_vars, run_user_command_line, unsupported_args, CommandOutput, CustomShell, ShellKind,
};
use crate::common::{parse_editor_tasks, warn_once};
use crate::common::text::read_text_or;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{IntoReport, Report, ResultExt};
use jsonc_parser::parse_to_serde_value;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Once;

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Configuration {
    pub label: String,
    pub command: String,
    pub args: Option<Vec<String>>,
    pub env: Option<HashMap<String, String>>,
    /// project root by default
    pub cwd: Option<String>,
    #[serde(default)]
    pub shell: Shell,
    pub use_new_terminal: Option<bool>,
    pub allow_concurrent_runs: Option<bool>,
}

/// Shell to run the task: `"system"`, `{"program": "bash"}`,
/// or `{"with_arguments": {"program": "bash", "args": ["--login"]}}`
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shell {
    /// `$SHELL` in Zed, but tk always uses `sh`, see `run_command_by_shell`
    #[default]
    System,
    Program(String),
    WithArguments {
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

impl Shell {
    /// `None` for the default shell. Zed also adds `-i`, but an interactive shell takes over the terminal,
    /// and tk may run without a terminal, such as in CI.
    fn custom_shell(&self) -> Option<CustomShell> {
        let (program, args) = match self {
            Shell::System => return None,
            Shell::Program(program) => (program, &[][..]),
            Shell::WithArguments { program, args } => (program, &args[..]),
        };
        let run_command: &[&str] = match ShellKind::of(program) {
            ShellKind::Cmd => &["/S", "/C"],
            ShellKind::PowerShell => &["-Command"],
            ShellKind::Posix | ShellKind::Other => &["-c"],
        };
        let args = args.iter().cloned().chain(run_command.iter().map(|arg| arg.to_string())).collect();
        Some(CustomShell { program: program.clone(), args })
    }
}

impl Configuration {
    #[allow(dead_code)]
    pub fn new_command(label: &str, command: &str, args: &[String]) -> Self {
        Configuration {
            label: label.to_string(),
            command: command.to_string(),
            args: Some(args.to_vec()),
            ..Default::default()
        }
    }

    pub fn command_line(&self) -> String {
        if self.args.is_none() {
            return self.command.clone();
        } else {
            let args = self
                .args
                .clone()
                .unwrap()
                .iter()
                .map(|s| shell_escape::escape(Cow::from(s)).to_string())
                .collect::<Vec<String>>();
            format!("{} {}", self.command, args.join(" "))
        }
    }

    /// Replace Zed variables in all fields like Zed, and make `cwd` absolute.
    /// `lookup` returns the value of a variable, or `None` if it's not available.
    fn resolve(
        &self,
        worktree_root: &str,
        lookup: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, Report<KeeperError>> {
        let resolve = |value: &str| {
            resolve_variables(value, lookup)
                .map_err(|message| failed_to_run(format!("zed task '{}': {}", self.label, message)))
        };
        let mut args = vec![];
        for arg in self.args.iter().flatten() {
            let value = resolve(arg)?;
            // Zed drops arguments without value, such as `${ZED_SELECTED_TEXT:}`
            if !value.is_empty() || arg.is_empty() {
                args.push(value);
            }
        }
        let mut env = HashMap::new();
        for (name, value) in self.env.iter().flatten() {
            env.insert(name.clone(), resolve(value)?);
        }
        // available for scripts too
        env.insert(WORKTREE_ROOT.to_owned(), worktree_root.to_owned());
        let cwd = match &self.cwd {
            Some(cwd) => {
                let dir = Path::new(worktree_root).join(expand_home(&resolve(cwd)?));
                Some(dir.to_string_lossy().to_string())
            }
            None => None,
        };
        Ok(Configuration {
            command: resolve(self.command.trim())?,
            args: Some(args),
            env: Some(env),
            cwd,
            ..self.clone()
        })
    }
}

const WORKTREE_ROOT: &str = "ZED_WORKTREE_ROOT";

/// Replace `$ZED_NAME`, `${ZED_NAME}` and `${ZED_NAME:default}`, even inside single quotes, as Zed does.
/// Variables without value are refused, because shell expands them to empty strings,
/// e.g. `rm -rf $ZED_DIRNAME/out` would remove `/out`. Other variables, such as `$HOME`, are left to shell.
fn resolve_variables(value: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut resolved = String::new();
    let mut rest = value;
    while let Some(start) = rest.find('$') {
        resolved.push_str(&rest[..start]);
        let expression = &rest[start..];
        let braced = expression.starts_with("${");
        let name_start = if braced { 2 } else { 1 };
        let name_end = expression[name_start..]
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .map_or(expression.len(), |length| name_start + length);
        let name = &expression[name_start..name_end];
        rest = &expression[name_end..];
        if !name.starts_with("ZED_") {
            // variables in the default value of shell, such as `${OUT:-$ZED_DIRNAME}`, are resolved next
            resolved.push_str(&expression[..name_end]);
            continue;
        }
        let mut default = None;
        if braced {
            let end = find_closing_brace(rest).ok_or_else(|| format!("no closing brace of variable {}", name))?;
            let modifier = &rest[..end];
            rest = &rest[end + 1..];
            default = modifier.strip_prefix(':').map(|text| text.strip_prefix('-').unwrap_or(text));
            if default.is_none() && !modifier.is_empty() {
                return Err(format!("'${{{}{}}}' is not supported by Zed", name, modifier));
            }
        }
        match (lookup(name), default) {
            (Some(text), _) => resolved.push_str(&text),
            (None, Some(default)) => resolved.push_str(&resolve_variables(default, lookup)?),
            (None, None) => {
                return Err(format!(
                    "variable {} is not available outside of Zed editor. Please run tk with this environment \
                     variable, or use a default value in tasks.json: ${{{}:default}}",
                    name, name
                ));
            }
        }
    }
    resolved.push_str(rest);
    Ok(resolved)
}

/// Find the brace closing a variable, whose default value may contain variables, such as `${ZED_FILE:${HOME}/a}`.
fn find_closing_brace(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (index, c) in text.char_indices() {
        match c {
            '{' if text[..index].ends_with('$') => depth += 1,
            '}' if depth == 0 => return Some(index),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Value of a Zed variable. Those of the editor are taken from environment variables, which are set by Zed
/// if tk itself is executed by a Zed task. Empty ones are as dangerous as missing ones.
fn lookup_variable(name: &str, worktree_root: &str) -> Option<String> {
    if name == WORKTREE_ROOT {
        return Some(worktree_root.to_owned());
    }
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// `~` is supported by Zed in `cwd` only.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix('~'), dirs::home_dir()) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with(std::path::is_separator) => home.join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}

fn failed_to_run(message: String) -> Report<KeeperError> {
    KeeperError::FailedToRunTasks(message).into_report()
}

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join(".zed").join("tasks.json").exists())
        .unwrap_or(false)
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    Ok(parse_tasks_json()?
        .iter()
        .map(|configuration| task!(&configuration.label, "zed", configuration.command_line()))
        .collect())
}

fn parse_tasks_json() -> Result<Vec<Configuration>, Report<KeeperError>> {
    let data = std::env::current_dir()
        .map(|dir| dir.join(".zed").join("tasks.json"))
        .and_then(|path| read_text_or(path, "[]"))
        .change_context(KeeperError::InvalidZedTasksJson)?;
    let (tasks, errors) = parse_tasks(&data)?;
    static WARNING: Once = Once::new();
    warn_once(&WARNING, &errors);
    Ok(tasks)
}

/// Parse all tasks, and return errors of the invalid ones.
fn parse_tasks(data: &str) -> Result<(Vec<Configuration>, Vec<String>), Report<KeeperError>> {
    let json_value = parse_to_serde_value::<serde_json::Value>(data, &Default::default())
        .change_context(KeeperError::InvalidZedTasksJson)?;
    let tasks = serde_json::from_value::<Vec<serde_json::Value>>(json_value)
        .change_context(KeeperError::InvalidZedTasksJson)?;
    Ok(parse_editor_tasks(tasks, ".zed/tasks.json"))
}

pub fn run_task(
    task_name: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let configurations = parse_tasks_json()?;
    let result = configurations
        .iter()
        .find(|configuration| configuration.label == task_name);
    if let Some(configuration) = result {
        run_configuration(configuration, &[task_args, global_args].concat(), verbose)
    } else {
        Err(KeeperError::TaskNotFound(task_name.to_owned()).into_report())
    }
}

/// Zed runs a task by shell, and `command` is often a whole command line, such as `cargo run --release`,
/// so only a single program with `args` is executed directly, which keeps argument boundaries.
/// `task_args` are given by users of tk, and passed to the program after its own arguments.
fn run_configuration(
    configuration: &Configuration,
    task_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let worktree_root = std::env::current_dir()
        .map(|dir| dir.to_string_lossy().to_string())
        .change_context(KeeperError::FailedToRunTasks(configuration.label.clone()))?;
    let task = configuration.resolve(&worktree_root, &|name| lookup_variable(name, &worktree_root))?;
    if let Some(cwd) = task.cwd.as_deref().filter(|cwd| !Path::new(cwd).is_dir()) {
        return Err(failed_to_run(format!(
            "working directory '{}' of zed task '{}' does not exist",
            cwd, task.label
        )));
    }
    let own_args: Vec<&str> = task.args.iter().flatten().map(|s| s.as_str()).collect();
    let has_args = !own_args.is_empty() || !task_args.is_empty();
    // everything is executed by the given shell, because its startup files may set `PATH` or define functions
    if let Some(shell) = task.shell.custom_shell() {
        let kind = shell.kind();
        let command = if has_args && find_program(&task.command, &task.cwd).is_some() {
            kind.quote_program(&task.command).ok_or_else(|| unsupported_args(&own_args, &task.command))?
        } else {
            task.command.clone()
        };
        let command_line = append_args_for_shell(kind, &join_args(kind, &command, &own_args)?, task_args)?;
        return run_command_by_custom_shell(&Some(shell), &command_line, &task.cwd, &task.env, verbose);
    }
    // the path of a program may contain spaces, such as that of the project
    if has_args && find_program(&task.command, &task.cwd).is_some() {
        let command_and_args = [&[task.command.as_str()], &own_args[..]].concat();
        let args = [own_args, place_args(&command_and_args, task_args)].concat();
        return run_command_with_env_vars(&task.command, &args, &task.cwd, &task.env, verbose);
    }
    let command_line = if own_args.is_empty() { task.command.clone() } else { task.command_line() };
    run_user_command_line(&append_args(&command_line, task_args)?, &task.cwd, &task.env, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse() {
        assert!(is_available());
        let tasks = list_tasks().unwrap();
        let names: Vec<&str> = tasks.iter().map(|task| task.name.as_str()).collect();
        assert_eq!(names, ["bash echo", "java-version"]);
        assert_eq!(tasks[1].description, "java --version");
    }

    #[test]
    fn test_invalid_task_does_not_affect_others() {
        let json = r#"[
            // no command
            {"label": "a"},
            {"label": "b", "command": "echo"},
            {"command": "echo"},
            {"label": "c", "command": "echo", "args": "hello"},
            "d",
        ]"#;
        let (tasks, errors) = parse_tasks(json).unwrap();
        assert_eq!(tasks.iter().map(|task| task.label.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(errors.len(), 4);
        for (error, (name, reason)) in errors.iter().zip([
            ("'a'", "missing field `command`"),
            ("#3", "missing field `label`"),
            ("'c'", "expected a sequence"),
            ("#5", "expected struct Configuration"),
        ]) {
            assert!(error.starts_with(&format!("task {} of .zed/tasks.json is ignored: ", name)), "{}", error);
            assert!(error.contains(reason), "{}", error);
        }
        for json in ["[{]", "{}"] {
            assert!(parse_tasks(json).is_err(), "{}", json);
        }
    }

    #[test]
    fn test_custom_shell() {
        let custom_shell = |shell: serde_json::Value| {
            let configuration = serde_json::json!({"label": "a", "command": "b", "shell": shell});
            let configuration: Configuration = serde_json::from_value(configuration).unwrap();
            configuration.shell.custom_shell().map(|shell| (shell.program, shell.args.join(" ")))
        };
        assert_eq!(custom_shell(serde_json::json!("system")), None);
        for (shell, program, args) in [
            (serde_json::json!({"program": "/bin/zsh"}), "/bin/zsh", "-c"),
            (serde_json::json!({"with_arguments": {"program": "bash", "args": ["--login"]}}), "bash", "--login -c"),
            (serde_json::json!({"with_arguments": {"program": "fish", "title_override": "x"}}), "fish", "-c"),
            (serde_json::json!({"program": "pwsh"}), "pwsh", "-Command"),
            (serde_json::json!({"program": "cmd.exe"}), "cmd.exe", "/S /C"),
        ] {
            assert_eq!(custom_shell(shell), Some((program.to_owned(), args.to_owned())));
        }
    }

    #[test]
    fn test_run() {
        assert!(run_task("bash echo", &[], &[], false).unwrap().status.success());
    }

    #[test]
    fn test_run_command_line_without_args() {
        let configuration = Configuration::new_command("version", "cargo --version", &[]);
        let configuration = Configuration { args: None, ..configuration };
        assert!(run_configuration(&configuration, &[], false).unwrap().status.success());
    }

    #[cfg(unix)]
    #[test]
    fn test_run_command_line_with_env() {
        let mut env = HashMap::new();
        env.insert("TK_ZED_ENV".to_owned(), "yes".to_owned());
        let configuration = Configuration {
            label: "env".to_owned(),
            command: "test \"$TK_ZED_ENV\" = yes".to_owned(),
            env: Some(env),
            ..Default::default()
        };
        assert!(run_configuration(&configuration, &[], false).unwrap().status.success());
    }

    #[test]
    fn test_run_command_with_spaces_and_args() {
        let configuration = Configuration::new_command("version", "cargo --color never", &["--version".to_owned()]);
        assert!(run_configuration(&configuration, &[], false).unwrap().status.success());
    }

    #[test]
    fn test_run_unavailable_command() {
        let configuration = Configuration::new_command("missing", "tk-no-such-command", &["x".to_owned()]);
        assert!(!run_configuration(&configuration, &[], false).unwrap().status.success());
    }

    #[cfg(unix)]
    #[test]
    fn test_run_shell_builtin_with_args() {
        // arguments arrive unchanged
        let check = r#"test "$#" = 2 && test "$1" = "a  b" && test "$2" = '$HOME;*'"#;
        let args = ["-c", check, "tk", "a  b", "$HOME;*"].map(str::to_owned);
        for (command, args) in [("exec", [&["sh".to_owned()], &args[..]].concat()), ("exec sh", args.to_vec())] {
            let configuration = Configuration::new_command("exec", command, &args);
            assert!(run_configuration(&configuration, &[], false).unwrap().status.success(), "{}", command);
        }
    }

    /// Only `ZED_WORKTREE_ROOT` and `ZED_STEM` are available.
    fn lookup(name: &str) -> Option<String> {
        match name {
            "ZED_WORKTREE_ROOT" => Some("/my project".to_owned()),
            "ZED_STEM" => Some("main".to_owned()),
            _ => None,
        }
    }

    #[test]
    fn test_resolve_variables() {
        for (value, expected) in [
            ("cd $ZED_WORKTREE_ROOT/a", "cd /my project/a"),
            ("'${ZED_WORKTREE_ROOT}'/$ZED_STEM.rs", "'/my project'/main.rs"),
            ("${ZED_STEM:lib}", "main"),
            ("${ZED_FILE:src/main.rs}!", "src/main.rs!"),
            ("${ZED_FILE:-src/main.rs}", "src/main.rs"),
            ("[${ZED_SELECTED_TEXT:}]", "[]"),
            ("${ZED_FILE:a:b}", "a:b"),
            // variables in default values
            ("${ZED_FILE:$ZED_WORKTREE_ROOT/${ZED_STEM}.rs}!", "/my project/main.rs!"),
            ("${ZED_FILE:${HOME}/a}", "${HOME}/a"),
            ("${OUT:-$ZED_WORKTREE_ROOT}/a", "${OUT:-/my project}/a"),
            // left to shell
            ("echo $HOME ${PORT:-80} $(date) $1 $$ $", "echo $HOME ${PORT:-80} $(date) $1 $$ $"),
            ("$MY_ZED_FILE $ZEDFILE ZED_FILE", "$MY_ZED_FILE $ZEDFILE ZED_FILE"),
            ("$名称 ${ZED_STEM}名称", "$名称 main名称"),
        ] {
            assert_eq!(resolve_variables(value, &lookup).as_deref(), Ok(expected), "{}", value);
        }
    }

    #[test]
    fn test_resolve_variables_unavailable() {
        for (value, message) in [
            ("rm -rf $ZED_DIRNAME/out", "variable ZED_DIRNAME"),
            ("rm -rf ${ZED_DIRNAME}/out", "variable ZED_DIRNAME"),
            ("$ZED_CUSTOM_RUST_PACKAGE", "variable ZED_CUSTOM_RUST_PACKAGE"),
            ("$$ZED_FILE", "variable ZED_FILE"),
            // not hidden by default values
            ("${ZED_FILE:$ZED_DIRNAME/a}", "variable ZED_DIRNAME"),
            ("${ZED_FILE:${ZED_DIRNAME}/a}", "variable ZED_DIRNAME"),
            ("${OUT:-$ZED_DIRNAME}/a", "variable ZED_DIRNAME"),
            ("${ZED_WORKTREE_ROOT%/*}", "'${ZED_WORKTREE_ROOT%/*}' is not supported"),
            ("${ZED_WORKTREE_ROOT", "no closing brace of variable ZED_WORKTREE_ROOT"),
        ] {
            let error = resolve_variables(value, &lookup).unwrap_err();
            assert!(error.contains(message), "{}: {}", value, error);
        }
    }

    #[test]
    fn test_resolve_configuration() {
        let configuration: Configuration = serde_json::from_value(serde_json::json!({
            "label": "$ZED_STEM",
            "command": " $ZED_WORKTREE_ROOT/run.sh ",
            "args": ["$ZED_STEM", "${ZED_SELECTED_TEXT:}", "", "$HOME"],
            "env": {"NAME": "${ZED_FILE:none}", "ZED_WORKTREE_ROOT": "/other"},
            "cwd": "sub"
        }))
        .unwrap();
        let task = configuration.resolve("/my project", &lookup).unwrap();
        assert_eq!(task.command, "/my project/run.sh");
        assert_eq!(task.args.unwrap(), ["main", "", "$HOME"]);
        let env = [("NAME", "none"), ("ZED_WORKTREE_ROOT", "/my project")];
        assert_eq!(task.env.unwrap(), env.map(|(name, value)| (name.to_owned(), value.to_owned())).into());
        assert_eq!(Path::new(&task.cwd.unwrap()), Path::new("/my project/sub"));
    }

    #[test]
    fn test_resolve_configuration_unavailable() {
        for (field, value) in [
            ("command", serde_json::json!("echo $ZED_FILE")),
            ("args", serde_json::json!(["$ZED_FILE"])),
            ("env", serde_json::json!({"SECRET": "s3cret $ZED_FILE"})),
            ("cwd", serde_json::json!("$ZED_FILE")),
        ] {
            let mut json = serde_json::json!({"label": "hello", "command": "echo"});
            json[field] = value;
            let configuration: Configuration = serde_json::from_value(json).unwrap();
            let error = configuration.resolve("/my project", &lookup).unwrap_err().to_string();
            assert!(error.contains("zed task 'hello': variable ZED_FILE"), "{}: {}", field, error);
            assert!(!error.contains("s3cret"), "{}", error);
        }
    }

    #[test]
    fn test_expand_home() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("~/a"), home.join("a"));
        for path in ["~a", "a/~", "/a", ""] {
            assert_eq!(expand_home(path), PathBuf::from(path));
        }
    }

    #[test]
    fn test_run_configuration() {
        let configuration =
            Configuration::new_command("my-ip", "curl", &["https://httpbin.org/ip".to_owned()]);
        run_configuration(&configuration, &[], true).unwrap();
    }
}
