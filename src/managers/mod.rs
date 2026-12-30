use crate::command_utils::CommandOutput;
use crate::common::notification::send_notification;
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
pub const MANAGERS: &'static [&'static str] = &[
    "maven", "gradle", "kotlin", "sbt", "bld", "npm", "cargo", "cmake", "meson", "composer",
    "bundle", "go", "swift", "bazel", "poetry", "pip", "pipenv", "uv", "lein", "rebar3",
    "mix", "dart", "zig", "xmake",
];

/// Tell why the wrapper of the project, such as `gradlew`, is ignored: it has no execute permission, which is
/// usual if it was committed on Windows. There is no such permission on Windows.
pub fn get_wrapper_problem(wrapper: &str) -> Option<String> {
    let path = format!("./{}", wrapper);
    let ignored = cfg!(unix) && Path::new(&path).is_file() && which(&path).is_err();
    ignored.then(|| format!("{} is ignored because it's not executable, please run `chmod +x {}`", path, wrapper))
}

/// The command in PATH may be another version, so the user should know that it's used instead of the wrapper.
pub fn warn_ignored_wrapper(wrapper: &str) {
    if let Some(problem) = get_wrapper_problem(wrapper) {
        eprintln!("{} {}", "[tk] Warning:".bold().yellow(), problem);
    }
}

pub fn get_available_managers() -> Vec<String> {
    let mut managers = Vec::new();
    if maven::is_available() {
        managers.push("maven".to_string());
    }
    if gradle::is_available() {
        managers.push("gradle".to_string());
    }
    if kotlin_toolchain::is_available() {
        managers.push("kotlin".to_string());
    }
    if sbt::is_available() {
        managers.push("sbt".to_string());
    }
    if bld::is_available() {
        managers.push("bld".to_string());
    }
    if npm::is_available() {
        managers.push("npm".to_string());
    }
    if cargo::is_available() {
        managers.push("cargo".to_string());
    }
    if composer::is_available() {
        managers.push("composer".to_string());
    }
    if bundler::is_available() {
        managers.push("bundle".to_string());
    }
    if golang::is_available() {
        managers.push("go".to_string());
    }
    if cmakeconan::is_available() {
        managers.push("cmake".to_string());
    }
    if meson::is_available() {
        managers.push("meson".to_string());
    }
    if swift::is_available() {
        managers.push("swift".to_string());
    }
    if bazel::is_available() {
        managers.push("bazel".to_string());
    }
    if poetry::is_available() {
        managers.push("poetry".to_string());
    }
    if pipenv::is_available() {
        managers.push("pipenv".to_string());
    }
    if requirements::is_available() {
        managers.push("pip".to_string());
    }
    if uv::is_available() {
        managers.push("uv".to_string());
    }
    if lein::is_available() {
        managers.push("lein".to_string());
    }
    if rebar3::is_available() {
        managers.push("rebar3".to_string());
    }
    if mix::is_available() {
        managers.push("mix".to_string());
    }
    if dart::is_available() {
        managers.push("dart".to_string());
    }
    if zig::is_available() {
        managers.push("zig".to_string());
    }
    if xmake::is_available() {
        managers.push("xmake".to_string());
    }
    managers
}

