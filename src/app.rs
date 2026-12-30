//! clap App for command cli
use clap::{Command, Arg, ArgAction, ArgMatches};

/// version from Cargo.toml, so `tk --version` is always in sync with the release
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn build_app() -> Command {
    Command::new("tk")
        .version(VERSION)
        .about("Task Keeper")
        .trailing_var_arg(true)
        .arg(
            Arg::new("verbose")
                .long("verbose")
                .short('v')
                .action(ArgAction::SetTrue)
                .help("Verbose output")
                .required(false),
        )
        .arg(
            Arg::new("summary")
                .long("summary")
                .action(ArgAction::SetTrue)
                .help("List names of available tasks")
                .required(false),
        )
        .arg(
            Arg::new("doctor")
                .long("doctor")
                .action(ArgAction::SetTrue)
                .help("Check your system for potential problems to run tasks, and exit with 1 if there is any")
                .required(false),
        )
        .arg(
            Arg::new("no-dotenv")
                .long("no-dotenv")
                .action(ArgAction::SetTrue)
                .help("Disable to load .env file")
                .required(false),
        )
        .arg(
            Arg::new("init")
                .long("init")
                .num_args(1)
                .value_parser(["shell", "make", "jbang", "just","vscode","pipenv","deno","argc","nur"])
                .help("Create a new task file by runner name")
                .required(false),
        )
        .arg(
            Arg::new("list")
                .long("list")
                .short('l')
                .action(ArgAction::SetTrue)
                .help("List all tasks")
                .required(false),
        )
        .arg(
            Arg::new("json")
                .long("json")
                .action(ArgAction::SetTrue)
                .requires("list")
                .help("Output task list as JSON, used with --list")
                .required(false),
        )
        .arg(
            Arg::new("runner")
                .long("runner")
                .short('r')
                .num_args(1)
                .help("Task Runner")
                .required(false),
        )
        .arg(
            Arg::new("from")
                .long("from")
                .num_args(1)
                .hide(true)
                .help("Source Runner")
                .required(false),
        )
        .arg(
            Arg::new("to")
                .long("to")
                .num_args(1)
                .hide(true)
                .help("Target Runner")
                .required(false),
        )
        .arg(Arg::new("tasks")
                 .required(false)
                 .help("Run task")
                 .index(1)
                 .num_args(1..),
        )
}

/// Command line to execute directly, such as `tk -v -- echo hi`, or `None` if tasks should be run.
///
/// clap removes the `--` that ends the options of tk, and keeps the one after task names, such as
/// `tk build -- --release`. Values of `tasks` are always the last arguments, so it's a command line
/// only if the argument before them is `--`.
///
/// With `--runner`, names after `--` are still tasks of the runner: `tk -r make -- hello`.
pub fn get_direct_command<'a>(matches: &'a ArgMatches, argv: &[String]) -> Option<Vec<&'a str>> {
    if matches.contains_id("runner") {
        return None;
    }
    let command_and_args: Vec<&str> = matches.get_many::<String>("tasks")?.map(|s| s.as_str()).collect();
    let separator_index = argv.len().checked_sub(command_and_args.len() + 1)?;
    (argv[separator_index] == "--").then_some(command_and_args)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `argv` without the program name
    fn direct_command(argv: &[&str]) -> Option<Vec<String>> {
        let argv: Vec<String> = argv.iter().map(|arg| arg.to_string()).collect();
        let matches = build_app()
            .no_binary_name(true)
            .try_get_matches_from(&argv)
            .unwrap();
        get_direct_command(&matches, &argv)
            .map(|command| command.into_iter().map(|arg| arg.to_string()).collect())
    }

    #[test]
    fn test_direct_command() {
        let echo = Some(vec!["echo".to_owned(), "hi".to_owned()]);
        assert_eq!(direct_command(&["--", "echo", "hi"]), echo);
        assert_eq!(direct_command(&["-v", "--", "echo", "hi"]), echo);
        assert_eq!(direct_command(&["--no-dotenv", "--", "echo", "hi"]), echo);
        assert_eq!(direct_command(&["--no-dotenv", "-v", "--", "echo", "hi"]), echo);
        // options and `--` after the command belong to the command
        assert_eq!(
            direct_command(&["-v", "--", "npm", "run", "-v", "--", "--name"]).unwrap(),
            ["npm", "run", "-v", "--", "--name"]
        );
    }

    #[test]
    fn test_tasks_are_not_direct_command() {
        assert_eq!(direct_command(&[]), None);
        assert_eq!(direct_command(&["-v", "--"]), None);
        assert_eq!(direct_command(&["build"]), None);
        assert_eq!(direct_command(&["-v", "build"]), None);
        assert_eq!(direct_command(&["build", "--", "--release"]), None);
        assert_eq!(direct_command(&["-v", "build", "-n", "x", "--", "--release"]), None);
        assert_eq!(direct_command(&["-r", "make", "--", "hello"]), None);
        assert_eq!(direct_command(&["--runner=make", "--", "hello"]), None);
    }
}
