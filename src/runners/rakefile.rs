use crate::command_utils::{capture_task_list, run_command, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::Report;
use which::which;

/// File names supported by rake. It prefers `rakefile` if both exist, but `Rakefile` is found as `rakefile` too if the
/// file system ignores case, as on macOS, so the usual name is the first one to display.
const TASK_FILES: [&str; 4] = ["Rakefile", "rakefile", "Rakefile.rb", "rakefile.rb"];

/// Find the task file in the current directory.
pub fn find_task_file() -> Option<&'static str> {
    let dir = std::env::current_dir().ok()?;
    TASK_FILES.into_iter().find(|name| dir.join(name).exists())
}

pub fn is_available() -> bool {
    find_task_file().is_some()
}

pub fn is_command_available() -> bool {
    which("rake").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    Ok(parse_tasks(&capture_task_list("rake", &["-AT"])?, "rake"))
}

/// Parse the output of `rake -AT` or `jake --tasks`, e.g. `rake greet[name,greeting]  # Say hi`.
/// The argument names are not part of the task name, so they are displayed in the description.
pub fn parse_tasks(output: &str, runner: &str) -> Vec<Task> {
    output
        .lines()
        .filter_map(|line| line.strip_prefix(runner)?.strip_prefix(' ')?.split_once("  # "))
        .map(|(signature, comment)| {
            let signature = signature.trim();
            let task_name = get_task_name(signature);
            let arg_names = &signature[task_name.len()..];
            let description = format!("{} {}", arg_names, comment.trim());
            task!(task_name, runner, description.trim())
        })
        .collect()
}

/// Get the task name without arguments, e.g. `greet` for `greet[Bob,Hi]`, with the same rule as rake. It's used for
/// jake too.
pub fn get_task_name(task: &str) -> &str {
    match task.find('[') {
        Some(offset) if offset > 0 && task.ends_with(']') => &task[..offset],
        _ => task,
    }
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command("rake", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_tasks() {
        // output of rake 13.0.6
        let text = "\
Loading Rakefile
rake a                     # \n\
rake db:migrate[version]   # Migrate
rake greet[name,greeting]  # Say hi
rake nodesc[x]             # \n\
rake plain                 # Fix issue #12 [wip]
rake with space            # \n";
        let tasks: Vec<(String, String)> = parse_tasks(text, "rake")
            .into_iter()
            .map(|task| (task.name, task.description))
            .collect();
        let expected = [
            ("a", ""),
            ("db:migrate", "[version] Migrate"),
            ("greet", "[name,greeting] Say hi"),
            ("nodesc", "[x]"),
            ("plain", "Fix issue #12 [wip]"),
            ("with space", ""),
        ];
        assert_eq!(
            tasks,
            expected.map(|(name, description)| (name.to_owned(), description.to_owned()))
        );
    }

    #[test]
    fn test_get_task_name() {
        assert_eq!(get_task_name("greet"), "greet");
        assert_eq!(get_task_name("greet[]"), "greet");
        assert_eq!(get_task_name("db:migrate[a b,[c]]"), "db:migrate");
        // not arguments for rake
        assert_eq!(get_task_name("greet[Bob"), "greet[Bob");
        assert_eq!(get_task_name("[Bob]"), "[Bob]");
    }

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("doit", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
