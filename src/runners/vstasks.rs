use crate::command_utils::{
    append_args_for_shell, exit_code, find_program, place_args, print_line, run_command_by_custom_shell,
    run_command_with_env_vars, split_command_line, CommandOutput, CustomShell, ShellKind, SigpipeIgnoredGuard,
};
use crate::common::{get_npm_command, parse_editor_tasks, parse_package_json, warn_once, PackageJson};
use crate::common::text::{read_text, read_text_or};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::signals::is_interrupted;
use crate::task;
use colored::Colorize;
use error_stack::{IntoReport, Report, ResultExt};
use jsonc_parser::parse_to_serde_value;
use serde::Deserialize;
use std::collections::HashMap;
use std::env;
use std::io::Write;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::{Mutex, Once, OnceLock};

#[derive(Deserialize, Debug, Default)]
struct TasksJson {
    /// parsed one by one, so that an unsupported task doesn't affect the others
    tasks: Option<Vec<serde_json::Value>>,
    /// options of all tasks, which don't affect the tasks either if they are invalid
    options: Option<serde_json::Value>,
    windows: Option<serde_json::Value>,
    linux: Option<serde_json::Value>,
    osx: Option<serde_json::Value>,
}

impl TasksJson {
    /// Options of all tasks for the current platform, and errors of the invalid ones, which are ignored.
    fn global_options(&mut self) -> (CommandOptions, Vec<String>) {
        let mut errors = vec![];
        let mut invalid = |name: &str, e: serde_json::Error| {
            errors.push(format!("`{}` of .vscode/tasks.json is ignored: {}", name, e));
        };
        let mut options = CommandOptions::default();
        if let Some(value) = self.options.take() {
            match serde_json::from_value(value) {
                Ok(global_options) => options = global_options,
                Err(e) => invalid("options", e),
            }
        }
        let (name, platform) = for_platform(
            ("windows", &mut self.windows),
            ("linux", &mut self.linux),
            ("osx", &mut self.osx),
        );
        if let Some(value) = platform.take() {
            match serde_json::from_value::<PlatformConfig>(value) {
                Ok(config) => options.assign(&config.options.unwrap_or_default()),
                Err(e) => invalid(name, e),
            }
        }
        (options, errors)
    }
}

/// Configuration for the current platform
fn for_platform<T>(windows: T, linux: T, osx: T) -> T {
    if cfg!(target_os = "windows") {
        windows
    } else if cfg!(target_os = "macos") {
        osx
    } else {
        linux
    }
}

