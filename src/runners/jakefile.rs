use crate::command_utils::{capture_task_list, redact_passwords, run_command, strip_ansi_codes, CommandOutput};
use crate::common::find_file;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::runners::rakefile;
use error_stack::{IntoReport, Report};
use which::which;

/// File names in the order of precedence of Jake
const TASK_FILES: &[&str] = &["jakefile.js", "jakefile", "Jakefile.js", "Jakefile"];

/// Find the task file in the current directory, which is the one used by Jake.
pub fn find_task_file() -> Option<&'static str> {
    find_file(TASK_FILES)
}

pub fn is_available() -> bool {
    find_task_file().is_some()
}

pub fn is_command_available() -> bool {
    which("jake").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    Ok(parse_tasks(&capture_task_list("jake", &["--tasks"])?))
}

/// Parse the output of `jake --tasks`, whose format is that of rake. Names are colored on Windows, or if the environment
/// variable `CI` is set, even if the output is not a terminal.
fn parse_tasks(jake_output: &str) -> Vec<Task> {
    rakefile::parse_tasks(&strip_ansi_codes(jake_output), "jake")
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let (task, task_args) = resolve_args(task, task_args)?;
    let args = [global_args, &[task.as_str()], &task_args].concat();
    run_command("jake", &args, verbose)
}

/// Get the task with its arguments, such as `greet[Bob,Hi]` for `tk greet - Bob Hi`, and arguments of jake itself.
///
/// Jake takes other arguments as names of the next tasks, so those before the first option are passed to the task, except
/// for environment variables, such as `NODE_ENV=production`. The first option and everything after it are for jake,
/// because the next argument may be its value, such as `-C dir`.
fn resolve_args<'a>(task: &str, task_args: &[&'a str]) -> Result<(String, Vec<&'a str>), Report<KeeperError>> {
    let options_index = task_args.iter().position(|arg| arg.starts_with('-')).unwrap_or(task_args.len());
    let (params, options) = task_args.split_at(options_index);
    let (mut jake_args, params): (Vec<&str>, Vec<&str>) = params.iter().copied().partition(|arg| arg.contains('='));
    jake_args.extend(options);

    let task_name = rakefile::get_task_name(task);
    // arguments in the task name, such as `Bob,Hi` of `greet[Bob,Hi]`
    let named_params = task[task_name.len()..].strip_prefix('[').and_then(|text| text.strip_suffix(']'));
    // Jake has no escape character: an argument is split at `,` and truncated at `[`, and `greet[a=b]` is an environment
    // variable, so the default task is executed instead
    if named_params.is_some_and(|text| text.contains(['[', '='])) || params.iter().any(|arg| arg.contains(['[', ','])) {
        let args: Vec<String> = named_params.into_iter().chain(params).map(redact_passwords).collect();
        return Err(KeeperError::FailedToRunTasks(format!(
            "arguments {:?} are not supported by jake task '{}', because jake can't escape `,`, `[` and `=` in them",
            args, task_name
        ))
        .into_report());
    }
    let params: Vec<&str> = named_params.into_iter().chain(params).collect();
    let task = if params.is_empty() { task.to_owned() } else { format!("{}[{}]", task_name, params.join(",")) };
    Ok((task, jake_args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_tasks() {
        // output of jake 13.0.3
        let text = "\
Loading
jake greet[name,greeting]         # Say hi
jake plain                        # Fix issue #12 [wip]
jake arrow[\"hi#[x]\"+name]         # Arrow
jake defaults[name=\"W\",l=[1,2]]  # Defaults
jake lines                        # Two
lines [x]
jake db:migrate[version]          # Migrate
jake with space[a]                # space";
        let expected = [
            ("greet", "[name,greeting] Say hi"),
            ("plain", "Fix issue #12 [wip]"),
            ("arrow", "[\"hi#[x]\"+name] Arrow"),
            ("defaults", "[name=\"W\",l=[1,2]] Defaults"),
            ("lines", "Two"),
            ("db:migrate", "[version] Migrate"),
            ("with space", "[a] space"),
        ];
        let parse = |text: &str| -> Vec<(String, String)> {
            let tasks = parse_tasks(text);
            assert!(tasks.iter().all(|task| task.runner == "jake"));
            tasks.into_iter().map(|task| (task.name, task.description)).collect()
        };
        assert_eq!(parse(text), expected.map(|(name, description)| (name.to_owned(), description.to_owned())));
        // with the environment variable `CI`
        let text = "jake \x1b[32mgreet\x1b[39m[name]  \x1b[90m# Say hi\x1b[39m\n\
                    jake \x1b[32mplain\x1b[39m        \x1b[90m# Fix #12\x1b[39m\n";
        let expected = [("greet", "[name] Say hi"), ("plain", "Fix #12")];
        assert_eq!(parse(text), expected.map(|(name, description)| (name.to_owned(), description.to_owned())));
    }

    #[test]
    fn test_resolve_args() {
        let resolve = |task: &str, args: &[&str]| {
            resolve_args(task, args)
                .map(|(task, args)| [&[task.as_str()], &args[..]].concat().join(" "))
                .map_err(|err| err.to_string())
        };
        for (task, args, expected) in [
            ("greet", &[][..], "greet"),
            ("greet", &["Bob"], "greet[Bob]"),
            ("db:migrate", &["a  b", "", "c]"], "db:migrate[a  b,,c]]"),
            ("greet[Bob]", &[], "greet[Bob]"),
            ("greet[Bob]", &["Hi"], "greet[Bob,Hi]"),
            ("greet[]", &[], "greet[]"),
            // environment variables and options of jake
            ("greet", &["A=1", "Bob", "B=2,[3"], "greet[Bob] A=1 B=2,[3"),
            ("greet", &["Bob", "--quiet"], "greet[Bob] --quiet"),
            ("greet", &["-C", "dir", "A=1"], "greet -C dir A=1"),
        ] {
            assert_eq!(resolve(task, args).as_deref(), Ok(expected));
        }
        for (task, args, expected) in [
            ("greet", &["Hi, Bob"][..], r#"["Hi, Bob"]"#),
            ("greet", &["Bob", "[x]"], r#"["Bob", "[x]"]"#),
            ("greet[a=b]", &[], r#"["a=b"]"#),
            ("greet[a[b]", &["c"], r#"["a[b", "c"]"#),
        ] {
            let err = resolve(task, args).unwrap_err();
            assert!(err.contains(&format!("arguments {} are not supported by jake task 'greet'", expected)), "{}", err);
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
        if let Ok(output) = run_task("hello", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
