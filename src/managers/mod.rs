use crate::command_utils::CommandOutput;
use crate::common::notification::send_notification;
use crate::common::tool::Tool;
use crate::errors::KeeperError;
use colored::Colorize;
use error_stack::{IntoReport, Report};
use std::collections::BTreeMap;
use std::path::Path;
use which::which;

pub mod bazel;
pub mod bld;
pub mod bundler;
pub mod cargo;
pub mod cmakeconan;
pub mod composer;
pub mod dart;
pub mod golang;
pub mod gradle;
pub mod kotlin_toolchain;
pub mod lein;
pub mod maven;
pub mod meson;
pub mod mix;
pub mod npm;
pub mod pipenv;
pub mod poetry;
pub mod rebar3;
pub mod requirements;
pub mod sbt;
pub mod swift;
pub mod uv;
pub mod xmake;
pub mod zig;
pub mod blood;

pub const COMMANDS: &'static [&'static str] = &[
    "sync",
    "install",
    "compile",
    "build",
    "release",
    "start",
    "test",
    "deps",
    "doc",
    "clean",
    "outdated",
    "update",
    "self-update",
    "sbom",
    "skills",
];

/// Package manager, which is used to list and run tasks, and by `tk --doctor`
pub struct Manager {
    pub name: &'static str,
    /// Check whether the project file exists in the current directory
    pub is_available: fn() -> bool,
    pub tool: Tool,
    /// Script of the project that is preferred to the command in PATH, such as `gradlew`
    wrapper: Option<&'static str>,
    /// Script of the project that can't be replaced by the command in PATH, such as `bld`
    required_wrapper: Option<&'static str>,
    run_task: ManagerTask,
}

impl Manager {
    const fn new(name: &'static str, is_available: fn() -> bool, tool: Tool, run_task: ManagerTask) -> Self {
        Manager { name, is_available, tool, wrapper: None, required_wrapper: None, run_task }
    }

    const fn with_wrapper(mut self, wrapper: &'static str) -> Self {
        self.wrapper = Some(wrapper);
        self
    }

    const fn with_required_wrapper(mut self, wrapper: &'static str) -> Self {
        self.required_wrapper = Some(wrapper);
        self
    }

    /// Message if the project file exists, but the command required by it is not available
    pub fn describe_missing_tool(&self) -> Option<String> {
        if (self.tool.is_available)() {
            return None;
        }
        // nothing should be installed if the script only has no execute permission
        let problem = match self.required_wrapper.filter(|wrapper| is_not_executable(wrapper)) {
            Some(wrapper) => format!("./{0} is not executable, please run `chmod +x {0}`", wrapper),
            None => self.tool.describe_missing(get_manager_file_name(self.name)),
        };
        Some(problem)
    }

    /// Message if the wrapper is ignored
    pub fn describe_ignored_wrapper(&self) -> Option<String> {
        self.wrapper.and_then(get_wrapper_problem)
    }
}

