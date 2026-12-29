use crate::common::notification::is_notification_enabled;
use crate::errors::KeeperError;
use colored::Colorize;
use error_stack::{IntoReport, Report, ResultExt};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::io::{Read, Write};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use which::which;

pub struct CommandOutput {
    pub status: ExitStatus,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
}

impl CommandOutput {
    pub fn from(output: Output) -> Self {
        CommandOutput {
            status: output.status,
            stdout: if output.stdout.len() == 0 {
                None
            } else {
                String::from_utf8(output.stdout).ok()
            },
            stderr: if output.stderr.len() == 0 {
                None
            } else {
                String::from_utf8(output.stderr).ok()
            },
        }
    }

    /// Turn a non-zero exit status into `KeeperError::TaskFailed` carrying the exit code.
    pub fn ensure_success(&self, task_name: &str) -> Result<(), Report<KeeperError>> {
        if self.status.success() {
            Ok(())
        } else {
            Err(KeeperError::TaskFailed(task_name.to_string(), exit_code(&self.status)).into_report())
        }
    }
}

/// Exit code of a finished process; on Unix, a process killed by a signal maps to 128 + signal.
pub fn exit_code(status: &ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}

/// Number of task processes running in the foreground, which receive Ctrl+C by themselves.
static RUNNING_CHILDREN: AtomicUsize = AtomicUsize::new(0);

/// Install Ctrl+C handler like cargo/just: while a task process is running, tk ignores Ctrl+C
/// and lets the process (which receives the same signal from terminal) clean up and exit,
/// then tk exits with its exit code. Otherwise tk exits immediately with 130.
pub fn install_ctrlc_handler() {
    let _ = ctrlc::set_handler(|| {
        if RUNNING_CHILDREN.load(Ordering::SeqCst) == 0 {
            std::process::exit(130);
        }
    });
}

/// Rust ignores SIGPIPE, so `println!` panics if the reader exits early, such as `tk --list | head -1`.
/// With the default action, tk is terminated silently like other Unix tools.
pub fn restore_default_sigpipe() {
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// Ignore SIGPIPE until the guard is dropped, so that writing to a closed pipe or socket
/// returns an error instead of terminating tk.
pub struct SigpipeIgnoredGuard {
    #[cfg(unix)]
    previous: libc::sighandler_t,
}

impl SigpipeIgnoredGuard {
    pub fn new() -> Self {
        SigpipeIgnoredGuard {
            #[cfg(unix)]
            previous: unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) },
        }
    }
}

impl Drop for SigpipeIgnoredGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::signal(libc::SIGPIPE, self.previous);
        }
    }
}

/// Mark a task process running until the guard is dropped. SIGPIPE is ignored in the meantime,
/// because the process may close its stdin early, and tk should wait for it even if stdout is closed.
struct RunningChildGuard {
    _sigpipe: SigpipeIgnoredGuard,
}

impl RunningChildGuard {
    fn new() -> Self {
        RUNNING_CHILDREN.fetch_add(1, Ordering::SeqCst);
        RunningChildGuard {
            _sigpipe: SigpipeIgnoredGuard::new(),
        }
    }
}

