//! `sq edit <name>` opens `~/.tk/snippets.just` at the line of the snippet
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const SNIPPETS: &str = "foo := '1'

foo-bar:
  echo foo-bar

foo:
  echo foo

@quiet sep=':':
  echo quiet

alias q := quiet
";

/// Create `~/.tk/snippets.just`, and `vim` that prints its arguments
fn create_home(home: &Path) {
    std::fs::create_dir(home.join(".tk")).unwrap();
    std::fs::write(home.join(".tk/snippets.just"), SNIPPETS).unwrap();
    let editor = home.join("vim");
    std::fs::write(&editor, "#!/bin/sh\necho \"$@\"\n").unwrap();
    std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn sq_edit(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sq"))
        .arg("edit")
        .args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("EDITOR", home.join("vim"))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn test_navigate_to_snippet() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    create_home(home);
    let snippets_file = home.join(".tk/snippets.just").display().to_string();
    for (args, location) in [
        (&["foo"][..], "+6 "),
        (&["foo-bar"], "+3 "),
        (&["quiet"], "+9 "),
        (&["q"], "+12 "),
        (&["--end"], "+12 "),
        (&[], ""),
    ] {
        let output = sq_edit(home, args);
        assert!(output.status.success(), "{:?} {:?}", args, output);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(stdout, format!("{location}{snippets_file}\n"), "{:?}", args);
    }
}

#[test]
fn test_snippet_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    create_home(home);
    for name in ["nope", "fo", ""] {
        let output = sq_edit(home, &[name]);
        assert_eq!(output.status.code(), Some(1), "{} {:?}", name, output);
        // the editor is not opened
        assert!(output.stdout.is_empty(), "{} {:?}", name, output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let error = format!("snippet `{name}` is not found in {}/.tk/snippets.just", home.display());
        assert!(stderr.contains(&error), "{}", stderr);
    }
}
