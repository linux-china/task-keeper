use crate::command_utils::{
    capture_command_output, capture_task_list, ensure_tasks_listed, run_command, CommandOutput,
};
use crate::common::text::strip_utf8_bom;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::Report;
use regex::Regex;
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use which::which;

/// File names supported by GNU make and mmake, in their order of precedence.
const TASK_FILES: [&str; 3] = ["GNUmakefile", "makefile", "Makefile"];

/// Find the task file in the current directory, which is the one used by make.
///
/// Names are compared with those in the directory, as make does: a broken symbolic link is an error of make, instead of
/// using the next name, and `Makefile` is not found as `makefile` if the file system ignores case, as on macOS.
pub fn find_task_file() -> Option<&'static str> {
    let files: Vec<OsString> = std::fs::read_dir(std::env::current_dir().ok()?)
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.file_name()))
        .collect();
    TASK_FILES.into_iter().find(|name| files.iter().any(|file| file == name))
}

pub fn is_available() -> bool {
    find_task_file().is_some()
}

pub fn is_command_available() -> bool {
    which("make").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let task_file = find_task_file().unwrap_or("Makefile");
    if let Ok(makefile) = std::fs::read(task_file) {
        // make ignores the BOM too, but it doesn't support UTF-16, and tells the reason below
        if let Ok(mf) = makefile_lossless::Makefile::from_reader(strip_utf8_bom(&makefile)) {
            return Ok(mf
                .rules()
                .flat_map(|r| r.targets().collect::<Vec<_>>())
                .filter(|task_name| task_name != ".PHONY")
                .map(|task_name| task!(task_name, "make"))
                .collect::<Vec<_>>());
        }
    }
    if which::which("mmake").is_ok() {
        return list_tasks_by_mmake();
    }
    // The goal is the file itself, instead of the default target, whose recipe may have `$(error)`. So errors with
    // a line number are only those of reading the file, and targets after that line are missing in the output.
    let args = ["-pRrq", task_file];
    let output = capture_command_output("make", &args)?;
    if is_invalid_makefile(&String::from_utf8_lossy(&output.stderr)) {
        ensure_tasks_listed("make", &args, &output)?;
    }
    let makefile_meta_text = String::from_utf8_lossy(&output.stdout);
    let re = Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9._-]*:.*").unwrap();

    let tasks: Vec<Task> = BufReader::new(makefile_meta_text.as_bytes())
        .lines()
        .filter(|line| line.is_ok() && re.is_match(line.as_ref().unwrap()))
        .map(|line| line.unwrap().split(':').nth(0).unwrap().to_owned())
        .filter(|task_name| task_name != task_file)
        .map(|task_name| task!(task_name, "make"))
        .collect();
    // the exit code is 1 if the file itself is not up to date, and targets are printed even if it's 2,
    // such as for a missing file of `include`
    if tasks.is_empty() && output.status.code() != Some(1) {
        ensure_tasks_listed("make", &args, &output)?;
    }
    Ok(tasks)
}

/// Whether make stopped at a line of the file, such as `Makefile:4: *** missing separator.  Stop.`
fn is_invalid_makefile(stderr: &str) -> bool {
    Regex::new(r"(?m)^[^:\n]+:\d+: \*\*\* ").unwrap().is_match(stderr)
}

fn list_tasks_by_mmake() -> Result<Vec<Task>, Report<KeeperError>> {
    Ok(parse_mmake_help(&capture_task_list("mmake", &["help"])?))
}

/// Parse the output of `mmake help`, such as `  start             Start the dev server.`
fn parse_mmake_help(text: &str) -> Vec<Task> {
    let re = Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9._-]*.*").unwrap();
    text.lines()
        .map(str::trim)
        .filter(|line| re.is_match(line))
        .map(|line| {
            // descriptions are aligned by many spaces, and a single one is in the targets of a rule, such as `one two:`
            let (targets, description) = line.split_once("  ").unwrap_or((line, ""));
            let task_name = targets.split_whitespace().next().unwrap_or(targets);
            task!(task_name, "make", description.trim_start())
        })
        .collect()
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
    run_command(get_make_command(), &args, verbose)
}

/// Returns the command to run Makefile, either "mmake" or "make"
fn get_make_command() -> &'static str {
    if which("mmake").is_ok() {
        "mmake"
    } else {
        "make"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_is_invalid_makefile() {
        for stderr in [
            "Makefile:4: *** missing separator.  Stop.\n",
            "warning\nmk/rules.mk:12: *** missing 'endif'.  Stop.\n",
        ] {
            assert!(is_invalid_makefile(stderr), "{}", stderr);
        }
        for stderr in [
            "",
            "Makefile:3: nope.mk: No such file or directory\nmake: *** No rule to make target 'nope.mk'.  Stop.\n",
            "make: *** [Makefile:3: build] Error 1\n",
            "make[1]: *** No rule to make target 'x'.  Stop.\n",
        ] {
            assert!(!is_invalid_makefile(stderr), "{}", stderr);
        }
    }

    #[test]
    fn test_parse_mmake_help() {
        // the output of mmake 1.4.0
        let text = "
  $(BIN)                                           Variable target
  %.o                                                indented comment
  a-very-long-target-name_x.y                      中文 描述
  empty                                            
  hello                                            Say \"hi\"  to   all: now
  one two                                          Two targets
  start                                            Start the dev server. (default)

";
        let tasks = parse_mmake_help(text);
        let tasks: Vec<_> = tasks.iter().map(|task| (task.name.as_str(), task.description.as_str())).collect();
        let expected = [
            ("a-very-long-target-name_x.y", "中文 描述"),
            ("empty", ""),
            ("hello", "Say \"hi\"  to   all: now"),
            ("one", "Two targets"),
            ("start", "Start the dev server. (default)"),
        ];
        assert_eq!(tasks, expected);
        assert!(parse_mmake_help("\n\n").is_empty());
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("hello", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
