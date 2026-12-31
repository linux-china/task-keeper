pub mod ant;
pub mod argcfile;
pub mod bun_shell;
pub mod composer;
pub mod denojson;
pub mod jbang;
pub mod justfile;
pub mod makefile;
pub mod makefiletoml;
pub mod markdown;
pub mod nurfile;
pub mod packagejson;
pub mod poe;
pub mod poetry;
pub mod procfile;
pub mod rakefile;
pub mod taskfileyml;
pub mod taskshell;
pub mod taskspy;
pub mod vstasks;
pub mod xtask;
pub mod xtask_go;
pub mod zed;
pub mod jakefile;
pub mod gulpfile;
pub mod gruntfile;
pub mod uv_scripts;
pub mod usql;
pub mod amberfile;

use crate::command_utils::{CommandOutput, redact_passwords};
use crate::common::tool::Tool;
use crate::errors::KeeperError;
use crate::models::Task;
use colored::Colorize;
use error_stack::{IntoReport, Report};

/// Task runner, which is used to list and run tasks, and by `tk --doctor`
pub struct Runner {
    pub name: &'static str,
    /// Check whether the task file exists in the current directory
    pub is_available: fn() -> bool,
    /// Command required by all tasks. Tasks of runners without it have their own commands, or those of a package
    /// manager, such as `cargo` for xtask.
    pub tool: Option<Tool>,
    pub list_tasks: fn() -> Result<Vec<Task>, Report<KeeperError>>,
}

impl Runner {
    const fn new(
        name: &'static str,
        is_available: fn() -> bool,
        list_tasks: fn() -> Result<Vec<Task>, Report<KeeperError>>,
    ) -> Self {
        Runner { name, is_available, tool: None, list_tasks }
    }

    const fn requires(mut self, tool: Tool) -> Self {
        self.tool = Some(tool);
        self
    }

    /// Message if the task file exists, but the command required by it is not available
    pub fn describe_missing_tool(&self) -> Option<String> {
        self.tool
            .filter(|tool| !(tool.is_available)())
            .map(|tool| tool.describe_missing(&get_runner_file_name(self.name)))
    }
}

/// All task runners. Tasks are listed and executed in this order.
pub const RUNNERS: &'static [Runner] = &[
    Runner::new("ant", ant::is_available, ant::list_tasks)
        .requires(Tool::new("ant", "https://ant.apache.org/", ant::is_command_available)),
    Runner::new("rake", rakefile::is_available, rakefile::list_tasks)
        .requires(Tool::new("rake", "https://ruby.github.io/rake/", rakefile::is_command_available)),
    Runner::new("jake", jakefile::is_available, jakefile::list_tasks)
        .requires(Tool::new("jake", "https://jakejs.com/", jakefile::is_command_available)),
    Runner::new("gulp", gulpfile::is_available, gulpfile::list_tasks)
        .requires(Tool::new("gulp", "https://gulpjs.com/", gulpfile::is_command_available)),
    Runner::new("grunt", gruntfile::is_available, gruntfile::list_tasks)
        .requires(Tool::new("grunt", "https://gruntjs.com/", gruntfile::is_command_available)),
    Runner::new("invoke", taskspy::is_available, taskspy::list_tasks)
        .requires(
            Tool::new("invoke", "https://www.pyinvoke.org", taskspy::is_command_available)
                .with_hint(", please use `uv tool install --python 3.11 invoke` to install"),
        ),
    Runner::new("task", taskfileyml::is_available, taskfileyml::list_tasks)
        .requires(
            Tool::new("task", "https://taskfile.dev", taskfileyml::is_command_available)
                .with_hint(". `task` of Taskwarrior can't run it"),
        ),
    Runner::new("cargo-make", makefiletoml::is_available, makefiletoml::list_tasks)
        .requires(Tool::new("cargo-make", "https://github.com/sagiegurari/cargo-make", makefiletoml::is_command_available)),
    Runner::new("just", justfile::is_available, justfile::list_tasks)
        .requires(Tool::new("just", "https://github.com/casey/just", justfile::is_command_available)),
    Runner::new("make", makefile::is_available, makefile::list_tasks)
        .requires(Tool::new("make", "https://www.gnu.org/software/make", makefile::is_command_available)),
    Runner::new("procfile", procfile::is_available, procfile::list_tasks),
    Runner::new("npm", packagejson::is_available, packagejson::list_tasks)
        .requires(Tool::new("npm", "https://nodejs.org", packagejson::is_command_available)),
    Runner::new("deno", denojson::is_available, denojson::list_tasks)
        .requires(Tool::new("deno", "https://deno.land", denojson::is_command_available)),
    Runner::new("composer", composer::is_available, composer::list_tasks)
        .requires(Tool::new("composer", "https://getcomposer.org/", composer::is_command_available)),
    Runner::new("jbang", jbang::is_available, jbang::list_tasks)
        .requires(Tool::new("jbang", "https://www.jbang.dev/", jbang::is_command_available)),
    Runner::new("shell", taskshell::is_available, taskshell::list_tasks),
    Runner::new("vscode", vstasks::is_available, vstasks::list_tasks),
    Runner::new("zed", zed::is_available, zed::list_tasks),
    Runner::new("markdown", markdown::is_available, markdown::list_tasks),
    Runner::new("poe", poe::is_available, poe::list_tasks)
        .requires(
            Tool::new("poe", "https://github.com/nat-n/poethepoet", poe::is_command_available)
                .with_hint(", please use `uv tool install --python 3.11 poethepoet` to install"),
        ),
    Runner::new("poetry", poetry::is_available, poetry::list_tasks)
        .requires(
            Tool::new("poetry", "https://python-poetry.org/", poetry::is_command_available)
                .with_hint(", please use `uv tool install --python 3.11 poetry` to install"),
        ),
    Runner::new("bun-shell", bun_shell::is_available, bun_shell::list_tasks)
        .requires(Tool::new("bun", "https://bun.sh/docs/runtime/shell", bun_shell::is_command_available)),
    Runner::new("argc", argcfile::is_available, argcfile::list_tasks)
        .requires(Tool::new("argc", "https://github.com/sigoden/argc", argcfile::is_command_available)),
    Runner::new("amber", amberfile::is_available, amberfile::list_tasks)
        .requires(Tool::new("amber", "https://amber-lang.com/", amberfile::is_command_available)),
    Runner::new("xtask", xtask::is_available, xtask::list_tasks),
    Runner::new("xtask-go", xtask_go::is_available, xtask_go::list_tasks),
    Runner::new("nur", nurfile::is_available, nurfile::list_tasks)
        .requires(Tool::new("nur", "https://github.com/ddanier/nur", nurfile::is_command_available)),
    Runner::new("uvs", uv_scripts::is_available, uv_scripts::list_tasks)
        .requires(Tool::new("uv", "https://github.com/astral-sh/uv", uv_scripts::is_command_available)),
    Runner::new("usql", usql::is_available, usql::list_tasks)
        .requires(Tool::new("usql", "https://github.com/xo/usql/", usql::is_command_available)),
];

