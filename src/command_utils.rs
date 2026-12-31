use crate::common::notification::is_notification_enabled;
use crate::errors::KeeperError;
use crate::signals::{is_interrupted, RunningChildGuard};
use colored::Colorize;
use error_stack::{IntoReport, Report, ResultExt};
use regex::Regex;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};
use which::{which, which_in};

#[derive(Default)]
pub struct CommandOutput {
    pub status: ExitStatus,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
}

impl CommandOutput {
    /// Run the next step of the same task if this one succeeds. The outputs are joined,
    /// and the status is that of the last executed step. If the next step can't be run, or it's cancelled
    /// by Ctrl+C or SIGTERM, the output of this one is attached to the error, see `describe_failure`.
    pub fn and_then(
        self,
        next_step: impl FnOnce() -> Result<CommandOutput, Report<KeeperError>>,
    ) -> Result<CommandOutput, Report<KeeperError>> {
        if !self.status.success() {
            return Ok(self);
        }
        // this step may handle the signal and succeed
        if is_interrupted() {
            return Err(KeeperError::Interrupted.into_report().attach_opaque(self));
        }
        let next = match next_step() {
            Ok(next) => next,
            Err(err) => return Err(err.attach_opaque(self)),
        };
        let join = |first: Option<String>, second: Option<String>| match (first, second) {
            (Some(first), Some(second)) => Some(first + &second),
            (first, second) => first.or(second),
        };
        Ok(CommandOutput {
            status: next.status,
            stdout: join(self.stdout, next.stdout),
            stderr: join(self.stderr, next.stderr),
        })
    }

    /// Turn a non-zero exit status into `KeeperError::TaskFailed` carrying the exit code.
    pub fn ensure_success(&self, task_name: &str) -> Result<(), Report<KeeperError>> {
        if self.status.success() {
            Ok(())
        } else {
            Err(KeeperError::TaskFailed(redact_passwords(task_name), exit_code(&self.status)).into_report())
        }
    }
}

/// Stdout and stderr of a task that can't be run: outputs of the steps executed before the failure, which are
/// attached to the error, and the error itself at the end of stderr.
pub fn describe_failure(err: &Report<KeeperError>) -> (Option<String>, String) {
    // the output attached last is the first frame, and it belongs to the outermost task, whose steps are executed first
    let outputs: Vec<&CommandOutput> = err.frames().filter_map(|frame| frame.downcast_ref()).collect();
    let stdout: String = outputs.iter().filter_map(|output| output.stdout.as_deref()).collect();
    let mut stderr: String = outputs.iter().filter_map(|output| output.stderr.as_deref()).collect();
    if !stderr.is_empty() && !stderr.ends_with('\n') {
        stderr.push('\n');
    }
    stderr.push_str(&format!("{:#}\n", err));
    ((!stdout.is_empty()).then_some(stdout), stderr)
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

pub fn is_command_available(command_name: &str) -> bool {
    which(command_name).is_ok()
}

/// Find the program to run in the working directory, which a path such as `./build.sh` is relative to.
pub fn find_program(command_name: &str, working_dir: &Option<String>) -> Option<PathBuf> {
    match working_dir {
        Some(dir) => which_in(command_name, std::env::var_os("PATH"), dir),
        None => which(command_name),
    }
    .ok()
}

/// Program to spawn for `command_name`.
/// On Windows, `Command::new` only appends `.exe` when searching PATH, so `.cmd`/`.bat` wrappers,
/// such as npm, pnpm, yarn and composer, are not found; `which` honors `PATHEXT` and gives the full path.
/// Since Rust 1.77, arguments for `.cmd`/`.bat` are escaped safely by std (CVE-2024-24576).
pub fn resolve_program(command_name: &str) -> OsString {
    resolve_program_in(command_name, &None)
}

fn resolve_program_in(command_name: &str, working_dir: &Option<String>) -> OsString {
    if cfg!(target_os = "windows") {
        if let Some(path) = find_program(command_name, working_dir) {
            return path.into_os_string();
        }
    }
    OsString::from(command_name)
}

/// Syntax of a shell, which decides how to quote arguments
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShellKind {
    Posix,
    Cmd,
    PowerShell,
    /// Strings in single quotes are supported, but not the escapes of POSIX shells in them
    Other,
}

impl Default for ShellKind {
    /// `sh`, or `cmd` on Windows, see `run_command_by_shell`
    fn default() -> Self {
        if cfg!(target_os = "windows") { ShellKind::Cmd } else { ShellKind::Posix }
    }
}

impl ShellKind {
    /// Unknown programs, such as a wrapper script, are considered as POSIX shells.
    pub fn of(program: &str) -> Self {
        let name = Path::new(program).file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
        match name.as_str() {
            "cmd" => ShellKind::Cmd,
            "powershell" | "pwsh" => ShellKind::PowerShell,
            "fish" | "nu" | "xonsh" | "elvish" | "csh" | "tcsh" | "rc" => ShellKind::Other,
            _ => ShellKind::Posix,
        }
    }

    fn split(self, command_line: &str) -> Option<Vec<String>> {
        match self {
            ShellKind::Cmd | ShellKind::PowerShell => {
                Some(windows_args::Args::parse_cmd(command_line).collect::<Vec<String>>())
            }
            ShellKind::Posix | ShellKind::Other => shlex::split(command_line),
        }
    }

    /// Quote an argument if necessary, or `None` if it's impossible.
    fn quote_arg(self, arg: &str) -> Option<String> {
        match self {
            ShellKind::Posix => Some(shell_escape::unix::escape(arg.into()).into_owned()),
            ShellKind::Cmd => quote_windows_arg(arg),
            _ if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "-_/=+".contains(c)) => {
                Some(arg.to_owned())
            }
            // empty arguments and `"` are not passed to programs correctly before PowerShell 7.3
            ShellKind::PowerShell if arg.is_empty() || arg.contains('"') || arg.ends_with('\\') => None,
            ShellKind::PowerShell => Some(format!("'{}'", arg.replace('\'', "''"))),
            ShellKind::Other if arg.contains(['\'', '\\']) => None,
            ShellKind::Other => Some(format!("'{}'", arg)),
        }
    }

    /// Quote the program of a command line, whose path may contain spaces.
    pub fn quote_program(self, program: &str) -> Option<String> {
        self.quote_arg(program).map(|quoted| self.call_operator(&quoted).to_owned() + &quoted)
    }

    /// PowerShell takes a string at the beginning as an expression without `&`.
    pub fn call_operator(self, command: &str) -> &'static str {
        if self == ShellKind::PowerShell && command.starts_with(['\'', '"']) { "& " } else { "" }
    }
}

