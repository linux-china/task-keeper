//! `sq` without a sub command or a snippet name

use std::process::{Command, Stdio};

#[test]
fn test_help_without_arguments() {
    for args in [&[][..], &["--"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_sq"))
            .args(args)
            .env_remove("CLICOLOR_FORCE")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let help = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{:?} {}", args, help);
        assert!(output.stdout.is_empty(), "{:?} {:?}", args, output);
        for text in ["Usage: sq <COMMAND>", "List cli snippets", "Add a new snippet", "--version"] {
            assert!(help.contains(text), "{:?} {}", args, help);
        }
    }
}