/// `command` or one of `args`: a string, strings joined by space, or `{"value": "a b", "quoting": "strong"}`
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(from = "CommandStringValue")]
struct CommandString {
    value: String,
    /// quotes to use in the shell, `None` for a string which is quoted only if necessary
    quoting: Option<Quoting>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Quoting {
    Escape,
    Strong,
    Weak,
}

#[derive(Deserialize)]
#[serde(untagged, expecting = "expected a string, an array of strings, or an object with `value`")]
enum CommandStringValue {
    Plain(StringOrWords),
    Quoted {
        value: StringOrWords,
        quoting: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StringOrWords {
    Text(String),
    Words(Vec<String>),
}

impl StringOrWords {
    fn into_string(self) -> String {
        match self {
            StringOrWords::Text(text) => text,
            StringOrWords::Words(words) => words.join(" "),
        }
    }
}

impl From<CommandStringValue> for CommandString {
    fn from(value: CommandStringValue) -> Self {
        match value {
            CommandStringValue::Plain(value) => CommandString {
                value: value.into_string(),
                quoting: None,
            },
            CommandStringValue::Quoted { value, quoting } => CommandString {
                value: value.into_string(),
                quoting: Some(match quoting.unwrap_or_default().to_lowercase().as_str() {
                    "escape" => Quoting::Escape,
                    "weak" => Quoting::Weak,
                    _ => Quoting::Strong,
                }),
            },
        }
    }
}

impl From<&str> for CommandString {
    fn from(value: &str) -> Self {
        CommandString {
            value: value.to_owned(),
            quoting: None,
        }
    }
}

// Command options
#[derive(Deserialize, Debug, Default, Clone, PartialEq)]
struct CommandOptions {
    // current working directory
    cwd: Option<String>,
    // environment variables passed to the task
    env: Option<HashMap<String, String>>,
    // shell to run the task, only for tasks of type `shell` and `npm`
    shell: Option<ShellOptions>,
}

impl CommandOptions {
    /// Override with platform-specific options. `env` is merged by variable name.
    fn assign(&mut self, options: &CommandOptions) {
        assign(&mut self.cwd, &options.cwd);
        if let Some(env_vars) = &options.env {
            self.env.get_or_insert_default().extend(env_vars.clone());
        }
        if let Some(shell) = &options.shell {
            let target = self.shell.get_or_insert_default();
            assign(&mut target.executable, &shell.executable);
            assign(&mut target.args, &shell.args);
            assign(&mut target.quoting, &shell.quoting);
        }
    }

    /// Use global options for the missing ones. Like VS Code, `env` is not merged: global variables are ignored
    /// if the task has its own.
    fn fill(&mut self, options: &CommandOptions) {
        fill(&mut self.cwd, &options.cwd);
        fill(&mut self.env, &options.env);
        if let Some(shell) = &options.shell {
            let target = self.shell.get_or_insert_default();
            fill(&mut target.executable, &shell.executable);
            fill(&mut target.args, &shell.args);
            fill(&mut target.quoting, &shell.quoting);
        }
    }
}

fn assign<T: Clone>(target: &mut Option<T>, source: &Option<T>) {
    if source.is_some() {
        target.clone_from(source);
    }
}

fn fill<T: Clone>(target: &mut Option<T>, source: &Option<T>) {
    if target.is_none() {
        target.clone_from(source);
    }
}

#[derive(Deserialize, Debug, Default, Clone, PartialEq)]
struct ShellOptions {
    executable: Option<String>,
    args: Option<Vec<String>>,
    quoting: Option<ShellQuotes>,
}

impl ShellOptions {
    fn resolve(self, resolve: &dyn Fn(&str) -> Result<String, Report<KeeperError>>) -> Result<Self, Report<KeeperError>> {
        Ok(ShellOptions {
            executable: self.executable.map(|executable| resolve(&executable)).transpose()?,
            args: self.args.map(|args| args.iter().map(|arg| resolve(arg)).collect()).transpose()?,
            quoting: self.quoting,
        })
    }

    /// Shell to run the task, or `None` for the default one of tk. Like VS Code, `-c` is not added to `args`
    /// of `executable`: `bash` without `args` runs a script file.
    fn custom_shell(&self) -> Option<CustomShell> {
        let mut args = self.args.clone().unwrap_or_default();
        if let Some(program) = self.executable.clone() {
            return Some(CustomShell { program, args });
        }
        // options for the default shell
        self.args.as_ref()?;
        let (program, run_command) = if cfg!(target_os = "windows") { ("cmd", "/c") } else { ("sh", "-c") };
        if !args.iter().any(|arg| arg.eq_ignore_ascii_case(run_command)) {
            args.push(run_command.to_owned());
        }
        Some(CustomShell { program: program.to_owned(), args })
    }

    fn kind(&self) -> ShellKind {
        self.executable.as_deref().map(ShellKind::of).unwrap_or_default()
    }

    fn quotes(&self) -> ShellQuotes {
        self.quoting.clone().unwrap_or_else(|| ShellQuotes::of(self.kind()))
    }
}

/// Characters of a shell to quote `command` and `args`
#[derive(Deserialize, Debug, Clone, PartialEq)]
struct ShellQuotes {
    escape: Option<EscapeQuotes>,
    strong: Option<char>,
    weak: Option<char>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(untagged, expecting = "expected a character, or an object with `escapeChar` and `charsToEscape`")]
enum EscapeQuotes {
    /// only spaces are escaped
    Spaces(char),
    #[serde(rename_all = "camelCase")]
    Chars { escape_char: char, chars_to_escape: String },
}

impl ShellQuotes {
    fn of(shell: ShellKind) -> Self {
        let quotes = |escape_char: char, chars_to_escape: &str| ShellQuotes {
            escape: Some(EscapeQuotes::Chars { escape_char, chars_to_escape: chars_to_escape.to_owned() }),
            strong: Some('\''),
            weak: Some('"'),
        };
        match shell {
            // cmd.exe only supports double quotes
            ShellKind::Cmd => ShellQuotes { escape: None, strong: Some('"'), weak: None },
            ShellKind::PowerShell => quotes('`', " \"'()"),
            ShellKind::Posix | ShellKind::Other => quotes('\\', " \"'"),
        }
    }

    fn escape_char(&self) -> Option<char> {
        self.escape.as_ref().map(|escape| match escape {
            EscapeQuotes::Spaces(escape_char) | EscapeQuotes::Chars { escape_char, .. } => *escape_char,
        })
    }

    /// The value is not changed if the shell doesn't support this kind of quotes.
    fn quote(&self, value: &str, quoting: Quoting) -> String {
        let surround = |quote: Option<char>| match quote {
            Some(quote) => format!("{quote}{value}{quote}"),
            None => value.to_owned(),
        };
        match quoting {
            Quoting::Strong => surround(self.strong),
            Quoting::Weak => surround(self.weak),
            Quoting::Escape => {
                let (escape_char, chars_to_escape) = match &self.escape {
                    Some(EscapeQuotes::Spaces(escape_char)) => (*escape_char, " "),
                    Some(EscapeQuotes::Chars { escape_char, chars_to_escape }) => (*escape_char, &chars_to_escape[..]),
                    None => return value.to_owned(),
                };
                let mut escaped = String::new();
                for c in value.chars() {
                    if chars_to_escape.contains(c) {
                        escaped.push(escape_char);
                    }
                    escaped.push(c);
                }
                escaped
            }
        }
    }

    fn quote_command_string(&self, command_string: &CommandString) -> String {
        match command_string.quoting {
            Some(quoting) => self.quote(&command_string.value, quoting),
            None => self.quote_if_necessary(&command_string.value),
        }
    }

    fn quote_if_necessary(&self, value: &str) -> String {
        if self.needs_quotes(value) {
            self.quote(value, Quoting::Strong)
        } else {
            value.to_owned()
        }
    }

    /// Check whether the value contains spaces which are neither quoted nor escaped.
    fn needs_quotes(&self, value: &str) -> bool {
        let is_quote = |c: char| Some(c) == self.strong || Some(c) == self.weak;
        // already quoted
        if value.len() >= 2 && value.starts_with(is_quote) && value.chars().last() == value.chars().next() {
            return false;
        }
        let escape_char = self.escape_char();
        let mut quote: Option<char> = None;
        let mut chars = value.chars();
        while let Some(c) = chars.next() {
            if quote.is_some() {
                if quote == Some(c) {
                    quote = None;
                }
            } else if Some(c) == escape_char {
                chars.next();
            } else if is_quote(c) {
                quote = Some(c);
            } else if c == ' ' {
                return true;
            }
        }
        false
    }
}

// --- Platform-specific configuration ---
#[derive(Deserialize, Debug, Default, Clone)]
struct PlatformConfig {
    command: Option<CommandString>,
    args: Option<Vec<CommandString>>,
    options: Option<CommandOptions>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(untagged, expecting = "expected `dependsOn` to be a task label, a task identifier, or an array of them")]
enum DependsOn {
    Many(Vec<Dependency>),
    One(Dependency),
}

#[derive(Deserialize, Debug, Clone)]
#[serde(untagged)]
enum Dependency {
    Label(String),
    /// task detected by VS Code, such as `{"type": "npm", "script": "build"}`
    Identifier {
        #[serde(rename = "type")]
        task_type: String,
        script: Option<String>,
        path: Option<String>,
    },
}

impl std::fmt::Display for Dependency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Dependency::Label(label) => f.write_str(label),
            Dependency::Identifier { task_type, script: Some(script), path } => {
                f.write_str(&detected_label(task_type, script, path.as_deref()))
            }
            Dependency::Identifier { task_type, .. } => write!(f, "type: {}", task_type),
        }
    }
}

#[derive(Deserialize, Debug, Default, Clone)]
#[serde(rename_all = "camelCase")]
struct VSTask {
    label: Option<String>,
    /// `process` by default
    #[serde(rename = "type")]
    task_type: Option<String>,
    command: Option<CommandString>,
    options: Option<CommandOptions>,
    args: Option<Vec<CommandString>>,
    // script of `npm` task, and directory of its package.json
    script: Option<String>,
    path: Option<String>,
    /// environment variables of `cargo` task. It's not checked, because other types don't have it
    env: Option<serde_json::Value>,
    depends_on: Option<DependsOn>,
    depends_order: Option<String>,
    is_background: Option<bool>,
    /// not listed, but it can be executed by name or as a dependency
    hide: Option<bool>,
    /// top-level `options` of tasks.json
    #[serde(skip)]
    global_options: CommandOptions,
    // Platform-specific configurations
    windows: Option<PlatformConfig>,
    linux: Option<PlatformConfig>,
    osx: Option<PlatformConfig>,
}

/// Label given by VS Code to a detected task, such as `npm: build` or `npm: build - web`
fn detected_label(task_type: &str, script: &str, path: Option<&str>) -> String {
    match normalize_path(path) {
        Some(path) => format!("{}: {} - {}", task_type, script, path),
        None => format!("{}: {}", task_type, script),
    }
}

fn normalize_path(path: Option<&str>) -> Option<&str> {
    path.map(|path| path.trim_end_matches('/')).filter(|path| !path.is_empty())
}

impl VSTask {
    fn npm(script: &str, path: Option<&str>) -> Self {
        VSTask {
            task_type: Some("npm".to_owned()),
            script: Some(script.to_owned()),
            path: path.map(str::to_owned),
            ..Default::default()
        }
    }

    fn npm_script(&self) -> Option<&str> {
        self.script.as_deref().filter(|_| self.task_type.as_deref() == Some("npm"))
    }

    /// Only labels of npm tasks can be omitted.
    fn label(&self) -> Option<String> {
        self.label
            .clone()
            .or_else(|| Some(detected_label("npm", self.npm_script()?, self.path.as_deref())))
    }

    fn is_shell(&self) -> bool {
        self.task_type.as_deref() == Some("shell")
    }

