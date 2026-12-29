use crate::command_utils::{run_command_line_with_args, CommandOutput};
use crate::common::{get_npm_command, parse_package_json};
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use which::which;

/// Update all packages within the version ranges of package.json, like `npm update`.
/// `yarn up` updates nothing without a pattern, and `yarn up "*"` ignores the version ranges.
const YARN_UP_ALL: &str = "yarn up -R \"*\"";

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("package.json").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    let package_json = parse_package_json().unwrap_or_default();
    let package_manager = get_npm_command(&package_json);
    which(package_manager).is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let package_json = parse_package_json().unwrap_or_default();
    let package_manager_raw = package_json
        .package_manager
        .clone()
        .unwrap_or_default();
    let package_manager = get_npm_command(&package_json);
    let scripts = &package_json.scripts.unwrap_or_else(|| HashMap::new());
    let mut task_command_map = HashMap::new();
    task_command_map.insert(
        "install".to_string(),
        format!("{} install", package_manager),
    );
    if scripts.contains_key("compile") {
        task_command_map.insert(
            "compile".to_string(),
            format!("{} run compile", package_manager),
        );
    }
    if scripts.contains_key("build") {
        task_command_map.insert(
            "build".to_string(),
            format!("{} run build", package_manager),
        );
    }
    if scripts.contains_key("start") {
        task_command_map.insert(
            "start".to_string(),
            format!("{} run start", package_manager),
        );
    }
    if scripts.contains_key("test") {
        task_command_map.insert("test".to_string(), format!("{} run test", package_manager));
    }
    if scripts.contains_key("doc") {
        task_command_map.insert("doc".to_string(), format!("{} run doc", package_manager));
    }
    if scripts.contains_key("clean") {
        task_command_map.insert(
            "clean".to_string(),
            format!("{} run clean", package_manager),
        );
    }
    if package_manager == "bun" {
        task_command_map.insert("deps".to_string(), format!("bun pm ls"));
        task_command_map.insert("outdated".to_string(), "bun outdated".to_string());
    } else {
        task_command_map.insert("deps".to_string(), format!("{} list", package_manager));
        task_command_map.insert(
            "outdated".to_string(),
            format!("{} outdated", package_manager),
        );
    }
    task_command_map.insert("update".to_string(), format!("{} update", package_manager));

    if package_manager == "yarn" {
        let yarn_lock = std::fs::read_to_string("yarn.lock").unwrap_or_default();
        let major_version = get_yarn_major_version(&package_manager_raw, &yarn_lock);
        if major_version < 2 {
            task_command_map.insert("update".to_string(), "yarn upgrade".to_string());
        } else {
            task_command_map.insert("deps".to_string(), "yarn info --dependents".to_string());
            task_command_map.insert(
                "outdated".to_string(),
                "yarn upgrade-interactive".to_string(),
            );
            // Yarn 2 has no `-R`
            let update = if major_version == 2 { "yarn up" } else { YARN_UP_ALL };
            task_command_map.insert("update".to_string(), update.to_string());
        }
    } else if package_manager == "npm" {
        if which::which("npm-check").is_ok() {
            task_command_map.insert("outdated".to_string(), "npm-check -u".to_string());
        }
    }
    task_command_map.insert("sbom".to_string(), "npx @cyclonedx/cyclonedx-npm -o application.cdx.json".to_string());
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if let Some(command_line) = get_task_command_map().get(task) {
        let (command_line, args) = place_args(command_line, args);
        run_command_line_with_args(command_line, &args, verbose)
    } else {
        Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "npm".to_string()
        ).into_report())
    }
}

/// Major version of Yarn from `packageManager`, such as `yarn@4.9.2`. If it has no version, the lock file
/// tells Yarn 1 from the later ones, whose commands are different.
fn get_yarn_major_version(package_manager: &str, yarn_lock: &str) -> u32 {
    package_manager
        .strip_prefix("yarn@")
        .and_then(|version| version.split('.').next())
        .and_then(|major| major.parse().ok())
        .unwrap_or_else(|| {
            if yarn_lock.lines().any(|line| line.starts_with("__metadata:")) {
                4
            } else {
                1
            }
        })
}

fn place_args<'a>(command_line: &'a str, args: &[&'a str]) -> (&'a str, Vec<&'a str>) {
    // npm takes options after `npm run <script>` as its own, unlike pnpm, yarn and bun
    if !args.is_empty() && command_line.starts_with("npm run ") {
        return (command_line, [&["--"], args].concat());
    }
    // update the given packages only, and `-R` doesn't accept versions, such as `react@18`
    if command_line == YARN_UP_ALL && args.iter().any(|arg| !arg.starts_with('-')) {
        return ("yarn up", args.to_vec());
    }
    (command_line, args.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_yarn_major_version() {
        let classic_lock = "# yarn lockfile v1\n\n\nms@2.0.0:\n  version \"2.0.0\"\n";
        let berry_lock = "# This file is generated\n\n__metadata:\n  version: 8\n";
        assert_eq!(get_yarn_major_version("yarn@1.22.22", ""), 1);
        assert_eq!(get_yarn_major_version("yarn@3.8.7+sha256.abc", ""), 3);
        assert_eq!(get_yarn_major_version("yarn@4.9.2", classic_lock), 4);
        assert_eq!(get_yarn_major_version("yarn@10.0.0", ""), 10);
        // no version in package.json
        assert_eq!(get_yarn_major_version("", classic_lock), 1);
        assert_eq!(get_yarn_major_version("", berry_lock), 4);
        assert_eq!(get_yarn_major_version("yarn", berry_lock), 4);
        assert_eq!(get_yarn_major_version("", ""), 1);
    }

    #[test]
    fn test_place_args() {
        assert_eq!(
            place_args("npm run test", &["--watch"]),
            ("npm run test", vec!["--", "--watch"])
        );
        assert_eq!(place_args("npm run test", &[]), ("npm run test", vec![]));
        assert_eq!(
            place_args("yarn run test", &["--watch"]),
            ("yarn run test", vec!["--watch"])
        );
        assert_eq!(place_args(YARN_UP_ALL, &[]), (YARN_UP_ALL, vec![]));
        assert_eq!(
            place_args(YARN_UP_ALL, &["--mode=skip-build"]),
            (YARN_UP_ALL, vec!["--mode=skip-build"])
        );
        assert_eq!(
            place_args(YARN_UP_ALL, &["react@18"]),
            ("yarn up", vec!["react@18"])
        );
    }
}
