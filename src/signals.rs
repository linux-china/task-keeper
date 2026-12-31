//! Signals to stop tk: Ctrl+C, SIGTERM and SIGHUP. While a task process is running, tk lets it clean up and exit,
//! then tk exits with its exit code. Otherwise tk is terminated immediately.
//!
//! The terminal sends Ctrl+C to all processes in the foreground, so tk only waits for them. But SIGTERM is often sent
//! to tk only, by `kill`, Docker or CI, and so is SIGHUP if tk is started by the terminal directly. They are forwarded.

use crate::command_utils::{describe_command, SigpipeIgnoredGuard};
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report, ResultExt};
use std::io;
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

/// Number of tasks running in the foreground
static RUNNING_CHILDREN: AtomicUsize = AtomicUsize::new(0);

/// The signal received while a task process was running: SIGINT of Ctrl+C, SIGTERM or SIGHUP. 0 if there is none.
static INTERRUPTED_BY: AtomicI32 = AtomicI32::new(0);

/// SIGINT, which is used for Ctrl+C on Windows too
const SIGINT: i32 = 2;

pub fn install_handlers() {
    install_ctrlc_handler();
    #[cfg(unix)]
    forwarding::install_handler();
}

/// Install Ctrl+C handler like cargo/just: while a task process is running, tk ignores Ctrl+C,
/// because the process receives the same signal from terminal. Otherwise tk exits immediately with 130.
fn install_ctrlc_handler() {
    // SIGINT is ignored by `tk start &` of a script, and tasks inherit it only if there is no handler
    #[cfg(unix)]
    if is_ignored(SIGINT) {
        return;
    }
    let _ = ctrlc::set_handler(|| {
        if RUNNING_CHILDREN.load(Ordering::SeqCst) == 0 {
            std::process::exit(128 + SIGINT);
        }
        INTERRUPTED_BY.store(SIGINT, Ordering::SeqCst);
    });
    // The handler above runs in another thread, and the task process may exit before it's executed.
    // This one runs in the signal handler, before tk knows that the process exited, and calls the one above.
    #[cfg(unix)]
    unsafe {
        let _ = signal_hook_registry::register(SIGINT, || INTERRUPTED_BY.store(SIGINT, Ordering::SeqCst));
    }
}

/// Check whether the signal is ignored by the parent process of tk. It should be called before a handler is installed.
#[cfg(unix)]
fn is_ignored(signal: i32) -> bool {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut action) == 0 && action.sa_sigaction == libc::SIG_IGN
    }
}

/// Check whether tk was asked to stop while a task process was running. Its exit code doesn't always tell it.
pub fn is_interrupted() -> bool {
    INTERRUPTED_BY.load(Ordering::SeqCst) != 0
}

/// Exit code of tk if there are tasks that are not executed because of the signal, as for a process killed by it
pub fn interrupted_exit_code() -> i32 {
    128 + INTERRUPTED_BY.load(Ordering::SeqCst)
}

/// Exit with the exit code of tasks. If they are stopped by SIGTERM or SIGHUP of tk, tk is terminated by the signal
/// too, instead of exiting with 143. It's the same for shells, but systemd takes the exit code as a failure.
pub fn exit(code: i32) -> ! {
    #[cfg(unix)]
    {
        let signal = INTERRUPTED_BY.load(Ordering::SeqCst);
        if forwarding::SIGNALS.contains(&signal) && code == 128 + signal {
            let _ = io::Write::flush(&mut io::stdout());
            forwarding::terminate_by(signal);
        }
    }
    std::process::exit(code)
}

/// Mark a task process running until the guard is dropped. SIGPIPE is ignored in the meantime,
/// because the process may close its stdin early, and tk should wait for it even if stdout is closed.
pub struct RunningChildGuard {
    _sigpipe: SigpipeIgnoredGuard,
}

impl RunningChildGuard {
    pub fn new() -> Self {
        RUNNING_CHILDREN.fetch_add(1, Ordering::SeqCst);
        RunningChildGuard {
            _sigpipe: SigpipeIgnoredGuard::new(),
        }
    }

