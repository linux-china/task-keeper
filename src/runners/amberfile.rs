use crate::command_utils::{CommandOutput, run_command};
use crate::common::text::read_text;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};
use std::env;
use which::which;

const ARGC_SCRIPT_NAMES: [&str; 2] = ["Amberfile", "amberfile"];

pub fn is_available() -> bool {
    env::current_dir()
        .map(|dir| ARGC_SCRIPT_NAMES.iter().any(|name| dir.join(name).exists()))
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("amber").is_ok()
}

pub fn find_amber_file_name() -> Option<String> {
    let current_dir = env::current_dir().unwrap();
    ARGC_SCRIPT_NAMES
        .iter()
        .map(|name| current_dir.join(name))
        .find(|path| path.exists())
        .map(|path| path.to_str().unwrap_or("").to_owned())
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    if let Some(amberfile) = find_amber_file_name() {
        let amberfile_text =
            read_text(&amberfile).change_context(KeeperError::InvalidAmberfile)?;
        Ok(parse_tasks(&amberfile_text))
    } else {
        Ok(vec![])
    }
}

fn parse_tasks(amberfile_text: &str) -> Vec<Task> {
    let mut tasks: Vec<Task> = vec![];
    let mut previous_line: &str = "";
    for line in amberfile_text.lines() {
        if let Some(declaration) = line.strip_prefix("pub fun ") {
            // extract function name from `pub fun xxxx() {`, and `(` may be missing in an unfinished declaration
            let task_name = declaration
                .trim_start()
                .split(|c: char| c == '(' || c.is_whitespace())
                .next()
                .unwrap_or("");
            if !task_name.is_empty() {
                let description = previous_line
                    .trim()
                    .strip_prefix("///")
                    .unwrap_or("")
                    .trim();
                tasks.push(task!(task_name, "amber", description))
            }
        }
        previous_line = line;
    }
    tasks
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let amberfile = find_amber_file_name().unwrap();
    let mut args = vec!["eval"];
    args.extend(global_args);
    let snippet = format!("import {{{}}} from \"{}\"; {}", task, amberfile, function_call(task, task_args));
    args.push(&snippet);
    run_command("amber", &args, verbose)
}

/// Call the function with arguments of type `Text`. Amber reports an error if the function doesn't accept them.
fn function_call(name: &str, args: &[&str]) -> String {
    let texts: Vec<String> = args
        .iter()
        // `{` starts an interpolation, and `$` is literal
        .map(|arg| format!("\"{}\"", arg.replace('\\', r"\\").replace('"', "\\\"").replace('{', r"\{")))
        .collect();
    format!("{}({})", name, texts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_function_call() {
        assert_eq!(function_call("hello", &[]), "hello()");
        assert_eq!(
            function_call("hello", &["a b", r#"say "hi""#, r"C:\n", "{x} $HOME"]),
            r#"hello("a b", "say \"hi\"", "C:\\n", "\{x} $HOME")"#
        );
    }

    #[test]
    fn test_parse_declarations() {
        let text = "/// say hello\npub fun hello() {\n}\nfun private() {\n}\npub fun  greet (name: Text): Null {\n}\n\
            pub fun unfinished\npub fun \npub fun (\n// pub fun comment()\n";
        let tasks = parse_tasks(text)
            .into_iter()
            .map(|task| (task.name, task.description))
            .collect::<Vec<_>>();
        let expected = [("hello", "say hello"), ("greet", ""), ("unfinished", "")]
            .map(|(name, description)| (name.to_owned(), description.to_owned()));
        assert_eq!(tasks, expected);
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
