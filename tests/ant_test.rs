//! Targets of Ant are listed from build.xml and the files imported by it. Ant is asked only if a file can't be found
//! without it, and the outputs are those of Ant 1.10.15.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// `-init` is taken as an option by Ant.
const BUILD_XML: &str = r#"<project name="main" default="hello">
    <property name="dir" location="shared"/>
    <import file="IMPORTED"/>
    <target name="-init"/>
    <target name="hello" depends="-init" description="say hi"/>
    <extension-point name="ready" depends="hello"/>
</project>"#;
const COMMON_XML: &str = r#"<project name="common">
    <target name="clean" description="from common.xml"/>
</project>"#;
const PROJECT_HELP: &str = "Apache Ant(TM) version 1.10.15 compiled on August 25 2024

Main targets:

 clean  from common.xml
 hello  say hi
Other targets:

 -init
 ready
Default target: hello";

/// A Cargo project with `build.xml`, and the stub of Ant, which executes the script to list targets.
fn create_project(imported: &str, list_targets: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("fake-bin")).unwrap();
    std::fs::create_dir_all(dir.path().join("shared")).unwrap();
    std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
    std::fs::write(dir.path().join("build.xml"), BUILD_XML.replace("IMPORTED", imported)).unwrap();
    std::fs::write(dir.path().join("shared/common.xml"), COMMON_XML).unwrap();
    let ant = format!("if [ \"$1\" = -p ]; then\necho \"$*\" >> listed.txt\n{list_targets}\nexit\nfi\necho \"ant executed: $*\"");
    for (command, script) in [("ant", ant.as_str()), ("cargo", "echo \"cargo executed: $*\"")] {
        let path = dir.path().join("fake-bin").join(command);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

fn run_tk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.join("fake-bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn stdout(dir: &Path, args: &[&str]) -> String {
    let output = run_tk(dir, args);
    assert!(output.status.success(), "{args:?} {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Without imported targets, `tk clean` would run `cargo clean`.
#[test]
fn test_imported_targets() {
    let help = format!("cat <<'END'\n{PROJECT_HELP}\nEND");
    // Ant knows properties, such as `${dir}`
    for (imported, listed_by_ant) in [("shared/common.xml", false), ("${dir}/common.xml", true)] {
        let dir = create_project(imported, &help);
        assert_eq!(stdout(dir.path(), &["--summary"]), "clean hello ready\n", "{imported}");
        let text = stdout(dir.path(), &["--list"]);
        assert!(text.contains("-- clean : from common.xml") && text.contains("-- hello : say hi"), "{text}");
        for name in ["clean", "ready"] {
            let text = stdout(dir.path(), &[name]);
            assert!(text.contains(&format!("ant executed: {name}\n")) && !text.contains("cargo executed"), "{text}");
        }
        let listed = std::fs::read_to_string(dir.path().join("listed.txt")).unwrap_or_default();
        assert_eq!(listed, if listed_by_ant { "-p -v\n".repeat(4) } else { String::new() }, "{imported}");
    }
}

#[test]
fn test_internal_targets_are_not_executed() {
    let dir = create_project("shared/common.xml", "");
    let output = run_tk(dir.path(), &["-r", "ant", "--", "-init"]);
    let text = [&output.stdout[..], &output.stderr[..]].map(String::from_utf8_lossy).concat();
    assert!(!output.status.success() && !text.contains("ant executed"), "{text}");
}

/// Ant can't execute any target in this case, and `clean` may be one of them.
#[test]
fn test_missing_file() {
    let dir = create_project("missing.xml", "echo 'build.xml:3: Cannot find missing.xml imported from build.xml' >&2; exit 1");
    let output = run_tk(dir.path(), &["clean"]);
    let text = [&output.stdout[..], &output.stderr[..]].map(String::from_utf8_lossy).concat();
    assert!(!output.status.success() && !text.contains("executed: clean"), "{text}");
    assert!(text.contains("Cannot find missing.xml imported from build.xml"), "{text}");
    assert!(text.contains("tasks of ant can't be listed"), "{text}");
}
