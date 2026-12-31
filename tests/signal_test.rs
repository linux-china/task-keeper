//! SIGTERM and SIGHUP may be sent to tk only, such as by Docker, and they are forwarded to its tasks
#![cfg(unix)]

mod common;

use common::{interrupt, stop, INTERRUPTED};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// It cleans up before it exits with 0, and `$1` is its name. It exits by itself if it gets no signal.
const SERVER: &str = "trap 'sleep 0.3; touch $1.cleaned; exit 0' TERM HUP\n\
                      echo $$ > $1.pid; touch started; for i in $(seq 200); do sleep 0.05; done\n";

const PROCFILE: &str = "web: sh ./server.sh web\n\
                        shell: cd . && sh ./server.sh shell; touch executed\n\
                        script: sh ./script.sh\n\
                        make: make server\n\
                        plain: echo $$ > plain.pid && touch started && exec sleep 10\n\
                        after: touch executed\n";

const SIGNALS: [(&str, i32); 2] = [("TERM", libc::SIGTERM), ("HUP", libc::SIGHUP)];

fn create_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, content) in [
        ("Procfile", PROCFILE),
        ("server.sh", SERVER),
        ("script.sh", "sh ./server.sh script\ntouch executed\n"),
        ("Makefile", "server:\n\tcd . && sh ./server.sh make\n"),
    ] {
        std::fs::write(dir.path().join(name), content).unwrap();
    }
    dir
}

fn tk(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    configure(&mut command, dir);
    command.args(args);
    command
}

fn configure(command: &mut Command, dir: &Path) {
    command.current_dir(dir).env("HOME", dir).stdin(Stdio::null());
    // the tests may be run by tk with notifications enabled
    for name in ["TK_TASK_ID", "TK_REPORTED_TASK_ID", "S3_BUCKET", "NATS_URL"] {
        command.env_remove(name);
    }
}

