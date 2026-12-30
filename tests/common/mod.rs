//! Helpers shared by tests

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Shell script of a process that creates the file `started`, handles Ctrl+C and exits with 0, as many dev servers do.
/// It takes a while to exit, so that tk handles Ctrl+C before that.
pub const SERVER: &str = "trap 'sleep 0.3; exit 0' INT; touch started; while :; do sleep 0.05; done";

/// Message of tk if Ctrl+C is pressed before all tasks are executed
pub const INTERRUPTED: &str = "[tk] interrupted, and the remaining tasks are not executed\n";

/// Run tk, and press Ctrl+C once the file `started` is created in the directory: the terminal sends SIGINT to tk and
/// its task, which are in the same process group.
pub fn interrupt(dir: &Path, command: &mut Command) -> Output {
    let mut child =
        command.process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !dir.join("started").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let group = format!("-{}", child.id());
    assert!(Command::new("kill").args(["-INT", "--", &group]).status().unwrap().success());
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = Command::new("kill").args(["-KILL", "--", &group]).status();
            panic!("tk is not stopped by Ctrl+C");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}
