//! `sq list` lists snippets of `~/.tk/snippets.just`
#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Output, Stdio};

fn sq(home: &Path, arg: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sq"))
        .arg(arg)
        .current_dir(home)
        .env("HOME", home)
        .env_remove("JUST_UNSTABLE")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// Snippets with unstable features of just can be executed, so they should be listed too
#[test]
fn test_list_with_unstable_features() {
    for unstable in ["set lists", "twice(x) := x + x"] {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir(home.join(".tk")).unwrap();
        std::fs::write(
            home.join(".tk/snippets.just"),
            format!("{unstable}\n\n# say hello\nhello:\n  @echo hello world\n"),
        )
        .unwrap();
        let output = sq(home, "hello");
        assert!(output.status.success(), "{} {:?}", unstable, output);
        assert_eq!(String::from_utf8_lossy(&output.stdout), "hello world\n", "{}", unstable);
        let output = sq(home, "list");
        assert!(output.status.success(), "{} {:?}", unstable, output);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("hello # say hello"), "{} {}", unstable, stdout);
    }
}
