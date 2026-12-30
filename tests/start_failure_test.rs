//! The reason is displayed if a command can't be started
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// Run tk with stubs in `fake-bin`, and return its exit code, stdout and stderr.
fn run_tk(dir: &Path, args: &[&str], env_vars: &[(&str, &str)]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.join("fake-bin").display()))
        .env_remove("TK_TASK_ID")
        .env_remove("DSN_URL")
        .envs(env_vars.iter().copied())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn write_file(path: &Path, content: &str, mode: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn test_reason_of_direct_command() {
    let dir = tempfile::tempdir().unwrap();
    write_file(&dir.path().join("build.sh"), "echo hi\n", 0o644);
    for (command, reason) in [
        ("tk-no-such-command", "No such file or directory (os error 2)"),
        ("./build.sh", "Permission denied (os error 13)"),
    ] {
        let (code, _, stderr) = run_tk(dir.path(), &["--", command], &[]);
        assert_eq!(code, 1);
        assert_eq!(stderr, format!("TK-100500: failed to run tasks: {command:?}: {reason}\n"));
    }
}

#[test]
fn test_reason_of_task() {
    let dir = tempfile::tempdir().unwrap();
    let tasks = r#"{"tasks": [
        {"label": "build", "type": "process", "command": "./build.sh", "args": ["x"]},
        {"label": "all", "type": "shell", "command": "echo all", "dependsOn": ["build"]}
    ]}"#;
    write_file(&dir.path().join(".vscode/tasks.json"), tasks, 0o644);
    write_file(&dir.path().join("build.sh"), "echo hi\n", 0o644);
    for (task, prefix) in [("build", ""), ("all", "[tk] dependency build failed to run: ")] {
        let (code, stdout, stderr) = run_tk(dir.path(), &[task], &[]);
        assert_eq!(code, 1);
        assert!(!stdout.contains("\nall"), "{stdout}");
        assert!(stderr.starts_with(&format!("{prefix}TK-100500: ")), "{stderr}");
        assert!(stderr.ends_with("\"./build.sh\" \"x\": Permission denied (os error 13)\n"), "{stderr}");
    }
}

const URL: &str = "postgres://u:s3cret@h/db";

/// A project with `queries.sql` and a stub of usql
fn create_usql_project(queries_sql: &str, usql: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    write_file(&dir.path().join("queries.sql"), queries_sql, 0o644);
    write_file(&dir.path().join("fake-bin/usql"), usql, 0o755);
    dir
}

#[test]
fn test_usql_without_dsn() {
    let usql = "#!/bin/sh\necho \"usql $@\"\n";
    for (header, env_vars) in [
        ("", vec![]),
        // empty values are the same as unset
        ("-- DSN_URL=\n", vec![("DSN_URL", "")]),
    ] {
        let dir = create_usql_project(&format!("{header}-- QUERY now\nselect 1;\n"), usql);
        let (code, stdout, stderr) = run_tk(dir.path(), &["now"], &env_vars);
        assert_eq!(code, 1);
        assert!(!stdout.contains("usql -c"), "{stdout}");
        assert!(stderr.contains("please set the environment variable DSN_URL"), "{stderr}");
        assert!(!stderr.contains("no tasks found"), "{stderr}");
    }
    // the environment variable takes precedence over the file, unless it's empty
    let dir = create_usql_project("-- DSN_URL=sqlite://a.db\n-- QUERY now\nselect 1;\n", usql);
    for (env_vars, url) in [
        (vec![], "sqlite://a.db"),
        (vec![("DSN_URL", "")], "sqlite://a.db"),
        (vec![("DSN_URL", URL)], URL),
    ] {
        let (code, stdout, stderr) = run_tk(dir.path(), &["now"], &env_vars);
        assert_eq!(code, 0, "{stderr}");
        assert!(stdout.ends_with(&format!("\nusql -c select 1; {url}\n")), "{stdout}");
    }
}

#[test]
fn test_password_of_dsn_is_never_printed() {
    let queries_sql = "-- QUERY now\nselect 1;\n";
    let printed = r#""usql" "-c" "select 1;" "postgres://u:***@h/db""#;
    // the stub checks that usql still gets the password
    let usql = format!("#!/bin/sh\ntest \"$3\" = '{URL}'\n");
    let dir = create_usql_project(queries_sql, &usql);
    let (code, stdout, stderr) = run_tk(dir.path(), &["-v", "now"], &[("DSN_URL", URL)]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains(printed), "{stdout}");
    assert!(!stdout.contains("s3cret"), "{stdout}");

    let dir = create_usql_project(queries_sql, "#!/no-such-interpreter\n");
    let (code, stdout, stderr) = run_tk(dir.path(), &["now"], &[("DSN_URL", URL)]);
    assert_eq!(code, 1);
    assert_eq!(
        stderr,
        format!("TK-100500: failed to run tasks: {printed}: No such file or directory (os error 2)\n")
    );
    assert!(!stdout.contains("s3cret"), "{stdout}");
}
