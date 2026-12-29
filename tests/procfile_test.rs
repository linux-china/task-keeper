//! Command lines of `Procfile` are written for a shell, and may start with a shell builtin
#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Output, Stdio};

fn run(dir: &Path, task: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(["-r", "procfile", task])
        .current_dir(dir)
        .env("HOME", dir)
        // the tests may be run by tk with notifications enabled
        .env_remove("TK_TASK_ID")
        .env_remove("TK_REPORTED_TASK_ID")
        .env_remove("S3_BUCKET")
        .env_remove("NATS_URL")
        .stdin(Stdio::null())
        .output()
        .unwrap()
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
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("[tk] execute {} from procfile\n{}", task, stdout)
        );
    }
    // the shell tells which command is missing
    let stderr = String::from_utf8_lossy(&run(dir.path(), "missing").stderr).to_string();
    assert!(stderr.contains("tk-no-such-command"), "{}", stderr);
}
