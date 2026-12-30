use crate::command_utils::{run_command_line_with_args, CommandOutput};
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use std::path::Path;
use which::which;

/// Files of a repository root, followed by those of a package. `WORKSPACE` is no longer supported since Bazel 9.
const BUILD_FILES: &[&str] = &[
    "MODULE.bazel",
    "REPO.bazel",
    "WORKSPACE.bazel",
    "WORKSPACE",
    "BUILD.bazel",
    "BUILD",
];

/// Options of `bazel build` and `bazel test` whose value is a label, so it's not a target to build, such as
/// `--platforms //platforms:linux`. They are from `bazel help test --long` of Bazel 9.4.
const LABEL_OPTIONS: &[&str] = &[
    "android_platforms", "aspects", "coverage_output_generator", "coverage_report_generator", "coverage_support",
    "cs_fdo_profile", "custom_malloc", "exec_aspects", "experimental_action_listener", "extra_execution_platforms",
    "extra_toolchains", "fdo_prefetch_hints", "fdo_profile", "grte_top", "host_grte_top", "host_java_launcher",
    "host_platform", "java_launcher", "legacy_main_dex_list_generator", "memprof_profile", "optimizing_dexer",
    "platforms", "plugin", "proguard_top", "propeller_optimize", "proto_compiler", "proto_profile_path",
    "proto_toolchain_for_cc", "proto_toolchain_for_j2objc", "proto_toolchain_for_java",
    "proto_toolchain_for_javalite", "python_native_rules_allowlist", "run_under", "target_environment",
    "xbinary_fdo", "xcode_version_config",
];

pub fn is_available() -> bool {
    find_build_file(Path::new(".")).is_some()
}

/// The file by which the project is detected
pub fn get_build_file() -> &'static str {
    find_build_file(Path::new(".")).unwrap_or(BUILD_FILES[0])
}

/// `build` is often a directory, which is the same as `BUILD` on macOS and Windows.
fn find_build_file(dir: &Path) -> Option<&'static str> {
    BUILD_FILES.iter().copied().find(|file| dir.join(file).is_file())
}

pub fn is_command_available() -> bool {
    which("bazel").is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    task_command_map.insert("install".to_string(), "bazel fetch //...".to_string());
    task_command_map.insert("build".to_string(), "bazel build //...".to_string());
    task_command_map.insert(
        "deps".to_string(),
        // single quotes are not quotes on Windows
        "bazel query --notool_deps --noimplicit_deps \"deps(//...)\"".to_string(),
    );
    task_command_map.insert("clean".to_string(), "bazel clean".to_string());
    task_command_map.insert("test".to_string(), "bazel test //...".to_string());
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if let Some(command_line) = get_task_command_map().get(task) {
        run_command_line_with_args(place_args(command_line, args), args, verbose)
    } else {
        Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "bazel".to_string()
        ).into_report())
    }
}

/// All targets are used by default, but only those given by users, such as `bazel test //foo:bar`.
fn place_args<'a>(command_line: &'a str, args: &[&str]) -> &'a str {
    match command_line.strip_suffix(" //...") {
        Some(command) if has_targets(args) => command,
        _ => command_line,
    }
}

/// Whether targets are given in arguments. Bazel has hundreds of options, and their values can be separated by a space,
/// such as `-c opt`, so an argument after an option is a target only if it looks like one. If it's wrong, all targets
/// are built. Otherwise nothing would be built, and Bazel exits with 0.
fn has_targets(args: &[&str]) -> bool {
    let mut previous = "";
    for (index, arg) in args.iter().enumerate() {
        if *arg == "--" {
            // the rest are targets, and `-//foo:bar` is excluded from the others
            return args[index + 1..].iter().any(|target| !target.starts_with('-'));
        }
        if !arg.starts_with('-') && !is_option_value(previous, arg) {
            return true;
        }
        previous = arg;
    }
    false
}

/// Whether the argument is the value of the option before it
fn is_option_value(option: &str, arg: &str) -> bool {
    // `-k` is `--keep_going`, and `-s` is `--subcommands`
    if !option.starts_with('-') || option.contains('=') || matches!(option, "-k" | "-s") {
        return false;
    }
    let is_label = arg.starts_with("//") || arg.starts_with(['@', ':']) || arg.ends_with("/...");
    !is_label || option.strip_prefix("--").is_some_and(|name| LABEL_OPTIONS.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_place_args() {
        for (args, all_targets) in [
            (&[][..], true),
            (&["-c", "opt"], true),
            (&["-k", "--config", "ci", "--jobs=4"], true),
            (&["--test_filter", "Foo.*:Bar.*"], true),
            (&["--test_arg=//foo"], true),
            (&["--platforms", "//platforms:linux"], true),
            (&["--extra_toolchains", "@llvm//:all", "-k"], true),
            (&["--", "-//foo:bar"], true),
            (&["//foo:bar"], false),
            (&["//foo:bar", "-c", "opt"], false),
            (&["-c", "opt", "//foo:bar"], false),
            (&["-c", "opt", "foo:bar"], false),
            (&[":bar"], false),
            (&["foo"], false),
            (&["foo/..."], false),
            (&["@repo//foo:bar"], false),
            (&["--nocache_test_results", "//foo:bar"], false),
            (&["--nocache_test_results", "foo/..."], false),
            (&["--test_output=all", "foo:bar"], false),
            (&["-k", "foo:bar"], false),
            (&["--platforms", "//platforms:linux", "//foo:bar"], false),
            (&["--platforms=//platforms:linux", "//foo:bar"], false),
            (&["--", "//foo/...", "-//foo:bar"], false),
            (&["-k", "--", "foo"], false),
        ] {
            for command in ["bazel build", "bazel test", "bazel fetch"] {
                let command_line = format!("{command} //...");
                let expected = if all_targets { &command_line } else { command };
                assert_eq!(place_args(&command_line, args), expected, "{args:?}");
            }
        }
        for task in ["clean", "deps"] {
            let command_line = &get_task_command_map()[task];
            assert_eq!(place_args(command_line, &["//foo:bar"]), command_line);
        }
    }

    #[test]
    fn test_find_build_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_build_file(dir.path()), None);
        for file in BUILD_FILES {
            let path = dir.path().join(file);
            std::fs::create_dir(&path).unwrap();
            assert_eq!(find_build_file(dir.path()), None, "directory {}", file);
            std::fs::remove_dir(&path).unwrap();
            std::fs::write(&path, "").unwrap();
            assert_eq!(find_build_file(dir.path()), Some(*file));
            std::fs::remove_file(&path).unwrap();
        }
        // a repository root is also a package usually
        for file in ["BUILD.bazel", "MODULE.bazel"] {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        assert_eq!(find_build_file(dir.path()), Some("MODULE.bazel"));
    }
}