    /// Start a task process, unless tk was asked to stop. `wait` is required afterwards.
    pub fn spawn(&self, command: &mut Command) -> Result<Child, Report<KeeperError>> {
        // a signal is either forwarded to the process, or prevents it from being started
        #[cfg(unix)]
        let mut processes = forwarding::TASK_PROCESSES.lock().unwrap();
        if is_interrupted() {
            return Err(KeeperError::Interrupted.into_report());
        }
        let child = command
            .spawn()
            .change_context_lazy(|| KeeperError::FailedToRunTasks(describe_command(command)))?;
        #[cfg(unix)]
        processes.push(forwarding::TaskProcess::new(child.id()));
        Ok(child)
    }

    /// Wait for a process started by `spawn`, and also for commands of a shell that was stopped by SIGTERM.
    pub fn wait(&self, child: &mut Child) -> io::Result<ExitStatus> {
        #[cfg(unix)]
        forwarding::wait_until_exited(child.id());
        let status = child.wait();
        #[cfg(unix)]
        forwarding::wait_for_commands(child.id());
        status
    }
}

impl Drop for RunningChildGuard {
    fn drop(&mut self) {
        RUNNING_CHILDREN.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(unix)]
mod forwarding {
    use super::{is_ignored, INTERRUPTED_BY, RUNNING_CHILDREN};
    use std::io::{self, Read};
    use std::os::fd::AsRawFd;
    use std::path::Path;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    pub const SIGNALS: [i32; 2] = [libc::SIGTERM, libc::SIGHUP];

    /// Programs that don't forward signals to their commands: shells, including `busybox` of Alpine,
    /// `npm` etc. installed by Volta, and `go run`.
    const NOT_FORWARDING: [&str; 11] =
        ["sh", "bash", "dash", "zsh", "ksh", "mksh", "ash", "fish", "busybox", "volta-shim", "go"];

    pub static TASK_PROCESSES: Mutex<Vec<TaskProcess>> = Mutex::new(Vec::new());

    /// A running process started by tk
    pub struct TaskProcess {
        id: i32,
        /// The process exited, and its ID may be used by another one
        exited: bool,
        /// Commands of its shells that SIGTERM was forwarded to, see `find_commands`. The shells may be terminated
        /// before they finish.
        commands: Vec<i32>,
    }

    impl TaskProcess {
        pub fn new(id: u32) -> Self {
            TaskProcess { id: id as i32, exited: false, commands: vec![] }
        }
    }

    /// Forward signals by a thread, because locks are not allowed in signal handlers.
    pub fn install_handler() {
        let Ok((mut reader, writer)) = io::pipe() else {
            return;
        };
        let forwarding = std::thread::Builder::new().spawn(move || {
            let mut signal = [0];
            while reader.read_exact(&mut signal).is_ok() {
                forward(signal[0].into());
            }
        });
        if forwarding.is_err() {
            return;
        }
        let writer = Arc::new(writer);
        for signal in SIGNALS {
            // SIGHUP is ignored by `nohup tk start`, and tasks inherit it
            if is_ignored(signal) {
                continue;
            }
            let writer = writer.clone();
            let handler = move || {
                INTERRUPTED_BY.store(signal, Ordering::SeqCst);
                let message = [signal as u8];
                unsafe {
                    libc::write(writer.as_raw_fd(), message.as_ptr().cast(), message.len());
                }
            };
            unsafe {
                let _ = signal_hook_registry::register(signal, handler);
            }
        }
    }

    /// Send the signal to all task processes, or terminate tk if there is none.
    fn forward(signal: i32) {
        // no process is started until tk is terminated
        let mut processes = TASK_PROCESSES.lock().unwrap();
        if RUNNING_CHILDREN.load(Ordering::SeqCst) == 0 {
            terminate_by(signal);
        }
        let all_processes = list_processes();
        for process in processes.iter_mut() {
            let mut commands = std::mem::take(&mut process.commands);
            if !process.exited {
                let targets = if signal == libc::SIGHUP {
                    find_group_members(process.id, &all_processes)
                } else {
                    find_commands(process.id, &all_processes)
                };
                for id in targets {
                    if !commands.contains(&id) {
                        commands.push(id);
                    }
                }
                send(process.id, signal);
            }
            commands.retain(|id| send(*id, signal));
            // SIGHUP is often ignored by a server in the background, which should run after the terminal is closed
            if signal == libc::SIGTERM {
                process.commands = commands;
            }
        }
    }

    fn send(id: i32, signal: i32) -> bool {
        unsafe { libc::kill(id, signal) == 0 }
    }

