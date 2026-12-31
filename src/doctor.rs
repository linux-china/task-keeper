//! `tk --doctor`: check the system for potential problems to run tasks

use crate::common::parse_pyproject_toml;
use crate::common::tool::Tool;
use crate::dotenv;
use crate::managers::MANAGERS;
use crate::polyglot;
use crate::runners::RUNNERS;
use crate::OTHER_ENV_FILES;
use colored::Colorize;
use std::collections::HashSet;

/// Print problems and suggestions, and return the number of problems.
pub fn diagnose(no_dotenv: bool) -> usize {
    let mut problems = Problems::default();
    for runner in RUNNERS.iter().filter(|runner| (runner.is_available)()) {
        match runner.describe_missing_tool() {
            Some(problem) => problems.report_missing_tool(runner.tool.as_ref(), &problem),
            None => suggest_for_runner(runner.name),
        }
    }
    // the reason is already printed by the detection of Poetry above
    if parse_pyproject_toml::<toml::Table>().is_err() {
        problems.count += 1;
    }
    for manager in MANAGERS.iter().filter(|manager| (manager.is_available)()) {
        match manager.describe_missing_tool() {
            Some(problem) => problems.report_missing_tool(Some(&manager.tool), &problem),
            None => suggest_for_manager(manager.name),
        }
        if let Some(problem) = manager.describe_ignored_wrapper() {
            problems.report(&problem);
        }
    }
    let language_problems =
        [polyglot::java::find_problem(), polyglot::node::find_problem(), polyglot::python::find_problem()];
    for problem in language_problems.iter().flatten() {
        problems.report(problem);
    }
    if polyglot::sdkman::is_available() {
        problems.count += polyglot::sdkman::diagnose();
    }
    if !no_dotenv {
        // the last check, because variables of the files are set, such as `JAVA_HOME`
        for problem in dotenv::try_load_env(OTHER_ENV_FILES) {
            problems.report(&problem);
        }
    }
    if problems.count > 0 {
        println!("{} {} problems found!", "Warning:".bold().yellow(), problems.count);
    } else {
        println!("{} no problems found, and you are a nice developer :)", "Success:".bold().green());
    }
    problems.count
}

#[derive(Default)]
struct Problems {
    count: usize,
    missing_commands: HashSet<&'static str>,
}

impl Problems {
    fn report(&mut self, problem: &str) {
        self.count += 1;
        println!("{} {}", "Warning:".bold().yellow(), problem);
    }

    /// The same command may be required several times, e.g. `npm` both runs scripts and manages packages.
    fn report_missing_tool(&mut self, tool: Option<&Tool>, problem: &str) {
        if tool.is_none_or(|tool| self.missing_commands.insert(tool.command_name())) {
            self.report(problem);
        }
    }
}

fn suggest(suggestion: &str) {
    println!("{} {}", "Suggestion:".bold().yellow(), suggestion);
}

fn suggest_for_runner(runner: &str) {
    if runner == "make" && which::which("mmake").is_err() {
        suggest("mmake(https://github.com/tj/mmake) is more powerful to run Makefile");
    }
}

/// Some tasks require a global plugin, which is configured by a file in the home directory.
fn suggest_for_manager(manager: &str) {
    let (config_file, task) = match manager {
        "gradle" => (".gradle/init.d/plugins.gradle", "dependencyUpdates"),
        "sbt" => (".sbt/1.0/plugins/plugins.sbt", "dependencyUpdates"),
        "lein" => (".lein/profiles.clj", "outdated"),
        _ => return,
    };
    if dirs::home_dir().is_some_and(|home| !home.join(config_file).exists()) {
        let file_name = config_file.rsplit('/').next().unwrap_or(config_file);
        suggest(&format!(
            "global {} not available for {} task, please check https://github.com/linux-china/task-keeper#{}",
            file_name.bold().blue(),
            task.bold().blue(),
            manager
        ));
    }
}
