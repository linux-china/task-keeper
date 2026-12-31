//! Statement headers of `queries.sql`: SQL of a task is never executed by another one
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// Run tk with a stub of usql, and return its exit code, stdout and stderr.
fn run_tk(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.join("fake-bin").display()))
        .env_remove("TK_TASK_ID")
        .env_remove("DSN_URL")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// `find_users`, and a statement with the given header that deletes all users
fn create_project(header: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let queries_sql = format!(
        "-- DSN_URL=sqlite:a.db\n-- QUERY find_users\nSELECT * FROM users;\n\n{header}\nDELETE FROM users;\n\n\
         -- QUERY version\nSELECT 1;\n"
    );
    std::fs::write(dir.path().join("queries.sql"), queries_sql).unwrap();
    let usql = dir.path().join("fake-bin/usql");
    std::fs::create_dir(usql.parent().unwrap()).unwrap();
    std::fs::write(&usql, "#!/bin/sh\necho \"usql $@\"\n").unwrap();
    std::fs::set_permissions(&usql, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

#[test]
fn test_headers_in_lower_case_or_indented() {
    for header in ["-- exec purge", "  -- EXEC purge", "\t--Exec purge :exec"] {
        let dir = create_project(header);
        for (task, sql) in [("find_users", "SELECT * FROM users;"), ("purge", "DELETE FROM users;")] {
            let (code, stdout, stderr) = run_tk(dir.path(), &[task]);
            assert_eq!((code, stderr.as_str()), (0, ""), "{header}");
            assert!(stdout.ends_with(&format!("\nusql -c {sql} sqlite:a.db\n")), "{header}: {stdout}");
        }
    }
}

#[test]
fn test_misspelled_headers() {
    for header in ["-- EXCE purge", "-- execute purge"] {
        let dir = create_project(header);
        let warning = format!(
            "[tk] Warning: `{header}` on line 5 of queries.sql looks like a statement header. \
             Please change it to `-- EXEC purge`, or reword it if it's a comment\n"
        );
        let (code, stdout, stderr) = run_tk(dir.path(), &["find_users"]);
        assert_eq!(code, 1);
        assert!(!stdout.contains("usql -c"), "{stdout}");
        // the warning is displayed only once
        let error = "TK-100500: failed to run tasks: 'find_users' is not executed, \
                     because SQL after line 5 of queries.sql may belong to another task\n";
        assert_eq!(stderr, format!("{warning}{error}"));
        // other tasks are not affected
        let (code, stdout, stderr) = run_tk(dir.path(), &["version"]);
        assert_eq!((code, stderr), (0, warning.clone()));
        assert!(stdout.ends_with("\nusql -c SELECT 1; sqlite:a.db\n"), "{stdout}");
        // stdout is read by scripts
        let (code, stdout, stderr) = run_tk(dir.path(), &["--summary"]);
        assert_eq!((code, stdout.as_str(), stderr), (0, "find_users version\n", warning));
    }
}
