//! Helpers shared by tests, each of which uses only some of them
#![allow(dead_code)]

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Shell script of a process that creates the file `started`, handles Ctrl+C and exits with 0, as many dev servers do.
/// It takes a while to exit, so that tk handles Ctrl+C before that.
pub const SERVER: &str = "trap 'sleep 0.3; exit 0' INT; touch started; while :; do sleep 0.05; done";

/// Message of tk if Ctrl+C is pressed before all tasks are executed
pub const INTERRUPTED: &str = "[tk] interrupted, and the remaining tasks are not executed\n";

/// Don't ignore signals that are ignored by the tests, which may be run by `cargo test &` of a script or `nohup`:
/// tk and its tasks would ignore them too.
pub fn restore_signals(command: &mut Command) -> &mut Command {
    unsafe {
        command.pre_exec(|| {
            for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        })
    }
}

/// Run tk, and press Ctrl+C once the file `started` is created in the directory: the terminal sends SIGINT to tk and
/// its task, which are in the same process group.
pub fn interrupt(dir: &Path, command: &mut Command) -> Output {
    stop(dir, command, "INT", true)
}

/// Run tk, and send the signal once the file `started` is created in the directory, either to its process group,
/// or only to tk.
pub fn stop(dir: &Path, command: &mut Command, signal: &str, to_group: bool) -> Output {
    let mut child =
        restore_signals(command).process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    // tk may exit before that if the test is wrong
    while child.try_wait().unwrap().is_none() && !dir.join("started").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let group = format!("-{}", child.id());
    let target = if to_group { group.clone() } else { child.id().to_string() };
    assert!(Command::new("kill").args([&format!("-{signal}"), "--", &target]).status().unwrap().success());
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = Command::new("kill").args(["-KILL", "--", &group]).status();
            panic!("tk is not stopped by SIG{signal}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}