/// Shell chosen by users to run a command line, instead of `sh` or `cmd`
#[derive(Debug, Clone, PartialEq)]
pub struct CustomShell {
    pub program: String,
    /// options before the command line, including `-c`
    pub args: Vec<String>,
}

impl CustomShell {
    pub fn kind(&self) -> ShellKind {
        ShellKind::of(&self.program)
    }

    fn command(&self, command_line: &str, working_dir: &Option<String>) -> Command {
        let mut command = Command::new(resolve_program_in(&self.program, working_dir));
        command.args(&self.args);
        add_command_line(&mut command, self.kind(), command_line);
        command
    }
}

/// Split a command line into command name and arguments.
/// On Windows, cmd.exe/PowerShell command lines follow different quoting rules
/// than POSIX shells (`shlex` targets), so a dedicated Windows-style splitter
/// is used there; on other platforms, `shlex::split` is used as before.
pub fn split_command_line(command_line: &str) -> Option<Vec<String>> {
    ShellKind::default().split(command_line)
}

pub fn run_command(
    command_name: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    run_command_with_env_vars(command_name, args, &None, &None, verbose)
}

/// Run command line, by shell only when it contains shell syntax.
pub fn run_command_line(command_line: &str, verbose: bool) -> Result<CommandOutput, Report<KeeperError>> {
    let command_and_args = parse_command_line(ShellKind::default(), command_line)?;
    if is_shell_script(command_line, &command_and_args) {
        return run_command_by_shell(command_line, &None, &None, verbose);
    }
    run_parsed_command_line(command_line, &command_and_args, &None, &None, verbose)
}

/// Run command line written by users for a shell, such as that of a Procfile or a Zed task.
/// If the first word is not a program in PATH, it may be a shell builtin or keyword, such as `exec`, `.` or `!`,
/// so the shell decides, and it reports missing commands by exit code 127.
pub fn run_user_command_line(
    command_line: &str,
    working_dir: &Option<String>,
    env_vars: &Option<HashMap<String, String>>,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let command_and_args = parse_command_line(ShellKind::default(), command_line)?;
    if is_shell_script(command_line, &command_and_args)
        || find_program(&command_and_args[0], working_dir).is_none()
    {
        return run_command_by_shell(command_line, working_dir, env_vars, verbose);
    }
    run_parsed_command_line(command_line, &command_and_args, working_dir, env_vars, verbose)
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
    let mut command_and_args = parse_command_line(ShellKind::default(), command_line)?;
    // no reliable way to append arguments to a shell script, so refuse them instead of dropping them
    if is_shell_script(command_line, &command_and_args) {
        return Err(unsupported_args(args, command_line));
    }
    command_and_args.extend(args.iter().map(|arg| arg.to_string()));
    run_parsed_command_line(command_line, &command_and_args, &None, &None, verbose)
}

/// Error for arguments that can't be passed to the task. They are never ignored.
pub fn unsupported_args(args: &[&str], command_line: &str) -> Report<KeeperError> {
    let args: Vec<String> = args.iter().map(|arg| redact_passwords(arg)).collect();
    let command_line = redact_passwords(command_line);
    KeeperError::FailedToRunTasks(format!("arguments {:?} are not supported by '{}'", args, command_line))
        .into_report()
}

/// Append arguments of `tk` to a command line written by users for a shell, such as that of a Procfile.
/// They are quoted, so that the program gets them unchanged, while `$PORT` in the command line still works.
/// If it's not a single command, such as `a | b`, they may go to the wrong command or nowhere, so they are refused.
pub fn append_args(command_line: &str, args: &[&str]) -> Result<String, Report<KeeperError>> {
    append_args_for_shell(ShellKind::default(), command_line, args)
}

/// Append arguments of `tk` to a command line for the shell, see `append_args`.
pub fn append_args_for_shell(
    shell: ShellKind,
    command_line: &str,
    args: &[&str],
) -> Result<String, Report<KeeperError>> {
    if args.is_empty() {
        return Ok(command_line.to_owned());
    }
    // `&` of PowerShell calls the program after it
    let command = match shell {
        ShellKind::PowerShell => command_line.strip_prefix("& ").unwrap_or(command_line),
        _ => command_line,
    };
    let command_and_args = parse_command_line(shell, command)?;
    // some shells, such as dash, ignore arguments of `. ./env.sh`
    if !is_single_command(shell, command) || command_and_args[0] == "." {
        return Err(unsupported_args(args, command_line));
    }
    join_args(shell, command_line, &place_args(&command_and_args, args))
}

/// Add quoted arguments to the end of a command line, or refuse them if it's impossible to quote them.
pub fn join_args(shell: ShellKind, command_line: &str, args: &[&str]) -> Result<String, Report<KeeperError>> {
    let mut joined = command_line.to_owned();
    for arg in args {
        let quoted_arg = shell.quote_arg(arg).ok_or_else(|| unsupported_args(args, command_line))?;
        joined.push(' ');
        joined.push_str(&quoted_arg);
    }
    Ok(joined)
}

/// Arguments to append to a command written by users. npm takes options after `npm run <script>` as its own,
/// and the script gets nothing, so `--` is required, unlike pnpm, yarn and bun.
pub fn place_args<'a, S: AsRef<str>>(command_and_args: &[S], args: &[&'a str]) -> Vec<&'a str> {
    let separated = args.first() == Some(&"--") || command_and_args.iter().any(|arg| arg.as_ref() == "--");
    if args.is_empty() || separated || !is_npm_script(command_and_args) {
        return args.to_vec();
    }
    [&["--"], args].concat()
}

