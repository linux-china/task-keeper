use crate::command_utils::{
    run_command_by_shell, run_command_with_env_vars, split_command_line, CommandOutput,
};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{IntoReport, Report, ResultExt};
use jsonc_parser::parse_to_serde_value;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::env;
use std::path::Path;

#[derive(Serialize, Deserialize, Debug, Default)]
struct TasksJson {
    pub version: String,
    pub tasks: Option<Vec<VSTask>>,
}

impl TasksJson {
    pub fn find_task(&self, task_name: &str) -> Option<VSTask> {
        if let Some(tasks) = &self.tasks {
            let result = tasks.iter().find(|task| {
                if let Some(label) = &task.label {
                    label == task_name
                } else {
                    false
                }
            });
            if let Some(task) = result {
                return Some(task.clone());
            }
        }
        None
    }
}

// Command options
#[derive(Serialize, Deserialize, Debug, Default, Clone)]
struct CommandOptions {
    // current working directory
    cwd: Option<String>,
    // environment variables passed to the task
    env: Option<HashMap<String, String>>,
}

// --- Platform-specific configuration ---
#[derive(Serialize, Deserialize, Debug, Default, Clone)]
struct PlatformConfig {
    command: Option<String>,
    args: Option<Vec<String>>,
    options: Option<CommandOptions>,
}

#[derive(Serialize, Deserialize, Debug, Default, Clone)]
struct VSTask {
    pub label: Option<String>,
    #[serde(rename = "type")]
    pub task_type: String,
    pub command: Option<String>,
    options: Option<CommandOptions>,
    args: Option<Vec<String>>,
    // Platform-specific configurations
    windows: Option<PlatformConfig>,
    linux: Option<PlatformConfig>,
    osx: Option<PlatformConfig>,
}

impl VSTask {
    /// Configuration for the current platform, merged like VS Code: platform-specific `command`, `args`
    /// and `cwd` replace those of the task, and `env` is merged by variable name.
    fn effective_config(&self) -> PlatformConfig {
        let mut config = PlatformConfig {
            command: self.command.clone(),
            args: self.args.clone(),
            options: self.options.clone(),
        };
        let platform_config = if cfg!(target_os = "windows") {
            &self.windows
        } else if cfg!(target_os = "macos") {
            &self.osx
        } else {
            &self.linux
        };
        if let Some(platform) = platform_config {
            if platform.command.is_some() {
                config.command = platform.command.clone();
            }
            if platform.args.is_some() {
                config.args = platform.args.clone();
            }
            if let Some(platform_options) = &platform.options {
                let options = config.options.get_or_insert_default();
                if platform_options.cwd.is_some() {
                    options.cwd = platform_options.cwd.clone();
                }
                if let Some(env_vars) = &platform_options.env {
                    options.env.get_or_insert_default().extend(env_vars.clone());
                }
            }
        }
        config
    }
}

/// Build the command line of a shell task like VS Code: `command` without `args` is a whole command line,
/// otherwise `command` and each argument are quoted if they contain unquoted spaces. Other shell syntax,
/// such as `$HOME` or `*.js`, is still interpreted by shell.
/// `original_command` is the command before variables are resolved: a single program, whose path has spaces
/// only after resolving, is quoted too.
fn build_shell_command_line(command: &str, original_command: &str, args: &[String]) -> String {
    if args.is_empty() && (command == original_command || needs_quotes(original_command)) {
        return command.to_owned();
    }
    std::iter::once(command)
        .chain(args.iter().map(String::as_str))
        .map(quote_if_necessary)
        .collect::<Vec<String>>()
        .join(" ")
}

fn quote_if_necessary(value: &str) -> String {
    if !needs_quotes(value) {
        value.to_owned()
    } else if cfg!(target_os = "windows") {
        format!("\"{}\"", value)
    } else {
        format!("'{}'", value)
    }
}