    /// Whether tk knows how to run `command`. Types are defined by extensions, and `command` is not always a program:
    /// `test` of a `cargo` task is `cargo test`, not `/usr/bin/test`. So it's never executed for unknown types.
    fn is_supported(&self) -> bool {
        match self.task_type.as_deref() {
            None | Some("shell" | "process" | "cppbuild" | "cargo") => true,
            _ => self.npm_script().is_some(),
        }
    }

    fn dependencies(&self) -> &[Dependency] {
        match &self.depends_on {
            Some(DependsOn::Many(dependencies)) => dependencies,
            Some(DependsOn::One(dependency)) => std::slice::from_ref(dependency),
            None => &[],
        }
    }

    /// Whether a task without command only runs its dependencies. Tasks of other types, such as `gulp`,
    /// have their own work to do, which is not supported by tk.
    fn is_compound(&self) -> bool {
        matches!(self.task_type.as_deref(), None | Some("shell" | "process")) && !self.dependencies().is_empty()
    }

    /// Dependencies are executed in parallel by default.
    fn is_sequential(&self) -> bool {
        self.depends_order.as_deref() == Some("sequence")
    }

    /// Configuration for the current platform, merged like VS Code: platform-specific `command`, `args`
    /// and `cwd` replace those of the task, and `env` is merged by variable name. Global options are used
    /// for the missing ones. Neither is used by npm and cargo tasks, which are defined by extensions.
    fn effective_config(&self) -> PlatformConfig {
        if let Some(script) = self.npm_script() {
            // the package manager is the one of the workspace, even if the script is in another directory
            let package_manager = get_npm_command(&parse_package_json().unwrap_or_default());
            return self.npm_config(script, package_manager);
        }
        if self.task_type.as_deref() == Some("cargo") {
            return self.cargo_config();
        }
        let mut config = PlatformConfig {
            command: self.command.clone(),
            args: self.args.clone(),
            options: self.options.clone(),
        };
        if let Some(platform) = for_platform(&self.windows, &self.linux, &self.osx) {
            assign(&mut config.command, &platform.command);
            assign(&mut config.args, &platform.args);
            if let Some(platform_options) = &platform.options {
                config.options.get_or_insert_default().assign(platform_options);
            }
        }
        config.options.get_or_insert_default().fill(&self.global_options);
        config
    }

    /// `npm run <script>` in the directory of package.json. `install` is the command of npm, not a script.
    fn npm_config(&self, script: &str, package_manager: &str) -> PlatformConfig {
        let args = if script == "install" { vec!["install"] } else { vec!["run", script] };
        let mut options = self.options.clone().unwrap_or_default();
        if options.cwd.is_none() {
            options.cwd = self.path.clone();
        }
        PlatformConfig {
            command: Some(package_manager.into()),
            args: Some(args.into_iter().map(CommandString::from).collect()),
            options: Some(options),
        }
    }

    /// `cargo <command> <args>`, as executed by rust-analyzer. Its `env` is overridden by that of `options`.
    fn cargo_config(&self) -> PlatformConfig {
        let env_vars = self.env.as_ref().and_then(serde_json::Value::as_object).map(|vars| {
            vars.iter()
                .map(|(name, value)| {
                    let value = match value {
                        serde_json::Value::String(text) => text.clone(),
                        serde_json::Value::Null => String::new(),
                        other => other.to_string(),
                    };
                    (name.clone(), value)
                })
                .collect()
        });
        let mut options = CommandOptions { env: env_vars, ..Default::default() };
        if let Some(task_options) = &self.options {
            options.assign(task_options);
        }
        PlatformConfig {
            command: self.command.as_ref().map(|_| "cargo".into()),
            args: Some(self.command.iter().chain(self.args.iter().flatten()).cloned().collect()),
            options: Some(options),
        }
    }
}

/// Build the command line of a shell task like VS Code: `command` without `args` is a whole command line,
/// otherwise `command` and each argument are quoted if they contain unquoted spaces. Other shell syntax,
/// such as `$HOME` or `*.js`, is still interpreted by shell.
/// `original_command` is the command before variables are resolved: a single program, whose path has spaces
/// only after resolving, is quoted too.
fn build_shell_command_line(
    shell: &ShellOptions,
    command: &CommandString,
    original_command: &str,
    args: &[CommandString],
) -> String {
    let quotes = shell.quotes();
    if args.is_empty()
        && command.quoting.is_none()
        && (command.value == original_command || quotes.needs_quotes(original_command))
    {
        return command.value.clone();
    }
    let command = quotes.quote_command_string(command);
    std::iter::once(shell.kind().call_operator(&command).to_owned() + &command)
        .chain(args.iter().map(|arg| quotes.quote_command_string(arg)))
        .collect::<Vec<String>>()
        .join(" ")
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
    Ok(parse_tasks_json()?.iter().filter_map(to_listed_task).collect())
}

/// Tasks without label or command are skipped, except compound tasks. Those with a command of an unsupported type are
/// hidden instead, so `tk build` fails with the reason, and doesn't run `build` of the package manager.
fn to_listed_task(task: &VSTask) -> Option<Task> {
    let hidden = task.hide.unwrap_or(false) || !task.is_supported();
    describe_task(task).map(|listed_task| Task { hidden, ..listed_task })
}

fn describe_task(task: &VSTask) -> Option<Task> {
    let label = task.label()?;
    let config = task.effective_config();
    let Some(command) = config.command else {
        let names: Vec<String> = task.dependencies().iter().map(Dependency::to_string).collect();
        return task
            .is_compound()
            .then(|| task!(label, "vscode", format!("dependsOn: {}", names.join(", "))));
    };
    let args = config.args.unwrap_or_default();
    if task.is_shell() {
        let shell = config.options.and_then(|options| options.shell).unwrap_or_default();
        let command_line = build_shell_command_line(&shell, &command, &command.value, &args);
        Some(task!(label, "vscode", "shell", command_line))
    } else {
        let quotes = ShellQuotes::of(ShellKind::default());
        let command_line = std::iter::once(command.value)
            .chain(args.iter().map(|arg| quotes.quote_if_necessary(&arg.value)))
            .collect::<Vec<String>>()
            .join(" ");
        Some(task!(label, "vscode", command_line))
    }
}

fn parse_tasks_json() -> Result<Vec<VSTask>, Report<KeeperError>> {
    let data = std::env::current_dir()
        .map(|dir| dir.join(".vscode").join("tasks.json"))
        .and_then(|path| read_text_or(path, "{}"))
        .change_context(KeeperError::InvalidVsCodeTasksJson)?;
    let (tasks, errors) = parse_tasks(&data)?;
    static WARNING: Once = Once::new();
    warn_once(&WARNING, &errors);
    Ok(tasks)
}

/// Parse all tasks with global options, and return errors of the invalid ones.
fn parse_tasks(data: &str) -> Result<(Vec<VSTask>, Vec<String>), Report<KeeperError>> {
    let json_value = parse_to_serde_value::<serde_json::Value>(data, &Default::default())
        .change_context(KeeperError::InvalidVsCodeTasksJson)?;
    let mut tasks_json = serde_json::from_value::<TasksJson>(json_value)
        .change_context(KeeperError::InvalidVsCodeTasksJson)?;
    let (global_options, mut errors) = tasks_json.global_options();
    let (mut tasks, task_errors) =
        parse_editor_tasks::<VSTask>(tasks_json.tasks.unwrap_or_default(), ".vscode/tasks.json");
    for task in &mut tasks {
        task.global_options = global_options.clone();
    }
    errors.extend(task_errors);
    Ok((tasks, errors))
}

