use crate::app::{build_app, get_direct_command};
use crate::common::notification::{init_notification, send_notification};
use crate::errors::KeeperError;
use crate::keeper::{list_visible_runner_tasks, run_tasks, ErrorOutput};
use crate::models::TaskContext;
use crate::polyglot::PATH_SEPARATOR;
use crate::runners::justfile::init_justfile;
use crate::runners::RUNNERS;
use colored::Colorize;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::env;
use std::fs::Permissions;
use std::io::Write;
use std::path::Path;

mod app;
mod command_utils;
mod common;
mod doctor;
mod dotenv;
mod errors;
mod keeper;
mod managers;
mod models;
mod polyglot;
mod runners;
mod signals;

/// Files loaded in addition to `.env` and `.env.{profile}`
const OTHER_ENV_FILES: &[&str] = &[".flaskenv"];

#[cfg(windows)]
fn enable_virtual_terminal_processing() {
    if let Err(e) = enable_ansi_support::enable_ansi_support() {
        eprintln!("Warning：failed to enable ANSI terminal support：{}", e);
    }
}

fn main() {
    #[cfg(windows)]
    enable_virtual_terminal_processing();
    command_utils::restore_default_sigpipe();
    signals::install_handlers();

    let app = build_app();
    let matches = app.get_matches();
    let verbose = matches.get_flag("verbose");
    let no_dotenv = matches.get_flag("no-dotenv");
    // runner, and an empty name is the same as unset
    let task_runner = matches.get_one::<String>("runner").filter(|runner| !runner.is_empty());
    if let Some(runner) = task_runner {
        check_runner_name(runner);
    }

    // summary to list all task names
    if matches.get_flag("summary") {
        reset_path_env();
        let mut task_names: BTreeSet<String> = BTreeSet::new();
        let all_tasks = list_visible_runner_tasks(task_runner.map_or("", String::as_str), ErrorOutput::Stderr);
        if let Ok(tasks_hashmap) = all_tasks {
            RUNNERS.iter().map(|runner| runner.name).for_each(|runner| {
                if let Some(tasks) = tasks_hashmap.get(runner) {
                    tasks.iter().for_each(|task| {
                        task_names.insert(task.name.clone());
                    });
                }
            });
        }
        println!(
            "{}",
            task_names.into_iter().collect::<Vec<String>>().join(" ")
        );
        return;
    }
    // check your system for potential problems to run tasks
    if matches.get_flag("doctor") {
        reset_path_env();
        if doctor::diagnose(no_dotenv) > 0 {
            std::process::exit(1);
        }
        return;
    }
    // migrate tasks
    if matches.contains_id("from") && matches.contains_id("to") {
        println!(
            "{}",
            "Task migration has not yet been implemented!".bold().red()
        );
        return;
    }
    // create task file by runner
    if matches.contains_id("init") {
        let runner_name = matches.get_one::<String>("init").unwrap();
        if runner_name == "shell" {
            let exists = Path::new("./task.sh").exists();
            if !exists {
                let mut tasksh_file = std::fs::File::create("task.sh").unwrap();
                tasksh_file
                    .write_all(include_bytes!("./templates/task.sh"))
                    .unwrap();
                set_executable("task.sh");
                println!("{}", "task.sh created".bold().green());
            } else {
                println!("{}", "[tk] task.sh already exists".bold().red());
            }
        } else if runner_name == "make" {
            let mut make_file = std::fs::File::create("Makefile").unwrap();
            make_file
                .write_all(include_bytes!("./templates/Makefile"))
                .unwrap();
            println!("{}", "Makefile created".bold().green());
        } else if runner_name == "just" {
            init_justfile();
            set_executable("justfile");
        } else if runner_name == "jbang" {
            let mut make_file = std::fs::File::create("jbang-catalog.json").unwrap();
            make_file
                .write_all(include_bytes!("./templates/jbang-catalog.json"))
                .unwrap();
            println!("{}", "jbang-catalog.json created".bold().green());
        } else if runner_name == "vscode" {
            if !Path::new(".vscode").exists() {
                std::fs::create_dir(".vscode").unwrap();
            }
            let mut tasks_file = std::fs::File::create(".vscode/tasks.json").unwrap();
            tasks_file
                .write_all(include_bytes!("./templates/tasks.json"))
                .unwrap();
            println!("{}", ".vscode/tasks.json created".bold().green());
        } else if runner_name == "pipenv" {
            let mut make_file = std::fs::File::create("Pipfile").unwrap();
            make_file
                .write_all(include_bytes!("./templates/Pipfile"))
                .unwrap();
            println!("{}", "Pipfile created".bold().green());
        } else if runner_name == "deno" {
            let mut deno_json_file = std::fs::File::create("deno.json").unwrap();
            deno_json_file
                .write_all(include_bytes!("./templates/deno.json"))
                .unwrap();
            let mut import_map_file = std::fs::File::create("import_map.json").unwrap();
            import_map_file
                .write_all(include_bytes!("./templates/import_map.json"))
                .unwrap();
            println!("{}", "deno.json and import_map.json created".bold().green());
        } else if runner_name == "argc" {
            let mut argc_file = std::fs::File::create("Argcfile.sh").unwrap();
            argc_file
                .write_all(include_bytes!("./templates/Argcfile.sh"))
                .unwrap();
            println!("{}", "Argcfile.sh created".bold().green());
            set_executable("Argcfile.sh");
        } else if runner_name == "nur" {
            let mut argc_file = std::fs::File::create("nurfile").unwrap();
            argc_file
                .write_all(include_bytes!("./templates/nurfile"))
                .unwrap();
            println!("{}", "nurfile created".bold().green());
        } else {
            println!("[tk] Create task file for {} not support now.", runner_name);
        }
        return;
    }
    // list tasks
    if matches.get_flag("list") {
        reset_path_env();
        if matches.get_flag("json") {
            list_tasks_json(task_runner);
        } else {
            list_tasks(task_runner);
        }
        return;
    }
    // run tasks
    if matches.contains_id("tasks") {
        // load .env for tasks
        if !no_dotenv {
            dotenv::load_env(OTHER_ENV_FILES);
        }
        // `TK_TASK_ID` may be set by .env
        init_notification();
        // inject polyglot for tasks
        polyglot::inject_languages();
        // after languages, so that commands of the project take precedence over those of the languages
        reset_path_env();
        // check to execute command directly
        let argv = env::args().skip(1).collect::<Vec<String>>();
        if let Some(command_and_args) = get_direct_command(&matches, &argv) {
            // execute command line after double dash
            let (command_name, command_args) = (command_and_args[0], &command_and_args[1..]);
            let result = command_utils::run_command(command_name, command_args, verbose);
            send_notification(&result, command_name, command_args);
            match result {
                Ok(output) => {
                    if !output.status.success() {
                        signals::exit(command_utils::exit_code(&output.status));
                    }
                }
                Err(err) => {
                    // with its causes, such as "Permission denied"
                    print_error(&format!("{:#}", err));
                    signals::exit(err.current_context().exit_code());
                }
            }
            return;
        }
        let tasks_options = matches
            .get_many::<String>("tasks")
            .into_iter()
            .flatten()
            .map(|s| s as &str)
            .collect::<Vec<_>>();
        let task_context = TaskContext::new(tasks_options);
        let tasks = task_context.names;
        let task_args = &task_context.task_options;
        let global_args = &task_context.global_options;
        let default_runner = "".to_owned();
        let runner = task_runner.unwrap_or(&default_runner);
        match run_tasks(runner, &tasks, task_args, global_args, verbose) {
            Ok(()) => {}
            Err(err) => {
                // nothing is executed if any task is not found
                if let KeeperError::TaskNotFound(task_names) = err.current_context() {
                    eprintln!(
                        "{}",
                        format!("[tk] no tasks found: {}", task_names).bold().red()
                    );
                    std::process::exit(1);
                }
                // propagate the exit code of the failed task
                if let KeeperError::TaskFailed(task_name, code) = err.current_context() {
                    let message = format!("[tk] task {} failed with exit code {}", task_name, code);
                    print_error(&message.bold().red().to_string());
                    signals::exit(*code);
                }
                if let KeeperError::Interrupted = err.current_context() {
                    let message = "[tk] interrupted, and the remaining tasks are not executed";
                    print_error(&message.bold().red().to_string());
                    signals::exit(err.current_context().exit_code());
                }
                print_error(&format!("{:#}", err));
                std::process::exit(1);
            }
        }
        return;
    }

    // display tasks
    reset_path_env();
    list_tasks(task_runner);
}

