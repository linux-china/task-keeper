use anyhow::{Context, bail};
use clap::{Arg, ArgAction, ArgMatches, Command};
use clap_complete::Shell;
use colored::Colorize;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

mod dotenv;

/// version from Cargo.toml, same as tk because sq is released with task-keeper
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const SUB_COMMANDS: [&str; 5] = ["list", "add", "edit", "completion", "help"];

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JustfileJson {
    pub recipes: HashMap<String, JustRecipe>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JustRecipe {
    pub name: String,
    pub doc: Option<String>,
}

fn main() {
    let args = Vec::from_iter(std::env::args());
    if args.len() >= 2 {
        let arg_1 = args[1].as_str();
        if !arg_1.starts_with("-") && !SUB_COMMANDS.contains(&arg_1) {
            let args = args.iter().map(|v| v.as_ref()).collect::<Vec<_>>();
            run_snippet(&args);
            return;
        }
    }
    // snippets are not affected, because just handles closed pipes by itself
    restore_default_sigpipe();
    let app = build_sq_app();
    let matches = app.get_matches();
    match matches.subcommand() {
        Some(("list", _)) => {
            list_snippets();
        }
        Some(("add", add_matches)) => {
            if let Err(e) = add_snippet(add_matches) {
                eprintln!("{} {:#}", "error:".bold().red(), e);
                std::process::exit(1);
            }
        }
        Some(("edit", edit_matches)) => {
            if let Err(e) = edit_snippet(edit_matches) {
                eprintln!("{} {:#}", "error:".bold().red(), e);
                std::process::exit(1);
            }
        }
        Some(("completion", completion_matches)) => {
            complete_shell(completion_matches);
        }
        // clap exits if the sub command is missing or unknown
        _ => unreachable!("sub command is required"),
    }
}

/// Rust ignores SIGPIPE, so `println!` panics if the reader exits early, such as `sq completion zsh | head -1`.
/// With the default action, sq is terminated silently like other Unix tools.
fn restore_default_sigpipe() {
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

fn get_snippets_file() -> PathBuf {
    let tk_home = dirs::home_dir().unwrap().join(".tk");
    let snippets_file_path = tk_home.join("snippets.just");
    if !snippets_file_path.exists() {
        if !tk_home.exists() {
            std::fs::create_dir_all(tk_home).unwrap();
        }
        std::fs::write(
            &snippets_file_path,
            include_bytes!("templates/just/snippets.just"),
        )
        .unwrap();
    }
    snippets_file_path
}

pub fn run_snippet(args: &[&str]) {
    dotenv::load_env(&[]);
    let snippet_file = get_snippets_file();
    let just_args = build_run_args(snippet_file.to_str().unwrap(), &args[1..]);
    unsafe {
        std::env::set_var("JUST_UNSTABLE", "1");
    }
    if let Err(code) = just::run(just_args.iter()) {
        std::process::exit(code);
    }
}

/// just runs recipes in the directory of the justfile by default, which is `~/.tk` for snippets,
/// so the current directory is passed as the working directory.
fn build_run_args<'a>(snippet_file: &'a str, args: &[&'a str]) -> Vec<&'a str> {
    let mut just_args = vec!["just", "-f", snippet_file, "-d", "."];
    just_args.extend(args);
    just_args
}

fn list_snippets() {
    let snippet_file = get_snippets_file();
    // unstable features are enabled as in `run_snippet`, otherwise snippets that can be executed are not listed
    let just_args = vec!["just", "--unstable", "-f", snippet_file.to_str().unwrap(), "--list"];
    if let Err(code) = just::run(just_args.iter()) {
        std::process::exit(code);
    }
}

fn add_snippet(matches: &ArgMatches) -> anyhow::Result<()> {
    let snippets_file_path = get_snippets_file();
    let snippets = load_snippets(&snippets_file_path)
        .with_context(|| format!("failed to load {}", snippets_file_path.display()))?;
    // read cli
    let cli = read_input("Cli: ")?.unwrap_or_default();
    if cli.is_empty() {
        bail!("command is empty, and no snippet is added");
    }
    // read name
    let mut name_arg = matches.get_one::<String>("name").cloned();
    let name = loop {
        let name = match name_arg.take() {
            Some(name) => name,
            None => read_input("Name: ")?.context("name is missing, and no snippet is added")?,
        };
        match check_snippet_name(&name, &snippets) {
            Ok(()) => break name,
            Err(e) if io::stdin().is_terminal() => {
                println!("{}", format!("{}, please input another name", e).red());
            }
            // the next line of piped input is the description instead of another name
            Err(e) => return Err(e),
        }
    };
    // read description
    let description = read_input("Description: ")?.unwrap_or_default();
    // append to snippets file
    append_snippet(
        &snippets_file_path,
        &format_snippet(&name, &description, &cli),
    )
    .with_context(|| format!("failed to add {}", name))?;
    println!("{} added successfully", name);
    Ok(())
}

/// Read a trimmed line from stdin, and `None` means end of input
fn read_input(prompt: &str) -> io::Result<Option<String>> {
    print!("{}", prompt.bold());
    io::stdout().flush()?;
    let mut line = String::new();
    let size = io::stdin().read_line(&mut line)?;
    Ok((size > 0).then(|| line.trim().to_owned()))
}

fn check_snippet_name(name: &str, snippets: &JustfileJson) -> anyhow::Result<()> {
    if name.is_empty() {
        bail!("Snippet name is empty");
    }
    let name_pattern = regex::Regex::new("^[a-zA-Z_][a-zA-Z0-9_-]*$").unwrap();
    if !name_pattern.is_match(name) {
        bail!(
            "Snippet name `{}` is invalid: only letters, digits, `_` and `-` are allowed, and it can't start with a digit or `-`",
            name
        );
    }
    if SUB_COMMANDS.contains(&name) {
        bail!("`{}` is a sub command of sq", name);
    }
    if snippets.recipes.contains_key(name) {
        bail!("Snippet of {} exists already", name);
    }
    Ok(())
}

/// The command is saved literally, so `{{` is escaped as `{{{{` to avoid just interpolation
fn format_snippet(name: &str, description: &str, cli: &str) -> String {
    format!(
        "\n# {}\n{}:\n  {}\n",
        description,
        name,
        cli.replace("{{", "{{{{")
    )
}

/// Parse snippets file by just, and syntax errors are returned as error
fn load_snippets(snippets_file_path: &Path) -> anyhow::Result<JustfileJson> {
    let output = capture_command_output(
        "just",
        &[
            "--unstable",
            "--dump",
            "--dump-format=json",
            "-f",
            snippets_file_path.to_str().unwrap(),
        ],
    )
    .context("failed to run just, please install it from https://just.systems")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// Append the snippet only if the new content is valid, because one syntax error makes all snippets unavailable
fn append_snippet(snippets_file_path: &Path, snippet: &str) -> anyhow::Result<()> {
    let mut content = std::fs::read(snippets_file_path)?;
    content.extend_from_slice(snippet.as_bytes());
    // in the same directory to resolve relative paths of `import` and `mod`
    let mut new_file = tempfile::Builder::new()
        .prefix(".snippets-")
        .suffix(".just")
        .tempfile_in(snippets_file_path.parent().unwrap())?;
    new_file.write_all(&content)?;
    load_snippets(&new_file.into_temp_path())?;
    // append instead of renaming the new file, because snippets.just may be a symbolic link
    std::fs::OpenOptions::new()
        .append(true)
        .open(snippets_file_path)?
        .write_all(snippet.as_bytes())?;
    Ok(())
}

fn edit_snippet(matches: &ArgMatches) -> anyhow::Result<()> {
    let editor = if matches.get_flag("vscode") {
        vec!["code".to_owned()]
    } else if matches.get_flag("zed") {
        vec!["zed".to_owned()]
    } else {
        get_editor()?
    };
    let snippet_file_path = get_snippets_file();
    let snippets_file = snippet_file_path.to_str().unwrap();
    // line number to navigate
    let line_number = if matches.get_flag("end") {
        count_lines(&snippet_file_path).unwrap()
    } else if let Some(name) = matches.get_one::<String>("name") {
        let justfile = std::fs::read(&snippet_file_path)
            .with_context(|| format!("failed to read {}", snippets_file))?;
        find_recipe_line_number(&String::from_utf8_lossy(&justfile), name)
            .with_context(|| format!("snippet `{}` is not found in {}", name, snippets_file))?
    } else {
        0
    };
    let (editor_name, editor_args) = editor.split_first().context("editor is empty")?;
    let mut args = editor_args.to_vec();
    args.extend(build_location_args(editor_name, snippets_file, line_number));
    run_command(editor_name, &args).with_context(|| format!("failed to run editor `{}`", editor_name))
}

/// Program and arguments of the editor in `EDITOR`, or nvim, vim or vi if it's not set
fn get_editor() -> anyhow::Result<Vec<String>> {
    match std::env::var("EDITOR") {
        Ok(editor) if !editor.trim().is_empty() => {
            parse_editor(&editor).with_context(|| format!("invalid EDITOR: {}", editor))
        }
        _ => {
            let editor = ["nvim", "vim"]
                .into_iter()
                .find(|name| which::which(name).is_ok())
                .unwrap_or("vi");
            Ok(vec![editor.to_owned()])
        }
    }
}

/// `EDITOR` may have arguments, such as `code --wait`
fn parse_editor(editor: &str) -> Option<Vec<String>> {
    // path of a program that contains spaces, and it's not quoted
    if which::which(editor).is_ok() {
        return Some(vec![editor.to_owned()]);
    }
    let parts = if cfg!(target_os = "windows") {
        // `\` is a path separator instead of an escape character
        windows_args::Args::parse_cmd(editor).collect()
    } else {
        shlex::split(editor)?
    };
    Some(parts).filter(|parts| !parts.is_empty())
}

/// Arguments to open the file, and navigate to the line if the editor is known
fn build_location_args(editor_name: &str, snippets_file: &str, line_number: usize) -> Vec<String> {
    let location = format!("{}:{}", snippets_file, line_number);
    if line_number == 0 {
        vec![snippets_file.to_owned()]
    } else if editor_name == "code" {
        vec!["--goto".to_owned(), location]
    } else if editor_name == "zed" {
        vec![location]
    } else if editor_name.starts_with("vi") || editor_name.ends_with("vim") {
        vec![format!("+{}", line_number), snippets_file.to_owned()]
    } else {
        vec![snippets_file.to_owned()]
    }
}

/// On Windows, `Command::new` only appends `.exe` when searching PATH,
/// so resolve `.cmd`/`.bat` wrappers, such as `code.cmd`, by `which` that honors `PATHEXT`.
fn resolve_program(command_name: &str) -> std::ffi::OsString {
    if cfg!(target_os = "windows") {
        if let Ok(path) = which::which(command_name) {
            return path.into_os_string();
        }
    }
    std::ffi::OsString::from(command_name)
}

fn run_command(command_name: &str, args: &[String]) -> anyhow::Result<()> {
    let mut command = std::process::Command::new(resolve_program(command_name));
    command
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .output()?;
    Ok(())
}

/// Line number of the recipe or alias in the justfile, and the first line is 1.
/// The text is searched instead of being parsed by just, because `sq edit` is also used to fix syntax errors.
fn find_recipe_line_number(justfile: &str, name: &str) -> Option<usize> {
    const NAME: &str = "([a-zA-Z_][a-zA-Z0-9_-]*)";
    // `:` in default values is not the end of parameters, such as `foo sep=":":`, and they may have several lines
    const PARAMETERS: &str = r##"(?:[^:'"`#\n]|\\\r?\n|'[^']*'|"(?:[^"\\]|\\(?s:.))*"|`[^`]*`)*"##;
    // `foo := 1` is a variable, and `set shell := ["sh"]` is not a recipe of `set`
    let definition = regex::Regex::new(&format!(
        r"(?m)^(?:alias[ \t]+{NAME}[ \t]*:=|(?:@[ \t]*)?{NAME}(?:[ \t]{PARAMETERS})?:(?:[^=]|$))"
    ))
    .unwrap();
    // just accepts BOM
    let text = justfile.trim_start_matches('\u{feff}');
    let start = definition
        .captures_iter(text)
        .filter_map(|captures| captures.get(1).or(captures.get(2)))
        .find(|defined_name| defined_name.as_str() == name)?
        .start();
    Some(bytecount::count(&text.as_bytes()[..start], b'\n') + 1)
}

pub fn count_lines<P: AsRef<Path>>(file_path: P) -> Result<usize, std::io::Error> {
    let handle = std::fs::File::open(file_path)?;
    let mut reader = BufReader::with_capacity(1024 * 32, handle);
    let mut count = 0;
    loop {
        let len = {
            let buf = reader.fill_buf()?;
            if buf.is_empty() {
                break;
            }
            count += bytecount::count(&buf, b'\n');
            buf.len()
        };
        reader.consume(len);
    }
    Ok(count)
}

fn complete_shell(matches: &ArgMatches) {
    if matches.get_flag("oh-my-zsh") {
        let seq_plugin_dir = dirs::home_dir()
            .unwrap()
            .join(".oh-my-zsh")
            .join("custom")
            .join("plugins")
            .join("sq");
        if !seq_plugin_dir.exists() {
            std::fs::create_dir_all(&seq_plugin_dir).unwrap();
        }
        let sq_plugin_file = seq_plugin_dir.join("_sq");
        // write completion script to file
        std::fs::write(
            &sq_plugin_file,
            include_bytes!("templates/completion/sq-completion.zsh"),
        )
        .unwrap();
        println!(
            "Completion script has been written to {}",
            sq_plugin_file.to_str().unwrap()
        );
        println!("Please add sq to plugins in your .zshrc file.");
        return;
    }
    let shell = if matches.get_flag("zsh") {
        Some(Shell::Zsh)
    } else {
        matches.get_one::<Shell>("shell").copied()
    };
    match shell {
        // zsh and PowerShell scripts complete snippet names dynamically from snippets.just
        Some(Shell::Zsh) => {
            println!("{}", include_str!("templates/completion/sq-completion.zsh"));
        }
        Some(Shell::PowerShell) => {
            println!("{}", include_str!("templates/completion/sq-completion.ps1"));
        }
        Some(shell) => {
            clap_complete::generate(shell, &mut build_sq_app(), "sq", &mut io::stdout());
        }
        None => {
            println!("Please specify a shell: bash, zsh, fish, powershell, elvish");
        }
    }
}

pub fn capture_command_output(command_name: &str, args: &[&str]) -> io::Result<Output> {
    let mut command = std::process::Command::new(resolve_program(command_name));
    if args.len() > 0 {
        command.args(args);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
}

pub fn build_sq_app() -> Command {
    Command::new("sq")
        .version(VERSION)
        .about("Command-line snippets keeper")
        // display help without arguments, and exit with 2 as other usage errors
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(Command::new("list").about("List cli snippets"))
        .subcommand(
            Command::new("add").about("Add a new snippet").arg(
                Arg::new("name")
                    .help("Snippet name")
                    .num_args(1)
                    .index(1)
                    .required(false),
            ),
        )
        .subcommand(
            Command::new("edit")
                .about("Edit cli snippet")
                .arg(
                    Arg::new("vscode")
                        .long("vscode")
                        .help("Open VS Code to edit snippet")
                        .num_args(0)
                        .action(ArgAction::SetTrue)
                        .required(false),
                )
                .arg(
                    Arg::new("zed")
                        .long("zed")
                        .help("Open Zed to edit snippet")
                        .num_args(0)
                        .action(ArgAction::SetTrue)
                        .required(false),
                )
                .arg(
                    Arg::new("end")
                        .long("end")
                        .help("Open editor and navigate to end and edit snippet")
                        .num_args(0)
                        .action(ArgAction::SetTrue)
                        .required(false),
                )
                .arg(
                    Arg::new("name")
                        .help("Open editor to edit snippet")
                        .num_args(1)
                        .index(1)
                        .required(false),
                ),
        )
        .subcommand(
            Command::new("completion")
                .about("Generate shell completion")
                .arg(
                    Arg::new("shell")
                        .help("Shell type")
                        .num_args(1)
                        .index(1)
                        .value_parser(clap::value_parser!(Shell))
                        .required(false),
                )
                .arg(
                    Arg::new("zsh")
                        .long("zsh")
                        .help("Generation zsh completion")
                        .num_args(0)
                        .action(ArgAction::SetTrue)
                        .required(false),
                )
                .arg(
                    Arg::new("oh-my-zsh")
                        .long("oh-my-zsh")
                        .help("Generation oh-my-zsh completion")
                        .num_args(0)
                        .action(ArgAction::SetTrue)
                        .required(false),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_list_snippets() {
        list_snippets();
    }

    #[test]
    fn test_check_snippet_name() {
        let snippets: JustfileJson =
            serde_json::from_str(r#"{"recipes": {"hello": {"name": "hello", "doc": null}}}"#)
                .unwrap();
        for name in ["dps", "_private", "docker-ps", "Docker_ps2", "import"] {
            assert!(check_snippet_name(name, &snippets).is_ok(), "{}", name);
        }
        for name in [
            "", "foo bar", "a:b", "1st", "-foo", "@foo", "foo\n", "名称", "hello", "list",
        ] {
            assert!(check_snippet_name(name, &snippets).is_err(), "{}", name);
        }
    }

    /// Run an added snippet by the embedded just: the command is executed literally in the current directory
    #[cfg(unix)]
    #[test]
    fn test_run_added_snippet() {
        let dir = tempfile::tempdir().unwrap();
        let snippets_file = dir.path().join("snippets.just");
        let output_file = dir.path().join("output.txt");
        let text = "{{.Names}} {{{x}}} {{{{y}}}} }}";
        let cli = format!("(pwd; echo '{}') > '{}'", text, output_file.display());
        std::fs::write(&snippets_file, format_snippet("demo", "desc", &cli)).unwrap();
        let just_args = build_run_args(snippets_file.to_str().unwrap(), &["demo"]);
        assert_eq!(just::run(just_args.iter()), Ok(()));
        assert_eq!(
            std::fs::read_to_string(&output_file).unwrap(),
            format!("{}\n{}\n", std::env::current_dir().unwrap().display(), text)
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_parse_editor() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("my editor");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let program = program.to_str().unwrap();
        for (editor, expected) in [
            ("tk-editor", vec!["tk-editor"]),
            ("tk-editor --wait", vec!["tk-editor", "--wait"]),
            ("tk-editor -c 'set nu'", vec!["tk-editor", "-c", "set nu"]),
            (program, vec![program]),
            (&format!("'{}' -w", program), vec![program, "-w"]),
        ] {
            assert_eq!(parse_editor(editor).unwrap(), expected, "{}", editor);
        }
        assert_eq!(parse_editor("tk-editor 'a"), None);
        assert_eq!(parse_editor("# comment"), None);
    }

    #[test]
    fn test_build_location_args() {
        for (editor, line_number, expected) in [
            ("code", 6, vec!["--goto", "a.just:6"]),
            ("zed", 6, vec!["a.just:6"]),
            ("vi", 6, vec!["+6", "a.just"]),
            ("/usr/bin/nvim", 6, vec!["+6", "a.just"]),
            ("nano", 6, vec!["a.just"]),
            ("code", 0, vec!["a.just"]),
        ] {
            assert_eq!(build_location_args(editor, "a.just", line_number), expected, "{}", editor);
        }
    }

    #[test]
    fn test_count_lines() {
        let lines: usize = count_lines("Cargo.toml").unwrap();
        let text = std::fs::read_to_string("Cargo.toml").unwrap();
        assert_eq!(lines, text.matches('\n').count());
    }

    #[test]
    fn test_find_recipe_line_number() {
        // accepted by just 1.59.0
        let justfile = r#"foo := "1"
set shell := ["sh", "-c"]
export region := "x"

foo-bar:
  foo: echo

# foo: doc
foo:
  echo foo

@quiet:
  echo quiet

alias q := quiet
alias  z:=foo

sep a=":" b=':=' +c="x\":":
  echo {{a}} {{b}} {{c}}

env a=env_var_or_default('A', ':') $b=(a / 'x'):
  echo {{a}} {{b}}

@ spaced x :
  echo {{x}}

export:
  echo export

set x:
  echo {{x}}

alias:
  echo alias

multi a='
:' : foo \
  quiet
  echo {{a}}

last a \
  b:
  echo {{a}} {{b}}
"#;
        let line_of = |definition: &str| {
            let index = justfile.lines().position(|line| line == definition);
            Some(index.unwrap_or_else(|| panic!("{}", definition)) + 1)
        };
        for (name, definition) in [
            ("foo", "foo:"),
            ("foo-bar", "foo-bar:"),
            ("quiet", "@quiet:"),
            ("q", "alias q := quiet"),
            ("z", "alias  z:=foo"),
            ("sep", r#"sep a=":" b=':=' +c="x\":":"#),
            ("env", "env a=env_var_or_default('A', ':') $b=(a / 'x'):"),
            ("spaced", "@ spaced x :"),
            ("export", "export:"),
            ("set", "set x:"),
            ("alias", "alias:"),
            ("multi", "multi a='"),
            ("last", "last a \\"),
        ] {
            let expected = line_of(definition);
            assert_eq!(find_recipe_line_number(justfile, name), expected, "{}", name);
            let windows = format!("\u{feff}{}", justfile.replace('\n', "\r\n"));
            assert_eq!(find_recipe_line_number(&windows, name), expected, "{} with CRLF", name);
        }
        // variables, settings, commands, a part of the name, and those that don't exist
        for name in ["region", "shell", "echo", "fo", "foo-", "bar", "nope", "", "@quiet", "foo:"] {
            assert_eq!(find_recipe_line_number(justfile, name), None, "{}", name);
        }
        assert_eq!(find_recipe_line_number("foo:", "foo"), Some(1));
        assert_eq!(find_recipe_line_number("import 'a:b'\nmod foo # a: b\n", "import"), None);
        assert_eq!(find_recipe_line_number("import 'a:b'\nmod foo # a: b\n", "mod"), None);
        // syntax errors in other recipes
        assert_eq!(find_recipe_line_number("a x=':\n  echo\n\nfoo:\n  echo\n", "foo"), Some(4));
    }
}
