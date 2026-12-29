//! Output of tasks is intercepted if `TK_TASK_ID` is set
#![cfg(unix)]

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// tk with `TK_TASK_ID`, and without services to notify
fn tk(dir: &Path, task_id: &str, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    command
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("TK_TASK_ID", task_id)
        // the tests may be run by tk with notifications enabled
        .env_remove("TK_REPORTED_TASK_ID")
        .env_remove("S3_BUCKET")
        .env_remove("NATS_URL")
        .stdin(Stdio::null());
    command
}

#[test]
fn test_background_process_does_not_block() {
    let dir = tempfile::tempdir().unwrap();
    let start = Instant::now();
    let output = tk(dir.path(), "1", &["--", "sh", "-c", "sleep 20 & echo started; exit 3"])
        .output()
        .unwrap();
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", output);
    assert_eq!(output.status.code(), Some(3), "{:?}", output);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "started\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("background processes are still running"), "{}", stderr);
}

#[test]
fn test_background_process_printing_all_the_time() {
    let dir = tempfile::tempdir().unwrap();
    // with pauses, and as fast as possible; both are terminated by SIGPIPE after tk exits
    for command in ["while :; do echo tick; sleep 0.02; done", "yes"] {
        let start = Instant::now();
        let status = tk(dir.path(), "1", &["--", "sh", "-c", &format!("({}) & exit 3", command)])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(start.elapsed() < Duration::from_secs(10), "{}", command);
        assert_eq!(status.code(), Some(3), "{}", command);
    }
}

#[test]
fn test_background_process_finished_soon() {
    let dir = tempfile::tempdir().unwrap();
    // such as `tee` of `exec > >(tee build.log)`
    let output = tk(dir.path(), "1", &["--", "sh", "-c", "(sleep 0.1; echo late) & echo started"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "started\nlate\n");
    assert!(output.stderr.is_empty(), "{:?}", output);
}

#[test]
fn test_background_process_is_alive_during_next_task() {
    let dir = tempfile::tempdir().unwrap();
    // the server prints after the first task is finished, and is terminated if nobody reads its output
    let tasks = "```shell {#server}\n(sleep 1; echo serving; echo alive > alive; sleep 20) &\n```\n\n\
                 ```shell {#check}\nfor i in $(seq 100); do test -f alive && exit 0; sleep 0.1; done; exit 3\n```\n";
    std::fs::write(dir.path().join("README.md"), tasks).unwrap();
    let output = tk(dir.path(), "1", &["server", "check"]).output().unwrap();
    assert!(output.status.success(), "{:?}", output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("serving\n"), "{}", stdout);
}

#[test]
fn test_slow_reader_gets_all_output() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = tk(dir.path(), "1", &["--", "sh", "-c", "sleep 20 & seq 1 30000"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // when the process exits, 64 KB is left in the pipe, and tk needs 0.8 seconds to print it,
    // which is longer than it waits for background processes
    let mut stdout = child.stdout.take().unwrap();
    let mut output = Vec::new();
    let mut buffer = [0; 8 * 1024];
    loop {
        let size = stdout.read(&mut buffer).unwrap();
        if size == 0 {
            break;
        }
        output.extend_from_slice(&buffer[..size]);
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(child.wait().unwrap().success());
    let expected: String = (1..=30000).map(|i| format!("{}\n", i)).collect();
    assert!(String::from_utf8(output).unwrap() == expected);
}

#[test]
fn test_not_intercepted_without_task_id() {
    let dir = tempfile::tempdir().unwrap();
    // stdout of the task is the file itself, rather than a pipe
    let script = "test -f /dev/stdout && echo file";
    for (task_id, intercepted) in [("", false), ("1", true)] {
        let path = dir.path().join("output");
        let status = tk(dir.path(), task_id, &["--", "sh", "-c", script])
            .stdout(std::fs::File::create(&path).unwrap())
            .status()
            .unwrap();
        assert_eq!(status.success(), !intercepted, "{:?}", task_id);
        let output = std::fs::read_to_string(&path).unwrap();
        assert_eq!(output == "file\n", !intercepted, "{:?}", task_id);
    }
}