/// All package managers. Tasks are listed and executed in this order.
pub const MANAGERS: &'static [Manager] = &[
    Manager::new(
        "maven",
        maven::is_available,
        Tool::new("maven", "https://maven.apache.org/", maven::is_command_available),
        maven::run_task,
    )
    .with_wrapper("mvnw"),
    Manager::new(
        "gradle",
        gradle::is_available,
        Tool::new("gradle", "https://gradle.org/", gradle::is_command_available),
        gradle::run_task,
    )
    .with_wrapper("gradlew"),
    Manager::new(
        "kotlin",
        kotlin_toolchain::is_available,
        Tool::new("Kotlin Toolchain", "https://kotlin-toolchain.org/", kotlin_toolchain::is_command_available),
        kotlin_toolchain::run_task,
    )
    .with_required_wrapper("kotlin"),
    Manager::new(
        "sbt",
        sbt::is_available,
        Tool::new("sbt", "https://www.scala-sbt.org/", sbt::is_command_available),
        sbt::run_task,
    ),
    Manager::new(
        "bld",
        bld::is_available,
        Tool::new("bld", "https://rife2.com/bld", bld::is_command_available),
        bld::run_task,
    )
    .with_required_wrapper("bld"),
    Manager::new(
        "npm",
        npm::is_available,
        Tool::new("npm", "https://nodejs.org", npm::is_command_available),
        npm::run_task,
    ),
    Manager::new(
        "cargo",
        cargo::is_available,
        Tool::new("cargo", "https://doc.rust-lang.org/cargo/", cargo::is_command_available),
        cargo::run_task,
    ),
    Manager::new(
        "blood",
        blood::is_available,
        Tool::new("blood", "https://blood-lang.org/", blood::is_command_available),
        blood::run_task,
    ),
    Manager::new(
        "composer",
        composer::is_available,
        Tool::new("composer", "https://getcomposer.org/", composer::is_command_available),
        composer::run_task,
    ),
    Manager::new(
        "bundle",
        bundler::is_available,
        Tool::new("bundle", "https://bundler.io/", bundler::is_command_available),
        bundler::run_task,
    ),
    Manager::new(
        "go",
        golang::is_available,
        Tool::new("go", "https://go.dev/", golang::is_command_available),
        golang::run_task,
    ),
    Manager::new(
        "cmake",
        cmakeconan::is_available,
        Tool::new("cmake", "https://cmake.org/", cmakeconan::is_command_available),
        cmakeconan::run_task,
    ),
    Manager::new(
        "meson",
        meson::is_available,
        Tool::new("meson", "https://mesonbuild.com", meson::is_command_available),
        meson::run_task,
    ),
    Manager::new(
        "swift",
        swift::is_available,
        Tool::new("swift", "https://www.swift.org/", swift::is_command_available),
        swift::run_task,
    ),
    Manager::new(
        "bazel",
        bazel::is_available,
        Tool::new("bazel", "https://bazel.build/", bazel::is_command_available),
        bazel::run_task,
    ),
    Manager::new(
        "poetry",
        poetry::is_available,
        Tool::new("poetry", "https://python-poetry.org/", poetry::is_command_available),
        poetry::run_task,
    ),
    Manager::new(
        "pipenv",
        pipenv::is_available,
        Tool::new("pipenv", "https://pipenv.pypa.io/en/latest/", pipenv::is_command_available),
        pipenv::run_task,
    ),
    Manager::new(
        "pip",
        requirements::is_available,
        Tool::new("pip", "https://pypi.org/project/pip/", requirements::is_command_available)
            .with_hint(". uv(https://github.com/astral-sh/uv) is used instead if it's installed and .venv exists"),
        requirements::run_task,
    ),
    Manager::new(
        "uv",
        uv::is_available,
        Tool::new("uv", "https://github.com/astral-sh/uv", uv::is_command_available),
        uv::run_task,
    ),
    Manager::new(
        "lein",
        lein::is_available,
        Tool::new("lein", "https://leiningen.org/", lein::is_command_available),
        lein::run_task,
    ),
    Manager::new(
        "rebar3",
        rebar3::is_available,
        Tool::new("rebar3", "https://rebar3.readme.io/", rebar3::is_command_available),
        rebar3::run_task,
    ),
    Manager::new(
        "mix",
        mix::is_available,
        Tool::new("mix", "https://hexdocs.pm/mix/1.13/Mix.html", mix::is_command_available),
        mix::run_task,
    ),
    Manager::new(
        "dart",
        dart::is_available,
        Tool::new("dart", "https://dart.dev/guides/packages", dart::is_command_available),
        dart::run_task,
    ),
    Manager::new(
        "zig",
        zig::is_available,
        Tool::new("zig", "https://ziglang.org/", zig::is_command_available),
        zig::run_task,
    ),
    Manager::new(
        "xmake",
        xmake::is_available,
        Tool::new("xmake", "https://xmake.io/", xmake::is_command_available),
        xmake::run_task,
    ),
];

/// The wrapper of the project, such as `gradlew`, exists but has no execute permission, which is usual if it was
/// committed on Windows. There is no such permission on Windows.
fn is_not_executable(wrapper: &str) -> bool {
    let path = format!("./{}", wrapper);
    cfg!(unix) && Path::new(&path).is_file() && which(&path).is_err()
}

