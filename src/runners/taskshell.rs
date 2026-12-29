use crate::command_utils::{capture_command_output, run_command, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{Report, ResultExt};

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("task.sh").exists())
        .unwrap_or(false)
}

/// The help text is printed by `./task.sh` without arguments. The script is not executed if it never
/// prints `commands:`, because it may do anything without arguments, such as a deployment.
pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let script = std::fs::read("./task.sh").change_context(KeeperError::InvalidTaskShell)?;
    if !declares_commands(&String::from_utf8_lossy(&script)) {
        return Ok(vec![]);
    }
    capture_command_output("./task.sh", &[])
        .map(|output| parse_tasks(&String::from_utf8_lossy(&output.stdout)))
}

/// Check if the script has `commands:` outside of comment lines.
fn declares_commands(script: &str) -> bool {
    script
        .lines()
        .any(|line| !line.trim_start().starts_with('#') && line.contains("commands:"))
}

/// Parse task names from the help text: `commands: start, stop` or `commands: start stop`.
fn parse_tasks(help_text: &str) -> Vec<Task> {
    help_text
        .lines()
        .filter_map(|line| line.strip_prefix("commands:"))
        .flat_map(|names| names.split(|c: char| c == ',' || c.is_whitespace()))
        .filter(|name| !name.is_empty())
        .map(|name| task!(name, "shell"))
        .collect()
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command("./task.sh", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_parse_tasks() {
        let names = |text: &str| -> Vec<String> {
            parse_tasks(text).into_iter().map(|task| task.name).collect()
        };
        assert_eq!(names("task <command>\n\ncommands: start, stop\n"), ["start", "stop"]);
        assert_eq!(names("commands: start stop"), ["start", "stop"]);
        assert_eq!(names("commands:start,stop ,\tdb:migrate,\r\n"), ["start", "stop", "db:migrate"]);
        assert!(names("commands:\n").is_empty());
        assert!(names("usage: start, stop\n").is_empty());
    }

    #[test]
    fn test_declares_commands() {
        for script in [
            include_str!("../templates/task.sh"),
            "echo \"commands: start, stop\"",
            "#!/bin/sh\r\n  echo 'commands: start' # help\r\n",
            "cat <<EOF\ncommands: start stop\nEOF\n",
            "printf 'usage\\ncommands: %s\\n' \"$names\"",
        ] {
            assert!(declares_commands(script), "{script}");
        }
        for script in [
            "",
            "#!/bin/bash\n./deploy.sh production\n",
            "#!/bin/bash\n# commands: start, stop\n  # commands: start\n./deploy.sh\n",
            "echo \"Commands: start\"",
        ] {
            assert!(!declares_commands(script), "{script}");
        }
    }

    /// Tasks and env vars of the template for `tk --init shell`.
    #[test]
    #[cfg(unix)]
    fn test_template() {
        let run = |env_text: &str, args: &[&str]| {
            let dir = tempfile::tempdir().unwrap();
            // print env vars from the `start` task
            let script = include_str!("../templates/task.sh")
                .replace("echo \"starting...\"", "sh -c 'echo \"[$TK_SH_A][$TK_SH_B]\"'");
            std::fs::write(dir.path().join("task.sh"), script).unwrap();
            std::fs::write(dir.path().join(".env"), env_text).unwrap();
            let output = std::process::Command::new("bash")
                .arg("task.sh")
                .args(args)
                .env("TK_SH_A", "from tk")
                .current_dir(dir.path())
                .output()
                .unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        for env_text in ["", "# comment only\n", "TK_SH_A=1\nTK_SH_B=2\n"] {
            let names: Vec<String> = parse_tasks(&run(env_text, &[])).into_iter().map(|task| task.name).collect();
            assert_eq!(names, ["start", "stop"], "{env_text}");
        }
        // variables that are already set are not overwritten
        assert_eq!(run("TK_SH_A=1\nTK_SH_B=2\n", &["start"]), "[from tk][2]\n");
        assert_eq!(run("# comment\nTK_SH_B=\"x  #y\" # z\n", &["start"]), "[from tk][x  #y]\n");
        assert_eq!(run("# comment\n\nTK_SH_B='$b'", &["start"]), "[from tk][$b]\n");
        // values decrypted by tk are not overwritten by the encrypted ones
        for env_text in ["TK_SH_A=encrypted:BAHd==\n", "# comment\nTK_SH_B=2\nTK_SH_A=\"encrypted:BAHd==\"\n"] {
            assert_eq!(run(env_text, &["start"]), "[from tk][]\n", "{env_text}");
        }
        assert_eq!(run("# TK_SH_A=encrypted:BAHd==\nTK_SH_B=2\n", &["start"]), "[from tk][2]\n");
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("start", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