fn find_task<'a>(tasks: &'a [VSTask], label: &str) -> Option<&'a VSTask> {
    tasks.iter().find(|task| task.label().as_deref() == Some(label))
}

/// Find a dependency in tasks.json, or in npm scripts, which are detected by VS Code automatically.
fn find_dependency(
    tasks: &[VSTask],
    dependency: &Dependency,
    has_npm_script: &dyn Fn(&str, Option<&str>) -> bool,
) -> Option<VSTask> {
    match dependency {
        Dependency::Label(label) => {
            if let Some(task) = find_task(tasks, label) {
                return Some(task.clone());
            }
            let name = label.strip_prefix("npm: ")?;
            if has_npm_script(name, None) {
                return Some(VSTask::npm(name, None));
            }
            let (script, path) = name.rsplit_once(" - ")?;
            has_npm_script(script, Some(path)).then(|| VSTask::npm(script, Some(path)))
        }
        Dependency::Identifier { task_type, script, path } => {
            let script = script.as_deref().filter(|_| task_type == "npm")?;
            let path = normalize_path(path.as_deref());
            tasks
                .iter()
                .find(|task| task.npm_script() == Some(script) && normalize_path(task.path.as_deref()) == path)
                .cloned()
                .or_else(|| has_npm_script(script, path).then(|| VSTask::npm(script, path)))
        }
    }
}

/// Whether package.json in the directory has the script. `install` is always available.
fn has_npm_script(script: &str, path: Option<&str>) -> bool {
    read_text(Path::new(path.unwrap_or(".")).join("package.json"))
        .ok()
        .and_then(|content| serde_json::from_str::<PackageJson>(&content).ok())
        .is_some_and(|package_json| {
            script == "install" || package_json.scripts.is_some_and(|scripts| scripts.contains_key(script))
        })
}

/// Command of a task, whose variables are resolved
#[derive(Debug)]
struct TaskCommand {
    program: Program,
    working_dir: String,
    env_vars: Option<HashMap<String, String>>,
}

#[derive(Debug)]
enum Program {
    /// command line, and the shell to run it instead of the default one
    Shell(String, Option<CustomShell>),
    Process(Process),
}

/// Program executed without shell
#[derive(Debug)]
struct Process {
    /// `command` as a single program, whose path may contain spaces, such as `/opt/my app/run`
    program: String,
    /// `command` as a command line, such as `cargo build`, or `None` if it can only be a single program
    command_line: Option<Vec<String>>,
    args: Vec<String>,
    /// arguments given by users of tk
    extra_args: Vec<String>,
}

impl Process {
    /// VS Code always takes `command` as a single program, but command lines are supported by tk too, so they are
    /// split only if there is no such program. It's checked right before running, because the program may be built by
    /// a dependency.
    fn command_and_args(&self, working_dir: &str) -> Vec<String> {
        let mut command_and_args = match &self.command_line {
            Some(command_line) if !is_program(&self.program, working_dir) => command_line.clone(),
            _ => vec![self.program.clone()],
        };
        command_and_args.extend(self.args.iter().cloned());
        let extra_args: Vec<&str> = self.extra_args.iter().map(AsRef::as_ref).collect();
        let extra_args = place_args(&command_and_args, &extra_args);
        command_and_args.extend(extra_args.into_iter().map(str::to_owned));
        command_and_args
    }
}

/// Whether the whole `command` is a program in PATH, or a path of a file. The file may be not executable, so that
/// the failure is reported with its path and the reason, instead of a part of the path.
fn is_program(command: &str, working_dir: &str) -> bool {
    let path = Path::new(command);
    path.components().count() > 1 && Path::new(working_dir).join(path).is_file()
        || find_program(command, &Some(working_dir.to_owned())).is_some()
}

impl TaskCommand {
    /// `None` if the task only runs its dependencies.
    fn resolve(task: &VSTask, label: &str, workspace_folder: &str) -> Result<Option<Self>, Report<KeeperError>> {
        let config = task.effective_config();
        let Some(command) = config.command else {
            if task.is_compound() {
                return Ok(None);
            }
            return Err(failed_to_run(format!(
                "no command for vscode task '{}' of type '{}'",
                label,
                task.task_type.as_deref().unwrap_or("process")
            )));
        };
        if !task.is_supported() {
            return Err(failed_to_run(match task.task_type.as_deref() {
                Some("npm") => format!("no script for vscode task '{}' of type 'npm'", label),
                task_type => format!(
                    "type '{}' of vscode task '{}' is not supported, and '{}' may not be a program",
                    task_type.unwrap_or_default(),
                    label,
                    command.value
                ),
            }));
        }
        let resolve = |value: &str| resolve_variables(value, workspace_folder);
        let resolve_string = |command_string: &CommandString| {
            Ok(CommandString {
                value: resolve(&command_string.value)?,
                quoting: command_string.quoting,
            })
        };
        let args = config
            .args
            .unwrap_or_default()
            .iter()
            .map(resolve_string)
            .collect::<Result<Vec<CommandString>, Report<KeeperError>>>()?;
        let options = config.options.unwrap_or_default();
        // relative `cwd` is based on the workspace folder
        let working_dir = match &options.cwd {
            Some(cwd) => Path::new(workspace_folder)
                .join(resolve(cwd)?)
                .to_string_lossy()
                .to_string(),
            None => workspace_folder.to_owned(),
        };
        let env_vars = options
            .env
            .map(|vars| {
                vars.into_iter()
                    .map(|(name, value)| Ok((name, resolve(&value)?)))
                    .collect::<Result<HashMap<String, String>, Report<KeeperError>>>()
            })
            .transpose()?;
        // npm is executed directly, unless its shell is given, such as a login shell which sets `PATH`
        let has_shell = task.npm_script().is_some() && options.shell.is_some();
        let program = if task.is_shell() || has_shell {
            let shell = options.shell.unwrap_or_default().resolve(&resolve)?;
            let command_line = build_shell_command_line(&shell, &resolve_string(&command)?, &command.value, &args);
            Program::Shell(command_line, shell.custom_shell())
        } else {
            let program = resolve(&command.value)?;
            // variables are resolved after splitting, because their values may contain spaces
            let command_line = split_command_line(&command.value)
                .filter(|parts| command.quoting.is_none() && !parts.is_empty())
                .map(|parts| parts.iter().map(|part| resolve(part)).collect::<Result<Vec<String>, _>>())
                .transpose()?;
            // such as an unclosed quote, which is valid in a path
            if command_line.is_none() && command.quoting.is_none() && !is_program(&program, &working_dir) {
                return Err(failed_to_run(format!("invalid command line: '{}'", command.value)));
            }
            Program::Process(Process {
                program,
                command_line,
                args: args.into_iter().map(|arg| arg.value).collect(),
                extra_args: vec![],
            })
        };
        Ok(Some(TaskCommand {
            program,
            working_dir,
            env_vars,
        }))
    }

