use crate::command_utils::{CommandOutput, run_command};
use crate::common::text::read_text;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};
use which::which;

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("Taskfile.ts").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("bun").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let taskfile_text = std::env::current_dir()
        .map(|dir| dir.join("Taskfile.ts"))
        .and_then(read_text)
        .change_context(KeeperError::InvalidTaskFileTs)?;
    Ok(parse_tasks(&taskfile_text))
}

fn parse_tasks(taskfile_text: &str) -> Vec<Task> {
    taskfile_text
        .lines()
        .filter_map(|line| {
            line.strip_prefix("export async function ")
                .or_else(|| line.strip_prefix("export function "))
        })
        // the name ends at `(`, or `<` of type parameters, and both may be in the next lines
        .filter_map(|declaration| {
            declaration
                .trim_start()
                .split(|c: char| c == '(' || c == '<' || c.is_whitespace())
                .next()
        })
        .filter(|name| !name.is_empty())
        .map(|name| task!(name, "bun-shell", ""))
        .collect()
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
    let stub = include_str!("./stubs/bunt.min.js").trim();
    // the stub calls the function with the arguments after its name
    let args = [global_args, &["--no-env-file", "-e", stub, "0", &task.name], task_args].concat();
    run_command("bun", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_command() {
        let stub = include_str!("./stubs/bunt.min.js").trim();
        let mut full_command = format!("bun -e '{}' 0 ", stub);
        full_command.push_str(" hello");
        let args = shlex::split(&full_command).unwrap();
        println!("{:?}", args);
    }

    #[test]
    fn test_parse_declarations() {
        let text = "export async function hello() {\n}\nexport function build<T>(a: T) {\n}\nexport function multi<\n  T\n>(a: T) {\n}\n\
            export function next_line\n(\n) {\n}\nexport function \nexport function (\nexport function $dollar () {\n}\nfunction internal() {\n}\n";
        let names = parse_tasks(text)
            .into_iter()
            .map(|task| task.name)
            .collect::<Vec<_>>();
        assert_eq!(names, ["hello", "build", "multi", "next_line", "$dollar"]);
    }

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("hello", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