/// Check whether the value contains spaces which are neither quoted nor escaped.
fn needs_quotes(value: &str) -> bool {
    // cmd.exe only supports double quotes
    let windows = cfg!(target_os = "windows");
    let is_quote = |c: char| c == '"' || (c == '\'' && !windows);
    // already quoted
    if value.len() >= 2 && value.starts_with(is_quote) && value.chars().last() == value.chars().next() {
        return false;
    }
    let mut quote: Option<char> = None;
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if quote.is_some() {
            if quote == Some(c) {
                quote = None;
            }
        } else if c == '\\' && !windows {
            chars.next();
        } else if is_quote(c) {
            quote = Some(c);
        } else if c == ' ' {
            return true;
        }
    }
    false
}

/// VS Code variables which depend on the editor or are not supported by tk.
const UNSUPPORTED_VARIABLES: &[&str] = &[
    "columnNumber",
    "cwd",
    "defaultBuildTask",
    "execInstallFolder",
    "execPath",
    "file",
    "fileBasename",
    "fileBasenameNoExtension",
    "fileDirname",
    "fileDirnameBasename",
    "fileExtname",
    "fileWorkspaceFolder",
    "fileWorkspaceFolderBasename",
    "lineNumber",
    "pathListSeparator",
    "pathSeparator",
    "relativeFile",
    "relativeFileDirname",
    "selectedText",
    "userHome",
    "workspaceFolderBasename",
    "workspaceRootFolderName",
];

/// VS Code variables in `${prefix:argument}` format, which are not supported by tk.
const UNSUPPORTED_PREFIXES: &[&str] =
    &["command", "config", "extensionInstallFolder", "input", "workspaceFolder", "workspaceRoot"];

/// Replace `${workspaceFolder}`, `${workspaceRoot}` and `${env:NAME}`. Other VS Code variables are refused,
/// because shell expands them to empty strings, e.g. `rm -rf ${fileDirname}/out` would remove `/out`.
/// Anything else, such as `${HOME}` or `${PORT:-80}`, is left to shell.
fn resolve_variables(value: &str, workspace_folder: &str) -> Result<String, Report<KeeperError>> {
    let mut resolved = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        resolved.push_str(&rest[..start]);
        rest = &rest[start + 2..];
        let Some(end) = rest.find('}') else {
            resolved.push_str("${");
            break;
        };
        let name = &rest[..end];
        // not shell parameter expansion, such as `${env:-prod}` or `${input:0:3}`
        let prefix_and_argument = name
            .split_once(':')
            .filter(|(_, argument)| argument.starts_with(|c: char| c.is_alphabetic() || c == '_'));
        match (name, prefix_and_argument) {
            ("workspaceFolder" | "workspaceRoot", _) => resolved.push_str(workspace_folder),
            (_, Some(("env", env_name))) => {
                resolved.push_str(&env::var(env_name).unwrap_or_default())
            }
            (_, Some((prefix, _)))
                if UNSUPPORTED_PREFIXES.contains(&prefix) || UNSUPPORTED_VARIABLES.contains(&prefix) =>
            {
                return Err(unsupported_variable(name, value));
            }
            _ if UNSUPPORTED_VARIABLES.contains(&name) => {
                return Err(unsupported_variable(name, value));
            }
            _ => {
                resolved.push_str("${");
                continue;
            }
        }
        rest = &rest[end + 1..];
    }
    resolved.push_str(rest);
    Ok(resolved)
}

fn unsupported_variable(name: &str, value: &str) -> Report<KeeperError> {
    KeeperError::FailedToRunTasks(format!("VS Code variable ${{{}}} is not supported in '{}'", name, value))
        .into_report()
}

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join(".vscode").join("tasks.json").exists())
        .unwrap_or(false)
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    Ok(parse_run_json()?
        .tasks
        .map(|tasks| {
            tasks
                .into_iter()
                // skip tasks without label or command, such as compound tasks with dependsOn
                .filter_map(|task| {
                    let label = task.label.as_ref()?;
                    let config = task.effective_config();
                    let command = config.command?;
                    let args = config.args.unwrap_or_default();
                    if task.task_type == "shell" {
                        let command_line = build_shell_command_line(&command, &command, &args);
                        Some(task!(label, "vscode", "shell", command_line))
                    } else {
                        let command_line = std::iter::once(command)
                            .chain(args.iter().map(|arg| quote_if_necessary(arg)))
                            .collect::<Vec<String>>()
                            .join(" ");
                        Some(task!(label, "vscode", command_line))
                    }
                })
                .collect()
        })
        .unwrap_or_else(|| vec![]))
}

