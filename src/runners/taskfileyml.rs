use error_stack::Report;
use crate::command_utils::{capture_command_output, ensure_tasks_listed, run_command, strip_ansi_codes, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use regex::Regex;
use std::sync::OnceLock;
use which::{which, which_all};

/// File names supported by go-task, in its order of precedence
const TASK_FILES: [&str; 8] = [
    "Taskfile.yml",
    "taskfile.yml",
    "Taskfile.yaml",
    "taskfile.yaml",
    "Taskfile.dist.yml",
    "taskfile.dist.yml",
    "Taskfile.dist.yaml",
    "taskfile.dist.yaml",
];

/// Find the task file in the current directory, which is the one used by go-task.
pub fn find_task_file() -> Option<&'static str> {
    let dir = std::env::current_dir().ok()?;
    TASK_FILES.into_iter().find(|name| dir.join(name).exists())
}

pub fn is_available() -> bool {
    find_task_file().is_some()
}

pub fn is_command_available() -> bool {
    get_go_task_command().is_some()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let command_name = get_go_task_command().unwrap();
    let args = ["--list-all"];
    let output = capture_command_output(&command_name, &args)?;
    let task_list_text = String::from_utf8_lossy(&output.stdout);
    // the exit code is 1 if there is no task, or all tasks are internal
    if !task_list_text.contains("task: No tasks available") {
        ensure_tasks_listed(&command_name, &args, &output)?;
    }
    Ok(parse_tasks(&task_list_text))
}

/// Parse the output of `task --list-all`, e.g. `* docs:serve:   Serve docs   (aliases: docs:s, d:s)`.
///
/// Task names can contain colons (namespaces of `includes`), so a name ends at the first colon
/// followed by whitespace or the end of the line. `--json` is not used, because older versions
/// (e.g. 3.24 - 3.40) execute the `status` commands of all tasks, or don't output the aliases.
///
/// Lines are colored if the environment variable `CI` or `FORCE_COLOR` is set, even if the output is not a terminal.
fn parse_tasks(task_list_text: &str) -> Vec<Task> {
    let task_re = Regex::new(r"^\* (.+?):(?:\s+(.*))?$").unwrap();
    // aliases are always the last column, and the description can contain `(aliases:` too
    let aliases_re = Regex::new(r"^(.*)\(aliases: (.+)\)$").unwrap();
    let mut tasks: Vec<Task> = vec![];
    for line in strip_ansi_codes(task_list_text).lines() {
        let Some(captures) = task_re.captures(line.trim_end()) else {
            continue;
        };
        let task_name = &captures[1];
        let description = captures.get(2).map_or("", |m| m.as_str());
        if let Some(captures) = aliases_re.captures(description) {
            tasks.push(task!(task_name, "task", captures[1].trim()));
            for alias in captures[2].split(',') {
                tasks.push(task!(
                    alias.trim(),
                    "task",
                    format!("Alias for {}", task_name)
                ));
            }
        } else {
            tasks.push(task!(task_name, "task", description));
        }
    }
    tasks
}

/// Check whether go-task executes the wildcard task for the name, e.g. `start:*` for `start:web`.
/// Each `*` matches any text, even an empty one, and the values are available as `{{.MATCH}}`.
pub fn matches_wildcard(wildcard_task: &str, task_name: &str) -> bool {
    // go-task takes `start:a=b` as a variable, and `--force` as an option, and executes the default task
    if !wildcard_task.contains('*') || task_name.contains('=') || task_name.starts_with('-') {
        return false;
    }
    let pattern = regex::escape(wildcard_task).replace(r"\*", ".*");
    Regex::new(&format!("^{pattern}$")).is_ok_and(|re| re.is_match(task_name))
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let args = build_args(task, task_args, global_args);
    run_command(&get_go_task_command().unwrap(), &args, verbose)
}

/// Arguments after `--` are available as `{{.CLI_ARGS}}`, otherwise go-task takes them as its own options
/// or other tasks. Leading `NAME=value` arguments are variables of go-task, and must be before `--`.
fn build_args<'a>(task: &'a str, task_args: &[&'a str], global_args: &[&'a str]) -> Vec<&'a str> {
    let variable_count = task_args.iter().take_while(|arg| is_variable(arg)).count();
    let (variables, cli_args) = task_args.split_at(variable_count);
    let mut args = vec![];
    args.extend(global_args);
    args.push(task);
    args.extend(variables);
    if !cli_args.is_empty() {
        args.push("--");
        args.extend(cli_args);
    }
    args
}

