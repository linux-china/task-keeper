use crate::command_utils::redact_passwords;
use crate::common::notification::send_notification;
use crate::common::parse_pyproject_toml;
use crate::errors::KeeperError;
use crate::managers::ManagerTask;
use crate::models::Task;
use crate::runners::RUNNERS;
use crate::signals::is_interrupted;
use crate::{managers, runners};
use colored::Colorize;
use error_stack::{IntoReport, Report};
use std::collections::{HashMap, HashSet};
use std::panic::resume_unwind;
use std::thread;

/// Where a task is executed
enum TaskTarget {
    /// name of the task runner
    Runner(&'static str),
    /// name of the package manager, and its function to run the task
    Manager(&'static str, ManagerTask),
}

/// Tasks of available runners
#[derive(Default)]
pub struct RunnerTasks {
    /// names of runners and their tasks
    pub tasks: HashMap<String, Vec<Task>>,
    /// Runners whose tasks can't be listed, such as for a syntax error in `justfile`. Runners whose command is
    /// not installed are not included.
    pub failed_runners: Vec<&'static str>,
}

/// Where errors are displayed if tasks of a runner can't be listed
#[derive(Clone, Copy)]
pub enum ErrorOutput {
    Stdout,
    /// for `--summary` and `--json`, whose stdout is read by scripts
    Stderr,
}

impl ErrorOutput {
    fn print(self, error: &str) {
        let message = format!("[tk] {}", error).bold().red();
        match self {
            ErrorOutput::Stdout => println!("{}", message),
            ErrorOutput::Stderr => eprintln!("{}", message),
        }
    }
}

/// Task of package managers that continues with the other managers after a failure. npm, pnpm, Yarn 1, Bundler
/// and Hex exit with 1 if there are outdated dependencies, and it can't be told from an error.
const OUTDATED: &str = "outdated";

/// Run tasks one by one, and stop at the first failed one, except for `outdated` of package managers.
/// All names are checked first, and nothing is executed if any of them is not found.
/// Ctrl+C and SIGTERM cancel the remaining tasks too, even if the running one handles it and succeeds,
/// such as a dev server.
pub fn run_tasks(
    cli_runner: &str,
    target_task_names: &[&str],
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<(), Report<KeeperError>> {
    let runner_tasks = list_all_runner_tasks(cli_runner, ErrorOutput::Stdout)?;
    let targets = find_all_targets(cli_runner, target_task_names, &runner_tasks)?;
    let several_managers = targets.iter().filter(|(task_name, _)| *task_name == OUTDATED).count() > 1;
    let mut outdated_failure = None;
    let mut targets = targets.into_iter().peekable();
    while let Some((task_name, target)) = targets.next() {
        // tasks after `outdated` are not executed, like those after any other failed task
        if outdated_failure.is_some() && task_name != OUTDATED {
            break;
        }
        match target {
            TaskTarget::Runner(runner) => {
                run_runner_task(runner, task_name, task_args, global_args, verbose)?
            }
            TaskTarget::Manager(manager, task) => {
                let result = managers::run_task(manager, task, task_name, task_args, global_args, verbose);
                match result {
                    Err(err) if task_name == OUTDATED && !is_stopped_by_user(&err) => {
                        if several_managers {
                            eprintln!("{}", describe_outdated_failure(manager, &err).bold().red());
                        }
                        // the exit code of tk is that of the first failure
                        outdated_failure.get_or_insert(err);
                    }
                    result => result?,
                }
            }
        }
        // if nothing is left, the exit code is that of the task
        if is_interrupted() && targets.peek().is_some() {
            return Err(KeeperError::Interrupted.into_report());
        }
    }
    outdated_failure.map_or(Ok(()), Err)
}

/// Interactive commands, such as `npm-check -u`, get Ctrl+C as a key instead of a signal, so tk only sees 130.
fn is_stopped_by_user(err: &Report<KeeperError>) -> bool {
    is_interrupted() || matches!(err.current_context(), KeeperError::TaskFailed(_, 130))
}

/// The output of the next manager follows, so the message tells which one it is about.
fn describe_outdated_failure(manager: &str, err: &Report<KeeperError>) -> String {
    match err.current_context() {
        KeeperError::TaskFailed(_, code) => format!("[tk] {} from {} exited with code {}", OUTDATED, manager, code),
        _ => format!("[tk] {} from {}: {:#}", OUTDATED, manager, err),
    }
}

/// Find targets of all tasks in the execution order, or report all names that are not found.
fn find_all_targets<'a>(
    cli_runner: &str,
    task_names: &[&'a str],
    runner_tasks: &RunnerTasks,
) -> Result<Vec<(&'a str, TaskTarget)>, Report<KeeperError>> {
    let mut all_targets = vec![];
    let mut missing_names = vec![];
    for task_name in task_names {
        let targets = find_targets(cli_runner, task_name, runner_tasks)?;
        if targets.is_empty() {
            // it may be an argument without `-` before it, such as a URL
            missing_names.push(redact_passwords(task_name));
        }
        all_targets.extend(targets.into_iter().map(|target| (*task_name, target)));
    }
    if !missing_names.is_empty() {
        return Err(KeeperError::TaskNotFound(missing_names.join(", ")).into_report());
    }
    Ok(all_targets)
}

/// Find task runners that have the task, or package managers that support it if there is no such runner.
/// Wildcard tasks of go-task, such as `start:*`, are used only if no runner has a task with the exact name.
///
/// Package managers are refused if tasks of any runner can't be listed, because it may have the task: `tk clean`
/// should not execute `cargo clean` if `clean` is in an invalid `justfile`. They can still be given by `--runner`.
fn find_targets(
    cli_runner: &str,
    task_name: &str,
    runner_tasks: &RunnerTasks,
) -> Result<Vec<TaskTarget>, Report<KeeperError>> {
    let all_tasks = &runner_tasks.tasks;
    let mut runners: Vec<TaskTarget> = RUNNERS
        .iter()
        .map(|runner| runner.name)
        .filter(|runner| cli_runner.is_empty() || *runner == cli_runner)
        .filter(|runner| {
            all_tasks
                .get(*runner)
                .is_some_and(|tasks| contains_task(runner, tasks, task_name))
        })
        .map(TaskTarget::Runner)
        .collect();
    if runners.is_empty() && (cli_runner.is_empty() || cli_runner == "task") {
        let wildcard_found = all_tasks.get("task").is_some_and(|tasks| {
            tasks.iter().any(|task| runners::taskfileyml::matches_wildcard(&task.name, task_name))
        });
        if wildcard_found {
            runners.push(TaskTarget::Runner("task"));
        }
    }
    if !runners.is_empty() {
        return Ok(runners);
    }
    let manager_allowed = cli_runner.is_empty() || managers::MANAGERS.iter().any(|manager| manager.name == cli_runner);
    if manager_allowed && managers::COMMANDS.contains(&task_name) {
        let manager_tasks = managers::find_tasks(cli_runner, task_name)?;
        if cli_runner.is_empty() && !manager_tasks.is_empty() && !runner_tasks.failed_runners.is_empty() {
            let managers: Vec<&str> = manager_tasks.iter().map(|(manager, _)| *manager).collect();
            return Err(refuse_managers(task_name, &managers, &runner_tasks.failed_runners));
        }
        return Ok(manager_tasks
            .into_iter()
            .map(|(manager, task)| TaskTarget::Manager(manager, task))
            .collect());
    }
    Ok(vec![])
}

/// The reason why runners failed is already displayed.
fn refuse_managers(task_name: &str, managers: &[&str], failed_runners: &[&str]) -> Report<KeeperError> {
    let commands: Vec<String> = managers.iter().map(|manager| format!("`tk -r {} {}`", manager, task_name)).collect();
    KeeperError::FailedToRunTasks(format!(
        "tasks of {} can't be listed, and `{}` may be one of them. Please fix it, or run {} for the package manager",
        failed_runners.join(", "),
        task_name,
        commands.join(" or ")
    ))
    .into_report()
}

fn contains_task(runner: &str, tasks: &[Task], task_name: &str) -> bool {
    // rake and jake tasks accept arguments after the name, e.g. `tk 'greet[Bob,Hi]'`
    let task_name = if matches!(runner, "rake" | "jake") {
        runners::rakefile::get_task_name(task_name)
    } else {
        task_name
    };
    tasks.iter().any(|task| task.name == task_name)
}

pub fn run_runner_task(
    runner: &str,
    task_name: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<(), Report<KeeperError>> {
    let result = runners::run_task(runner, task_name, task_args, global_args, verbose);
    send_notification(&result, task_name, &[task_args, global_args].concat());
    result?.ensure_success(task_name)
}

/// List tasks of all runners, or only those of `cli_runner` if it's not empty.
///
/// Other runners are not loaded at all, because some of them execute a command to list tasks,
/// such as `cargo xtask --help`. Nothing is loaded if `cli_runner` is a package manager only.
/// The command may be slow, e.g. it compiles the project first, so all of them are executed at the same time.
pub fn list_all_runner_tasks(
    cli_runner: &str,
    error_output: ErrorOutput,
) -> Result<RunnerTasks, KeeperError> {
    let mut runner_tasks = RunnerTasks::default();
    thread::scope(|scope| {
        let listings: Vec<_> = RUNNERS
            .iter()
            .filter(|runner| cli_runner.is_empty() || cli_runner == runner.name)
            .filter(|runner| (runner.is_available)())
            .map(|runner| match runner.describe_missing_tool() {
                Some(problem) => (runner.name, Err(problem)),
                None => (runner.name, Ok(scope.spawn(runner.list_tasks))),
            })
            .collect();
        // errors are displayed in the order of runners, no matter which one is finished first
        for (runner, listing) in listings {
            match listing {
                Ok(thread) => {
                    let result = thread.join().unwrap_or_else(|panic| resume_unwind(panic));
                    if result.is_err() {
                        runner_tasks.failed_runners.push(runner);
                    }
                    insert_runner_tasks(&mut runner_tasks.tasks, runner, result, error_output);
                }
                Err(problem) => error_output.print(&problem),
            }
        }
    });
    // its runners, such as poe, are not available if it's invalid, and the warning is already displayed
    if cli_runner.is_empty() && parse_pyproject_toml::<toml::Table>().is_err() {
        runner_tasks.failed_runners.push("pyproject.toml");
    }
    Ok(runner_tasks)
}

/// List tasks to be displayed. Hidden tasks are excluded, but they can still be executed by name.
pub fn list_visible_runner_tasks(
    cli_runner: &str,
    error_output: ErrorOutput,
) -> Result<HashMap<String, Vec<Task>>, KeeperError> {
    let mut all_tasks = list_all_runner_tasks(cli_runner, error_output)?.tasks;
    all_tasks.retain(|_, tasks| {
        tasks.retain(|task| !task.hidden);
        !tasks.is_empty()
    });
    Ok(all_tasks)
}

/// Add tasks of a runner, or display the error, such as invalid task file, instead of ignoring it.
///
/// Only the first task is kept for each name: a Makefile can have several rules for the same target,
/// and runners execute a task by its name, so duplicates are always the same task.
fn insert_runner_tasks<E: std::fmt::Display>(
    all_tasks: &mut HashMap<String, Vec<Task>>,
    runner: &str,
    result: Result<Vec<Task>, E>,
    error_output: ErrorOutput,
) {
    match result {
        Ok(mut runner_tasks) => {
            let mut names = HashSet::new();
            runner_tasks.retain(|task| names.insert(task.name.clone()));
            if !runner_tasks.is_empty() {
                all_tasks.insert(runner.to_string(), runner_tasks);
            }
        }
        Err(err) => error_output.print(&format!("{:#}", err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task;

    #[test]
    fn test_insert_runner_tasks_without_duplicates() {
        let tasks = vec![
            task!("deploy", "make", "first"),
            task!("build", "make"),
            task!("deploy", "make", "second"),
        ];
        let mut all_tasks = HashMap::new();
        insert_runner_tasks(&mut all_tasks, "make", Ok::<_, KeeperError>(tasks), ErrorOutput::Stdout);
        let tasks = all_tasks["make"]
            .iter()
            .map(|task| (task.name.as_str(), task.description.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(tasks, vec![("deploy", "first"), ("build", "")]);
    }

    #[test]
    fn test_contains_task_with_args() {
        for runner in ["rake", "jake"] {
            let tasks = [task!("greet", runner, "[name,greeting] Say hi")];
            assert!(contains_task(runner, &tasks, "greet"));
            assert!(contains_task(runner, &tasks, "greet[Bob,Hi]"));
            assert!(!contains_task(runner, &tasks, "hello[Bob]"));
        }
        // other runners don't support arguments in the task name
        let tasks = [task!("greet", "make")];
        assert!(!contains_task("make", &tasks, "greet[Bob,Hi]"));
    }

    fn target_names(
        cli_runner: &str,
        task_names: &[&str],
        all_tasks: &HashMap<String, Vec<Task>>,
    ) -> Result<Vec<String>, String> {
        target_names_with_failures(cli_runner, task_names, all_tasks, &[])
    }

    fn target_names_with_failures(
        cli_runner: &str,
        task_names: &[&str],
        all_tasks: &HashMap<String, Vec<Task>>,
        failed_runners: &[&'static str],
    ) -> Result<Vec<String>, String> {
        let runner_tasks = RunnerTasks { tasks: all_tasks.clone(), failed_runners: failed_runners.to_vec() };
        find_all_targets(cli_runner, task_names, &runner_tasks)
            .map(|targets| {
                targets
                    .into_iter()
                    .map(|(task_name, target)| match target {
                        TaskTarget::Runner(runner) => format!("{}:{}", runner, task_name),
                        TaskTarget::Manager(manager, _) => format!("{}:{}", manager, task_name),
                    })
                    .collect()
            })
            .map_err(|err| err.current_context().to_string())
    }

    #[test]
    fn test_find_all_targets() {
        let all_tasks = HashMap::from([
            ("make".to_owned(), vec![task!("hello", "make"), task!("lint", "make")]),
            ("just".to_owned(), vec![task!("hello", "just")]),
        ]);
        // targets are in the order of names, then runners
        assert_eq!(
            target_names("", &["lint", "hello"], &all_tasks).unwrap(),
            ["make:lint", "just:hello", "make:hello"]
        );
        assert_eq!(target_names("just", &["hello"], &all_tasks).unwrap(), ["just:hello"]);
    }

    #[test]
    fn test_find_all_targets_with_missing_names() {
        let all_tasks = HashMap::from([
            ("make".to_owned(), vec![task!("hello", "make"), task!("lint", "make")]),
            ("just".to_owned(), vec![task!("hello", "just")]),
        ]);
        let not_found = |names: &str| Err(KeeperError::TaskNotFound(names.to_owned()).to_string());
        assert_eq!(target_names("", &["typo", "hello"], &all_tasks), not_found("typo"));
        assert_eq!(target_names("", &["typo", "hello", "typo2"], &all_tasks), not_found("typo, typo2"));
        // the task is available in another runner only
        assert_eq!(target_names("just", &["hello", "lint"], &all_tasks), not_found("lint"));
        assert_eq!(target_names("unknown", &["hello"], &all_tasks), not_found("hello"));
        // a command of package managers, but `make` is not a package manager
        assert_eq!(target_names("make", &["hello", "build"], &all_tasks), not_found("build"));
        // `skills` is supported by Maven and Gradle only, and tests run in a Cargo project
        assert_eq!(target_names("", &["hello", "skills"], &all_tasks), not_found("skills"));
    }

    #[test]
    fn test_find_all_targets_with_wildcard_tasks() {
        let all_tasks = HashMap::from([
            ("task".to_owned(), vec![task!("start:*", "task"), task!("start:web", "task"), task!("b*", "task")]),
            ("npm".to_owned(), vec![task!("start:api", "npm"), task!("lint:*", "npm")]),
        ]);
        let not_found = |names: &str| Err(KeeperError::TaskNotFound(names.to_owned()).to_string());
        assert_eq!(target_names("", &["start:db", "start:web"], &all_tasks).unwrap(), ["task:start:db", "task:start:web"]);
        assert_eq!(target_names("", &["start:*"], &all_tasks).unwrap(), ["task:start:*"]);
        // the exact name takes precedence, even if it's from another runner
        assert_eq!(target_names("", &["start:api"], &all_tasks).unwrap(), ["npm:start:api"]);
        assert_eq!(target_names("task", &["start:api"], &all_tasks).unwrap(), ["task:start:api"]);
        // package managers are used only if no runner has the task
        assert_eq!(target_names("", &["build"], &all_tasks).unwrap(), ["task:build"]);
        // only go-task supports wildcards
        assert_eq!(target_names("npm", &["start:db"], &all_tasks), not_found("start:db"));
        assert_eq!(target_names("", &["lint:js", "start"], &all_tasks), not_found("lint:js"));
    }

    #[test]
    fn test_package_managers_are_refused_if_a_runner_failed() {
        // tests run in a Cargo project
        let all_tasks = HashMap::from([("make".to_owned(), vec![task!("hello", "make"), task!("test", "make")])]);
        let find = |cli_runner: &str, task_names: &[&str]| {
            target_names_with_failures(cli_runner, task_names, &all_tasks, &["just", "task"])
        };
        for task_names in [&["clean"][..], &["hello", "clean"]] {
            let err = find("", task_names).unwrap_err();
            assert!(err.contains("tasks of just, task can't be listed, and `clean` may be one of them"), "{}", err);
            assert!(err.contains("`tk -r cargo clean`"), "{}", err);
        }
        assert_eq!(find("cargo", &["clean"]).unwrap(), ["cargo:clean"]);
        // tasks of other runners are still available
        assert_eq!(find("", &["hello", "test"]).unwrap(), ["make:hello", "make:test"]);
        // no package manager has the task
        let not_found = KeeperError::TaskNotFound("skills".to_owned()).to_string();
        assert_eq!(find("", &["skills"]).unwrap_err(), not_found);
    }

    #[test]
    #[ignore]
    fn test_run_task() {
        let result = run_runner_task("npm", "start", &[], &[], true);
        assert!(result.is_ok(), "{:?}", result);
    }
}