    /// Append arguments given by users of tk. Variables in them are not resolved.
    fn append_args(&mut self, args: &[&str]) -> Result<(), Report<KeeperError>> {
        match &mut self.program {
            Program::Shell(command_line, shell) => {
                let kind = shell.as_ref().map(CustomShell::kind).unwrap_or_default();
                *command_line = append_args_for_shell(kind, command_line, args)?;
            }
            Program::Process(process) => {
                process.extra_args.extend(args.iter().map(|arg| arg.to_string()));
            }
        }
        Ok(())
    }

    fn run(&self, label: &str, verbose: bool) -> Result<CommandOutput, Report<KeeperError>> {
        // checked right before running, because the directory may be created by a dependency
        if !Path::new(&self.working_dir).is_dir() {
            return Err(failed_to_run(format!(
                "working directory '{}' of vscode task '{}' does not exist",
                self.working_dir, label
            )));
        }
        let working_dir = Some(self.working_dir.clone());
        match &self.program {
            Program::Shell(command_line, shell) => {
                run_command_by_custom_shell(shell, command_line, &working_dir, &self.env_vars, verbose)
            }
            Program::Process(process) => {
                let command_and_args = process.command_and_args(&self.working_dir);
                let args: Vec<&str> = command_and_args[1..].iter().map(AsRef::as_ref).collect();
                run_command_with_env_vars(&command_and_args[0], &args, &working_dir, &self.env_vars, verbose)
            }
        }
    }
}

fn failed_to_run(message: String) -> Report<KeeperError> {
    KeeperError::FailedToRunTasks(message).into_report()
}

#[derive(Debug)]
struct PlannedTask {
    label: String,
    /// `None` if the task only runs its dependencies
    command: Option<TaskCommand>,
    /// indexes of the plan
    dependencies: Vec<usize>,
    sequential: bool,
    /// background task, or compound task with a background task
    background: bool,
    /// result of the task, which is executed only once even if several tasks depend on it
    succeeded: OnceLock<bool>,
}

/// Tasks to run, dependencies first. All of them are checked before anything is executed.
#[derive(Default, Debug)]
struct Plan {
    tasks: Vec<PlannedTask>,
    warnings: Vec<String>,
}

impl Plan {
    fn new(
        tasks: &[VSTask],
        task: &VSTask,
        workspace_folder: &str,
        has_npm_script: &dyn Fn(&str, Option<&str>) -> bool,
    ) -> Result<Self, Report<KeeperError>> {
        let mut plan = Plan::default();
        plan.add(tasks, task, workspace_folder, has_npm_script, &mut vec![])?;
        Ok(plan)
    }

    /// Add the task after its dependencies, and return its index.
    /// `ancestors` holds the labels of the tasks which depend on it, outermost first, to detect a cycle.
    fn add(
        &mut self,
        tasks: &[VSTask],
        task: &VSTask,
        workspace_folder: &str,
        has_npm_script: &dyn Fn(&str, Option<&str>) -> bool,
        ancestors: &mut Vec<String>,
    ) -> Result<usize, Report<KeeperError>> {
        let label = task.label().unwrap_or_default();
        if let Some(index) = self.tasks.iter().position(|planned| planned.label == label) {
            return Ok(index);
        }
        if ancestors.contains(&label) {
            return Err(failed_to_run(format!(
                "circular dependsOn of vscode tasks: {} -> {}",
                ancestors.join(" -> "),
                label
            )));
        }
        ancestors.push(label.clone());
        let mut dependencies = vec![];
        for dependency in task.dependencies() {
            let dependency_task = find_dependency(tasks, dependency, has_npm_script).ok_or_else(|| {
                failed_to_run(format!("dependency '{}' of vscode task '{}' is not found", dependency, label))
            })?;
            dependencies.push(self.add(tasks, &dependency_task, workspace_folder, has_npm_script, ancestors)?);
        }
        ancestors.pop();
        let command = TaskCommand::resolve(task, &label, workspace_folder)?;
        let sequential = task.is_sequential();
        // VS Code continues once the problem matcher finds that the background task is ready
        let awaited = match dependencies.split_last() {
            Some(_) if command.is_none() && !sequential => &[],
            Some((_, others)) if command.is_none() => others,
            _ => &dependencies[..],
        };
        for index in awaited.iter().filter(|index| self.tasks[**index].background) {
            self.warnings.push(format!(
                "'{}' is a background task, and '{}' continues only after it exits",
                self.tasks[*index].label, label
            ));
        }
        let background = task.is_background.unwrap_or(false)
            || command.is_none() && dependencies.iter().any(|index| self.tasks[*index].background);
        self.tasks.push(PlannedTask {
            label,
            command,
            dependencies,
            sequential,
            background,
            succeeded: OnceLock::new(),
        });
        Ok(self.tasks.len() - 1)
    }

    /// Append arguments given by users of tk to the command of the task to run, but not to its dependencies.
    fn append_args(&mut self, args: &[&str]) -> Result<(), Report<KeeperError>> {
        let Some(task) = self.tasks.last_mut().filter(|_| !args.is_empty()) else {
            return Ok(());
        };
        match &mut task.command {
            Some(command) => command.append_args(args),
            None => Err(failed_to_run(format!(
                "arguments {:?} are not supported by vscode task '{}', which has no command and only runs its dependencies",
                args, task.label
            ))),
        }
    }
}

/// Execution of a plan, whose last task is the one to run
struct Execution<'a> {
    plan: &'a Plan,
    verbose: bool,
    outputs: Mutex<Vec<CommandOutput>>,
    first_failure: Mutex<Option<Result<ExitStatus, Report<KeeperError>>>>,
}

impl<'a> Execution<'a> {
    fn new(plan: &'a Plan, verbose: bool) -> Self {
        Execution {
            plan,
            verbose,
            outputs: Mutex::default(),
            first_failure: Mutex::default(),
        }
    }

    /// Outputs of all tasks, with the exit status of the first failed one. If it can't be run,
    /// the outputs are attached to the error, see `describe_failure`.
    fn run(self) -> Result<CommandOutput, Report<KeeperError>> {
        self.run_task(self.plan.tasks.len() - 1);
        let outputs = self.outputs.into_inner().unwrap();
        let join = |parts: Vec<&str>| (!parts.is_empty()).then(|| parts.concat());
        let output = CommandOutput {
            status: ExitStatus::default(),
            stdout: join(outputs.iter().filter_map(|output| output.stdout.as_deref()).collect()),
            stderr: join(outputs.iter().filter_map(|output| output.stderr.as_deref()).collect()),
        };
        match self.first_failure.into_inner().unwrap() {
            Some(Err(err)) => Err(err.attach_opaque(output)),
            Some(Ok(status)) => Ok(CommandOutput { status, ..output }),
            None => Ok(output),
        }
    }

    /// Run the task after its dependencies, and return whether all of them succeed.
    /// If the task is being executed by another thread, wait for its result.
    fn run_task(&self, index: usize) -> bool {
        let task = &self.plan.tasks[index];
        *task
            .succeeded
            .get_or_init(|| self.run_dependencies(task) && self.run_command(task, index))
    }

