use crate::command_utils::{append_args, run_user_command_line, CommandOutput};
use crate::common::text::read_text;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};
use regex::{NoExpand, Regex};
use std::collections::HashMap;
use std::env;

/// `PORT` of processes if it's not set
const DEFAULT_PORT: &str = "8000";

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("Procfile").exists())
        .unwrap_or(false)
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let procfile_text = env::current_dir()
        .map(|dir| dir.join("Procfile"))
        .and_then(read_text)
        .change_context(KeeperError::InvalidProcfile)?;
    Ok(parse_tasks(&procfile_text))
}

/// Lines of `name: command`. Others, such as comments, are ignored, as Heroku and foreman do.
fn parse_tasks(procfile_text: &str) -> Vec<Task> {
    procfile_text
        .lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| is_process_name(name))
        .map(|(name, command)| task!(name, "procfile", command.trim()))
        .collect()
}

fn is_process_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let tasks = list_tasks()?;
    let task = tasks
        .iter()
        .find(|t| t.name == task)
        .ok_or_else(|| KeeperError::TaskNotFound(task.to_string()))?;
    let mut command_line = task.description.clone();
    if cfg!(target_os = "windows") {
        let port = env::var("PORT").unwrap_or_else(|_| DEFAULT_PORT.to_owned());
        command_line = expand_port(&command_line, &port);
    }
    // for the shell, and for programs that read `PORT` by themselves
    let env_vars = (env::var_os("PORT").is_none() && !has_own_default_port(&command_line))
        .then(|| HashMap::from([("PORT".to_owned(), DEFAULT_PORT.to_owned())]));
    let command_line = append_args(&command_line, &[task_args, global_args].concat())?;
    run_user_command_line(&command_line, &None, &env_vars, verbose)
}

/// Check whether the command chooses the port if `PORT` is not set, such as `${PORT:-5000}`.
fn has_own_default_port(command_line: &str) -> bool {
    ["${PORT:-", "${PORT-", "${PORT:=", "${PORT="]
        .iter()
        .any(|expression| command_line.contains(expression))
}

/// Replace `$PORT` and `${PORT}` for cmd.exe, which only supports `%PORT%`. On other platforms it's done by the shell.
fn expand_port(command_line: &str, port: &str) -> String {
    let variable = Regex::new(r"\$(?:PORT\b|\{PORT\})").unwrap();
    variable.replace_all(command_line, NoExpand(port)).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_command() {
        let args = shlex::split("java -jar demo.jar \"demo dh\"").unwrap();
        assert_eq!(args, ["java", "-jar", "demo.jar", "demo dh"]);
    }

    #[test]
    fn test_parse_tasks() {
        let text = "# web: old\n#web: old\n  # web: old\n\nno colon\n: no name\nmy web: space in name\n\
                    web: server --bind 0.0.0.0:$PORT\r\n\
                    my-worker_2:run a:b  \n";
        let tasks = parse_tasks(text);
        let tasks: Vec<(&str, &str)> =
            tasks.iter().map(|task| (task.name.as_str(), task.description.as_str())).collect();
        assert_eq!(tasks, [("web", "server --bind 0.0.0.0:$PORT"), ("my-worker_2", "run a:b")]);
    }

    #[test]
    fn test_expand_port() {
        for (command_line, expected) in [
            ("server $PORT", "server 80"),
            ("server :${PORT}/$PORT", "server :80/80"),
            ("$PORTAL_URL $PORT_2 ${PORTAL} ${PORT:-1} %PORT%", "$PORTAL_URL $PORT_2 ${PORTAL} ${PORT:-1} %PORT%"),
        ] {
            assert_eq!(expand_port(command_line, "80"), expected);
        }
        // the value is not a template
        assert_eq!(expand_port("server $PORT", "$0"), "server $0");
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("my-ip", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