/// Print the reason why a task failed. Unlike `eprintln!`, it never panics if stderr is not available any more,
/// because the terminal may have been closed while the task was running, see `signals`.
fn print_error(message: &str) {
    let _ = writeln!(std::io::stderr(), "{}", message);
}

/// Exit with 1 if `--runner` is neither a task runner nor a package manager, such as a typo.
fn check_runner_name(name: &str) {
    let mut names: Vec<&str> = RUNNERS.iter().map(|runner| runner.name).collect();
    for manager in managers::MANAGERS {
        // npm, composer and poetry are both
        if !names.contains(&manager.name) {
            names.push(manager.name);
        }
    }
    if !names.contains(&name) {
        eprintln!("{}", format!("[tk] unknown runner: {}", name).bold().red());
        eprintln!("Supported runners: {}", names.join(", "));
        std::process::exit(1);
    }
}

/// Add directories of the project to PATH, such as `node_modules/.bin`.
///
/// Task runners are often installed in the project only, so it's required to run tasks, and also
/// to list them and to check whether the commands are available.
fn reset_path_env() {
    // the current directory may have been deleted
    let Ok(current_dir) = env::current_dir() else {
        return;
    };
    let mut new_path = env::var("PATH").unwrap_or_else(|_| "".to_string());
    // Windows venvs put executables in `Scripts` instead of `bin`
    let venv_bin = if cfg!(windows) { "Scripts" } else { "bin" };
    for dir in [
        PathBuf::from("bin"),
        PathBuf::from(".bin"),
        PathBuf::from("node_modules").join(".bin"),
        PathBuf::from("venv").join(venv_bin),
        PathBuf::from(".venv").join(venv_bin),
        PathBuf::from("vendor").join("bin"),
    ]
    .iter()
    {
        let bin_path = current_dir.join(dir);
        if bin_path.exists() {
            new_path = format!(
                "{}{}{}",
                bin_path.to_string_lossy().to_string(),
                PATH_SEPARATOR,
                new_path
            );
        }
    }
    unsafe {
        env::set_var("PATH", new_path);
    }
}

