//! Values of environment variables may be secrets, so they are never printed by tk, and variables
//! which are not valid UTF-8 are passed to commands as is
#![cfg(unix)]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const TASK_SH: &str = "#!/bin/sh\n[ -n \"$1\" ] && echo \"run $1\" || echo 'commands: start'\n";

fn write_file(path: &Path, content: &str, mode: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn tk(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    command
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", "/usr/bin:/bin")
        .env("MY_FAKE_SECRET", "inherited-secret")
        // the tests may be run by tk with notifications enabled
        .env_remove("TK_TASK_ID")
        .env_remove("TK_REPORTED_TASK_ID")
        .env_remove("S3_BUCKET")
        .env_remove("NATS_URL")
        .stdin(Stdio::null());
    command
}

/// Both stdout and stderr
fn printed(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn test_inherited_secrets_are_not_printed() {
    let dir = tempfile::tempdir().unwrap();
    // not executable, so tasks can't be listed
    write_file(&dir.path().join("task.sh"), TASK_SH, 0o644);
    for args in [&[][..], &["--list"], &["--list", "--json"], &["--summary"], &["--doctor"], &["start"]] {
        let text = printed(&tk(dir.path(), args).output().unwrap());
        assert!(!text.contains("inherited-secret"), "{args:?}: {text}");
        assert!(!text.contains("MY_FAKE_SECRET"), "{args:?}: {text}");
    }
    // the failure is still reported with the command
    let text = printed(&tk(dir.path(), &["--list"]).output().unwrap());
    assert!(text.contains(r#"failed to run tasks: "./task.sh""#), "{text}");
}

#[test]
fn test_secrets_of_tasks_are_not_printed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("not-executable"), "", 0o644);
    let task = |label: &str, command: &str| {
        serde_json::json!({
            "label": label, "type": "process", "command": command, "args": ["say hi"],
            "options": {"env": {"API_KEY": "task-secret"}}
        })
    };
    let tasks = serde_json::json!({
        "version": "2.0.0",
        "tasks": [task("hello", "echo"), task("broken", "./not-executable")]
    });
    write_file(&root.join(".vscode/tasks.json"), &tasks.to_string(), 0o644);
    write_file(&root.join("my.env"), "API_KEY=task-secret\n", 0o644);
    let scripts = r#"[tool.rye.scripts]
hello = { cmd = ["echo", "say hi"], env-file = "my.env" }
broken = { cmd = ["./not-executable", "say hi"], env-file = "my.env" }
"#;
    write_file(&root.join("pyproject.toml"), scripts, 0o644);
    // only required to be available
    write_file(&root.join("bin/uv"), "#!/bin/sh\n", 0o755);

    for runner in ["vscode", "uvs"] {
        // the output is intercepted if notifications are enabled
        for task_id in [None, Some("1")] {
            for (name, command) in [("hello", r#""echo" "say hi""#), ("broken", r#""./not-executable" "say hi""#)] {
                for args in [&["-r", runner, name][..], &["-v", "-r", runner, name]] {
                    let mut tk = tk(root, args);
                    if let Some(task_id) = task_id {
                        // nothing listens on the port
                        tk.env("TK_TASK_ID", task_id).env("NATS_URL", "nats://127.0.0.1:1");
                    }
                    let output = tk.output().unwrap();
                    let text = printed(&output);
                    assert_eq!(output.status.success(), name == "hello", "{args:?}: {text}");
                    assert!(!text.contains("secret"), "{args:?} {task_id:?}: {text}");
                    if name == "broken" || args[0] == "-v" {
                        assert!(text.contains(command), "{args:?} {task_id:?}: {text}");
                    }
                }
            }
        }
    }
}

#[test]
fn test_env_vars_not_utf8() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("task.sh"), TASK_SH, 0o755);
    write_file(&root.join("README.md"), "```javascript {#js}\nconsole.log(1)\n```\n", 0o644);
    // the code is passed from stdin, and the size of the variable is printed
    for name in ["bun", "deno", "node"] {
        let script = "#!/bin/sh\ncat\necho\nprintf %s \"$NOT_UTF8\" | wc -c\n";
        write_file(&root.join("bin").join(name), script, 0o755);
    }
    for (args, expected) in [
        (&["--summary"][..], "start"),
        (&["start"], "run start"),
        (&["-r", "markdown", "js"], "console.log(1)\n2"),
    ] {
        let output = tk(root, args).env("NOT_UTF8", OsStr::from_bytes(b"\xff\xfe")).output().unwrap();
        let text = printed(&output);
        assert!(output.status.success(), "{args:?}: {text}");
        // `wc` of macOS pads the number with spaces
        assert!(text.replace(' ', "").contains(&expected.replace(' ', "")), "{args:?}: {text}");
    }
}