/// Wait until the process exits, and return whether it does.
fn is_stopped(dir: &Path, name: &str) -> bool {
    let id: i32 = std::fs::read_to_string(dir.join(format!("{name}.pid"))).unwrap().trim().parse().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while unsafe { libc::kill(id, 0) } == 0 {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

#[test]
fn test_task_cleans_up() {
    for (signal, _) in SIGNALS {
        // output is intercepted if `TK_TASK_ID` is set
        for (args, task_id) in [(&["web"][..], ""), (&["web"], "1"), (&["--", "sh", "server.sh", "web"], "")] {
            let project = create_project();
            let dir = project.path();
            let output = stop(dir, tk(dir, args).env("TK_TASK_ID", task_id), signal, false);
            // tk waits for the task, and its exit code is that of the task
            assert!(dir.join("web.cleaned").exists(), "{signal} {args:?}: {output:?}");
            assert_eq!(output.status.code(), Some(0), "{signal} {args:?}: {output:?}");
        }
    }
}

/// systemd takes the exit code 143 as a failure, but not SIGTERM.
#[test]
fn test_tk_is_terminated_by_the_same_signal() {
    for (signal, number) in SIGNALS {
        let project = create_project();
        let dir = project.path();
        let start = Instant::now();
        let output = stop(dir, &mut tk(dir, &["plain"]), signal, false);
        assert_eq!(output.status.signal(), Some(number), "{signal}: {output:?}");
        // the output ends only after the task exits, which takes 10 seconds without the signal
        assert!(start.elapsed() < Duration::from_secs(5), "{signal}: {output:?}");
        assert!(is_stopped(dir, "plain"), "{signal}");
    }
}

/// Shells don't forward signals, and make doesn't forward SIGHUP.
#[test]
fn test_commands_of_shells() {
    for (signal, number) in SIGNALS {
        for task in ["shell", "script", "make"] {
            let project = create_project();
            let dir = project.path();
            let output = stop(dir, &mut tk(dir, &["-r", "procfile", task]), signal, false);
            assert_eq!(output.status.signal(), Some(number), "{signal} {task}: {output:?}");
            // a container is killed once tk exits
            let cleaned = dir.join(format!("{task}.cleaned"));
            assert!(signal == "HUP" || cleaned.exists(), "{signal} {task}: {output:?}");
            assert!(is_stopped(dir, task), "{signal} {task}");
            assert!(cleaned.exists(), "{signal} {task}");
            assert!(!dir.join("executed").exists(), "{signal} {task}: {output:?}");
        }
    }
}

#[test]
fn test_remaining_tasks_are_not_executed() {
    for (signal, number) in SIGNALS {
        let project = create_project();
        let dir = project.path();
        let output = stop(dir, &mut tk(dir, &["web", "after"]), signal, false);
        assert_eq!(output.status.signal(), Some(number), "{signal}: {output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).ends_with(INTERRUPTED), "{signal}: {output:?}");
        assert!(dir.join("web.cleaned").exists() && !dir.join("executed").exists(), "{signal}: {output:?}");
    }
}

#[test]
fn test_tasks_in_parallel() {
    let project = create_project();
    let dir = project.path();
    let tasks = serde_json::json!({"version": "2.0.0", "tasks": [
        {"label": "all", "type": "shell", "command": "touch executed", "dependsOn": ["a", "b"]},
        {"label": "a", "type": "shell", "command": "sh ./server.sh a"},
        {"label": "b", "type": "shell", "command": "cd . && sh ./server.sh b"},
    ]});
    std::fs::create_dir(dir.join(".vscode")).unwrap();
    std::fs::write(dir.join(".vscode/tasks.json"), tasks.to_string()).unwrap();
    let both_started = "while ! [ -e a.pid -a -e b.pid ]; do sleep 0.05; done; touch started";
    std::fs::write(dir.join("server.sh"), SERVER.replace("touch started", both_started)).unwrap();
    let output = stop(dir, &mut tk(dir, &["all"]), "TERM", false);
    assert_eq!(output.status.signal(), Some(libc::SIGTERM), "{output:?}");
    assert!(dir.join("a.cleaned").exists() && dir.join("b.cleaned").exists(), "{output:?}");
    assert!(!dir.join("executed").exists(), "{output:?}");
}

#[test]
fn test_nohup() {
    let project = create_project();
    let dir = project.path();
    let mut command = Command::new("nohup");
    configure(&mut command, dir);
    command.arg(env!("CARGO_BIN_EXE_tk")).arg("hangup");
    // the task is finished, although tk gets SIGHUP
    let procfile = "hangup: touch started; kill -HUP $PPID; sleep 0.3; touch executed\n";
    std::fs::write(dir.join("Procfile"), procfile).unwrap();
    let output = command.output().unwrap();
    assert!(output.status.success() && dir.join("executed").exists(), "{output:?}");
}

/// Scripts ignore SIGINT for commands in the background, such as `tk start &`. Ctrl+C is sent to all processes in the
/// process group of the script, but it shouldn't stop them.
#[test]
fn test_ignored_ctrl_c() {
    let ignore = "trap '' INT; exec \"$0\" \"$@\"";
    // output is intercepted if `TK_TASK_ID` is set
    for (args, task_id) in [(&["wait", "after"][..], ""), (&["wait", "after"], "1"), (&["--", "sh", "wait.sh"], "")] {
        let project = create_project();
        let dir = project.path();
        std::fs::write(dir.join("wait.sh"), "touch started\nsleep 0.5\ntouch finished\n").unwrap();
        std::fs::write(dir.join("Procfile"), "wait: sh ./wait.sh\nafter: touch executed\n").unwrap();
        let mut command = Command::new("sh");
        configure(&mut command, dir);
        command.args(["-c", ignore, env!("CARGO_BIN_EXE_tk")]).args(args).env("TK_TASK_ID", task_id);
        let output = interrupt(dir, &mut command);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(dir.join("finished").exists(), "{args:?}: {output:?}");
        // the remaining tasks are executed too
        assert_eq!(dir.join("executed").exists(), args.contains(&"after"), "{args:?}: {output:?}");
    }
}

/// Usage of `task.sh`, which is executed to list tasks
const LISTING: &str = "#!/bin/bash\ntouch started\nsleep 2\necho 'commands: hello'\n";

/// There is nothing to wait for while tasks are being listed.
#[test]
fn test_no_running_task() {
    for (signal, number) in SIGNALS {
        let project = create_project();
        let dir = project.path();
        std::fs::write(dir.join("task.sh"), LISTING).unwrap();
        Command::new("chmod").args(["+x", "task.sh"]).current_dir(dir).status().unwrap();
        let start = Instant::now();
        let output = stop(dir, &mut tk(dir, &["after"]), signal, false);
        assert_eq!(output.status.signal(), Some(number), "{signal}: {output:?}");
        assert!(start.elapsed() < Duration::from_secs(2), "{signal}");
        assert!(!dir.join("executed").exists(), "{signal}: {output:?}");
    }
}
