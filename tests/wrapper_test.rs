//! `gradlew`, `mvnw`, `bld` and `kotlin` without execute permission
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// Files of a project, and names of the wrapper and the command in PATH
const PROJECTS: [(&str, &str, &str, &str); 2] = [
    ("build.gradle", "gradle", "gradlew", "gradle"),
    ("pom.xml", "maven", "mvnw", "mvn"),
];

fn write_script(path: &Path, script: &str, mode: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A project whose wrapper has the given permission, or no wrapper. `command` is in PATH if it's required.
fn create_project(
    (build_file, _, wrapper, command): (&str, &str, &str, &str),
    wrapper_mode: Option<u32>,
    command_available: bool,
) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(build_file), "").unwrap();
    if let Some(mode) = wrapper_mode {
        write_script(&dir.path().join(wrapper), &format!("echo {wrapper} executed: $@"), mode);
    }
    if command_available {
        write_script(&dir.path().join("fake-bin").join(command), &format!("echo {command} executed: $@"), 0o755);
    }
    dir
}

/// Run tk, and return its exit code, stdout and stderr.
fn run_tk(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        // no other directories, which may have a real mvn
        .env("PATH", format!("{}:/bin", dir.join("fake-bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn problem(wrapper: &str) -> String {
    format!("./{wrapper} is ignored because it's not executable, please run `chmod +x {wrapper}`")
}

#[test]
fn test_wrapper_is_preferred() {
    for project in PROJECTS {
        let (_, manager, wrapper, command) = project;
        for (mode, executed) in [(Some(0o755), wrapper), (None, command)] {
            let dir = create_project(project, mode, true);
            let (code, stdout, stderr) = run_tk(dir.path(), &["-r", manager, "test"]);
            assert_eq!((code, stderr.as_str()), (0, ""), "{stdout}");
            assert!(stdout.ends_with(&format!("\n{executed} executed: test\n")), "{stdout}");
            let (_, stdout, _) = run_tk(dir.path(), &["--doctor"]);
            assert!(!stdout.contains("not executable"), "{stdout}");
        }
    }
}

#[test]
fn test_wrapper_without_execute_permission() {
    for project in PROJECTS {
        let (_, manager, wrapper, command) = project;
        let dir = create_project(project, Some(0o644), true);
        let (code, stdout, stderr) = run_tk(dir.path(), &["test", "--info"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(stdout.ends_with(&format!("\n{command} executed: test --info\n")), "{stdout}");
        assert_eq!(stderr, format!("[tk] Warning: {}\n", problem(wrapper)));
        // the listed commands are those to be executed
        let (_, stdout, _) = run_tk(dir.path(), &["-r", manager, "--list"]);
        assert!(stdout.contains(&format!("-- test : {command} test\n")), "{stdout}");
        let (_, stdout, _) = run_tk(dir.path(), &["--doctor"]);
        assert!(stdout.contains(&format!("Warning: {}\n", problem(wrapper))), "{stdout}");
        assert!(!stdout.contains("no problems found"), "{stdout}");
    }
}

#[test]
fn test_no_command_available() {
    for project in PROJECTS {
        let (_, _, wrapper, _) = project;
        let dir = create_project(project, Some(0o644), false);
        let (code, stdout, stderr) = run_tk(dir.path(), &["test"]);
        assert_eq!(code, 1);
        assert!(stdout.contains("command not available"), "{stdout}");
        assert!(stderr.contains(&problem(wrapper)), "{stderr}");
        let (_, stdout, _) = run_tk(dir.path(), &["--doctor"]);
        assert!(stdout.contains("command not available"), "{stdout}");
        assert!(stdout.contains(&problem(wrapper)), "{stdout}");
    }
}

/// `bld` and `kotlin` in PATH are other programs, so they are not used instead of the wrapper.
#[test]
fn test_required_wrapper_without_execute_permission() {
    for (build_file, manager, command) in [("bld.bat", "bld", "jar"), ("module.yaml", "kotlin", "package")] {
        let project = (build_file, manager, manager, manager);
        let problem = format!("./{manager} is not executable, please run `chmod +x {manager}`");
        let dir = create_project(project, Some(0o644), true);
        // only the script for Unix is required
        std::fs::set_permissions(dir.path().join(build_file), std::fs::Permissions::from_mode(0o755)).unwrap();
        for args in [&["build"][..], &["-r", manager, "build"]] {
            let (code, stdout, stderr) = run_tk(dir.path(), args);
            assert_eq!(code, 1, "{stdout}");
            assert!(stdout.starts_with(&format!("[tk] {problem}\n")), "{stdout}");
            for output in [&stdout, &stderr] {
                assert!(!output.contains("command not") && !output.contains("executed"), "{output}");
            }
        }
        // it's a single problem
        let (code, stdout, _) = run_tk(dir.path(), &["--doctor"]);
        assert_eq!((code, stdout), (1, format!("Warning: {problem}\nWarning: 1 problems found!\n")));

        // other package managers are still available
        std::fs::write(dir.path().join("pom.xml"), "").unwrap();
        write_script(&dir.path().join("fake-bin/mvn"), "echo mvn executed: $@", 0o755);
        let (code, stdout, _) = run_tk(dir.path(), &["build"]);
        assert_eq!(code, 0, "{stdout}");
        assert!(stdout.starts_with(&format!("[tk] {problem}\n")), "{stdout}");
        assert!(stdout.ends_with("\nmvn executed: -DskipTests package\n"), "{stdout}");
        std::fs::remove_file(dir.path().join("pom.xml")).unwrap();

        // fixed by the suggested command
        let status = Command::new("chmod").args(["+x", manager]).current_dir(dir.path()).status().unwrap();
        assert!(status.success());
        let (code, stdout, stderr) = run_tk(dir.path(), &["build"]);
        assert_eq!((code, stderr.as_str()), (0, ""), "{stdout}");
        assert_eq!(stdout, format!("[tk] execute build from {manager}\n{manager} executed: {command}\n"));
        let (code, stdout, _) = run_tk(dir.path(), &["--doctor"]);
        assert_eq!(code, 0, "{stdout}");
    }
}