pub fn run_task(
    runner: &str,
    task_name: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    println!(
        "{}",
        // with arguments of rake and jake, such as `greet[Bob,Hi]`
        format!("[tk] execute {} from {}", redact_passwords(task_name), runner)
            .bold()
            .blue()
    );
    match runner {
        "ant" => ant::run_task(task_name, task_args, global_args, verbose),
        "npm" => packagejson::run_task(task_name, task_args, global_args, verbose),
        "just" => justfile::run_task(task_name, task_args, global_args, verbose),
        "vscode" => vstasks::run_task(task_name, task_args, global_args, verbose),
        "zed" => zed::run_task(task_name, task_args, global_args, verbose),
        "deno" => denojson::run_task(task_name, task_args, global_args, verbose),
        "make" => makefile::run_task(task_name, task_args, global_args, verbose),
        "rake" => rakefile::run_task(task_name, task_args, global_args, verbose),
        "jake" => jakefile::run_task(task_name, task_args, global_args, verbose),
        "gulp" => gulpfile::run_task(task_name, task_args, global_args, verbose),
        "grunt" => gruntfile::run_task(task_name, task_args, global_args, verbose),
        "task" => taskfileyml::run_task(task_name, task_args, global_args, verbose),
        "invoke" => taskspy::run_task(task_name, task_args, global_args, verbose),
        "cargo-make" => makefiletoml::run_task(task_name, task_args, global_args, verbose),
        "procfile" => procfile::run_task(task_name, task_args, global_args, verbose),
        "usql" => usql::run_task(task_name, task_args, global_args, verbose),
        "composer" => composer::run_task(task_name, task_args, global_args, verbose),
        "markdown" => markdown::run_task(task_name, task_args, global_args, verbose),
        "shell" => taskshell::run_task(task_name, task_args, global_args, verbose),
        "jbang" => jbang::run_task(task_name, task_args, global_args, verbose),
        "poe" => poe::run_task(task_name, task_args, global_args, verbose),
        "poetry" => poetry::run_task(task_name, task_args, global_args, verbose),
        "argc" => argcfile::run_task(task_name, task_args, global_args, verbose),
        "amber" => amberfile::run_task(task_name, task_args, global_args, verbose),
        "nur" => nurfile::run_task(task_name, task_args, global_args, verbose),
        "uvs" => uv_scripts::run_task(task_name, task_args, global_args, verbose),
        "bun-shell" => bun_shell::run_task(task_name, task_args, global_args, verbose),
        "xtask" => xtask::run_task(task_name, task_args, global_args, verbose),
        "xtask-go" => xtask_go::run_task(task_name, task_args, global_args, verbose),
        _ => Err(KeeperError::FailedToRunTasks(format!(
            "Unknown runner: {}",
            runner
        )).into_report()),
    }
}