    fn run_dependencies(&self, task: &PlannedTask) -> bool {
        if task.sequential || task.dependencies.len() < 2 {
            // stop on first failure
            return task.dependencies.iter().all(|index| self.run_task(*index));
        }
        // Each process ignores SIGPIPE while it's running, and restores the previous action afterwards.
        // Processes don't finish in the reverse order here, so it's restored after all of them.
        let _sigpipe = SigpipeIgnoredGuard::new();
        std::thread::scope(|scope| {
            let threads: Vec<_> = task
                .dependencies
                .iter()
                .map(|index| scope.spawn(|| self.run_task(*index)))
                .collect();
            let results: Vec<bool> = threads
                .into_iter()
                .map(|thread| thread.join().unwrap_or(false))
                .collect();
            results.into_iter().all(|succeeded| succeeded)
        })
    }

    fn run_command(&self, task: &PlannedTask, index: usize) -> bool {
        let Some(command) = &task.command else {
            return true;
        };
        // a dependency may handle Ctrl+C or SIGTERM and succeed, such as a dev server
        if is_interrupted() {
            self.first_failure.lock().unwrap().get_or_insert_with(|| Err(KeeperError::Interrupted.into_report()));
            return false;
        }
        // the task itself is displayed by the caller
        let is_dependency = index + 1 < self.plan.tasks.len();
        if is_dependency {
            let message = format!("[tk] execute {} from vscode", task.label);
            print_line(&message.bold().blue().to_string());
        }
        let (failure, message) = match command.run(&task.label, self.verbose) {
            Ok(output) => {
                let status = output.status;
                self.outputs.lock().unwrap().push(output);
                if status.success() {
                    return true;
                }
                (Ok(status), format!("with exit code {}", exit_code(&status)))
            }
            Err(e) => {
                let message = format!("to run: {:#}", e);
                (Err(e), message)
            }
        };
        if is_dependency {
            // displayed immediately, because other dependencies may be still running
            let message = format!("[tk] dependency {} failed {}", task.label, message);
            let _ = writeln!(std::io::stderr(), "{}", message.bold().red());
        }
        self.first_failure.lock().unwrap().get_or_insert(failure);
        false
    }
}