/// Tell why the wrapper of the project is ignored, and the command in PATH is used instead
fn get_wrapper_problem(wrapper: &str) -> Option<String> {
    is_not_executable(wrapper)
        .then(|| format!("./{0} is ignored because it's not executable, please run `chmod +x {0}`", wrapper))
}

/// The command in PATH may be another version, so the user should know that it's used instead of the wrapper.
pub fn warn_ignored_wrapper(wrapper: &str) {
    if let Some(problem) = get_wrapper_problem(wrapper) {
        eprintln!("{} {}", "[tk] Warning:".bold().yellow(), problem);
    }
}

/// Available managers, or only the given one if `runner` is not empty. Others are not checked at all, so their
/// problems are not displayed.
fn available_managers(runner: &str) -> impl Iterator<Item = &'static Manager> {
    MANAGERS
        .iter()
        .filter(move |manager| runner.is_empty() || manager.name == runner)
        .filter(|manager| (manager.is_available)())
}

pub fn get_available_managers(runner: &str) -> Vec<String> {
    available_managers(runner).map(|manager| manager.name.to_owned()).collect()
}

/// Path of the project file relative to the current directory, which can be opened by editors. The default name is
/// returned if the file doesn't exist.
pub fn get_manager_file_name(runner: &str) -> &'static str {
    match runner {
        "maven" => "pom.xml",
        "gradle" => gradle::find_project_file().unwrap_or("build.gradle"),
        "kotlin" => kotlin_toolchain::find_project_file().unwrap_or("module.yaml"),
        "sbt" => "build.sbt",
        "bld" => bld::find_project_file().unwrap_or("bld"),
        "npm" => "package.json",
        "cargo" => "Cargo.toml",
        "blood" => "package.blood",
        "cmake" => cmakeconan::find_project_file().unwrap_or("CMakeLists.txt"),
        "meson" => "meson.build",
        "composer" => "composer.json",
        "go" => "go.mod",
        "swift" => "Package.swift",
        "bundle" => "Gemfile",
        "bazel" => bazel::get_build_file(),
        "poetry" => "pyproject.toml",
        "lein" => "project.clj",
        "rebar3" => "rebar.config",
        "mix" => "mix.exs",
        "pip" => "requirements.txt",
        "uv" => uv::find_project_file().unwrap_or("uv.lock"),
        "pipenv" => "Pipfile",
        "dart" => "pubspec.yaml",
        "zig" => "build.zig",
        "xmake" => "xmake.lua",
        _ => "unknown",
    }
}

pub fn get_manager_web_url(runner: &str) -> &'static str {
    match runner {
        "maven" => "https://maven.apache.org",
        "gradle" => "https://gradle.org",
        "kotlin" => "https://kotlin-toolchain.org/",
        "sbt" => "https://www.scala-sbt.org",
        "bld" => "https://rife2.com/bld",
        "npm" => "https://nodejs.org",
        "cargo" => "https://doc.rust-lang.org/cargo/",
        "blood" => "https://blood-lang.org/",
        "cmake" => "https://cmake.org/",
        "meson" => "https://mesonbuild.com/",
        "composer" => "https://getcomposer.org",
        "go" => "https://go.dev/ref/mod",
        "swift" => "https://www.swift.org/package-manager/",
        "bundle" => "https://bundler.io/",
        "bazel" => "https://bazel.build/",
        "poetry" => "https://python-poetry.org",
        "lein" => "https://leiningen.org",
        "rebar3" => "https://rebar3.org",
        "mix" => "https://hexdocs.pm/mix/Mix.html",
        "pip" => "https://pip.pypa.io/en/stable/reference/requirements-file-format/",
        "pipenv" => "https://pipenv.pypa.io",
        "uv" => "https://github.com/astral-sh/uv",
        "dart" => "https://dart.dev/guides/packages",
        "zig" => "https://ziglang.org/learn/build-system/",
        "xmake" => "https://xmake.io",
        _ => "unknown",
    }
}

