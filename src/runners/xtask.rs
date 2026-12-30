use crate::command_utils::{capture_command_output, ensure_tasks_listed, run_command, strip_ansi_codes, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::Report;

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("Cargo.toml").exists() && dir.join("xtask").exists())
        .unwrap_or(false)
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let args = ["-q", "xtask", "--help"];
    let output = capture_command_output("cargo", &args)?;
    let tasks = parse_tasks(&String::from_utf8_lossy(&output.stdout), "xtask");
    if tasks.is_empty() && !is_xtask_undefined(&String::from_utf8_lossy(&output.stderr)) {
        ensure_tasks_listed("cargo", &args, &output)?;
    }
    Ok(tasks)
}

/// Whether `cargo xtask` doesn't exist, so the directory `xtask` has no tasks for tk, and it's not a failure.
///
/// Only cargo knows it: the alias can be in `.cargo/config.toml` of any parent directory, `$CARGO_HOME/config.toml` or
/// `CARGO_ALIAS_XTASK`, and `cargo-xtask` in PATH works without any alias.
fn is_xtask_undefined(stderr: &str) -> bool {
    // `subcommand` is from old versions of cargo
    strip_ansi_codes(stderr)
        .lines()
        .any(|line| matches!(line.trim_end(), "error: no such command: `xtask`" | "error: no such subcommand: `xtask`"))
}

/// Parse tasks from the usage, one per line with indentation: `  build  Build it` or `  build - Build it`.
///
/// If the usage has sections of commands, such as `Commands:` of clap and `Available Commands:` of cobra, only they
/// are parsed. Otherwise all indented lines are tasks, except options.
pub fn parse_tasks(usage: &str, runner: &str) -> Vec<Task> {
    parse_command_sections(usage)
        .unwrap_or_else(|| usage.lines().filter(|line| line.starts_with("  ")).collect())
        .into_iter()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('-'))
        .map(|line| {
            let (name, description) = line.split_once(' ').unwrap_or((line, ""));
            let description = description.trim();
            task!(name, runner, description.strip_prefix('-').unwrap_or(description).trim())
        })
        .collect()
}

/// Lines of all sections of commands, or `None` if there is no such section. A line with more indentation than the
/// first one of the section continues the description of the previous line.
fn parse_command_sections(usage: &str) -> Option<Vec<&str>> {
    let mut commands = None;
    let mut in_section = false;
    let mut section_indent = None;
    for line in usage.lines().filter(|line| !line.trim().is_empty()) {
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            // `Commands:`, `SUBCOMMANDS:` or `Available Commands:`
            in_section = line.trim_end().to_lowercase().ends_with("commands:");
            section_indent = None;
            if in_section {
                commands.get_or_insert_with(Vec::new);
            }
        } else if in_section && indent <= *section_indent.get_or_insert(indent) {
            commands.get_or_insert_with(Vec::new).push(line);
        }
    }
    commands
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.push("-q");
    args.push("xtask");
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command("cargo", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(usage: &str) -> Vec<(String, String)> {
        parse_tasks(usage, "xtask").into_iter().map(|task| (task.name, task.description)).collect()
    }

    fn pairs(tasks: &[(&str, &str)]) -> Vec<(String, String)> {
        tasks.iter().map(|(name, description)| (name.to_string(), description.to_string())).collect()
    }

    /// Usage of clap 4, including a wrapped description
    #[test]
    fn test_parse_clap() {
        let usage = "Automation of the project

Usage: xtask [OPTIONS] <COMMAND>

Commands:
  dist       Build the application
  gen-docs   Generate documents of all crates, and
             publish them
  lint
  help       Print this message or the help of the given subcommand(s)

Options:
  -v, --verbose  Print more
  -h, --help     Print help
  -V, --version  Print version
";
        let expected = pairs(&[
            ("dist", "Build the application"),
            ("gen-docs", "Generate documents of all crates, and"),
            ("lint", ""),
            ("help", "Print this message or the help of the given subcommand(s)"),
        ]);
        assert_eq!(parse(usage), expected);
        assert_eq!(parse(&usage.replace('\n', "\r\n")), expected);
        // clap 3
        assert_eq!(parse("USAGE:\n    xtask\n\nSUBCOMMANDS:\n    dist    Build it\n"), pairs(&[("dist", "Build it")]));
    }

    /// Usage of cobra with groups of commands
    #[test]
    fn test_parse_cobra() {
        let usage = "Usage:
  xtask [command]

Build Commands:
  dist        Build the application

Additional Commands:
  help        Help about any command

Flags:
  -h, --help   help for xtask

Use \"xtask [command] --help\" for more information about a command.
";
        assert_eq!(parse(usage), pairs(&[("dist", "Build the application"), ("help", "Help about any command")]));
    }

    #[test]
    fn test_is_xtask_undefined() {
        let help = "\n\nhelp: a command with a similar name exists: `test`\n";
        assert!(is_xtask_undefined(&format!("error: no such command: `xtask`{help}")));
        assert!(is_xtask_undefined(&format!("\x1b[1m\x1b[91merror\x1b[0m: no such command: `xtask`\r{help}")));
        assert!(is_xtask_undefined("error: no such subcommand: `xtask`\n"));
        // the alias is wrong, or the crate can't be compiled
        assert!(!is_xtask_undefined("error: no such command: `rnu`\n"));
        assert!(!is_xtask_undefined("error: could not compile `xtask` (bin \"xtask\") due to 1 previous error\n"));
        assert!(!is_xtask_undefined(""));
    }

    #[test]
    fn test_parse_without_commands() {
        // https://github.com/linux-china/xtask-demo
        let usage = "Tasks:\n  hello - hello task\n  dist - builds application and man pages\n";
        assert_eq!(parse(usage), pairs(&[("hello", "hello task"), ("dist", "builds application and man pages")]));
        assert_eq!(parse("Tasks:\n  hello\n\nOptions:\n  -h, --help  Print help\n  --quiet\n"), pairs(&[("hello", "")]));
        assert!(parse("Usage: xtask\n\nOptions:\n  -h, --help  Print help\n").is_empty());
        assert!(parse("Commands:\n\nOptions:\n  -h, --help  Print help\n").is_empty());
    }
}