fn parse_run_json() -> Result<TasksJson, Report<KeeperError>> {
    let data = std::env::current_dir()
        .map(|dir| dir.join(".vscode").join("tasks.json"))
        .map(|path| std::fs::read_to_string(path).unwrap_or("{}".to_owned()))
        .change_context(KeeperError::InvalidVsCodeTasksJson)?;
    let json_value = parse_to_serde_value::<serde_json::Value>(&data, &Default::default())
        .change_context(KeeperError::InvalidVsCodeTasksJson)?;
    serde_json::from_value::<TasksJson>(json_value).change_context(KeeperError::InvalidVsCodeTasksJson)
}

pub fn run_task(
    task_name: &str,
    _task_args: &[&str],
    _global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let tasks_json = parse_run_json()?;
    let task = tasks_json
        .find_task(task_name)
        .ok_or_else(|| KeeperError::TaskNotFound(task_name.to_string()))?;
    let config = task.effective_config();
    let command = config.command.ok_or_else(|| {
        KeeperError::FailedToRunTasks(format!("no command for vscode task: {}", task_name))
            .into_report()
    })?;
    let workspace_folder = env::current_dir()
        .map(|dir| dir.to_string_lossy().to_string())
        .change_context(KeeperError::FailedToRunTasks(task_name.to_string()))?;
    let resolve = |value: &str| resolve_variables(value, &workspace_folder);
    let args = config
        .args
        .unwrap_or_default()
        .iter()
        .map(|arg| resolve(arg))
        .collect::<Result<Vec<String>, _>>()?;
    let options = config.options.unwrap_or_default();
    // relative `cwd` is based on the workspace folder
    let working_dir = match &options.cwd {
        Some(cwd) => Path::new(&workspace_folder)
            .join(resolve(cwd)?)
            .to_string_lossy()
            .to_string(),
        None => workspace_folder.clone(),
    };
    if !Path::new(&working_dir).is_dir() {
        return Err(KeeperError::FailedToRunTasks(format!(
            "working directory '{}' of vscode task '{}' does not exist",
            working_dir, task_name
        ))
        .into_report());
    }
    let working_dir = Some(working_dir);
    let env_vars = options
        .env
        .map(|vars| {
            vars.into_iter()
                .map(|(name, value)| Ok((name, resolve(&value)?)))
                .collect::<Result<HashMap<String, String>, Report<KeeperError>>>()
        })
        .transpose()?;
    if task.task_type == "shell" {
        let command_line = build_shell_command_line(&resolve(&command)?, &command, &args);
        run_command_by_shell(&command_line, &working_dir, &env_vars, verbose)
    } else {
        // variables are resolved after splitting, because their values may contain spaces
        let command_and_args = split_command_line(&command)
            .filter(|parts| !parts.is_empty())
            .ok_or_else(|| {
                KeeperError::FailedToRunTasks(format!("invalid command line: '{}'", command))
                    .into_report()
            })?
            .iter()
            .map(|part| resolve(part))
            .collect::<Result<Vec<String>, _>>()?;
        let command_args: Vec<&str> = command_and_args[1..]
            .iter()
            .chain(&args)
            .map(AsRef::as_ref)
            .collect();
        run_command_with_env_vars(
            &command_and_args[0],
            &command_args,
            &working_dir,
            &env_vars,
            verbose,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn test_effective_config() {
        let platform = serde_json::json!({
            "command": "npm.cmd",
            "args": ["test"],
            "options": {"env": {"B": "platform"}}
        });
        let task: VSTask = serde_json::from_value(serde_json::json!({
            "label": "build",
            "type": "shell",
            "command": "npm",
            "args": ["run", "build"],
            "options": {"cwd": "web", "env": {"A": "task", "B": "task"}},
            "windows": platform,
            "linux": platform,
            "osx": platform
        }))
        .unwrap();
        let config = task.effective_config();
        assert_eq!(config.command.as_deref(), Some("npm.cmd"));
        // args are replaced rather than appended
        assert_eq!(config.args, Some(strings(&["test"])));
        let options = config.options.unwrap();
        assert_eq!(options.cwd.as_deref(), Some("web"));
        let env_vars = options.env.unwrap();
        assert_eq!(env_vars["A"], "task");
        assert_eq!(env_vars["B"], "platform");
    }

    #[test]
    fn test_effective_config_without_platform() {
        let task: VSTask = serde_json::from_value(serde_json::json!({
            "type": "shell",
            "command": "npm",
            "args": ["run", "build"]
        }))
        .unwrap();
        let config = task.effective_config();
        assert_eq!(config.command.as_deref(), Some("npm"));
        assert_eq!(config.args, Some(strings(&["run", "build"])));
        assert!(config.options.is_none());
    }

    #[cfg(not(windows))]
    #[test]
    fn test_build_shell_command_line() {
        let build = |command: &str, args: &[&str]| {
            build_shell_command_line(command, command, &strings(args))
        };
        // whole command line
        assert_eq!(build("echo a | wc -l", &[]), "echo a | wc -l");
        assert_eq!(build("npm", &["run", "build"]), "npm run build");
        assert_eq!(build("/my apps/run.sh", &["x"]), "'/my apps/run.sh' x");
        // only unquoted spaces are quoted, and shell syntax is kept
        assert_eq!(
            build("echo", &["a b", "$HOME", "*.js", "'c d'", "--x=\"e f\"", "g\\ h"]),
            "echo 'a b' $HOME *.js 'c d' --x=\"e f\" g\\ h"
        );
        // spaces from resolved variables
        let resolved = |command: &str, original: &str| build_shell_command_line(command, original, &[]);
        assert_eq!(resolved("/my dir/run.sh", "${workspaceFolder}/run.sh"), "'/my dir/run.sh'");
        assert_eq!(resolved("ls /dir | wc", "ls ${workspaceFolder} | wc"), "ls /dir | wc");
    }

    #[cfg(windows)]
    #[test]
    fn test_build_shell_command_line() {
        let args = strings(&["a b", "\"c d\"", "C:\\dir"]);
        assert_eq!(
            build_shell_command_line("echo", "echo", &args),
            "echo \"a b\" \"c d\" C:\\dir"
        );
    }

    #[test]
    fn test_resolve_variables() {
        let resolve = |value: &str| resolve_variables(value, "/work space");
        assert_eq!(resolve("${workspaceFolder}/a:${workspaceRoot}/b").unwrap(), "/work space/a:/work space/b");
        assert_eq!(resolve("${env:PATH}").unwrap(), env::var("PATH").unwrap());
        assert_eq!(resolve("[${env:TK_NO_SUCH_VARIABLE}]").unwrap(), "[]");
        assert_eq!(resolve("${DIR:-${workspaceFolder}}").unwrap(), "${DIR:-/work space}");
        // left to shell
        for value in ["$HOME ${HOME}", "${PORT:-80}", "${env:-prod}", "${input:0:3}", "a ${b", "中文${变量}"] {
            assert_eq!(resolve(value).unwrap(), value);
        }
        // refused rather than expanded to empty strings by shell
        for value in ["${file}", "${fileDirname}/out", "${config:a.b}", "${input:name}", "${workspaceFolder:api}"] {
            let error = resolve(value).unwrap_err();
            assert!(error.to_string().contains(value), "{}", error);
        }
    }

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("run-tests", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
        if let Ok(output) = run_task("node-version", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
