use crate::command_utils::{
    capture_command_output, ensure_tasks_listed, listing_failed, run_command, CommandOutput,
};
use crate::common::find_file_ignore_case;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::Report;
use which::which;

/// File names supported by Grunt, in its order of precedence. Their case is ignored. Those of languages that are
/// hardly used, such as `Gruntfile.iced`, are omitted.
const TASK_FILES: &[&str] =
    &["Gruntfile.js", "Gruntfile.babel.js", "Gruntfile.coffee", "Gruntfile.ts", "Gruntfile.cjs"];

/// Find the task file in the current directory, which is the one used by Grunt.
pub fn find_task_file() -> Option<&'static str> {
    find_file_ignore_case(TASK_FILES)
}

pub fn is_available() -> bool {
    find_task_file().is_some()
}

pub fn is_command_available() -> bool {
    which("grunt").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let args = ["--help"];
    let output = capture_command_output("grunt", &args)?;
    ensure_tasks_listed("grunt", &args, &output)?;
    parse_tasks(&String::from_utf8_lossy(&output.stdout))
        .map_err(|reason| listing_failed("grunt", &args, &output.status, &reason))
}

/// Parse the output of `grunt --help`, or return the reason why there is no task. Grunt exits with 0
/// even if `Gruntfile.js` is invalid, and the error is printed to stdout before the help.
fn parse_tasks(help_text: &str) -> Result<Vec<Task>, String> {
    let lines = help_text.lines().collect::<Vec<&str>>();
    // extract lines between "Available tasks" and the next empty line
    let Some(header_index) = lines.iter().position(|&line| line.trim() == "Available tasks") else {
        // printed by grunt-cli if grunt is not installed in the project
        return Err(help_text.to_owned());
    };
    let start_index = header_index + 1;
    let end_index = lines[start_index..]
        .iter()
        .position(|&line| line.trim().is_empty())
        .map(|i| start_index + i)
        .unwrap_or(lines.len());
    if lines[start_index..end_index].iter().any(|line| line.trim() == "(no tasks found)") {
        let errors: Vec<&str> = lines.iter().take_while(|line| !line.starts_with("Grunt: ")).copied().collect();
        let reason = errors.join("\n");
        return if reason.trim().is_empty() { Ok(vec![]) } else { Err(reason) };
    }
    let tasks: Vec<Task> = lines[start_index..end_index]
        .iter()
        .map(|line| {
            let parts = line.trim().splitn(2, ' ').collect::<Vec<&str>>();
            let description = if parts.len() > 1 { parts[1].trim() } else { "" };
            task!(parts[0], "grunt", description)
        })
        .collect();
    Ok(tasks)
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
    run_command("grunt", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Output of grunt 1.6.3, without most of the options
    fn help_text(errors: &str, tasks: &str) -> String {
        format!(
            "{errors}Grunt: The JavaScript Task Runner (v1.6.3)\n\nUsage\n grunt [options] [task [task ...]]\n\n\
            Options\n    --help, -h  Display this help text.\n\nAvailable tasks\n{tasks}\n\n\
            Tasks run in the order specified.\n"
        )
    }

    fn names(help_text: &str) -> Result<Vec<String>, String> {
        parse_tasks(help_text).map(|tasks| tasks.into_iter().map(|task| task.name).collect())
    }

    #[test]
    fn test_parse_tasks() {
        assert_eq!(names(&help_text("", "         hello  Say hi")), Ok(vec!["hello".to_owned()]));
        // tasks are available even if a plugin is missing
        let warning = ">> Local Npm module \"nope\" not found. Is it installed?\n";
        assert_eq!(names(&help_text(warning, "         hello  Say hi")), Ok(vec!["hello".to_owned()]));
    }

    #[test]
    fn test_parse_tasks_without_tasks() {
        assert_eq!(names(&help_text("", "(no tasks found)")), Ok(vec![]));
        let error = "Loading \"Gruntfile.js\" tasks...ERROR\n>> SyntaxError: Unexpected end of input";
        assert_eq!(names(&help_text(&format!("{error}\n"), "(no tasks found)")), Err(error.to_owned()));
        let text = "grunt-cli: The grunt command line interface (v1.5.0)\n\nIf you're seeing this message, ...\n";
        assert_eq!(names(text), Err(text.to_owned()));
    }
}