    /// Terminate tk by the default action of the signal, so that the parent process knows the reason.
    pub fn terminate_by(signal: i32) -> ! {
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        // the default action is ignored for the first process of a container
        std::process::exit(128 + signal)
    }

    /// Wait for the process without reading its status. Its ID can't be used by another process until then,
    /// so signals are never forwarded to a wrong process.
    pub fn wait_until_exited(id: u32) {
        let options = libc::WEXITED | libc::WNOWAIT;
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            while libc::waitid(libc::P_PID, id as libc::id_t, &mut info, options) == -1
                && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
            {}
        }
        for process in TASK_PROCESSES.lock().unwrap().iter_mut().filter(|process| process.id == id as i32) {
            process.exited = true;
        }
    }

    /// Wait for commands of the exited shell, if they are being stopped: a container is killed once tk exits.
    pub fn wait_for_commands(id: u32) {
        loop {
            {
                let mut processes = TASK_PROCESSES.lock().unwrap();
                processes.retain_mut(|process| {
                    if process.id != id as i32 || !process.exited {
                        return true;
                    }
                    process.commands.retain(|id| is_running(*id));
                    !process.commands.is_empty()
                });
                if !processes.iter().any(|process| process.id == id as i32 && process.exited) {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn is_running(id: i32) -> bool {
        // its parent is tk now if tk is the first process of a container
        let reaped = unsafe { libc::waitpid(id, std::ptr::null_mut(), libc::WNOHANG) == id };
        !reaped && send(id, 0) && !is_zombie(id)
    }

    /// Commands started by the shells of a task, which nobody else forwards SIGTERM to. They may be started indirectly:
    /// make, just and npm forward it only to their shells. Children of other programs are left to them, because
    /// they may be disturbed by getting it twice, such as workers of a server.
    fn find_commands(id: i32, processes: &[Process]) -> Vec<i32> {
        let mut commands = vec![];
        let mut parents: Vec<&Process> = processes.iter().filter(|process| process.id == id).collect();
        while let Some(parent) = parents.pop() {
            for process in processes.iter().filter(|process| process.parent == parent.id) {
                if !parent.forwards {
                    commands.push(process.id);
                }
                parents.push(process);
            }
        }
        commands
    }

    /// All processes started by the task in the process group of tk. The terminal sends SIGHUP to all of them when it's
    /// closed, so make and just don't forward it, and only wait for their commands.
    fn find_group_members(id: i32, processes: &[Process]) -> Vec<i32> {
        let mut members = vec![];
        let mut parents = vec![id];
        while let Some(parent) = parents.pop() {
            let children = processes.iter().filter(|process| process.parent == parent).map(|process| process.id);
            parents.extend(children.clone());
            members.extend(children.filter(|id| unsafe { libc::getpgid(*id) == libc::getpgrp() }));
        }
        members
    }

    #[derive(Debug, PartialEq)]
    struct Process {
        id: i32,
        parent: i32,
        /// It's not one of `NOT_FORWARDING`
        forwards: bool,
    }

    /// Check the path of the executable, which is that of the shell for a script. `-sh` is a login shell.
    fn forwards_signals(program: &Path) -> bool {
        let name = program.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        !NOT_FORWARDING.contains(&name.trim_start_matches('-'))
    }

    /// `ps` is often not installed in containers of Linux.
    #[cfg(target_os = "linux")]
    fn list_processes() -> Vec<Process> {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return vec![];
        };
        entries
            .flatten()
            .filter_map(|entry| {
                let id = entry.file_name().to_str()?.parse().ok()?;
                let (_, parent) = read_stat(id)?;
                // it's not readable for processes of other users
                let program = std::fs::read_link(entry.path().join("exe")).unwrap_or_default();
                Some(Process { id, parent, forwards: forwards_signals(&program) })
            })
            .collect()
    }

    #[cfg(not(target_os = "linux"))]
    fn list_processes() -> Vec<Process> {
        let output = std::process::Command::new("ps").args(PS_ARGS).output();
        output.map_or(vec![], |output| parse_processes(&String::from_utf8_lossy(&output.stdout)))
    }

    #[cfg(any(test, not(target_os = "linux")))]
    const PS_ARGS: [&str; 7] = ["-A", "-o", "pid=", "-o", "ppid=", "-o", "comm="];

    #[cfg(any(test, not(target_os = "linux")))]
    fn parse_processes(text: &str) -> Vec<Process> {
        let parse = |line: &str| {
            let (id, line) = line.trim_start().split_once(' ')?;
            let (parent, program) = line.trim_start().split_once(' ')?;
            let forwards = forwards_signals(Path::new(program.trim()));
            Some(Process { id: id.parse().ok()?, parent: parent.parse().ok()?, forwards })
        };
        text.lines().filter_map(parse).collect()
    }

    /// State and parent of the process
    #[cfg(target_os = "linux")]
    fn read_stat(id: i32) -> Option<(char, i32)> {
        let stat = std::fs::read(format!("/proc/{}/stat", id)).ok()?;
        let stat = String::from_utf8_lossy(&stat);
        // the name is in parentheses, and may contain any character
        let mut fields = stat[stat.rfind(')')? + 1..].split_whitespace();
        Some((fields.next()?.chars().next()?, fields.next()?.parse().ok()?))
    }

    /// Check whether the process exited, but its parent doesn't read the status, such as the first process of
    /// a container.
    #[cfg(target_os = "linux")]
    fn is_zombie(id: i32) -> bool {
        read_stat(id).is_none_or(|(state, _)| state == 'Z')
    }

    /// launchd reads the status of all processes without parent.
    #[cfg(not(target_os = "linux"))]
    fn is_zombie(_id: i32) -> bool {
        false
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn process(id: i32, parent: i32, program: &str) -> Process {
            Process { id, parent, forwards: forwards_signals(Path::new(program)) }
        }

        #[test]
        fn test_find_commands() {
            // `(cd web && npm start) | tee log`, whose npm is installed by Volta and runs `node server.js`
            // with a worker, and `cd web && node server.js` of Makefile
            let processes = [
                process(1, 0, "/sbin/init"),
                process(10, 1, "/usr/bin/dash"),
                process(11, 10, "/usr/bin/dash"),
                process(12, 11, "/root/.volta/bin/volta-shim"),
                process(13, 12, "/usr/bin/node"),
                process(14, 13, "/usr/bin/dash"),
                process(15, 14, "/usr/bin/node"),
                process(16, 15, "/usr/bin/node"),
                process(17, 10, "/usr/bin/tee"),
                process(20, 1, "/usr/bin/make"),
                process(21, 20, "/usr/bin/dash"),
                process(22, 21, "/usr/bin/node"),
            ];
            let find = |id| {
                let mut commands = find_commands(id, &processes);
                commands.sort();
                commands
            };
            // npm and make forward the signal to their shells, and the server to its worker
            assert_eq!(find(10), [11, 12, 13, 15, 17]);
            assert_eq!(find(20), [22]);
            assert!(find(15).is_empty());
            assert!(find(99).is_empty());
        }

        #[test]
        fn test_parse_processes() {
            let text = "    1     0 /sbin/launchd\n  310     1 -zsh\n 4021   310 /usr/bin/make\n\
                        \x204022  4021 /Applications/My App/node\n invalid\n";
            let expected = [
                Process { id: 1, parent: 0, forwards: true },
                Process { id: 310, parent: 1, forwards: false },
                Process { id: 4021, parent: 310, forwards: true },
                Process { id: 4022, parent: 4021, forwards: true },
            ];
            assert_eq!(parse_processes(text), expected);
        }

        /// Both ways to list processes find a command of the shell.
        #[test]
        fn test_list_processes() {
            let mut shell = std::process::Command::new("sh")
                .args(["-c", "sleep 20 & echo $!; wait"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut line = String::new();
            io::BufRead::read_line(&mut io::BufReader::new(shell.stdout.take().unwrap()), &mut line).unwrap();
            let command: i32 = line.trim().parse().unwrap();
            let listed = find_commands(shell.id() as i32, &list_processes());
            // it may be not installed
            let printed = std::process::Command::new("ps").args(PS_ARGS).output().map(|output| {
                find_commands(shell.id() as i32, &parse_processes(&String::from_utf8_lossy(&output.stdout)))
            });
            let running = is_running(command);
            send(command, libc::SIGKILL);
            shell.wait().unwrap();
            assert_eq!(listed, [command]);
            assert_eq!(printed.unwrap_or(vec![command]), [command]);
            assert!(running);
        }
    }
}