impl Drop for RunningChildGuard {
    fn drop(&mut self) {
        RUNNING_CHILDREN.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn is_command_available(command_name: &str) -> bool {
    which(command_name).is_ok()
}

/// Program to spawn for `command_name`.
/// On Windows, `Command::new` only appends `.exe` when searching PATH, so `.cmd`/`.bat` wrappers,
/// such as npm, pnpm, yarn and composer, are not found; `which` honors `PATHEXT` and gives the full path.
/// Since Rust 1.77, arguments for `.cmd`/`.bat` are escaped safely by std (CVE-2024-24576).
pub fn resolve_program(command_name: &str) -> OsString {
    if cfg!(target_os = "windows") {
        if let Ok(path) = which(command_name) {
            return path.into_os_string();
        }
    }
    OsString::from(command_name)
}

/// Split a command line into command name and arguments.
/// On Windows, cmd.exe/PowerShell command lines follow different quoting rules
/// than POSIX shells (`shlex` targets), so a dedicated Windows-style splitter
/// is used there; on other platforms, `shlex::split` is used as before.
pub fn split_command_line(command_line: &str) -> Option<Vec<String>> {
    if cfg!(target_os = "windows") {
        Some(windows_args::Args::parse_cmd(command_line).collect::<Vec<String>>())
    } else {
        shlex::split(command_line)
    }
}

pub fn run_command(
    command_name: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    run_command_with_env_vars(command_name, args, &None, &None, verbose)
}

pub fn run_command_line(command_line: &str, verbose: bool) -> Result<CommandOutput, Report<KeeperError>> {
    run_command_line_with_env_vars(command_line, &None, verbose)
}

/// Run command line with extra environment variables, by shell only when it contains shell syntax.
pub fn run_command_line_with_env_vars(
    command_line: &str,
    env_vars: &Option<HashMap<String, String>>,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let command_and_args = parse_command_line(command_line)?;
    // command line contains shell syntax, such as pipe, redirection, `&&` or `$VAR`
    if needs_shell(command_line) || starts_with_env_assignment(&command_and_args[0]) {
        let mut command = shell_command(command_line);
        if let Some(vars) = env_vars {
            command.envs(vars);
        }
        return execute_command(command, verbose);
    }
    run_parsed_command_line(command_line, &command_and_args, env_vars, verbose)
}

/// Run command line with extra arguments appended. The arguments are passed to the program unchanged,
/// so that spaces, quotes and shell characters in them are kept.
pub fn run_command_line_with_args(
    command_line: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    if args.is_empty() {
        return run_command_line(command_line, verbose);
    }
    let mut command_and_args = parse_command_line(command_line)?;
    // no reliable way to append arguments to a shell script, so refuse them instead of dropping them
    if needs_shell(command_line) || starts_with_env_assignment(&command_and_args[0]) {
        return Err(KeeperError::FailedToRunTasks(format!(
            "arguments {:?} are not supported by '{}'",
            args, command_line
        ))
        .into_report());
    }
    command_and_args.extend(args.iter().map(|arg| arg.to_string()));
    run_parsed_command_line(command_line, &command_and_args, &None, verbose)
}

fn parse_command_line(command_line: &str) -> Result<Vec<String>, Report<KeeperError>> {
    split_command_line(command_line)
        .filter(|parts| !parts.is_empty())
        .ok_or_else(|| {
            KeeperError::FailedToRunTasks(format!("invalid command line: '{}'", command_line))
                .into_report()
        })
}

/// Run the program directly, without shell; `command_line` is only used in the error message.
fn run_parsed_command_line(
    command_line: &str,
    command_and_args: &[String],
    env_vars: &Option<HashMap<String, String>>,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let command_name = &command_and_args[0];
    let args: Vec<&str> = command_and_args[1..].iter().map(AsRef::as_ref).collect();
    if is_command_available(&command_name) {
        run_command_with_env_vars(&command_name, &args, &None, env_vars, verbose)
    } else {
        println!(
            "{}",
            format!(
                "{} is not available to run '{}'",
                command_name, command_line
            )
            .bold()
            .red()
        );
        Err(KeeperError::CommandNotFound(command_name.to_string()).into_report())
    }
}

pub fn run_command_line_from_stdin(
    command_line: &str,
    input: &str,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let command_and_args = split_command_line(command_line).unwrap();
    let command_name = &command_and_args[0];
    let args: Vec<&str> = if command_and_args.len() > 1 {
        command_and_args[1..].iter().map(AsRef::as_ref).collect()
    } else {
        vec![]
    };
    if verbose {
        println!("[tk] command line:  {:?}", command_line);
    }
    if is_command_available(&command_name) {
        let _guard = RunningChildGuard::new();
        let mut child = Command::new(resolve_program(command_name))
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .change_context(KeeperError::FailedToRunTasks(format!("{:?}", command_name)))?;
        // stdin is closed after writing, and the process sees the end of input
        let written = child
            .stdin
            .take()
            .map_or(Ok(()), |mut stdin| stdin.write_all(input.as_bytes()));
        let output = child
            .wait_with_output()
            .map(CommandOutput::from)
            .change_context(KeeperError::FailedToRunTasks(format!("{:?}", command_name)))?;
        match written {
            // the process exited or closed stdin before reading all input, and its exit code tells the result
            Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
                Err(e).change_context(KeeperError::FailedToRunTasks(format!("{:?}", command_name)))
            }
            _ => Ok(output),
        }
    } else {
        println!(
            "{}",
            format!(
                "{} is not available to run '{}'",
                command_name, command_line
            )
            .bold()
            .red()
        );
        Err(KeeperError::CommandNotFound(command_name.to_string()).into_report())
    }
}

pub fn run_command_with_env_vars(
    command_name: &str,
    args: &[&str],
    working_dir: &Option<String>,
    env_vars: &Option<HashMap<String, String>>,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut command = Command::new(resolve_program(command_name));
    if args.len() > 0 {
        command.args(args);
    }
    if let Some(current_dir) = working_dir {
        command.current_dir(current_dir);
    }
    if let Some(vars) = env_vars {
        for (key, value) in vars {
            command.env(key, value);
        }
    }
    execute_command(command, verbose)
}

/// Spawn the command with inherited stdio and wait for it, or intercept its output for notification.
fn execute_command(mut command: Command, verbose: bool) -> Result<CommandOutput, Report<KeeperError>> {
    if verbose {
        print_line(&format!("[tk] command line:  {}", describe_command(&command)));
    }
    if is_notification_enabled() {
        return intercept_output(&mut command);
    }
    let _guard = RunningChildGuard::new();
    command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .output()
        .map(CommandOutput::from)
        .change_context(KeeperError::FailedToRunTasks(describe_command(&command)))
}

/// Working directory, program and arguments of the command, to be printed in logs and error messages.
/// `{:?}` of `Command` is not used, because it prints values of environment variables, which may be secrets.
fn describe_command(command: &Command) -> String {
    let mut text = String::new();
    if let Some(dir) = command.get_current_dir() {
        text.push_str(&format!("cd {:?} && ", dir));
    }
    text.push_str(&format!("{:?}", command.get_program()));
    for arg in command.get_args() {
        text.push_str(&format!(" {:?}", arg));
    }
    text
}

/// Run command line by POSIX `sh -c` (`cmd /C` on Windows), never by `$SHELL`,
/// because fish/nushell/xonsh are not compatible with POSIX syntax.
pub fn run_command_by_shell(
    command_line: &str,
    working_dir: &Option<String>,
    env_vars: &Option<HashMap<String, String>>,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut command = shell_command(command_line);
    if let Some(current_dir) = working_dir {
        command.current_dir(current_dir);
    }
    if let Some(vars) = env_vars {
        command.envs(vars);
    }
    execute_command(command, verbose)
}

/// Command to run the command line by `sh -c`, or by `cmd` on Windows.
fn shell_command(command_line: &str) -> Command {
    if cfg!(target_os = "windows") {
        cmd_command(command_line)
    } else {
        let mut command = Command::new(resolve_program("sh"));
        command.args(["-c", command_line]);
        command
    }
}

/// Run command line by `cmd /D /S /C "<command line>"` on Windows.
pub fn run_command_by_cmd(command_line: &str, verbose: bool) -> Result<CommandOutput, Report<KeeperError>> {
    execute_command(cmd_command(command_line), verbose)
}

/// cmd.exe doesn't parse its command line by the MSVCRT rules that `Command::arg` escapes for,
/// e.g. `"` would become `\"`, so the command line is passed verbatim by `raw_arg`.
/// `/S` strips only the outermost quotes, and `/D` skips AutoRun commands from the registry.
fn cmd_command(command_line: &str) -> Command {
    let mut command = Command::new("cmd");
    command.args(["/D", "/S", "/C"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.raw_arg(format!("\"{}\"", command_line));
    }
    #[cfg(not(windows))]
    command.arg(command_line);
    command
}

/// Check whether command line contains shell syntax outside of quotes:
/// pipe, redirection, `&&`, `||`, `;`, `&`, subshell, `$VAR`, `$(...)`, backtick, glob or `~`.
fn needs_shell(command_line: &str) -> bool {
    let windows = cfg!(target_os = "windows");
    let mut in_single_quote = false;
    let mut in_double_quote = false;
    let mut chars = command_line.chars();
    while let Some(c) = chars.next() {
        if in_single_quote {
            if c == '\'' {
                in_single_quote = false;
            }
            continue;
        }
        match c {
            // escaped character is literal, except on Windows where `\` is a path separator
            '\\' if !windows => {
                chars.next();
            }
            '\'' if !in_double_quote => in_single_quote = true,
            '"' => in_double_quote = !in_double_quote,
            // expansion still works inside double quotes
            '$' | '`' => return true,
            '%' if windows => return true,
            '|' | '&' | ';' | '<' | '>' | '(' | ')' | '*' | '?' | '[' | '~' | '\n'
                if !in_double_quote =>
            {
                return true
            }
            '^' if windows && !in_double_quote => return true,
            _ => {}
        }
    }
    false
}

/// Check `FOO=bar` style environment variable assignment before the command name
fn starts_with_env_assignment(first_arg: &str) -> bool {
    match first_arg.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        None => false,
    }
}

pub fn intercept_output(command: &mut Command) -> Result<CommandOutput, Report<KeeperError>> {
    let _guard = RunningChildGuard::new();
    let mut child = command
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .change_context(KeeperError::FailedToRunTasks(describe_command(command)))?;
    // Create threads to handle both streams
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let stdout_thread = std::thread::spawn(move || forward_output(stdout, unbuffered_stdout()));
    let stderr_thread = std::thread::spawn(move || forward_output(stderr, io::stderr()));

    let output = stdout_thread.join().unwrap();
    let error = stderr_thread.join().unwrap();

    let status = child.wait().unwrap();
    Ok(CommandOutput {
        status,
        stdout: if output.is_empty() {
            None
        } else {
            Some(output)
        },
        stderr: if error.is_empty() { None } else { Some(error) },
    })
}

/// Print output of the process to console as soon as it arrives, and collect all of it.
/// Failures of printing are ignored, e.g. the reader of `tk hello | head -1` exits early,
/// because the process should finish and its output is still required by the notification.
fn forward_output(mut output: impl Read, mut console: impl Write) -> String {
    let mut output_bytes = Vec::new();
    let mut buffer = [0; 8192];
    while let Ok(n) = output.read(&mut buffer) {
        if n == 0 {
            break;
        }
        let content = &buffer[..n];
        let _ = console.write_all(content).and_then(|_| console.flush());
        output_bytes.extend_from_slice(content);
    }
    String::from_utf8_lossy(&output_bytes).to_string()
}

/// Print a line to stdout. Unlike `println!`, it never panics if stdout is closed while other processes
/// are running and SIGPIPE is ignored, see `SigpipeIgnoredGuard`.
pub fn print_line(line: &str) {
    let _ = unbuffered_stdout().write_all(format!("{}\n", line).as_bytes());
}

/// Stdout without the line buffer of std. Content that can't be written stays in that buffer,
/// and writing it again when tk exits would terminate tk by SIGPIPE and lose the exit code of the task.
#[cfg(unix)]
fn unbuffered_stdout() -> Box<dyn Write> {
    use std::os::fd::AsFd;
    match io::stdout().as_fd().try_clone_to_owned() {
        Ok(fd) => Box::new(std::fs::File::from(fd)),
        Err(_) => Box::new(io::stdout()),
    }
}

/// No SIGPIPE on Windows, and std is required to print UTF-8 to the console.
#[cfg(not(unix))]
fn unbuffered_stdout() -> Box<dyn Write> {
    Box::new(io::stdout())
}

pub fn capture_command_output(command_name: &str, args: &[&str]) -> Result<Output, Report<KeeperError>> {
    let mut command = Command::new(resolve_program(command_name));
    if args.len() > 0 {
        command.args(args);
    }
    let output = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .change_context(KeeperError::FailedToRunTasks(describe_command(&command)))?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_needs_shell() {
        for line in [
            "ls -al | wc -l",
            "ls -al|wc -l",
            "cargo build && cargo test",
            "make clean; make",
            "echo hi > out.txt",
            "cmd 2>&1",
            "echo $HOME",
            "echo \"$HOME\"",
            "echo $(date)",
            "echo `date`",
            "rm -rf build/*",
            "ls ~/bin",
            "(cd src && ls)",
            "sleep 1 &",
        ] {
            assert!(needs_shell(line), "{} should need shell", line);
        }
        for line in [
            "cargo build --release",
            "npm run build",
            "echo 'a | b && c'",
            "echo \"a | b; c > d\"",
            "echo 'single $HOME'",
            "echo a\\|b",
            "mvn -DskipTests package",
        ] {
            assert!(!needs_shell(line), "{} should not need shell", line);
        }
    }

    #[cfg(windows)]
    #[test]
    fn test_run_command_by_cmd_with_quotes() {
        // quotes reach cmd.exe verbatim, rather than escaped as `\"`
        let output = run_command_by_shell("if \"a b\"==\"a b\" (exit 0) else (exit 3)", &None, &None, false).unwrap();
        assert!(output.status.success());
        let output = run_command_by_shell("echo \"hello world\" | findstr \"hello world\"", &None, &None, false).unwrap();
        assert!(output.status.success());
        let output = run_command_by_shell("exit 7", &None, &None, false).unwrap();
        assert_eq!(exit_code(&output.status), 7);
    }

    #[test]
    fn test_resolve_program() {
        if cfg!(target_os = "windows") {
            // `cmd` is resolved by PATHEXT to the full path of cmd.exe
            let program = resolve_program("cmd").to_string_lossy().to_lowercase();
            assert!(program.ends_with("cmd.exe"), "{}", program);
        } else {
            assert_eq!(resolve_program("sh"), OsString::from("sh"));
        }
        assert_eq!(resolve_program("tk-no-such-command"), OsString::from("tk-no-such-command"));
    }

    #[test]
    fn test_starts_with_env_assignment() {
        assert!(starts_with_env_assignment("RUST_LOG=debug"));
        assert!(starts_with_env_assignment("FOO="));
        assert!(!starts_with_env_assignment("cargo"));
        assert!(!starts_with_env_assignment("--name=value"));
        assert!(!starts_with_env_assignment("1FOO=bar"));
        assert!(!starts_with_env_assignment("=bar"));
    }

    #[test]
    fn test_run_shell_syntax() {
        let output = run_command_line("true && false", false).unwrap();
        assert!(!output.status.success());
        let output = run_command_line("FOO=bar sh -c 'test \"$FOO\" = bar'", false).unwrap();
        assert!(output.status.success());
        let output = run_command_line("test \"$(echo ok)\" = ok", false).unwrap();
        assert!(output.status.success());
    }

    #[cfg(unix)]
    #[test]
    fn test_run_command_line_with_args() {
        // arguments arrive unchanged after those of the command line
        let check = r#"test "$#" = 4 && test "$1" = x && test "$2" = "a b" && test "$3" = '$HOME;*' && test -z "$4""#;
        let command_line = format!("sh -c '{}' tk x", check.replace('\'', r"'\''"));
        let output =
            run_command_line_with_args(&command_line, &["a b", "$HOME;*", ""], false).unwrap();
        assert!(output.status.success());
        let output = run_command_line_with_args("test ok = ok", &[], false).unwrap();
        assert!(output.status.success());
    }

    #[test]
    fn test_run_command_line_with_args_unsupported() {
        // refused rather than dropped, and nothing is executed
        for command_line in ["exit 0 | exit 0", "FOO=bar tk-no-such-command"] {
            let error = run_command_line_with_args(command_line, &["--release"], false)
                .err()
                .unwrap();
            assert!(error.to_string().contains("--release"), "{}", error);
        }
    }

    #[test]
    fn test_run_pipe_line() {
        run_command_line("ls -al | wc -l", true).unwrap();
    }

    #[test]
    fn test_run_command_line_from_stdin() {
        run_command_line_from_stdin("deno run -", "console.log('hello world')", true).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn test_run_command_line_from_stdin_not_read() {
        // larger than the pipe buffer, so writing fails after the process exits
        let input = "x".repeat(1024 * 1024);
        for code in [0, 3] {
            let output = run_command_line_from_stdin(&format!("sh -c 'exit {}'", code), &input, false).unwrap();
            assert_eq!(exit_code(&output.status), code);
        }
        // all input is received, and then the end of input
        let command_line = format!("sh -c 'test \"$(wc -c)\" -eq {}'", input.len());
        let output = run_command_line_from_stdin(&command_line, &input, false).unwrap();
        assert!(output.status.success());
    }

    #[test]
    fn test_function_alias() {
        let command_name = "lss";
        if let Ok(path) = which(command_name) {
            println!("{:?}", path);
        } else {
            println!("{} is a function", command_name);
        }
    }

    #[test]
    fn test_describe_command_without_env_vars() {
        let mut command = Command::new("npm");
        command.args(["run", "say hello"]).env("API_KEY", "secret");
        assert_eq!(describe_command(&command), r#""npm" "run" "say hello""#);
        command.current_dir("web");
        assert_eq!(describe_command(&command), r#"cd "web" && "npm" "run" "say hello""#);
    }

    #[test]
    fn test_forward_output_to_closed_console() {
        struct ClosedConsole;
        impl Write for ClosedConsole {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        // larger than the buffer, and all of it is collected
        let content = "hello\n".repeat(10_000);
        assert_eq!(forward_output(content.as_bytes(), ClosedConsole), content);
        let mut console = Vec::new();
        assert_eq!(forward_output(content.as_bytes(), &mut console), content);
        assert_eq!(console, content.as_bytes());
    }

    #[test]
    fn test_intercept_output() {
        let mut command = Command::new("java");
        command.args(["-version"]);
        let output = intercept_output(&mut command).unwrap();
        println!("{}", output.stderr.unwrap())
    }
}
