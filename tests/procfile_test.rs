//! Command lines of `Procfile` are written for a shell: they may start with a shell builtin, and use `$PORT`
#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Output, Stdio};

fn run(dir: &Path, task: &str) -> Output {
    command(dir, task).output().unwrap()
}

fn command(dir: &Path, task: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    command
        .args(["-r", "procfile", task])
        .current_dir(dir)
        .env("HOME", dir)
        // the tests may be run by tk with notifications enabled
        .env_remove("TK_TASK_ID")
        .env_remove("TK_REPORTED_TASK_ID")
        .env_remove("S3_BUCKET")
        .env_remove("NATS_URL")
        .env_remove("PORT")
        .stdin(Stdio::null());
    command
}

/// Output of the task, without the line printed by tk
fn task_output(output: &Output, task: &str) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let title = format!("[tk] execute {} from procfile\n", task);
    stdout.strip_prefix(&title).unwrap_or_else(|| panic!("{:?}", output)).to_owned()
}

#[test]
fn test_shell_builtins() {
    let dir = tempfile::tempdir().unwrap();
    let procfile = "web: exec sh -c 'echo \"$0 $1\"; exit 3' app 'a  b'\n\
                    env: . ./env.sh\n\
                    missing: tk-no-such-command --port 1\n";
    std::fs::write(dir.path().join("Procfile"), procfile).unwrap();
    std::fs::write(dir.path().join("env.sh"), "echo loaded\n").unwrap();
    for (task, code, stdout) in [("web", 3, "app a  b\n"), ("env", 0, "loaded\n"), ("missing", 127, "")] {
        let output = run(dir.path(), task);
        assert_eq!(output.status.code(), Some(code), "{:?}", output);
        assert_eq!(task_output(&output, task), stdout);
    }
    // the shell tells which command is missing
    let stderr = String::from_utf8_lossy(&run(dir.path(), "missing").stderr).to_string();
    assert!(stderr.contains("tk-no-such-command"), "{}", stderr);
}

#[test]
fn test_port() {
    let dir = tempfile::tempdir().unwrap();
    // `program` is executed without shell, and `own` has its own default value
    let procfile = "plain: echo $PORT\n\
                    braces: echo \"0.0.0.0:${PORT}\"\n\
                    quoted: sh -c 'echo $PORT'\n\
                    program: printenv PORT\n\
                    own: echo ${PORT:-5000}\n\
                    other: echo $PORTAL_URL\n";
    std::fs::write(dir.path().join("Procfile"), procfile).unwrap();
    let check = |port: Option<&str>, expected: [(&str, &str); 6]| {
        for (task, expected) in expected {
            let output = command(dir.path(), task)
                .env("PORTAL_URL", "http://portal")
                .envs(port.map(|port| ("PORT", port)))
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output);
            assert_eq!(task_output(&output, task), format!("{}\n", expected), "{} {:?}", task, port);
        }
    };
    let expected = |port, address, own| {
        [
            ("plain", port),
            ("braces", address),
            ("quoted", port),
            ("program", port),
            ("own", own),
            ("other", "http://portal"),
        ]
    };
    check(None, expected("8000", "0.0.0.0:8000", "5000"));
    check(Some("9000"), expected("9000", "0.0.0.0:9000", "9000"));
    // `.env` is loaded by tk
    std::fs::write(dir.path().join(".env"), "PORT=7000\n").unwrap();
    check(None, expected("7000", "0.0.0.0:7000", "7000"));
}

#[test]
fn test_comments_are_not_tasks() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("Procfile"), "# web: echo old\nweb: echo new\n").unwrap();
    let output = run(dir.path(), "--summary");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "web", "{:?}", output);
    let output = run(dir.path(), "# web");
    assert_eq!(output.status.code(), Some(1), "{:?}", output);
    assert_eq!(task_output(&run(dir.path(), "web"), "web"), "new\n");
}