pub fn get_manager_file_name(runner: &str) -> &'static str {
    match runner {
        "maven" => "pom.xml",
        "gradle" => gradle::get_gradle_build_file(),
        "kotlin" => "module.yaml",
        "sbt" => "build.sbt",
        "bld" => "bld",
        "npm" => "package.json",
        "cargo" => "Cargo.toml",
        "cmake" => "CMakeLists.txt, conanfile.txt",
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
        "uv" => "uv.lock",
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
/// Managers are in the same order as `get_available_managers`, and their tasks are executed in this order.
pub fn find_tasks(
    runner: &str,
    task_name: &str,
) -> Result<Vec<(&'static str, ManagerTask)>, Report<KeeperError>> {
    let mut queue: Vec<(&'static str, ManagerTask)> = vec![];
    if maven::is_available() {
        if maven::is_command_available() {
            queue.push(("maven", maven::run_task));
        } else {
            println!(
                "{}",
                "[tk] maven(https://maven.apache.org/) command not available for pom.xml"
                    .bold()
                    .red()
            );
            warn_ignored_wrapper("mvnw");
        }
    }
    if gradle::is_available() {
        if gradle::is_command_available() {
            queue.push(("gradle", gradle::run_task));
        } else {
            println!(
                "{}",
                "[tk] gradle(https://gradle.org/) command not available"
                    .bold()
                    .red()
            );
            warn_ignored_wrapper("gradlew");
        }
    }
    if kotlin_toolchain::is_available() {
        if kotlin_toolchain::is_command_available() {
            queue.push(("kotlin", kotlin_toolchain::run_task));
        } else {
            println!(
                "{}",
                "[tk] Kotlin Toolchain(https://kotlin-toolchain.org) command not available"
                    .bold()
                    .red()
            );
        }
    }
    if sbt::is_available() {
        if sbt::is_command_available() {
            queue.push(("sbt", sbt::run_task));
        } else {
            println!(
                "{}",
                "[tk] sbt(https://www.scala-sbt.org/) command not available for build.sbt"
                    .bold()
                    .red()
            );
        }
    }
    if bld::is_available() {
        if bld::is_command_available() {
            queue.push(("bld", bld::run_task));
        } else {
            println!(
                "{}",
                "[tk] bld(https://rife2.com/bld) command not available"
                    .bold()
                    .red()
            );
        }
    }
    if npm::is_available() {
        if npm::is_command_available() {
            queue.push(("npm", npm::run_task));
        } else {
            println!(
                "{}",
                "[tk] npm(https://nodejs.org/) command not available for package.json"
                    .bold()
                    .red()
            );
        }
    }
    if cargo::is_available() {
        if cargo::is_command_available() {
            queue.push(("cargo", cargo::run_task));
        } else {
            println!(
                "{}",
                "[tk] cargo(https://doc.rust-lang.org/cargo/) command not available for Cargo.toml"
                    .bold()
                    .red()
            );
        }
    }
    if composer::is_available() {
        if composer::is_command_available() {
            queue.push(("composer", composer::run_task));
        } else {
            println!(
                "{}",
                "[tk] composer(https://getcomposer.org) command not available for composer.json"
                    .bold()
                    .red()
            );
        }
    }
    if bundler::is_available() {
        if bundler::is_command_available() {
            queue.push(("bundle", bundler::run_task));
        } else {
            println!(
                "{}",
                "[tk] bundle(https://bundler.io/) command not available for Gemfile"
                    .bold()
                    .red()
            );
        }
    }
    if golang::is_available() {
        if golang::is_command_available() {
            queue.push(("go", golang::run_task));
        } else {
            println!(
                "{}",
                "[tk] go(https://go.dev/) command not available for go.mod"
                    .bold()
                    .red()
            );
        }
    }
    if cmakeconan::is_available() {
        if cmakeconan::is_command_available() {
            queue.push(("cmake", cmakeconan::run_task));
        } else {
            println!("{}", "[tk] cmake and conan(https://github.com/conan-io/cmake-conan/) command not available for CMakeLists.txt and conanfile.txt".bold().red());
        }
    }
    if meson::is_available() {
        if meson::is_command_available() {
            queue.push(("meson", meson::run_task));
        } else {
            println!(
                "{}",
                "[tk] meson(https://mesonbuild.com) command not available for meson.build"
                    .bold()
                    .red()
            );
        }
    }
    if swift::is_available() {
        if swift::is_command_available() {
            queue.push(("swift", swift::run_task));
        } else {
            println!(
                "{}",
                "[tk] swift(https://www.swift.org/) command not available for Package.swift"
                    .bold()
                    .red()
            );
        }
    }
    if bazel::is_available() {
        if bazel::is_command_available() {
            queue.push(("bazel", bazel::run_task));
        } else {
            println!(
                "{}",
                format!(
                    "[tk] bazel(https://bazel.build/) command not available for {}",
                    bazel::get_build_file()
                )
                .bold()
                .red()
            );
        }
    }
    if poetry::is_available() {
        if poetry::is_command_available() {
            queue.push(("poetry", poetry::run_task));
        } else {
            println!(
                "{}",
                "[tk] poetry(https://python-poetry.org/) command not available for pyproject.toml"
                    .bold()
                    .red()
            );
        }
    }
    if pipenv::is_available() {
        if pipenv::is_command_available() {
            queue.push(("pipenv", pipenv::run_task));
        } else {
            println!(
                "{}",
                "[tk] pipenv(https://pipenv.pypa.io/en/latest/) command not available for Pipfile"
                    .bold()
                    .red()
            );
        }
    }
    if requirements::is_available() {
        if requirements::is_command_available() {
            queue.push(("pip", requirements::run_task));
        } else {
            println!("{}", "[tk] pip(https://pypi.org/project/pip/) command not available for requirements.txt. uv(https://github.com/astral-sh/uv) is used instead if it's installed and .venv exists".bold().red());
        }
    }
    if uv::is_available() {
        if uv::is_command_available() {
            queue.push(("uv", uv::run_task));
        } else {
            println!(
                "{}",
                "[tk] uv(https://github.com/astral-sh/uv) command not available for uv.lock"
                    .bold()
                    .red()
            );
        }
    }
    if lein::is_available() {
        if lein::is_command_available() {
            queue.push(("lein", lein::run_task));
        } else {
            println!(
                "{}",
                "[tk] lein(https://leiningen.org/) command not available for project.clj"
                    .bold()
                    .red()
            );
        }
    }
    if rebar3::is_available() {
        if rebar3::is_command_available() {
            queue.push(("rebar3", rebar3::run_task));
        } else {
            println!(
                "{}",
                "[tk] rebar3(https://rebar3.readme.io/) command not available for rebar.config"
                    .bold()
                    .red()
            );
        }
    }
    if mix::is_available() {
        if mix::is_command_available() {
            queue.push(("mix", mix::run_task));
        } else {
            println!(
                "{}",
                "[tk] mix(https://hexdocs.pm/mix/1.13/Mix.html) command not available for mix.exs"
                    .bold()
                    .red()
            );
        }
    }
    if dart::is_available() {
        if dart::is_command_available() {
            queue.push(("dart", dart::run_task));
        } else {
            println!("{}", "[tk] dart(https://dart.dev/guides/packages) command not available for pubspec.yaml".bold().red());
        }
    }
    if zig::is_available() {
        if zig::is_command_available() {
            queue.push(("zig", zig::run_task));
        } else {
            println!(
                "{}",
                "[tk] zig(https://ziglang.org/) command not available for build.zig"
                    .bold()
                    .red()
            );
        }
    }
    if xmake::is_available() {
        if xmake::is_command_available() {
            queue.push(("xmake", xmake::run_task));
        } else {
            println!(
                "{}",
                "[tk] xmake(https://xmake.io/) command not available for xmake.lua"
                    .bold()
                    .red()
            );
        }
    }
    if queue.is_empty() {
        // no manager found
        println!("{}", "[tk] no available manager detected".bold().red());
        return Ok(vec![]);
    }
    if !runner.is_empty() && !queue.iter().any(|(manager, _)| *manager == runner) {
        return Err(KeeperError::FailedToRunTasks(format!(
            "{} manager not available",
            runner
        ))
        .into_report());
    }
    Ok(queue
        .into_iter()
        .filter(|(manager, _)| runner.is_empty() || *manager == runner)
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
        let listed = get_available_managers();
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