/// Path of the task file relative to the current directory, which can be opened by editors. The default name is returned
/// if the file doesn't exist.
pub fn get_runner_file_name(runner: &str) -> String {
    let file = match runner {
        // case of these names is ignored, so the file may be `JUSTFILE`
        "gulp" => return gulpfile::find_task_file().unwrap_or("gulpfile.js".to_owned()),
        "grunt" => return gruntfile::find_task_file().unwrap_or("Gruntfile.js".to_owned()),
        "just" => return justfile::find_task_file().unwrap_or("justfile".to_owned()),
        "ant" => "build.xml",
        "rake" => rakefile::find_task_file().unwrap_or("Rakefile"),
        "jake" => jakefile::find_task_file().unwrap_or("jakefile.js"),
        "invoke" => "tasks.py",
        "task" => taskfileyml::find_task_file().unwrap_or("Taskfile.yml"),
        "cargo-make" => "Makefile.toml",
        "make" => makefile::find_task_file().unwrap_or("Makefile"),
        "procfile" => "Procfile",
        "usql" => "queries.sql",
        "npm" => "package.json",
        "deno" => denojson::find_config_file().unwrap_or("deno.json"),
        "composer" => "composer.json",
        "vscode" => ".vscode/tasks.json",
        "zed" => ".zed/tasks.json",
        "shell" => "task.sh",
        "markdown" => "README.md",
        "jbang" => "jbang-catalog.json",
        "poe" => "pyproject.toml",
        "poetry" => "pyproject.toml",
        "bun-shell" => "Taskfile.ts",
        "argc" => argcfile::find_task_file().unwrap_or("Argcfile.sh"),
        "amber" => amberfile::find_task_file().unwrap_or("Amberfile"),
        "nur" => "nurfile",
        "uvs" => "pyproject.toml",
        "xtask" => "xtask/",
        "xtask-go" => "xtask/main.go",
        _ => "unknown",
    };
    file.to_owned()
}

pub fn get_runner_web_url(runner: &str) -> &'static str {
    match runner {
        "ant" => "https://ant.apache.org/",
        "rake" => "https://ruby.github.io/rake/",
        "jake" => "https://jakejs.com/",
        "gulp" => "https://gulpjs.com/",
        "grunt" => "https://gruntjs.com/",
        "invoke" => "https://www.pyinvoke.org",
        "task" => "https://taskfile.dev",
        "cargo-make" => "https://github.com/sagiegurari/cargo-make",
        "just" => "https://github.com/casey/just",
        "usql" => "https://github.com/xo/usql/",
        "make" => "https://www.gnu.org/software/make",
        "procfile" => "https://devcenter.heroku.com/articles/procfile",
        "npm" => "https://nodejs.org",
        "deno" => "https://deno.land",
        "composer" => "https://getcomposer.org",
        "vscode" => "https://code.visualstudio.com/docs/editor/tasks",
        "zed" => "https://zed.dev/docs/tasks",
        "shell" => "https://www.gnu.org/software/bash/",
        "markdown" => "https://github.com/linux-china/task-keeper#tasks-from-readmemd",
        "jbang" => "https://www.jbang.dev/",
        "poe" => "https://github.com/nat-n/poethepoet",
        "poetry" => "https://python-poetry.org",
        "bun-shell" => "https://bun.sh/docs/runtime/shell",
        "argc" => "https://github.com/sigoden/argc",
        "amber" => "https://amber-lang.com",
        "nur" => "https://github.com/ddanier/nur",
        "uvs" => "https://rye.astral.sh/guide/pyproject/#toolryescripts",
        "xtask" => "https://github.com/matklad/cargo-xtask",
        "xtask-go" => "https://github.com/linux-china/xtask-go-demo",
        _ => "unknown",
    }
}

/// Helpers shared by tests of runners, which use the task files in the root directory of this project
#[cfg(test)]
pub mod test_helper {
    use super::*;

    /// Names and descriptions of tasks
    pub fn describe(tasks: &[Task]) -> Vec<(&str, &str)> {
        tasks.iter().map(|task| (task.name.as_str(), task.description.as_str())).collect()
    }

    /// Tasks are listed by a command, so it should fail only if the command is not installed.
    pub fn assert_listed(
        is_installed: bool,
        result: Result<Vec<Task>, Report<KeeperError>>,
        expected: &[(&str, &str)],
    ) {
        match result {
            Ok(tasks) => assert_eq!(describe(&tasks), expected),
            Err(err) => assert!(!is_installed, "{:?}", err),
        }
    }

    /// The task should succeed if its command is installed, otherwise it can't be executed.
    pub fn assert_run(is_installed: bool, result: Result<CommandOutput, Report<KeeperError>>) {
        match result {
            Ok(output) => assert!(output.status.success(), "{}", output.status),
            Err(err) => assert!(!is_installed, "{:?}", err),
        }
    }
}
