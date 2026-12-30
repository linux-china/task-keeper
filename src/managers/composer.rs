use crate::command_utils::{run_command_line_with_args, CommandOutput};
use crate::common::parse_composer_json;
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use std::env::current_dir;
use which::which;

pub fn is_available() -> bool {
    current_dir()
        .map(|dir| dir.join("composer.json").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("composer").is_ok()
}

/// Tasks which are available only if `composer.json` has the script. A missing script fails, and other package
/// managers are not executed after that. Composer has no build artifacts to clean, and `composer clear-cache` is for
/// the cache shared by all projects of the user.
const SCRIPT_TASKS: &[&str] = &["build", "start", "test", "doc", "clean"];

pub fn get_task_command_map() -> HashMap<String, String> {
    let scripts = parse_composer_json().unwrap_or_default().scripts.unwrap_or_default();
    let mut task_command_map = HashMap::new();
    task_command_map.insert("install".to_string(), "composer install".to_string());
    task_command_map.insert(
        "compile".to_string(),
        "composer check-platform-reqs".to_string(),
    );
    for task in SCRIPT_TASKS {
        if scripts.contains_key(*task) {
            task_command_map.insert(task.to_string(), format!("composer run-script {}", task));
        }
    }
    // laravel
    if current_dir()
        .map(|dir| dir.join("artisan").exists())
        .unwrap_or(false)
    {
        task_command_map.insert("start".to_string(), "php artisan serve".to_string());
    } else if current_dir()
        .map(|dir| dir.join("spark").exists())
        .unwrap_or(false)
    {
        // CodeIgniter4
        task_command_map.insert("start".to_string(), "php spark serve".to_string());
    }
    task_command_map.insert("deps".to_string(), "composer show --tree".to_string());
    task_command_map.insert("outdated".to_string(), "composer outdated".to_string());
    task_command_map.insert("update".to_string(), "composer update".to_string());
    task_command_map.insert("sbom".to_string(), "composer CycloneDX:make-sbom --output-format=json --output-file=application.cdx.json".to_string());
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if let Some(command_line) = get_task_command_map().get(task) {
        run_command_line_with_args(command_line, &place_args(command_line, args), verbose)
    } else {
        Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "composer".to_string()
        ).into_report())
    }
}

/// Composer takes options after `composer run-script <script>` as its own, and fails if they are unknown.
fn place_args<'a>(command_line: &str, args: &[&'a str]) -> Vec<&'a str> {
    if !args.is_empty() && command_line.starts_with("composer run-script ") {
        return [&["--"], args].concat();
    }
    args.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_place_args() {
        assert_eq!(
            place_args("composer run-script test", &["--filter=Foo"]),
            ["--", "--filter=Foo"]
        );
        assert!(place_args("composer run-script test", &[]).is_empty());
        assert_eq!(place_args("composer update", &["--no-dev"]), ["--no-dev"]);
        assert_eq!(place_args("php artisan serve", &["--port=80"]), ["--port=80"]);
    }
}