fn is_variable(arg: &str) -> bool {
    arg.split_once('=').is_some_and(|(name, _)| {
        !name.starts_with(|c: char| c.is_ascii_digit())
            && !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// `go-task`, or the first `task` in PATH that is not Taskwarrior, whose command has the same name.
fn get_go_task_command() -> Option<String> {
    // PATH is not changed after the first call, and the version is checked only once
    static COMMAND: OnceLock<Option<String>> = OnceLock::new();
    COMMAND
        .get_or_init(|| {
            let path = which("go-task").ok().or_else(|| {
                which_all("task").ok()?.find(|path| {
                    // it's go-task if the version is unknown, so that the reason is displayed if it can't list tasks
                    !capture_command_output(&path.to_string_lossy(), &["--version"])
                        .is_ok_and(|output| is_taskwarrior_version(&String::from_utf8_lossy(&output.stdout)))
                })
            })?;
            Some(path.to_str().unwrap().to_owned())
        })
        .clone()
}

/// Check whether the output of `task --version` is from Taskwarrior, which prints only the version, such as `2.6.2`.
///
/// So does go-task since 3.43.0, but it printed `Task version: v3.42.1 (h1:...)` before, and the latest version of
/// Taskwarrior is 3.6.0. Other arguments can't be used to tell them apart: Taskwarrior takes them as a filter of its
/// tasks, asks to create `~/.taskrc`, and executes hooks.
fn is_taskwarrior_version(output: &str) -> bool {
    const FIRST_GO_TASK: (u32, u32) = (3, 43);
    let mut numbers = output.trim().split('.').map_while(|number| number.parse::<u32>().ok());
    match (numbers.next(), numbers.next()) {
        (Some(major), Some(minor)) => (major, minor) < FIRST_GO_TASK,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runners::test_helper::{assert_listed, assert_run};

    #[test]
    fn test_which_task() {
        if let Some(path) = get_go_task_command() {
            assert!(std::path::Path::new(&path).is_file(), "{}", path);
        }
    }

    #[test]
    fn test_parse() {
        // the command is required by `list_tasks`
        if is_command_available() {
            assert_listed(true, list_tasks(), &[("hello", "Say Hello"), ("hello2", "")]);
        }
    }

    #[test]
    fn test_is_taskwarrior_version() {
        for output in ["2.6.2\n", "3.0.2\n", "3.4.2\n", "3.6.0\n", "2.6.0.beta1\n"] {
            assert!(is_taskwarrior_version(output), "{output}");
        }
        for output in [
            // go-task
            "Task version: 2.8.1\n",
            "Task version: v3.4.2 (h1:DRATD5qavWC5FqpopJ/JcCelOMakFtGS7CubdZ/FiQY=)\n",
            "Task version: v3.42.1 (h1:HOaFbZGLOrAy2V/dLsX2rGJZVG2Qx6268KUIAIXdNE4=)\n",
            "3.43.1\n",
            "3.55.0\n",
            "3.55.0+1a2b3c4.dirty\n",
            "4.0.0\n",
            // unknown
            "",
            "v3.6.0\n",
            "3\n",
        ] {
            assert!(!is_taskwarrior_version(output), "{output}");
        }
    }

    fn parse(text: &str) -> Vec<(String, String)> {
        parse_tasks(text)
            .into_iter()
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
    fn test_parse_namespaced_tasks() {
        // output of go-task 3.55.0
        let text = "\
task: Available tasks for this project:
* default:            \n\
* hello:              Say: hello      (aliases: hi, h:i)
* docs:api:gen:       Gen: api          (aliases: d:api:gen)
* docs:build:                           (aliases: d:build)
* docs:serve:         Serve docs
* start:*:            wildcard
";
        assert_eq!(
            parse(text),
            pairs(&[
                ("default", ""),
                ("hello", "Say: hello"),
                ("hi", "Alias for hello"),
                ("h:i", "Alias for hello"),
                ("docs:api:gen", "Gen: api"),
                ("d:api:gen", "Alias for docs:api:gen"),
                ("docs:build", ""),
                ("d:build", "Alias for docs:build"),
                ("docs:serve", "Serve docs"),
                ("start:*", "wildcard"),
            ])
        );
    }

    /// go-task prints colors if the environment variable `CI` or `FORCE_COLOR` is set
    #[test]
    fn test_parse_colors() {
        // output of go-task 3.55.0
        let text = "\x1b[0mtask: Available tasks for this project:\n\
\x1b[0m\x1b[33m* \x1b[0m\x1b[32mclean\x1b[0m\x1b[0m:            Clean: all\x1b[0m\x1b[36m      (aliases: c, x:y)\x1b[0m\n\
\x1b[33m* \x1b[0m\x1b[32mhello\x1b[0m\x1b[0m:            \x1b[0m\n\
\x1b[33m* \x1b[0m\x1b[32mdocs:build\x1b[0m\x1b[0m:       \x1b[0m\x1b[36m      (aliases: d)\x1b[0m\n";
        assert_eq!(
            parse(text),
            pairs(&[
                ("clean", "Clean: all"),
                ("c", "Alias for clean"),
                ("x:y", "Alias for clean"),
                ("hello", ""),
                ("docs:build", ""),
                ("d", "Alias for docs:build"),
            ])
        );
        assert!(parse("\x1b[33mtask: No tasks available\n\x1b[0m").is_empty());
    }

    #[test]
    fn test_parse_aliases_in_description() {
        let text = "\
* tricky:             See (aliases: foo) docs
* tricky2:            See (aliases: foo) docs      (aliases: t2)
";
        assert_eq!(
            parse(text),
            pairs(&[
                ("tricky", "See (aliases: foo) docs"),
                ("tricky2", "See (aliases: foo) docs"),
                ("t2", "Alias for tricky2"),
            ])
        );
    }

    #[test]
    fn test_parse_special_names() {
        let text = "\
* a/b+c@d:            special chars
* with space:         spaced
* 部署:                 中文
* empty:
";
        assert_eq!(
            parse(text),
            pairs(&[
                ("a/b+c@d", "special chars"),
                ("with space", "spaced"),
                ("部署", "中文"),
                ("empty", ""),
            ])
        );
        assert!(parse("task: No tasks available\n").is_empty());
    }

    #[test]
    fn test_matches_wildcard() {
        // the same results as go-task 3.55.0
        for (wildcard_task, task_name) in [
            ("start:*", "start:web"),
            ("start:*", "start:web:dev"),
            ("start:*", "start:"),
            ("start:*", "start:a b"),
            ("start:*:*", "start:web:dev"),
            ("*:start", "web:start"),
            ("a.b+(c):*", "a.b+(c):x"),
            ("部署:*", "部署:生产"),
        ] {
            assert!(matches_wildcard(wildcard_task, task_name), "{wildcard_task} {task_name}");
        }
        for (wildcard_task, task_name) in [
            ("start:*", "start"),
            ("start:*", "restart:web"),
            ("start:*:*", "start:web"),
            ("*:start", "web:start:dev"),
            // other characters are not a regular expression
            ("a.b+(c):*", "axb+(c):x"),
            ("a.b+(c):*", "a.bbc:x"),
            // a variable and an option of go-task
            ("start:*", "start:a=b"),
            ("*", "--force"),
            // not a wildcard task
            ("start", "start"),
        ] {
            assert!(!matches_wildcard(wildcard_task, task_name), "{wildcard_task} {task_name}");
        }
    }

    #[test]
    fn test_build_args() {
        assert_eq!(
            build_args("hello", &["--name", "linux_china"], &["--silent"]),
            ["--silent", "hello", "--", "--name", "linux_china"]
        );
        assert_eq!(build_args("hello", &["Jackie"], &[]), ["hello", "--", "Jackie"]);
        assert_eq!(build_args("hello", &[], &[]), ["hello"]);
    }

    #[test]
    fn test_build_args_with_variables() {
        assert_eq!(build_args("hello", &["NAME=jack"], &[]), ["hello", "NAME=jack"]);
        assert_eq!(
            build_args("hello", &["NAME=jack", "_v2=", "--define", "A=b"], &[]),
            ["hello", "NAME=jack", "_v2=", "--", "--define", "A=b"]
        );
        // not variables
        for arg in ["--name=jack", "https://example.com/?a=b", "=x", "1a=b"] {
            assert_eq!(build_args("hello", &[arg], &[]), ["hello", "--", arg]);
        }
    }

    #[test]
    fn test_run() {
        // the command is required by `run_task`
        if is_command_available() {
            assert_run(true, run_task("hello", &[], &[], true));
        }
    }
}
