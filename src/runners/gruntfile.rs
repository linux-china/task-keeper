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
    // extract lines between "Available tasks" and the next empty line. Empty lines of descriptions are padded with spaces
    let Some(header_index) = lines.iter().position(|&line| line.trim() == "Available tasks") else {
        // printed by grunt-cli if grunt is not installed in the project
        return Err(help_text.to_owned());
    };
    let start_index = header_index + 1;
    let end_index = lines[start_index..]
        .iter()
        .position(|line| line.is_empty())
        .map(|i| start_index + i)
        .unwrap_or(lines.len());
    if lines[start_index..end_index].iter().any(|line| line.trim() == "(no tasks found)") {
        let errors: Vec<&str> = lines.iter().take_while(|line| !line.starts_with("Grunt: ")).copied().collect();
        let reason = errors.join("\n");
        return if reason.trim().is_empty() { Ok(vec![]) } else { Err(reason) };
    }
    Ok(parse_task_table(&lines[start_index..end_index]))
}

/// Parse the table of tasks: names are right-aligned, and descriptions are wrapped and start at the same column.
///
/// ```text
///         build  Compile all the sources of the project, minify them, generate
///                the source maps
///          test  Run tests
/// ```
fn parse_task_table(lines: &[&str]) -> Vec<Task> {
    let mut tasks: Vec<Task> = vec![];
    let mut description_column = None;
    // the previous line of the description is a part of a word that is too long, such as a URL
    let mut word_broken = false;
    for line in lines {
        let text = line.trim_start_matches(' ');
        let indent = line.len() - text.len();
        let description = match (description_column, tasks.last_mut()) {
            // there is no name, so it continues the description of the previous task
            (Some(column), Some(task)) if indent >= column || text.is_empty() => {
                if !word_broken && !task.description.is_empty() && !text.is_empty() {
                    task.description.push(' ');
                }
                task.description.push_str(text.trim_end());
                text
            }
            _ => {
                // the name may contain a space
                let (name, description) = text.split_once("  ").unwrap_or((text, ""));
                // Grunt aligns columns by UTF-16 code units
                description_column.get_or_insert(indent + name.encode_utf16().count() + 2);
                tasks.push(task!(name.trim_end(), "grunt", description.trim()));
                description
            }
        };
        // lines are padded with spaces, and only words that don't fit into a line are broken
        word_broken = !description.is_empty() && !description.contains(' ');
    }
    tasks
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

    fn descriptions(tasks: &str) -> Vec<(String, String)> {
        let tasks = parse_tasks(&help_text("", tasks)).unwrap();
        tasks.into_iter().map(|task| (task.name, task.description)).collect()
    }

    /// Lines are padded with spaces by Grunt, so `|` is their end.
    #[test]
    fn test_parse_wrapped_descriptions() {
        let tasks = "         build  Compile all the sources of the project, minify them, generate  |
                the source maps and then                                       |
                clean everything in the dist directory.                        |
          para  First line.                                                    |
                                                                               |
                test the second paragraph                                      |
                  indented                                                     |
       my task  Has a space                                                    |
      构建项目  编译项目                                                           |
           url  See                                                            |
                https://example.com/a/very/long/path/that/does/not/fit/into/one|
                /line/of/the/table/index.html for it                           |
         multi  Multi task *                                                   |";
        let expected = [
            (
                "build",
                "Compile all the sources of the project, minify them, generate the source maps and then clean everything \
                in the dist directory.",
            ),
            ("para", "First line. test the second paragraph indented"),
            ("my task", "Has a space"),
            ("构建项目", "编译项目"),
            ("url", "See https://example.com/a/very/long/path/that/does/not/fit/into/one/line/of/the/table/index.html for it"),
            ("multi", "Multi task *"),
        ]
        .map(|(name, description)| (name.to_owned(), description.to_owned()));
        assert_eq!(descriptions(&tasks.replace('|', "")), expected);
        assert_eq!(descriptions(&tasks.replace("|\n", "\r\n").replace('|', "")), expected);
    }

    /// The column of descriptions depends on the first line, whose name may be longer or shorter than the others, or not ASCII.
    #[test]
    fn test_parse_description_column() {
        let expected = |tasks: &[(&str, &str)]| -> Vec<(String, String)> {
            tasks.iter().map(|(name, description)| (name.to_string(), description.to_string())).collect()
        };
        assert_eq!(descriptions("  a  One \n     two \n bcd  Three "), expected(&[("a", "One two"), ("bcd", "Three")]));
        assert_eq!(descriptions(" bcd  One \n      two \n   a  Three "), expected(&[("bcd", "One two"), ("a", "Three")]));
        assert_eq!(descriptions(" 构建  One \n     two \n  a  Three "), expected(&[("构建", "One two"), ("a", "Three")]));
        // without description
        assert_eq!(descriptions("  a  \n bc"), expected(&[("a", ""), ("bc", "")]));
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