fn list_tasks(task_runner: Option<&String>) {
    let mut task_found = false;
    let all_tasks = list_visible_runner_tasks(task_runner.map_or("", String::as_str), ErrorOutput::Stdout);
    if let Ok(tasks_hashmap) = all_tasks {
        if !tasks_hashmap.is_empty() {
            task_found = true;
            println!("{}", "Available task runners:".bold().green());
            RUNNERS.iter().map(|runner| runner.name).for_each(|runner| {
                if task_runner.is_none() || task_runner.unwrap() == runner {
                    if let Some(tasks) = tasks_hashmap.get(runner) {
                        if !tasks.is_empty() {
                            println!(
                                "{}",
                                format!(
                                    "  {}: {} - {}",
                                    runner,
                                    runners::get_runner_file_name(runner),
                                    runners::get_runner_web_url(runner)
                                )
                                .bold()
                                .blue()
                            );
                            tasks.iter().for_each(|task| {
                                if task.description.is_empty() {
                                    println!("    -- {}", task.name.bold());
                                } else {
                                    println!(
                                        "    -- {} : {}",
                                        task.name.bold(),
                                        format_description(&task.description)
                                    );
                                }
                            });
                        }
                    }
                }
            });
        }
    }
    let managers = managers::get_available_managers(task_runner.map_or("", String::as_str));
    if !managers.is_empty() {
        task_found = true;
        println!(
            "{}",
            "Available project/package management tools:".bold().green()
        );
        managers.into_iter().for_each(|manager_name| {
            if manager_name == "npm" {
                let package_json = common::parse_package_json().unwrap_or_default();
                let package_command = common::get_npm_command(&package_json);
                println!(
                    "{}",
                    format!(
                        "  {}: {} - {}",
                        package_command,
                        managers::get_manager_file_name(&manager_name),
                        managers::get_manager_web_url(&manager_name)
                    )
                    .bold()
                    .blue()
                );
            } else {
                println!(
                    "{}",
                    format!(
                        "  {}: {} - {}",
                        manager_name,
                        managers::get_manager_file_name(&manager_name),
                        managers::get_manager_web_url(&manager_name)
                    )
                    .bold()
                    .blue()
                );
            }
            let task_command_map = managers::get_manager_command_map(&manager_name);
            if !task_command_map.is_empty() {
                task_command_map
                    .into_iter()
                    .for_each(|(task_name, command_line)| {
                        if &task_name != "init" {
                            println!("    -- {} : {}", task_name.bold(), command_line);
                        }
                    });
            }
        });
    }
    if !task_found {
        let message = match task_runner {
            Some(runner) => format!("No tasks of {} found!", runner),
            None => "No task runner or project management tool found!".to_owned(),
        };
        println!("{}", message.bold().red());
    }
}