/// Check whether the command runs a script or a program by npm, such as `npm run build` or `npm --prefix web start`.
fn is_npm_script<S: AsRef<str>>(command_and_args: &[S]) -> bool {
    let mut words = command_and_args
        .iter()
        .map(AsRef::as_ref)
        .skip_while(|word| *word == "exec" || starts_with_env_assignment(word));
    // `npm.cmd` on Windows
    if words.next().and_then(|program| Path::new(program).file_stem()) != Some("npm".as_ref()) {
        return false;
    }
    while let Some(word) = words.next() {
        match word {
            // options followed by a value
            "--prefix" | "-C" | "--workspace" | "-w" => {
                words.next();
            }
            _ if word.starts_with('-') => {}
            _ => return matches!(word, "run" | "run-script" | "start" | "stop" | "restart" | "test" | "t" | "exec" | "x"),
        }
    }
    false
}

/// Quote a path to be a single argument in a command line, such as a build directory with spaces.
pub fn quote_path(path: &str) -> String {
    // only on Windows, where `"` is not allowed in paths, and `\` at the end is not necessary
    ShellKind::default().quote_arg(path).unwrap_or_else(|| format!("\"{}\"", path.trim_end_matches('\\')))
}

/// Quote an argument both for cmd.exe and for programs, which parse the command line by themselves.
/// They disagree about `"` and `%`, and a backslash before the closing quote escapes it for programs only.
fn quote_windows_arg(arg: &str) -> Option<String> {
    if !arg.is_empty() && arg.chars().all(|c| c.is_alphanumeric() || "-_./:=\\@+,".contains(c)) {
        Some(arg.to_owned())
    } else if arg.contains(['"', '%', '\r', '\n']) || arg.ends_with('\\') {
        None
    } else {
        Some(format!("\"{}\"", arg))
    }
}

fn parse_command_line(shell: ShellKind, command_line: &str) -> Result<Vec<String>, Report<KeeperError>> {
    shell
        .split(command_line)
        .filter(|parts| !parts.is_empty())
        .ok_or_else(|| {
            KeeperError::FailedToRunTasks(format!("invalid command line: '{}'", redact_passwords(command_line)))
                .into_report()
        })
}

/// Run the program directly, without shell; `command_line` is only used in the error message.
fn run_parsed_command_line(
    command_line: &str,
    command_and_args: &[String],
    working_dir: &Option<String>,
    env_vars: &Option<HashMap<String, String>>,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let command_name = &command_and_args[0];
    let args: Vec<&str> = command_and_args[1..].iter().map(AsRef::as_ref).collect();
    if find_program(command_name, working_dir).is_some() {
        run_command_with_env_vars(&command_name, &args, working_dir, env_vars, verbose)
    } else {
        println!(
            "{}",
            format!(
                "{} is not available to run '{}'",
                command_name,
                redact_passwords(command_line)
            )
            .bold()
            .red()
        );
        Err(KeeperError::CommandNotFound(command_name.to_string()).into_report())
    }
}