/// Commands of a package manager, sorted by task name to list them in a stable order.
pub fn get_manager_command_map(runner: &str) -> BTreeMap<String, String> {
    let task_command_map = match runner {
        "maven" => maven::get_task_command_map(),
        "gradle" => gradle::get_task_command_map(),
        "kotlin" => kotlin_toolchain::get_task_command_map(),
        "sbt" => sbt::get_task_command_map(),
        "bld" => bld::get_task_command_map(),
        "npm" => npm::get_task_command_map(),
        "cargo" => cargo::get_task_command_map(),
        "blood" => blood::get_task_command_map(),
        "composer" => composer::get_task_command_map(),
        "go" => golang::get_task_command_map(),
        "cmake" => cmakeconan::get_task_command_map(),
        "meson" => meson::get_task_command_map(),
        "bundle" => bundler::get_task_command_map(),
        "swift" => swift::get_task_command_map(),
        "bazel" => bazel::get_task_command_map(),
        "poetry" => poetry::get_task_command_map(),
        "lein" => lein::get_task_command_map(),
        "rebar3" => rebar3::get_task_command_map(),
        "mix" => mix::get_task_command_map(),
        "pip" => requirements::get_task_command_map(),
        "pipenv" => pipenv::get_task_command_map(),
        "uv" => uv::get_task_command_map(),
        "dart" => dart::get_task_command_map(),
        "zig" => zig::get_task_command_map(),
        "xmake" => xmake::get_task_command_map(),
        _ => return BTreeMap::new(),
    };
    task_command_map.into_iter().collect()
}

/// `run_task(task_name, args, verbose)` of a package manager. `args` must be passed to the task's command,
/// or reported as unsupported, never ignored.
pub type ManagerTask = fn(&str, &[&str], bool) -> Result<CommandOutput, Report<KeeperError>>;

/// Find available managers which support the task, or only the given one if `runner` is not empty.
/// Nothing is executed, and the result is empty if the task is not supported.
/// Managers are in the order of `MANAGERS`, and their tasks are executed in this order.
pub fn find_tasks(
    runner: &str,
    task_name: &str,
) -> Result<Vec<(&'static str, ManagerTask)>, Report<KeeperError>> {
    let mut queue: Vec<(&'static str, ManagerTask)> = vec![];
    for manager in available_managers(runner) {
        match manager.describe_missing_tool() {
            None => queue.push((manager.name, manager.run_task)),
            Some(problem) => {
                println!("{}", format!("[tk] {}", problem).bold().red());
                if let Some(wrapper) = manager.wrapper {
                    warn_ignored_wrapper(wrapper);
                }
            }
        }
    }
    if queue.is_empty() {
        if !runner.is_empty() {
            return Err(KeeperError::FailedToRunTasks(format!("{} manager not available", runner)).into_report());
        }
        // no manager found
        println!("{}", "[tk] no available manager detected".bold().red());
        return Ok(vec![]);
    }
    Ok(queue
        .into_iter()
        .filter(|(manager, _)| get_manager_command_map(manager).contains_key(task_name))
        .collect())
}

/// Run a task returned by `find_tasks`
pub fn run_task(
    runner: &str,
    task: ManagerTask,
    task_name: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<(), Report<KeeperError>> {
    println!(
        "{}",
        format!("[tk] execute {} from {}", task_name, runner)
            .bold()
            .blue()
    );
    // `tk test -run Foo` and `tk build -- --release`: both are arguments of the task's command
    let args = [task_args, global_args].concat();
    let result = task(task_name, &args, verbose);
    send_notification(&result, task_name, task_args);
    result?.ensure_success(task_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_tasks_in_listed_order() {
        // tests run in a project with package.json and Cargo.toml
        let listed = get_available_managers("");
        for task_name in COMMANDS {
            let found = find_tasks("", task_name)
                .unwrap()
                .into_iter()
                .map(|(manager, _)| manager)
                .collect::<Vec<_>>();
            let expected = listed
                .iter()
                .filter(|manager| found.contains(&manager.as_str()))
                .collect::<Vec<_>>();
            assert_eq!(found, expected, "{}", task_name);
        }
    }
}
