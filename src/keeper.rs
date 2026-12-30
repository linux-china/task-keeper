use crate::command_utils::is_interrupted;
use crate::common::notification::send_notification;
use crate::errors::KeeperError;
use crate::managers::ManagerTask;
use crate::models::Task;
use crate::runners::RUNNERS;
use crate::{managers, runners};
use colored::Colorize;
use error_stack::{IntoReport, Report};
use std::collections::{HashMap, HashSet};

/// Where a task is executed
enum TaskTarget {
    /// name of the task runner
    Runner(&'static str),
    /// name of the package manager, and its function to run the task
    Manager(&'static str, ManagerTask),
}

/// Task of package managers that continues with the other managers after a failure. npm, pnpm, Yarn 1, Bundler
/// and Hex exit with 1 if there are outdated dependencies, and it can't be told from an error.
const OUTDATED: &str = "outdated";

/// Run tasks one by one, and stop at the first failed one, except for `outdated` of package managers.
/// All names are checked first, and nothing is executed if any of them is not found.
pub fn run_tasks(
    cli_runner: &str,
    target_task_names: &[&str],
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<(), Report<KeeperError>> {
    let all_tasks = list_all_runner_tasks(cli_runner, true)?;
    let targets = find_all_targets(cli_runner, target_task_names, &all_tasks)?;
    let several_managers = targets.iter().filter(|(task_name, _)| *task_name == OUTDATED).count() > 1;
    let mut outdated_failure = None;
    for (task_name, target) in targets {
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
        err => format!("[tk] {} from {}: {}", OUTDATED, manager, err),
    }
}

/// Find targets of all tasks in the execution order, or report all names that are not found.
fn find_all_targets<'a>(
    cli_runner: &str,
    task_names: &[&'a str],
    all_tasks: &HashMap<String, Vec<Task>>,
) -> Result<Vec<(&'a str, TaskTarget)>, Report<KeeperError>> {
    let mut all_targets = vec![];
    let mut missing_names = vec![];
    for task_name in task_names {
        let targets = find_targets(cli_runner, task_name, all_tasks)?;
        if targets.is_empty() {
            missing_names.push(*task_name);
        }
        all_targets.extend(targets.into_iter().map(|target| (*task_name, target)));
    }
    if !missing_names.is_empty() {
        return Err(KeeperError::TaskNotFound(missing_names.join(", ")).into_report());
    }
    Ok(all_targets)
}

/// Find task runners that have the task, or package managers that support it if there is no such runner.
fn find_targets(
    cli_runner: &str,
    task_name: &str,
    all_tasks: &HashMap<String, Vec<Task>>,
) -> Result<Vec<TaskTarget>, Report<KeeperError>> {
    let runners: Vec<TaskTarget> = RUNNERS
        .iter()
        .filter(|runner| cli_runner.is_empty() || **runner == cli_runner)
        .filter(|runner| {
            all_tasks
                .get(**runner)
                .is_some_and(|tasks| contains_task(runner, tasks, task_name))
        })
        .map(|runner| TaskTarget::Runner(runner))
        .collect();
    if !runners.is_empty() {
        return Ok(runners);
    }
    let manager_allowed = cli_runner.is_empty() || managers::MANAGERS.contains(&cli_runner);
    if manager_allowed && managers::COMMANDS.contains(&task_name) {
        return Ok(managers::find_tasks(cli_runner, task_name)?
            .into_iter()
            .map(|(manager, task)| TaskTarget::Manager(manager, task))
            .collect());
    }
    Ok(vec![])
}

fn contains_task(runner: &str, tasks: &[Task], task_name: &str) -> bool {
    // rake tasks accept arguments after the name, e.g. `tk 'greet[Bob,Hi]'`
    let task_name = if runner == "rake" {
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
    let command_output = runners::run_task(runner, task_name, task_args, global_args, verbose)?;
    send_notification(&command_output, task_name, task_args);
    command_output.ensure_success(task_name)
}

/// List tasks of all runners, or only those of `cli_runner` if it's not empty.
///
/// Other runners are not loaded at all, because some of them execute a command to list tasks,
/// such as `cargo xtask --help`. Nothing is loaded if `cli_runner` is a package manager only.
pub fn list_all_runner_tasks(
    cli_runner: &str,
    error_display: bool,
) -> Result<HashMap<String, Vec<Task>>, KeeperError> {
    let selected = |runner: &str| cli_runner.is_empty() || cli_runner == runner;
    let mut all_tasks = HashMap::new();
    if selected("ant") && runners::ant::is_available() {
        if runners::ant::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "ant", runners::ant::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] ant(https://ant.apache.org/) command not available for build.xml"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("fleet") && runners::fleet::is_available() {
        insert_runner_tasks(&mut all_tasks, "fleet", runners::fleet::list_tasks(), error_display);
    }
    if selected("vscode") && runners::vstasks::is_available() {
        insert_runner_tasks(&mut all_tasks, "vscode", runners::vstasks::list_tasks(), error_display);
    }
    if selected("zed") && runners::zed::is_available() {
        insert_runner_tasks(&mut all_tasks, "zed", runners::zed::list_tasks(), error_display);
    }
    if selected("procfile") && runners::procfile::is_available() {
        insert_runner_tasks(&mut all_tasks, "procfile", runners::procfile::list_tasks(), error_display);
    }
    if selected("markdown") && runners::markdown::is_available() {
        insert_runner_tasks(&mut all_tasks, "markdown", runners::markdown::list_tasks(), error_display);
    }
    if selected("shell") && runners::taskshell::is_available() {
        insert_runner_tasks(&mut all_tasks, "shell", runners::taskshell::list_tasks(), error_display);
    }
    if selected("just") && runners::justfile::is_available() {
        if runners::justfile::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "just", runners::justfile::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] just(https://github.com/casey/just) command not available for justfile"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("npm") && runners::packagejson::is_available() {
        if runners::packagejson::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "npm", runners::packagejson::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] npm(https://nodejs.org) command not available for package.json"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("deno") && runners::denojson::is_available() {
        if runners::denojson::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "deno", runners::denojson::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] deno(https://deno.land) command not available for deno.json"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("make") && runners::makefile::is_available() {
        if runners::makefile::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "make", runners::makefile::list_tasks(), error_display);
        } else {
            if error_display {
                println!("{}", "[tk] make(https://www.gnu.org/software/make) command not available for makefile".bold().red());
            }
        }
    }
    if selected("rake") && runners::rakefile::is_available() {
        if runners::rakefile::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "rake", runners::rakefile::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] rake(https://ruby.github.io/rake/) command not available for rakefile"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("jake") && runners::jakefile::is_available() {
        if runners::jakefile::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "jake", runners::jakefile::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] jake(https://jakejs.com) command not available for jakefile.js"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("gulp") && runners::gulpfile::is_available() {
        if runners::gulpfile::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "gulp", runners::gulpfile::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] gulp(https://gulpjs.com/) command not available for gulpfile.js"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("grunt") && runners::gruntfile::is_available() {
        if runners::gruntfile::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "grunt", runners::gruntfile::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] grunt(https://gruntjs.com/) command not available for Gruntfile.js"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("task") && runners::taskfileyml::is_available() {
        if runners::taskfileyml::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "task", runners::taskfileyml::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] task(https://taskfile.dev) command not available for Taskfile.yml"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("cargo-make") && runners::makefiletoml::is_available() {
        if runners::makefiletoml::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "cargo-make", runners::makefiletoml::list_tasks(), error_display);
        } else {
            if error_display {
                println!("{}", "[tk] cargo-make(https://github.com/sagiegurari/cargo-make) command not available for Makefile.toml".bold().red());
            }
        }
    }
    if selected("bun-shell") && runners::bun_shell::is_available() {
        if runners::bun_shell::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "bun-shell", runners::bun_shell::list_tasks(), error_display);
        } else {
            if error_display {
                println!("{}", "[tk] bun(https://bun.sh/docs/runtime/shell) command not available for Taskfile.ts".bold().red());
            }
        }
    }
    if selected("invoke") && runners::taskspy::is_available() {
        if runners::taskspy::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "invoke", runners::taskspy::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] invoke(https://www.pyinvoke.org) command not available for tasks.py"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("composer") && runners::composer::is_available() {
        if runners::composer::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "composer", runners::composer::list_tasks(), error_display);
        } else {
            if error_display {
                println!("{}", "[tk] composer(https://getcomposer.org/) command not available for composer.json".bold().red());
            }
        }
    }
    if selected("jbang") && runners::jbang::is_available() {
        if runners::jbang::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "jbang", runners::jbang::list_tasks(), error_display);
        } else {
            if error_display {
                println!("{}", "[tk] jbang(https://www.jbang.dev/) command not available for jbang-catalog.json".bold().red());
            }
        }
    }
    if selected("poetry") && runners::poetry::is_available() {
        if runners::poetry::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "poetry", runners::poetry::list_tasks(), error_display);
        } else {
            if error_display {
                println!("{}", "[tk] poetry(https://python-poetry.org/) command not available for pyproject.toml".bold().red());
            }
        }
    }
    if selected("poe") && runners::poe::is_available() {
        if runners::poe::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "poe", runners::poe::list_tasks(), error_display);
        } else {
            if error_display {
                println!("{}", "[tk] poe(https://github.com/nat-n/poethepoet) command not available for pyproject.toml".bold().red());
            }
        }
    }
    if selected("argc") && runners::argcfile::is_available() {
        if runners::argcfile::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "argc", runners::argcfile::list_tasks(), error_display);
        } else {
            if error_display {
                println!("{}", "[tk] argc(https://github.com/sigoden/argc) command not available for Argcfile.sh".bold().red());
            }
        }
    }
    if selected("amber") && runners::amberfile::is_available() {
        if runners::amberfile::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "amber", runners::amberfile::list_tasks(), error_display);
        } else {
            if error_display {
                println!("{}", "[tk] Amber(https://amber-lang.com/) command not available for Amberfile".bold().red());
            }
        }
    }
    if selected("uvs") && runners::uv_scripts::is_available() {
        if runners::uv_scripts::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "uvs", runners::uv_scripts::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] uv(https://github.com/astral-sh/uv) command not available for pyproject.toml"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("nur") && runners::nurfile::is_available() {
        if runners::nurfile::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "nur", runners::nurfile::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] nur(https://github.com/ddanier/nur) command not available for nurfile"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("usql") && runners::usql::is_available() {
        if runners::usql::is_command_available() {
            insert_runner_tasks(&mut all_tasks, "usql", runners::usql::list_tasks(), error_display);
        } else {
            if error_display {
                println!(
                    "{}",
                    "[tk] usql(https://github.com/xo/usql/) command not available for queries.sql"
                        .bold()
                        .red()
                );
            }
        }
    }
    if selected("xtask") && runners::xtask::is_available() {
        insert_runner_tasks(&mut all_tasks, "xtask", runners::xtask::list_tasks(), error_display);
    }
    if selected("xtask-go") && runners::xtask_go::is_available() {
        insert_runner_tasks(&mut all_tasks, "xtask-go", runners::xtask_go::list_tasks(), error_display);
    }
    /*all_tasks.iter().for_each(|(runner, tasks)| {
        println!("{}", format!("[tk] {} tasks:", runner).bold().green());
        tasks.iter().for_each(|task| {
            println!("{}", format!("[tk]   {}", &task.name).bold().yellow());
        });
    });*/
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
    error_display: bool,
) {
    match result {
        Ok(mut runner_tasks) => {
            let mut names = HashSet::new();
            runner_tasks.retain(|task| names.insert(task.name.clone()));
            if !runner_tasks.is_empty() {
                all_tasks.insert(runner.to_string(), runner_tasks);
            }
        }
        Err(err) => {
            if error_display {
                println!("{}", format!("[tk] {:#}", err).bold().red());
            }
        }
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
        insert_runner_tasks(&mut all_tasks, "make", Ok::<_, KeeperError>(tasks), false);
        let tasks = all_tasks["make"]
            .iter()
            .map(|task| (task.name.as_str(), task.description.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(tasks, vec![("deploy", "first"), ("build", "")]);
    }

    #[test]
    fn test_contains_task_with_rake_args() {
        let tasks = [task!("greet", "rake", "[name,greeting] Say hi")];
        assert!(contains_task("rake", &tasks, "greet"));
        assert!(contains_task("rake", &tasks, "greet[Bob,Hi]"));
        assert!(!contains_task("rake", &tasks, "hello[Bob]"));
        // only rake supports arguments in the task name
        assert!(!contains_task("make", &tasks, "greet[Bob,Hi]"));
    }

    fn target_names(
        cli_runner: &str,
        task_names: &[&str],
        all_tasks: &HashMap<String, Vec<Task>>,
    ) -> Result<Vec<String>, String> {
        find_all_targets(cli_runner, task_names, all_tasks)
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
    #[ignore]
    fn test_run_task() {
        let _ = run_runner_task("npm", "start", &[], &[], true);
    }
}