/// Command line to run the task by shell. Task names are from project files, so they are escaped
/// to be a single argument, and never executed as shell code.
fn get_task_command_line(runner: &str, task_name: &str) -> String {
    // otherwise the name is parsed as an option of tk, such as `--init=make`
    let separator = if task_name.starts_with('-') { "-- " } else { "" };
    format!("tk -r {} {}{}", runner, separator, shell_escape::escape(task_name.into()))
}

/// list tasks as machine-readable JSON, for IDE plugins or fzf integration
fn list_tasks_json(task_runner: Option<&String>) {
    let mut runners_json: Vec<serde_json::Value> = vec![];
    let runner_name = task_runner.map_or("", String::as_str);
    // errors are displayed on stderr, otherwise stdout would not be valid JSON
    if let Ok(tasks_hashmap) = list_visible_runner_tasks(runner_name, ErrorOutput::Stderr) {
        RUNNERS.iter().map(|runner| runner.name).for_each(|runner| {
            if task_runner.is_none() || task_runner.unwrap() == runner {
                if let Some(tasks) = tasks_hashmap.get(runner) {
                    if !tasks.is_empty() {
                        let tasks_json: Vec<serde_json::Value> = tasks
                            .iter()
                            .map(|task| {
                                serde_json::json!({
                                    "name": task.name,
                                    "description": task.description,
                                    "command": get_task_command_line(runner, &task.name),
                                })
                            })
                            .collect();
                        runners_json.push(serde_json::json!({
                            "name": runner,
                            "file": runners::get_runner_file_name(runner),
                            "url": runners::get_runner_web_url(runner),
                            "tasks": tasks_json,
                        }));
                    }
                }
            }
        });
    }
    let mut managers_json: Vec<serde_json::Value> = vec![];
    managers::get_available_managers(runner_name)
        .into_iter()
        .for_each(|manager_name| {
            let tool = if manager_name == "npm" {
                let package_json = common::parse_package_json().unwrap_or_default();
                common::get_npm_command(&package_json).to_string()
            } else {
                manager_name.clone()
            };
            let tasks_json: Vec<serde_json::Value> = managers::get_manager_command_map(&manager_name)
                .into_iter()
                .filter(|(task_name, _)| task_name != "init")
                .map(|(task_name, command_line)| {
                    serde_json::json!({
                        "name": task_name,
                        "command": command_line,
                    })
                })
                .collect();
            managers_json.push(serde_json::json!({
                "name": manager_name,
                "tool": tool,
                "file": managers::get_manager_file_name(&manager_name),
                "url": managers::get_manager_web_url(&manager_name),
                "tasks": tasks_json,
            }));
        });
    let output = serde_json::json!({
        "runners": runners_json,
        "managers": managers_json,
    });
    println!("{}", serde_json::to_string_pretty(&output).unwrap());
}

/// Keep the first line of description and at most 60 characters (not bytes, to be safe for UTF-8)
fn format_description(description: &str) -> String {
    const MAX_CHARS: usize = 60;
    let mut lines = description.lines();
    let mut chars = lines.next().unwrap_or("").chars();
    let mut short_desc: String = chars.by_ref().take(MAX_CHARS).collect();
    // truncated: characters left in the first line, or more lines after it
    if chars.next().is_some() || lines.next().is_some() {
        short_desc.push_str(" ...");
    }
    short_desc
}

#[cfg(unix)]
fn set_executable<P: AsRef<Path>>(path: P) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
}

#[cfg(not(unix))]
fn set_executable<P: AsRef<Path>>(_path: P) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_description() {
        assert_eq!(format_description(""), "");
        assert_eq!(format_description("short"), "short");
        assert_eq!(format_description("first\nsecond"), "first ...");
        let ascii = "a".repeat(61);
        assert_eq!(format_description(&ascii), format!("{} ...", "a".repeat(60)));
        assert_eq!(format_description(&"a".repeat(60)), "a".repeat(60));
        // byte 60 falls inside a multi-byte char
        let mixed = format!("a{}", "中文描述".repeat(20));
        let expected: String = mixed.chars().take(60).collect();
        assert_eq!(format_description(&mixed), format!("{} ...", expected));
        assert_eq!(format_description("中文描述"), "中文描述");
        // a trailing line break is not truncation
        assert_eq!(format_description("first\n"), "first");
        assert_eq!(format_description("first\r\n"), "first");
        assert_eq!(format_description(&"中".repeat(60)), "中".repeat(60));
    }
}