pub fn run_task(
    task_name: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let tasks = parse_tasks_json()?;
    let task = find_task(&tasks, task_name).ok_or_else(|| KeeperError::TaskNotFound(task_name.to_string()))?;
    let workspace_folder = env::current_dir()
        .map(|dir| dir.to_string_lossy().to_string())
        .change_context(KeeperError::FailedToRunTasks(task_name.to_string()))?;
    let mut plan = Plan::new(&tasks, task, &workspace_folder, &has_npm_script)?;
    plan.append_args(&[task_args, global_args].concat())?;
    for warning in &plan.warnings {
        eprintln!("{} {}", "[tk] Warning:".bold().yellow(), warning);
    }
    Execution::new(&plan, verbose).run()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<CommandString> {
        values.iter().map(|value| CommandString::from(*value)).collect()
    }

    fn quoted(value: &str, quoting: Quoting) -> CommandString {
        CommandString {
            value: value.to_owned(),
            quoting: Some(quoting),
        }
    }

    fn parse(tasks: serde_json::Value) -> Vec<VSTask> {
        let (tasks, errors) = parse_tasks(&serde_json::json!({"version": "2.0.0", "tasks": tasks}).to_string()).unwrap();
        assert!(errors.is_empty(), "{:?}", errors);
        tasks
    }

    /// package.json has script `lint`, and web/package.json has script `build`
    fn has_script(script: &str, path: Option<&str>) -> bool {
        matches!((script, path), ("lint", None) | ("build", Some("web")))
    }

    fn plan(tasks: &[VSTask], label: &str) -> Result<Plan, String> {
        Plan::new(tasks, find_task(tasks, label).unwrap(), "/work", &has_script).map_err(|e| e.to_string())
    }

    /// Labels in the plan with those of their dependencies
    fn planned_labels(plan: &Plan) -> Vec<(&str, Vec<&str>)> {
        let label = |index: &usize| plan.tasks[*index].label.as_str();
        plan.tasks
            .iter()
            .map(|task| (task.label.as_str(), task.dependencies.iter().map(label).collect()))
            .collect()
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
        assert_eq!(config.command, Some("npm.cmd".into()));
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
        assert_eq!(config.command, Some("npm".into()));
        assert_eq!(config.args, Some(strings(&["run", "build"])));
        assert_eq!(config.options, Some(CommandOptions::default()));
    }

    fn parse_with_options(json: serde_json::Value) -> Vec<CommandOptions> {
        let (tasks, errors) = parse_tasks(&json.to_string()).unwrap();
        assert!(errors.is_empty(), "{:?}", errors);
        tasks.iter().map(|task| task.effective_config().options.unwrap()).collect()
    }

    #[test]
    fn test_global_options() {
        let platform = serde_json::json!({"options": {"env": {"B": "platform"}, "shell": {"args": ["-e", "-c"]}}});
        let options = parse_with_options(serde_json::json!({
            "options": {"cwd": "web", "env": {"A": "global", "B": "global"}, "shell": {"executable": "bash", "args": ["-c"]}},
            "windows": platform,
            "linux": platform,
            "osx": platform,
            "tasks": [
                {"label": "default", "type": "shell", "command": "a"},
                {"label": "own", "type": "shell", "command": "a",
                    "options": {"cwd": "api", "env": {"C": "task"}, "shell": {"executable": "zsh"}}},
                {"label": "platform", "type": "shell", "command": "a",
                    "windows": platform, "linux": platform, "osx": platform},
                {"type": "npm", "script": "build"}
            ]
        }));
        let expected = |cwd: &str, env: serde_json::Value, executable: &str| -> CommandOptions {
            let shell = serde_json::json!({"executable": executable, "args": ["-e", "-c"]});
            serde_json::from_value(serde_json::json!({"cwd": cwd, "env": env, "shell": shell})).unwrap()
        };
        assert_eq!(options[0], expected("web", serde_json::json!({"A": "global", "B": "platform"}), "bash"));
        // `env` is not merged with that of the task, but `shell` is
        assert_eq!(options[1], expected("api", serde_json::json!({"C": "task"}), "zsh"));
        assert_eq!(options[2], expected("web", serde_json::json!({"B": "platform"}), "bash"));
        assert_eq!(options[3], CommandOptions::default());
    }

    #[test]
    fn test_invalid_global_options_do_not_affect_tasks() {
        let (tasks, errors) = parse_tasks(
            r#"{
                "options": {"env": {"PORT": 80}},
                "windows": {"options": {"cwd": 1}},
                "linux": {"options": {"cwd": 1}},
                "osx": {"options": {"cwd": 1}},
                "tasks": [{"label": "a", "command": "echo"}, {"label": "b"}, {"label": 1}]
            }"#,
        )
        .unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(errors.len(), 3);
        assert!(errors[0].starts_with("`options` of .vscode/tasks.json is ignored: "), "{}", errors[0]);
        let platform = for_platform("windows", "linux", "osx");
        assert!(errors[1].starts_with(&format!("`{}` of .vscode/tasks.json is ignored: ", platform)), "{}", errors[1]);
        assert!(errors[2].contains("#3"), "{}", errors[2]);
    }

    fn shell(json: serde_json::Value) -> ShellOptions {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn test_custom_shell() {
        let custom_shell = |json: serde_json::Value| {
            let resolve = |value: &str| resolve_variables(value, "/work");
            let shell = shell(json).resolve(&resolve).unwrap().custom_shell()?;
            Some([&[shell.program], &shell.args[..]].concat().join(" "))
        };
        assert_eq!(custom_shell(serde_json::json!({})), None);
        // `-c` is not added, as in VS Code
        assert_eq!(custom_shell(serde_json::json!({"executable": "bash"})).unwrap(), "bash");
        assert_eq!(
            custom_shell(serde_json::json!({"executable": "${workspaceFolder}/sh", "args": ["${workspaceFolder}", "-c"]}))
                .unwrap(),
            "/work/sh /work -c"
        );
        // options of the default shell
        let expected = if cfg!(windows) { ["cmd -x /c", "cmd /C"] } else { ["sh -x -c", "sh -c"] };
        assert_eq!(custom_shell(serde_json::json!({"args": ["-x"]})).unwrap(), expected[0]);
        let run_command = if cfg!(windows) { "/C" } else { "-c" };
        assert_eq!(custom_shell(serde_json::json!({"args": [run_command]})).unwrap(), expected[1]);
    }

    #[test]
    fn test_build_command_line_for_shell() {
        let args = ["a b".into(), quoted("it's (x)", Quoting::Escape), quoted("$x", Quoting::Weak)];
        let quoting = serde_json::json!({"escape": "^", "strong": "|"});
        for (json, expected) in [
            (serde_json::json!({"executable": "/bin/bash"}), r#"'my app' 'a b' it\'s\ (x) "$x""#),
            (serde_json::json!({"executable": "pwsh"}), r#"& 'my app' 'a b' it`'s` `(x`) "$x""#),
            (serde_json::json!({"executable": "cmd.exe"}), r#""my app" "a b" it's (x) $x"#),
            (serde_json::json!({"executable": "bash", "quoting": quoting}), "|my app| |a b| it's^ (x) $x"),
        ] {
            assert_eq!(build_shell_command_line(&shell(json), &"my app".into(), "my app", &args), expected);
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn test_build_shell_command_line() {
        let build = |command: &str, args: &[&str]| {
            build_shell_command_line(&ShellOptions::default(), &command.into(), command, &strings(args))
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
        let resolved = |command: &str, original: &str| {
            build_shell_command_line(&ShellOptions::default(), &command.into(), original, &[])
        };
        assert_eq!(resolved("/my dir/run.sh", "${workspaceFolder}/run.sh"), "'/my dir/run.sh'");
        assert_eq!(resolved("ls /dir | wc", "ls ${workspaceFolder} | wc"), "ls /dir | wc");
    }

    #[cfg(not(windows))]
    #[test]
    fn test_build_shell_command_line_with_quoting() {
        let args = [
            quoted("$HOME", Quoting::Strong),
            quoted("$HOME x", Quoting::Weak),
            quoted("it's \"a b\"", Quoting::Escape),
        ];
        let shell = ShellOptions::default();
        assert_eq!(
            build_shell_command_line(&shell, &"echo".into(), "echo", &args),
            r#"echo '$HOME' "$HOME x" it\'s\ \"a\ b\""#
        );
        // a quoted command is a single program
        let command = quoted("my app", Quoting::Strong);
        assert_eq!(build_shell_command_line(&shell, &command, "my app", &[]), "'my app'");
    }

    #[test]
    fn test_parse_command_strings() {
        let tasks = parse(serde_json::json!([{
            "label": "a",
            "command": ["npm", "run"],
            "args": [
                "x",
                {"value": "a b", "quoting": "weak"},
                {"value": ["c", "d"], "quoting": "escape"},
                {"value": "e"}
            ]
        }]));
        assert_eq!(tasks[0].command, Some("npm run".into()));
        assert_eq!(
            tasks[0].args,
            Some(vec![
                "x".into(),
                quoted("a b", Quoting::Weak),
                quoted("c d", Quoting::Escape),
                quoted("e", Quoting::Strong),
            ])
        );
    }

    #[test]
    fn test_invalid_task_does_not_affect_others() {
        let json = r#"{
            // `version` is optional
            "tasks": [
                {"label": "a", "command": "echo"},
                {"label": "b", "command": "echo", "args": [1]},
                {"command": 1},
            ]
        }"#;
        let (tasks, errors) = parse_tasks(json).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(errors.len(), 2);
        assert!(errors[0].contains("'b'") && errors[0].contains("expected a string"), "{}", errors[0]);
        assert!(errors[1].contains("#3"), "{}", errors[1]);
    }

    #[test]
    fn test_npm_tasks() {
        let tasks = parse(serde_json::json!([
            {"type": "npm", "script": "build"},
            {"type": "npm", "script": "build", "path": "web/", "options": {"env": {"A": "1"}}},
            {"type": "npm", "script": "install", "label": "setup", "path": "web", "options": {"cwd": "api"}}
        ]));
        let labels: Vec<String> = tasks.iter().filter_map(VSTask::label).collect();
        assert_eq!(labels, ["npm: build", "npm: build - web", "setup"]);
        let configs: Vec<PlatformConfig> = tasks
            .iter()
            .map(|task| task.npm_config(task.npm_script().unwrap(), "pnpm"))
            .collect();
        assert_eq!(configs[0].command, Some("pnpm".into()));
        assert_eq!(configs[0].args, Some(strings(&["run", "build"])));
        assert_eq!(configs[2].args, Some(strings(&["install"])));
        let cwds: Vec<Option<&str>> = configs
            .iter()
            .map(|config| config.options.as_ref().unwrap().cwd.as_deref())
            .collect();
        assert_eq!(cwds, [None, Some("web/"), Some("api")]);
        assert_eq!(configs[1].options.as_ref().unwrap().env.as_ref().unwrap()["A"], "1");
    }

    /// `command` is a subcommand of cargo, see `targetToExecution` of rust-analyzer
    #[test]
    fn test_cargo_tasks() {
        let platform = serde_json::json!({"command": "clean"});
        let (tasks, errors) = parse_tasks(
            &serde_json::json!({
                "options": {"cwd": "global", "env": {"GLOBAL": "1"}},
                "tasks": [
                    {"label": "test", "type": "cargo", "command": "test", "args": ["--all", "a b"],
                        "windows": platform, "linux": platform, "osx": platform},
                    {"label": "env", "type": "cargo", "command": "build", "env": {"A": "env", "B": "env", "C": 1, "D": null},
                        "options": {"cwd": "api", "env": {"B": "options"}}},
                    {"label": "no command", "type": "cargo", "dependsOn": ["test"]},
                    // `env` is only for cargo
                    {"label": "shell", "type": "shell", "command": "echo", "env": ["ignored"]}
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert!(errors.is_empty(), "{:?}", errors);
        let config = tasks[0].effective_config();
        assert_eq!(config.command, Some("cargo".into()));
        assert_eq!(config.args, Some(strings(&["test", "--all", "a b"])));
        assert_eq!(config.options, Some(CommandOptions::default()));
        let options = tasks[1].effective_config().options.unwrap();
        assert_eq!(options.cwd.as_deref(), Some("api"));
        let expected = [("A", "env"), ("B", "options"), ("C", "1"), ("D", "")];
        assert_eq!(options.env.unwrap(), expected.map(|(name, value)| (name.to_owned(), value.to_owned())).into());
        assert!(plan(&tasks, "no command").unwrap_err().contains("no command for vscode task 'no command' of type 'cargo'"));
        assert_eq!(tasks[3].effective_config().options.unwrap().env.unwrap()["GLOBAL"], "1");
    }

    #[test]
    fn test_unsupported_types() {
        let tasks = parse(serde_json::json!([
            {"label": "cpp", "type": "cppbuild", "command": "/usr/bin/gcc", "args": ["-g"]},
            {"label": "unknown", "type": "deno", "command": "test"},
            {"label": "npm", "type": "npm", "command": "install"},
            {"label": "all", "dependsOn": ["cpp", "unknown"]}
        ]));
        let visible: Vec<String> =
            tasks.iter().filter_map(to_listed_task).filter(|task| !task.hidden).map(|task| task.name).collect();
        assert_eq!(visible, ["cpp", "all"]);
        assert!(plan(&tasks, "cpp").is_ok());
        for (label, message) in [
            ("unknown", "type 'deno' of vscode task 'unknown' is not supported"),
            ("npm", "no script for vscode task 'npm' of type 'npm'"),
            ("all", "type 'deno' of vscode task 'unknown' is not supported"),
        ] {
            let error = plan(&tasks, label).unwrap_err();
            assert!(error.contains(message), "{}: {}", label, error);
        }
    }

    #[test]
    fn test_listed_tasks() {
        let tasks = parse(serde_json::json!([
            {"label": "all", "dependsOn": ["a", {"type": "npm", "script": "build", "path": "web"}]},
            {"label": "one", "type": "shell", "dependsOn": "a"},
            {"label": "a", "type": "shell", "command": "echo", "args": [{"value": "x y", "quoting": "weak"}]},
            {"label": "default type", "command": "echo hi"},
            {"label": "rust: cargo test", "type": "cargo", "command": "test", "args": ["--all"]},
            // it can be executed by name
            {"label": "hidden", "command": "echo hi", "hide": true},
            // nothing to run, or not supported
            {"label": "empty"},
            {"label": "gulp", "type": "gulp", "task": "build", "dependsOn": ["a"]},
            {"command": "echo no label"}
        ]));
        let (hidden, listed): (Vec<Task>, Vec<Task>) =
            tasks.iter().filter_map(to_listed_task).partition(|task| task.hidden);
        assert_eq!(hidden.iter().map(|task| task.name.as_str()).collect::<Vec<_>>(), ["hidden"]);
        let listed: Vec<(String, String)> = listed
            .into_iter()
            .map(|task| (task.name, task.description))
            .collect();
        let quoted_arg = if cfg!(windows) { "echo x y" } else { "echo \"x y\"" };
        let expected = [
            ("all", "dependsOn: a, npm: build - web"),
            ("one", "dependsOn: a"),
            ("a", quoted_arg),
            ("default type", "echo hi"),
            ("rust: cargo test", "cargo test --all"),
        ];
        assert_eq!(listed, expected.map(|(name, description)| (name.to_owned(), description.to_owned())));
    }

    #[test]
    fn test_plan_dependencies_once() {
        let tasks = parse(serde_json::json!([
            {"label": "all", "dependsOn": ["b", "c"], "dependsOrder": "sequence"},
            {"label": "b", "command": "echo b", "dependsOn": "gen"},
            {"label": "c", "command": "echo c", "dependsOn": ["gen"]},
            {"label": "gen", "command": "echo gen"}
        ]));
        let plan = plan(&tasks, "all").unwrap();
        assert_eq!(
            planned_labels(&plan),
            [("gen", vec![]), ("b", vec!["gen"]), ("c", vec!["gen"]), ("all", vec!["b", "c"])]
        );
        assert!(plan.tasks[3].sequential && !plan.tasks[1].sequential);
        assert!(plan.tasks[3].command.is_none());
    }

    #[test]
    fn test_plan_npm_dependencies() {
        let tasks = parse(serde_json::json!([
            {"label": "all", "dependsOn": [
                "npm: lint",
                "npm: build - web",
                {"type": "npm", "script": "build", "path": "web/"},
                {"type": "npm", "script": "test"}
            ]},
            {"label": "unit tests", "type": "npm", "script": "test"}
        ]));
        let plan = plan(&tasks, "all").unwrap();
        // the configured task is used if there is one
        let names = ["npm: lint", "npm: build - web", "unit tests"];
        assert_eq!(plan.tasks.iter().map(|task| task.label.as_str()).collect::<Vec<_>>()[..3], names);
        assert_eq!(plan.tasks[3].dependencies, [0, 1, 1, 2]);
    }

    #[test]
    fn test_plan_errors() {
        let tasks = parse(serde_json::json!([
            {"label": "a", "command": "echo", "dependsOn": ["b"]},
            {"label": "b", "command": "echo", "dependsOn": ["c"]},
            {"label": "c", "command": "echo", "dependsOn": ["b"]},
            {"label": "self", "command": "echo", "dependsOn": "self"},
            {"label": "missing", "command": "echo", "dependsOn": ["npm: biuld"]},
            {"label": "missing gulp", "command": "echo", "dependsOn": {"type": "gulp", "task": "x"}},
            {"label": "unsupported", "command": "echo", "dependsOn": ["gulp"]},
            {"label": "gulp", "type": "gulp", "task": "x"},
            {"label": "variable", "command": "echo", "dependsOn": ["file"]},
            {"label": "file", "command": "echo ${file}"}
        ]));
        for (label, message) in [
            ("a", "a -> b -> c -> b"),
            ("self", "self -> self"),
            ("missing", "dependency 'npm: biuld' of vscode task 'missing' is not found"),
            ("missing gulp", "dependency 'type: gulp' of vscode task 'missing gulp' is not found"),
            ("unsupported", "no command for vscode task 'gulp' of type 'gulp'"),
            ("variable", "${file}"),
        ] {
            let error = plan(&tasks, label).unwrap_err();
            assert!(error.contains(message), "{}: {}", label, error);
        }
    }

    #[test]
    fn test_background_dependency_warnings() {
        let tasks = parse(serde_json::json!([
            {"label": "watch", "command": "echo", "isBackground": true},
            {"label": "a", "command": "echo"},
            {"label": "parallel", "dependsOn": ["watch", "a"]},
            {"label": "last", "dependsOn": ["a", "watch"], "dependsOrder": "sequence"},
            {"label": "first", "dependsOn": ["watch", "a"], "dependsOrder": "sequence"},
            {"label": "test", "command": "echo", "dependsOn": ["parallel"]},
            {"label": "after test", "command": "echo", "dependsOn": ["test"]}
        ]));
        let warnings = |label: &str| plan(&tasks, label).unwrap().warnings;
        assert!(warnings("parallel").is_empty());
        assert!(warnings("last").is_empty());
        assert_eq!(warnings("first").len(), 1);
        assert_eq!(warnings("test").len(), 1);
        assert_eq!(warnings("after test").len(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn test_build_shell_command_line() {
        let args = strings(&["a b", "\"c d\"", "C:\\dir"]);
        assert_eq!(
            build_shell_command_line(&ShellOptions::default(), &"echo".into(), "echo", &args),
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