/// Run the command with the input as its stdin.
pub fn run_command_with_input(
    command_name: &str,
    args: &[&str],
    input: &str,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut command = Command::new(resolve_program(command_name));
    command.args(args);
    let command_line = describe_command(&command);
    if verbose {
        print_line(&format!("[tk] command line:  {}", command_line));
    }
    if is_command_available(command_name) {
        if is_notification_enabled() {
            return intercept_output(&mut command, Some(input));
        }
        let guard = RunningChildGuard::new();
        let failure = || KeeperError::FailedToRunTasks(command_line.clone());
        command.stdin(Stdio::piped()).stdout(Stdio::inherit()).stderr(Stdio::inherit());
        let mut child = guard.spawn(&mut command)?;
        let written = write_input(&mut child, input);
        let status = guard.wait(&mut child).change_context_lazy(failure)?;
        written.change_context_lazy(failure)?;
        Ok(CommandOutput { status, ..Default::default() })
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

/// Write the input to stdin of the process and close it, so that the process sees the end of input.
fn write_input(child: &mut Child, input: &str) -> io::Result<()> {
    let written = child
        .stdin
        .take()
        .map_or(Ok(()), |mut stdin| stdin.write_all(input.as_bytes()));
    match written {
        // the process exited or closed stdin before reading all input, and its exit code tells the result
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

pub fn run_command_with_env_vars(
    command_name: &str,
    args: &[&str],
    working_dir: &Option<String>,
    env_vars: &Option<HashMap<String, String>>,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut command = Command::new(resolve_program_in(command_name, working_dir));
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
        return intercept_output(&mut command, None);
    }
    let guard = RunningChildGuard::new();
    command.stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit());
    let mut child = guard.spawn(&mut command)?;
    let status = guard.wait(&mut child)
        .change_context_lazy(|| KeeperError::FailedToRunTasks(describe_command(&command)))?;
    Ok(CommandOutput { status, ..Default::default() })
}

/// Working directory, program and arguments of the command, to be printed in logs and error messages.
/// `{:?}` of `Command` is not used, because it prints values of environment variables, which may be secrets.
/// Passwords of URLs in the arguments, such as the DSN for usql, are not printed either.
pub fn describe_command(command: &Command) -> String {
    let mut text = String::new();
    if let Some(dir) = command.get_current_dir() {
        text.push_str(&format!("cd {:?} && ", dir));
    }
    text.push_str(&format!("{:?}", command.get_program()));
    for arg in command.get_args() {
        text.push_str(&format!(" {:?}", redact_passwords(&arg.to_string_lossy())));
    }
    text
}

/// Replace passwords of URLs in an argument or a command line with `***`, e.g. `postgres://user:***@host/db`.
/// The scheme can be followed by the user directly, such as `mysql:user:password@host/db`, which is valid for usql.
pub fn redact_passwords(text: &str) -> String {
    static PATTERNS: LazyLock<[Regex; 3]> = LazyLock::new(|| password_patterns(""));
    replace_passwords(&PATTERNS, text)
}

/// Replace passwords of URLs in the output of a task, see `redact_passwords`.
///
/// `"` and escape codes of colors end a URL here. Otherwise `","email":"a` in `{"url":"https://h","email":"a@b"}` is
/// taken as a password. `"` is not valid in URLs, but `redact_passwords` still accepts it to be on the safe side.
pub fn redact_passwords_in_output(text: &str) -> String {
    static PATTERNS: LazyLock<[Regex; 3]> = LazyLock::new(|| password_patterns(r#""\x1b"#));
    replace_passwords(&PATTERNS, text)
}

/// Patterns of text before a password, which is the first group, and the password. `end` has characters that end a URL,
/// in addition to whitespaces.
fn password_patterns(end: &str) -> [Regex; 3] {
    [
        // `@` may be part of the user or the password, and the last one before the path separates the host
        format!(r"(://[^\s:/?#{end}]*:)[^\s/?#{end}]*@"),
        // `[` and `,` are before arguments of rake and jake, such as `greet[Bob,mysql:user:password@host/db]`
        format!(r#"((?:^|[\s'"=\[,])[A-Za-z][A-Za-z0-9+]*:[^\s:/?#{end}]+:)[^\s/?#{end}]*@"#),
        // `?password=xxx` in the query, or `;pwd=xxx` in a connection string
        format!(r"(?i)([?&;](?:password|passwd|pass|pwd)=)[^\s&;#{end}]*"),
    ]
    .map(|pattern| Regex::new(&pattern).unwrap())
}

fn replace_passwords([with_slashes, without_slashes, in_query]: &[Regex; 3], text: &str) -> String {
    let text = with_slashes.replace_all(text, "${1}***@");
    let text = without_slashes.replace_all(&text, "${1}***@");
    in_query.replace_all(&text, "${1}***").into_owned()
}

/// Run command line by POSIX `sh -c` (`cmd /C` on Windows), never by `$SHELL`,
/// because fish/nushell/xonsh are not compatible with POSIX syntax.
pub fn run_command_by_shell(
    command_line: &str,
    working_dir: &Option<String>,
    env_vars: &Option<HashMap<String, String>>,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    run_command_by_custom_shell(&None, command_line, working_dir, env_vars, verbose)
}

/// Run command line by the given shell, or by the default one, see `run_command_by_shell`.
pub fn run_command_by_custom_shell(
    shell: &Option<CustomShell>,
    command_line: &str,
    working_dir: &Option<String>,
    env_vars: &Option<HashMap<String, String>>,
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut command = match shell {
        Some(shell) => shell.command(command_line, working_dir),
        None => shell_command(command_line),
    };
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

/// `/S` strips only the outermost quotes, and `/D` skips AutoRun commands from the registry.
fn cmd_command(command_line: &str) -> Command {
    let mut command = Command::new("cmd");
    command.args(["/D", "/S", "/C"]);
    add_command_line(&mut command, ShellKind::Cmd, command_line);
    command
}

/// Add the command line to run as the last argument of the shell.
/// cmd.exe doesn't parse its command line by the MSVCRT rules that `Command::arg` escapes for,
/// e.g. `"` would become `\"`, so the command line is passed verbatim by `raw_arg`.
fn add_command_line(command: &mut Command, shell: ShellKind, command_line: &str) {
    #[cfg(windows)]
    if shell == ShellKind::Cmd {
        use std::os::windows::process::CommandExt;
        command.raw_arg(format!("\"{}\"", command_line));
        return;
    }
    #[cfg(not(windows))]
    let _ = shell;
    command.arg(command_line);
}

/// Check whether command line can't be executed as a program with arguments: it contains shell syntax,
/// such as pipe, redirection, `&&` or `$VAR`, or it starts with `FOO=bar`.
fn is_shell_script(command_line: &str, command_and_args: &[String]) -> bool {
    needs_shell(command_line) || starts_with_env_assignment(&command_and_args[0])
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

/// Check whether arguments appended to the command line belong to its only command: there is no pipe, redirection,
/// `&&`, `||`, `;`, `&`, subshell or comment outside of quotes.
fn is_single_command(shell: ShellKind, command_line: &str) -> bool {
    let is_cmd = shell == ShellKind::Cmd;
    let escape = match shell {
        ShellKind::Posix | ShellKind::Other => Some('\\'),
        ShellKind::PowerShell => Some('`'),
        ShellKind::Cmd => None,
    };
    let mut quote: Option<char> = None;
    let mut previous = ' ';
    let mut chars = command_line.chars();
    while let Some(c) = chars.next() {
        match c {
            _ if quote == Some(c) => quote = None,
            _ if quote == Some('\'') => {}
            // an escaped character is literal, and nothing should be escaped by the last one
            _ if escape == Some(c) => {
                if chars.next().is_none() {
                    return false;
                }
            }
            _ if quote.is_some() => {}
            '"' => quote = Some(c),
            '\'' if !is_cmd => quote = Some(c),
            '|' | '&' | ';' | '<' | '>' | '(' | ')' | '\n' => return false,
            '^' if is_cmd => return false,
            '#' if previous.is_whitespace() => return false,
            _ => {}
        }
        previous = c;
    }
    quote.is_none()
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

/// How long to wait for more output after the process exits. The output usually ends at once, but processes
/// started in the background keep it open: `tee` of `exec > >(tee build.log)` for a moment, or a server forever.
const OUTPUT_GRACE_PERIOD: Duration = Duration::from_millis(500);

/// Reading takes no time if there is any output in the pipe, so the pipe is empty after this period.
const EMPTY_PIPE_PERIOD: Duration = Duration::from_millis(100);

/// No pipe holds more than this: it's 64 KB by default, or 1 MB on Linux with memory pages of 64 KB.
const MAX_PIPE_CAPACITY: usize = 1024 * 1024;

/// Run the command, print its output as soon as it arrives, and collect the output for notification.
/// It returns soon after the process exits, even if background processes started by it still hold the output.
/// The input is written to stdin of the process, which is inherited if there is no input.
pub fn intercept_output(command: &mut Command, input: Option<&str>) -> Result<CommandOutput, Report<KeeperError>> {
    let guard = RunningChildGuard::new();
    command
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::inherit() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = guard.spawn(command)?;
    let stdout = OutputCollector::start(child.stdout.take().unwrap(), unbuffered_stdout);
    let stderr = OutputCollector::start(child.stderr.take().unwrap(), io::stderr);
    // the output is already being read, so the process is never blocked by it while the input is written
    let written = input.map_or(Ok(()), |input| write_input(&mut child, input));

    let status = guard.wait(&mut child).unwrap();
    let deadline = Instant::now() + OUTPUT_GRACE_PERIOD;
    stdout.process_exited();
    stderr.process_exited();
    let (output, stdout_ended) = stdout.finish(deadline);
    let (error, stderr_ended) = stderr.finish(deadline);
    if !stdout_ended || !stderr_ended {
        // no `eprintln!`, which panics if stderr is closed and SIGPIPE is ignored
        let _ = writeln!(
            io::stderr(),
            "{} background processes are still running, and their output is not saved any more. \
             Please redirect it to a file if they should run after tk exits.",
            "[tk] Warning:".bold().yellow()
        );
    }
    written.change_context_lazy(|| KeeperError::FailedToRunTasks(describe_command(command)))?;
    let non_empty = |text: String| (!text.is_empty()).then_some(text);
    Ok(CommandOutput {
        status,
        stdout: non_empty(output),
        stderr: non_empty(error),
    })
}

/// Collects output of a process, which is printed by a thread. If background processes still hold the output
/// when it's finished, the thread goes on printing until tk exits, because they are terminated by SIGPIPE
/// if nobody reads their output, e.g. a server started by the first task and used by the second one.
#[derive(Default)]
struct OutputCollector {
    state: Mutex<OutputState>,
    ended: Condvar,
}

#[derive(Default)]
struct OutputState {
    /// Output that is already printed
    content: Vec<u8>,
    /// All processes closed the output
    ended: bool,
    /// The thread is waiting for output since then, and `None` while it's printing
    reading_since: Option<Instant>,
    /// Size of the output printed after the process exited, and `None` if it's running
    size_after_exit: Option<usize>,
    /// The pipe was empty after the process exited, so all of its own output is printed
    drained: bool,
    /// The output is finished, and nothing is collected any more
    finished: bool,
}

impl OutputCollector {
    /// Start a thread to print and collect the output.
    fn start<W: Write + 'static>(output: impl Read + Send + 'static, console: fn() -> W) -> Arc<Self> {
        let collector = Arc::new(OutputCollector::default());
        let thread_collector = collector.clone();
        std::thread::spawn(move || {
            // the thread may outlive `SigpipeIgnoredGuard`, and writing should not terminate tk
            block_sigpipe();
            thread_collector.forward(output, console());
        });
        collector
    }

    /// Print output of the process to console as soon as it arrives, and collect all of it.
    /// Failures of printing are ignored, e.g. the reader of `tk hello | head -1` exits early,
    /// because the process should finish and its output is still required by the notification.
    fn forward(&self, mut output: impl Read, mut console: impl Write) {
        let mut buffer = [0; 8192];
        loop {
            let exited = {
                let mut state = self.state.lock().unwrap();
                state.reading_since = Some(Instant::now());
                state.size_after_exit.is_some()
            };
            let size = output.read(&mut buffer).unwrap_or(0);
            self.state.lock().unwrap().reading_since = None;
            if size == 0 {
                break;
            }
            let content = &buffer[..size];
            let _ = console.write_all(content).and_then(|_| console.flush());
            let mut state = self.state.lock().unwrap();
            if !state.finished {
                state.content.extend_from_slice(content);
            }
            if let Some(size_after_exit) = &mut state.size_after_exit {
                *size_after_exit += size;
                // reading less than requested means that nothing is left in the pipe
                state.drained |= *size_after_exit >= MAX_PIPE_CAPACITY || exited && size < buffer.len();
            }
        }
        self.state.lock().unwrap().ended = true;
        self.ended.notify_all();
    }

    fn process_exited(&self) {
        self.state.lock().unwrap().size_after_exit = Some(0);
    }

    /// Wait for the end of the output, and return the output and whether it's ended.
    /// After the deadline, wait only until the output of the process itself is printed, which may take a while
    /// if the console is slow, such as `tk hello | less`.
    fn finish(&self, deadline: Instant) -> (String, bool) {
        let mut state = self.state.lock().unwrap();
        while !state.ended {
            let empty = state.reading_since.is_some_and(|since| since.elapsed() >= EMPTY_PIPE_PERIOD);
            if Instant::now() >= deadline && (state.drained || empty) {
                break;
            }
            state = self.ended.wait_timeout(state, Duration::from_millis(20)).unwrap().0;
        }
        state.finished = true;
        let content = std::mem::take(&mut state.content);
        (String::from_utf8_lossy(&content).to_string(), state.ended)
    }
}

/// Block SIGPIPE for the current thread, so that writing to a closed pipe always returns an error.
fn block_sigpipe() {
    #[cfg(unix)]
    unsafe {
        let mut signals = std::mem::zeroed();
        libc::sigemptyset(&mut signals);
        libc::sigaddset(&mut signals, libc::SIGPIPE);
        libc::pthread_sigmask(libc::SIG_BLOCK, &signals, std::ptr::null_mut());
    }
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

/// Stdout of a command that lists tasks, or an error with the reason printed by the command if it fails.
pub fn capture_task_list(command_name: &str, args: &[&str]) -> Result<String, Report<KeeperError>> {
    let output = capture_command_output(command_name, args)?;
    ensure_tasks_listed(command_name, args, &output)?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// List tasks from the usage printed by a script of the project, such as `task.sh`.
///
/// Such a script often exits with 1 after printing the usage, because no task is given.
/// So it's a failure only if there is no task in the usage.
pub fn list_tasks_from_usage<T>(
    command_name: &str,
    args: &[&str],
    parse_tasks: impl FnOnce(&str) -> Vec<T>,
) -> Result<Vec<T>, Report<KeeperError>> {
    let output = capture_command_output(command_name, args)?;
    let tasks = parse_tasks(&String::from_utf8_lossy(&output.stdout));
    if tasks.is_empty() {
        ensure_tasks_listed(command_name, args, &output)?;
    }
    Ok(tasks)
}

/// Turn a non-zero exit status into an error with stderr, or stdout if nothing is printed to stderr.
pub fn ensure_tasks_listed(command_name: &str, args: &[&str], output: &Output) -> Result<(), Report<KeeperError>> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = if stderr.trim().is_empty() { String::from_utf8_lossy(&output.stdout) } else { stderr };
    Err(listing_failed(command_name, args, &output.status, &reason))
}

/// Error of a command that can't list tasks. The command line is included, because the reason is only a summary.
pub fn listing_failed(command_name: &str, args: &[&str], status: &ExitStatus, reason: &str) -> Report<KeeperError> {
    let mut text = describe_command(Command::new(resolve_program(command_name)).args(args));
    if !status.success() {
        text.push_str(&format!(", exit code {}", exit_code(status)));
    }
    let summary = summarize_output(reason);
    if !summary.is_empty() {
        text.push_str(&format!(":\n{}", summary));
    }
    KeeperError::FailedToListTasks(text).into_report()
}

/// Remove ANSI escape codes, such as colors, which some tools print even if the output is not a terminal.
pub fn strip_ansi_codes(output: &str) -> Cow<'_, str> {
    Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").unwrap().replace_all(output, "")
}

/// First and last lines of the output without blank lines and ANSI escape codes. Both ends are required,
/// because the reason is at the beginning of most outputs, but at the end of a Python traceback.
fn summarize_output(output: &str) -> String {
    const HALF: usize = 5;
    // such as those of go-task
    let output = strip_ansi_codes(output);
    let mut lines: Vec<&str> = output.lines().map(str::trim_end).filter(|line| !line.is_empty()).collect();
    let omitted = format!("... ({} more lines)", lines.len().saturating_sub(HALF * 2));
    if lines.len() > HALF * 2 {
        lines.splice(HALF..lines.len() - HALF, [omitted.as_str()]);
    }
    lines.join("\n")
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
    fn test_run_user_command_line() {
        let env_vars = Some(HashMap::from([("TK_USER_ENV".to_owned(), "yes".to_owned())]));
        // builtins and keywords of shell, which are not programs in PATH
        for (command_line, code) in [
            ("exec sh -c 'test \"$TK_USER_ENV\" = yes && exit 3'", 3),
            (". /dev/null", 0),
            ("! false", 0),
            ("tk-no-such-command --port 1", 127),
        ] {
            let output = run_user_command_line(command_line, &None, &env_vars, false).unwrap();
            assert_eq!(exit_code(&output.status), code, "{}", command_line);
        }
        // only for command lines of users, and tk tells which tool is missing for built-in ones
        assert!(run_command_line("tk-no-such-command --port 1", false).is_err());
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

    #[cfg(not(windows))]
    #[test]
    fn test_append_args() {
        let args = ["--name", "a b", "$HOME;*", "it's", "hi!", "", "中文"];
        let quoted = r"--name 'a b' '$HOME;*' 'it'\''s' 'hi'\!'' '' '中文'";
        for command_line in [
            "server",
            "server --bind 0.0.0.0:$PORT",
            "FOO=bar exec server ${PORT:-80} *.js ~/a",
            "server 'a | b' \"c && d # e\" f\\;g h#i \"it's\"",
        ] {
            assert_eq!(append_args(command_line, &args).unwrap(), format!("{} {}", command_line, quoted));
            assert_eq!(append_args(command_line, &[]).unwrap(), command_line);
        }
        // the program gets them unchanged
        let command_and_args = split_command_line(&append_args("server", &args).unwrap()).unwrap();
        assert_eq!(command_and_args[1..], args);
        assert_eq!(append_args("npm run dev", &["--port", "1"]).unwrap(), "npm run dev -- --port 1");
    }

    #[test]
    fn test_append_args_unsupported() {
        for command_line in [
            "a | b",
            "a && b",
            "a; b",
            "a &",
            "(cd web && a)",
            "a > out.txt",
            "a $(b)",
            "a\nb",
            "a # comment",
            "# comment",
            "a \"b",
            ". ./env.sh",
            "",
        ] {
            let error = append_args(command_line, &["--name"]).unwrap_err();
            assert!(matches!(error.current_context(), KeeperError::FailedToRunTasks(_)), "{}", error);
            // nothing to append
            assert_eq!(append_args(command_line, &[]).unwrap(), command_line);
        }
        if cfg!(not(windows)) {
            for command_line in ["a 'b", "a \\"] {
                assert!(append_args(command_line, &["--name"]).is_err(), "{}", command_line);
            }
        }
    }

    #[test]
    fn test_append_args_for_shell() {
        let append = |program: &str, command_line: &str, args: &[&str]| {
            append_args_for_shell(ShellKind::of(program), command_line, args).ok()
        };
        for (program, command_line, args, expected) in [
            ("/bin/bash", "a", ["it's", "b\\"], Some(r"a 'it'\''s' 'b\'")),
            ("C:/Git/bin/bash.exe", "a \\; b", ["$HOME", "x"], Some(r"a \; b '$HOME' x")),
            ("cmd.exe", "a", ["b c", "$HOME"], Some("a \"b c\" \"$HOME\"")),
            ("cmd", "a", ["%PATH%", "x"], None),
            ("pwsh", "a", ["it's $x", "C:\\b"], Some(r"a 'it''s $x' 'C:\b'")),
            ("PowerShell.exe", "& 'my app' `; 'x | y'", ["--port", "1"], Some("& 'my app' `; 'x | y' --port 1")),
            ("pwsh", "a; b", ["x", "y"], None),
            ("pwsh", "a", ["say \"hi\"", ""], None),
            ("fish", "a", ["b c", "--x=$HOME"], Some("a 'b c' '--x=$HOME'")),
            // escaped in other ways than POSIX shells
            ("fish", "a", ["it's", "x"], None),
            ("nu", "a", ["b\\", "x"], None),
        ] {
            assert_eq!(append(program, command_line, &args).as_deref(), expected, "{} {}", program, command_line);
        }
        assert_eq!(ShellKind::of("bash").quote_program("/my dir/a").as_deref(), Some("'/my dir/a'"));
        assert_eq!(ShellKind::of("pwsh").quote_program("/my dir/a").as_deref(), Some("& '/my dir/a'"));
        assert_eq!(ShellKind::of("pwsh").quote_program("cargo").as_deref(), Some("cargo"));
    }

    #[test]
    fn test_place_args() {
        let place = |command_line: &str, args: &[&str]| {
            let command_and_args: Vec<&str> = command_line.split(' ').collect();
            place_args(&command_and_args, args).join(" ")
        };
        for command_line in [
            "npm run build",
            "npm.cmd run-script build",
            "/usr/bin/npm start",
            "npm --prefix web -s test",
            "PORT=80 exec npm run dev",
            "npm exec vite",
        ] {
            assert_eq!(place(command_line, &["--watch", "x"]), "-- --watch x", "{}", command_line);
            assert_eq!(place(command_line, &["--", "--watch"]), "-- --watch", "{}", command_line);
            assert_eq!(place(command_line, &[]), "", "{}", command_line);
        }
        for command_line in [
            "npm install",
            "npm run build -- --mode dev",
            "npm --prefix run install",
            "npm",
            "pnpm run build",
            "yarn run build",
            "echo npm run build",
        ] {
            assert_eq!(place(command_line, &["--watch"]), "--watch", "{}", command_line);
        }
    }

    #[test]
    fn test_quote_windows_arg() {
        for (arg, quoted) in [
            ("--out=C:\\dir\\", Some("--out=C:\\dir\\")),
            ("a b", Some("\"a b\"")),
            ("a&b|c", Some("\"a&b|c\"")),
            ("it's", Some("\"it's\"")),
            ("", Some("\"\"")),
            ("say \"hi\"", None),
            ("%PATH%", None),
            ("a b\\", None),
            ("a\nb", None),
        ] {
            assert_eq!(quote_windows_arg(arg).as_deref(), quoted, "{}", arg);
        }
    }

    #[test]
    #[cfg(unix)]
    fn test_run_pipe_line() {
        assert!(run_command_line("ls -al | wc -l", true).unwrap().status.success());
    }

    #[cfg(unix)]
    #[test]
    fn test_run_command_with_input() {
        // arguments of the script, which is read from stdin
        let script = r#"test "$#" = 3 && test "$1" = --name && test "$2" = 'a  $b' && test -z "$3""#;
        let output = run_command_with_input("sh", &["-s", "--", "--name", "a  $b", ""], script, true).unwrap();
        assert!(output.status.success());
        assert!(run_command_with_input("tk-no-such-command", &["-"], script, false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn test_run_command_with_input_not_read() {
        // larger than the pipe buffer, so writing fails after the process exits
        let input = "x".repeat(1024 * 1024);
        for code in [0, 3] {
            let output = run_command_with_input("sh", &["-c", &format!("exit {}", code)], &input, false).unwrap();
            assert_eq!(exit_code(&output.status), code);
        }
        // all input is received, and then the end of input
        let script = format!("test \"$(wc -c)\" -eq {}", input.len());
        let output = run_command_with_input("sh", &["-c", &script], &input, false).unwrap();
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
    fn test_describe_command_without_passwords() {
        let mut command = Command::new("usql");
        command.args(["-c", "select 1", "postgres://u:s3cret@h/db"]);
        assert_eq!(describe_command(&command), r#""usql" "-c" "select 1" "postgres://u:***@h/db""#);
    }

    #[test]
    fn test_redact_passwords() {
        for (text, redacted) in [
            ("postgres://u:s3cret@h:5432/db?sslmode=disable", "postgres://u:***@h:5432/db?sslmode=disable"),
            ("redis://:s3cret@h", "redis://:***@h"),
            ("jdbc:odbc+postgres://u:s3cret@h", "jdbc:odbc+postgres://u:***@h"),
            // `@` and `:` in the user or the password
            ("mysql://u@server:s3:c@ret@h/db", "mysql://u@server:***@h/db"),
            ("mongodb://u:s3cret@h1:1,h2:2/db", "mongodb://u:***@h1:1,h2:2/db"),
            // without `//`
            ("mysql:u:s3cret@h/db", "mysql:u:***@h/db"),
            ("DSN_URL=my:u:s3cret@h tk now", "DSN_URL=my:u:***@h tk now"),
            // in a task name
            ("greet[pg://u:s3cret@h/db]", "greet[pg://u:***@h/db]"),
            ("greet[my:u:s3cret@h]", "greet[my:u:***@h]"),
            ("greet[Bob,my:u:s3cret@h/db]", "greet[Bob,my:u:***@h/db]"),
            // in a shell command line
            (
                "psql 'pg://u:s3cret@h/a' && psql \"pg://u:s3cret@h/b\" | tee a@b",
                "psql 'pg://u:***@h/a' && psql \"pg://u:***@h/b\" | tee a@b",
            ),
            ("sqlserver://h?user=u&Password=s3cret&x=1", "sqlserver://h?user=u&Password=***&x=1"),
            ("Server=h;Pwd=s3cret;Port=1", "Server=h;Pwd=***;Port=1"),
        ] {
            assert_eq!(redact_passwords(text), redacted);
        }
        for text in [
            "",
            "https://example.com:8080/@scope/a",
            "ssh://git@github.com:22/a",
            "git@github.com:a/b",
            "sqlite3:demo.sqlite3",
            "com.google.guava:guava:33.0@jar",
            "npm:pkg@1.0",
            "a::b@c",
            "http://h/a?passwords=1",
        ] {
            assert_eq!(redact_passwords(text), text);
        }
    }

    #[test]
    fn test_redact_passwords_in_output() {
        for (text, redacted) in [
            ("a\npg://u:s3cret@h/a\r\nmysql:u:s3cret@h/b\n", "a\npg://u:***@h/a\r\nmysql:u:***@h/b\n"),
            // JSON without spaces
            (
                r#"{"a":"pg://u:s3c@ret@h","b":"my:u:s3cret@h","c":"http://h?pwd=s3cret","d":"a@b"}"#,
                r#"{"a":"pg://u:***@h","b":"my:u:***@h","c":"http://h?pwd=***","d":"a@b"}"#,
            ),
            // the color is still reset
            ("\x1b[1mcurl http://h?pwd=s3cret\x1b[0m\n", "\x1b[1mcurl http://h?pwd=***\x1b[0m\n"),
        ] {
            assert_eq!(redact_passwords_in_output(text), redacted);
        }
        for text in [
            r#"{"url":"https://example.com","email":"a@b.com"}"#,
            r#"{"url":"http://localhost:3000","email":"a@b.com"}"#,
            r#"{"a":"b:c:d","e":"x@y"}"#,
            "\x1b[36mhttp://localhost:3000\x1b[39m,a@b.com",
        ] {
            assert_eq!(redact_passwords_in_output(text), text);
        }
    }

    #[test]
    fn test_errors_without_passwords() {
        let url = "pg://u:s3cret@h/db";
        for error in [
            append_args(&format!("psql {} | cat", url), &["-c"]).unwrap_err(),
            append_args("psql | cat", &[url]).unwrap_err(),
            append_args(&format!("psql \"{}", url), &["-c"]).unwrap_err(),
        ] {
            assert!(error.to_string().contains("pg://u:***@h/db"), "{}", error);
        }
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
        let forward = |console: &mut dyn Write| {
            let collector = OutputCollector::default();
            collector.forward(content.as_bytes(), console);
            collector.finish(Instant::now())
        };
        assert_eq!(forward(&mut ClosedConsole), (content.clone(), true));
        let mut console = Vec::new();
        assert_eq!(forward(&mut console), (content.clone(), true));
        assert_eq!(console, content.as_bytes());
    }

    #[test]
    fn test_summarize_output() {
        assert_eq!(summarize_output(""), "");
        assert_eq!(summarize_output("\n  \r\n"), "");
        assert_eq!(summarize_output("error: a\r\n\n  | ^\n"), "error: a\n  | ^");
        // output of go-task 3.55.0
        assert_eq!(summarize_output("  2 | \x1b[33mtasks\x1b[0m\x1b[1m\x1b[30m:\x1b[0m\n"), "  2 | tasks:");
        let lines = |range: std::ops::RangeInclusive<i32>| range.map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
        assert_eq!(summarize_output(&lines(1..=10)), lines(1..=10));
        assert_eq!(
            summarize_output(&lines(1..=30)),
            format!("{}\n... (20 more lines)\n{}", lines(1..=5), lines(26..=30))
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_capture_task_list() {
        let capture = |script: &str| capture_task_list("sh", &["-c", script]).map_err(|err| err.to_string());
        let error = |script: &str, text: &str| {
            Err(format!("TK-100503: failed to list tasks by \"sh\" \"-c\" {:?}, exit code {}", script, text))
        };
        // warnings are ignored
        assert_eq!(capture("echo hello; echo warning >&2"), Ok("hello\n".to_owned()));
        let script = "echo hello; echo bad >&2; exit 3";
        assert_eq!(capture(script), error(script, "3:\nbad"));
        let script = "echo bad; exit 3";
        assert_eq!(capture(script), error(script, "3:\nbad"));
        assert_eq!(capture("exit 3"), error("exit 3", "3"));
        assert_eq!(capture("kill -9 $$"), error("kill -9 $$", "137"));
    }

    #[cfg(unix)]
    #[test]
    fn test_list_tasks_from_usage() {
        let list = |script: &str| {
            list_tasks_from_usage("sh", &["-c", script], |text| text.lines().map(str::to_owned).collect::<Vec<_>>())
        };
        assert_eq!(list("echo start; exit 1").unwrap(), ["start"]);
        assert!(list("exit 0").unwrap().is_empty());
        assert!(list("echo bad >&2; exit 1").unwrap_err().to_string().ends_with("exit code 1:\nbad"));
    }

    #[test]
    fn test_and_then() {
        let output = |stdout: Option<&str>, stderr: Option<&str>| CommandOutput {
            status: ExitStatus::default(),
            stdout: stdout.map(str::to_owned),
            stderr: stderr.map(str::to_owned),
        };
        let joined = CommandOutput::default()
            .and_then(|| Ok(output(Some("1\n"), None)))
            .and_then(|first| first.and_then(|| Ok(output(Some("2\n"), Some("e2\n")))))
            .and_then(|second| second.and_then(|| Ok(output(None, Some("e3\n")))))
            .unwrap();
        assert_eq!(joined.stdout.as_deref(), Some("1\n2\n"));
        assert_eq!(joined.stderr.as_deref(), Some("e2\ne3\n"));
    }

    #[cfg(unix)]
    #[test]
    fn test_and_then_stops_at_failure() {
        let step = |script: &str| intercept_output(Command::new("sh").args(["-c", script]), None);
        let output = step("echo 1").unwrap().and_then(|| step("echo 2; exit 3")).unwrap();
        let output = output.and_then(|| panic!("executed after the failed step")).unwrap();
        assert_eq!(exit_code(&output.status), 3);
        assert_eq!(output.stdout.as_deref(), Some("1\n2\n"));
    }

    #[cfg(unix)]
    #[test]
    fn test_describe_failure() {
        let step = |script: &str| intercept_output(Command::new("sh").args(["-c", script]), None);
        let missing = || run_command("tk-no-such-command", &[], false);
        let error = r#"TK-100500: failed to run tasks: "tk-no-such-command": No such file or directory (os error 2)"#;
        assert_eq!(describe_failure(&missing().err().unwrap()), (None, format!("{}\n", error)));
        // outputs of the previous steps are kept in the execution order, even if tasks are nested
        let nested = || step("echo 2; printf e2 >&2").unwrap().and_then(missing);
        let err = step("echo 1; echo e1 >&2").unwrap().and_then(nested).err().unwrap();
        assert_eq!(describe_failure(&err), (Some("1\n2\n".to_owned()), format!("e1\ne2\n{}\n", error)));
    }

    #[cfg(unix)]
    #[test]
    fn test_intercept_output_with_input() {
        // both the input and the output are larger than the pipe buffer
        let input = "hello\n".repeat(100_000);
        let output = intercept_output(Command::new("sh").args(["-c", "tail -c 600000"]), Some(&input)).unwrap();
        assert!(output.stdout.as_deref() == Some(&input));
        // not read by the process
        let output = intercept_output(Command::new("sh").args(["-c", "echo hi; exit 3"]), Some(&input)).unwrap();
        assert_eq!((exit_code(&output.status), output.stdout.as_deref()), (3, Some("hi\n")));
    }

    #[test]
    fn test_intercept_output() {
        let mut command = Command::new("java");
        command.args(["-version"]);
        let output = intercept_output(&mut command, None).unwrap();
        assert!(output.status.success());
        let stderr = output.stderr.unwrap();
        assert!(stderr.contains("version \""), "{}", stderr);
    }
}
