//! Projects detected by files, and commands executed for them. The commands are stubs printing their arguments.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

fn create_project(files: &[&str], commands: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for file in files {
        std::fs::write(dir.path().join(file), "").unwrap();
    }
    let bin = dir.path().join("fake-bin");
    std::fs::create_dir(&bin).unwrap();
    for command in commands {
        let path = bin.join(command);
        std::fs::write(&path, format!("#!/bin/sh\necho {command} executed: \"$@\"\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

fn tk_command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    command
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        // no other directories, which may have the real commands
        .env("PATH", dir.join("fake-bin"))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null());
    command
}

/// Run tk, and return its exit code and stdout.
fn run_tk(dir: &Path, args: &[&str]) -> (i32, String) {
    let output = tk_command(dir, args).output().unwrap();
    (output.status.code().unwrap(), String::from_utf8(output.stdout).unwrap())
}

fn assert_executed(dir: &Path, args: &[&str], command: &str) {
    let (code, stdout) = run_tk(dir, args);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.ends_with(&format!("\n{command}\n")), "{command}: {stdout}");
}

#[test]
fn test_go() {
    let dir = create_project(&["go.mod", "main.go"], &["go"]);
    for (args, command) in [
        (&["start"][..], "go executed: run ."),
        (&["start", "--name", "x"], "go executed: run . --name x"),
        (&["test"], "go executed: test ./..."),
        (&["test", "-run", "Foo"], "go executed: test ./... -run Foo"),
        // only the given packages
        (&["test", "-", "./sub"], "go executed: test ./sub"),
        (&["test", "-v", "./sub"], "go executed: test -v ./sub"),
        (&["test", "--", "./sub", "-v"], "go executed: test ./sub -v"),
    ] {
        assert_executed(dir.path(), args, command);
    }
}

/// Tasks without a script in `composer.json` fail, so other package managers must not be blocked by them.
#[test]
fn test_composer_without_scripts() {
    for composer_json in ["{}", r#"{"scripts": {}}"#, r#"{"scripts": {"hello": "echo hi", "post-build": "echo hi"}}"#] {
        let dir = create_project(&["go.mod", "main.go"], &["composer", "go"]);
        std::fs::write(dir.path().join("composer.json"), composer_json).unwrap();
        for (task, command) in [
            ("build", "go executed: build"),
            ("start", "go executed: run ."),
            ("test", "go executed: test ./..."),
            ("doc", "go executed: doc"),
        ] {
            let (code, stdout) = run_tk(dir.path(), &[task]);
            assert_eq!((code, stdout), (0, format!("[tk] execute {task} from go\n{command}\n")), "{composer_json}");
        }
        // tasks without scripts are still executed by both
        let (code, stdout) = run_tk(dir.path(), &["update"]);
        assert_eq!(code, 0, "{stdout}");
        assert!(stdout.contains("\ncomposer executed: update\n"), "{stdout}");
        assert!(stdout.contains("\ngo executed: get -u"), "{stdout}");
    }
}

#[test]
fn test_composer_with_scripts() {
    let dir = create_project(&[], &["composer"]);
    let composer_json = r#"{"scripts": {"build": "echo hi", "doc": ["echo a", "echo b"]}}"#;
    std::fs::write(dir.path().join("composer.json"), composer_json).unwrap();
    let (_, stdout) = run_tk(dir.path(), &["--list"]);
    for (task, available) in [("build", true), ("doc", true), ("start", false), ("test", false)] {
        assert_eq!(stdout.contains(&format!("composer run-script {task}\n")), available, "{task}: {stdout}");
        if available {
            assert_executed(dir.path(), &[task], &format!("composer executed: run-script {task}"));
        } else {
            let (code, stdout) = run_tk(dir.path(), &[task]);
            assert_eq!(code, 1, "{stdout}");
            assert!(!stdout.contains("executed"), "{stdout}");
        }
    }
}

/// Only scripts of Composer's events are hidden, not all names with `pre-` or `post-`.
#[test]
fn test_composer_event_scripts() {
    let dir = create_project(&[], &["composer"]);
    let composer_json = r#"{"scripts": {"pre-commit": "echo a", "post-deploy": "echo b", "pre-install-cmd": "echo c",
        "post-autoload-dump": "echo d", "post-package-install": "echo e"}}"#;
    std::fs::write(dir.path().join("composer.json"), composer_json).unwrap();
    let (_, stdout) = run_tk(dir.path(), &["--summary"]);
    assert_eq!(stdout, "post-deploy pre-commit\n");
    for script in ["pre-commit", "post-deploy"] {
        assert_executed(dir.path(), &[script], &format!("composer executed: run-script {script}"));
    }
}

#[test]
fn test_composer_script_args() {
    let dir = create_project(&[], &["composer"]);
    std::fs::write(dir.path().join("composer.json"), r#"{"scripts": {"test": "phpunit"}}"#).unwrap();
    for (args, command) in [
        (&["test", "--filter=Foo"][..], "composer executed: run-script test -- --filter=Foo"),
        (&["test", "-", "x"], "composer executed: run-script test -- x"),
        // global options are those of Composer
        (&["test", "--", "--no-interaction"], "composer executed: --no-interaction run-script test"),
        // not a script
        (&["update", "--no-dev"], "composer executed: update --no-dev"),
    ] {
        assert_executed(dir.path(), args, command);
    }
}

#[test]
fn test_composer_start_of_frameworks() {
    for (file, command) in [("artisan", "php executed: artisan serve"), ("spark", "php executed: spark serve")] {
        let dir = create_project(&[file], &["composer", "php"]);
        std::fs::write(dir.path().join("composer.json"), "{}").unwrap();
        assert_executed(dir.path(), &["start"], command);
    }
}

/// `bld` and `kotlin` are wrapper scripts, not directories.
#[test]
fn test_directories_are_not_wrappers() {
    let dir = create_project(&["go.mod", "main.go", "module.yaml"], &["go"]);
    for directory in ["bld", "kotlin"] {
        std::fs::create_dir(dir.path().join(directory)).unwrap();
    }
    let (code, stdout) = run_tk(dir.path(), &["build"]);
    assert_eq!((code, stdout.as_str()), (0, "[tk] execute build from go\ngo executed: build\n"));
    // scripts are still detected
    for (script, command) in [("bld", "bld executed: jar"), ("kotlin", "kotlin executed: package")] {
        let dir = create_project(&["module.yaml"], &[script]);
        std::fs::rename(dir.path().join("fake-bin").join(script), dir.path().join(script)).unwrap();
        assert_executed(dir.path(), &["build"], command);
    }
}

#[test]
fn test_gradle_start() {
    for (file, code, command) in [
        ("build.gradle", "plugins { id \"org.springframework.boot\" version \"4.0.1\" }", "bootRun"),
        ("build.gradle", "plugins { id('io.quarkus') }", "--console=plain quarkusDev"),
        ("build.gradle.kts", "plugins {\n    application\n}", "run"),
        ("build.gradle.kts", "plugins {\n    alias(libs.plugins.spring.boot)\n}", "bootRun"),
        ("sub/build.gradle", "plugins {\n    alias(libs.plugins.spring.boot)\n}", "bootRun"),
    ] {
        let dir = create_project(&[], &["gradle"]);
        for directory in ["gradle", "sub"] {
            std::fs::create_dir(dir.path().join(directory)).unwrap();
        }
        let catalog = "[plugins]\nspring-boot = { id = \"org.springframework.boot\", version = \"4.0.1\" }\n";
        std::fs::write(dir.path().join("gradle/libs.versions.toml"), catalog).unwrap();
        let build_file = dir.path().join(file);
        std::fs::write(&build_file, code).unwrap();
        let output = tk_command(dir.path(), &["start"]).current_dir(build_file.parent().unwrap()).output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(stdout, format!("[tk] execute start from gradle\ngradle executed: {command}\n"), "{file}: {code}");
    }
    let dir = create_project(&[], &["gradle"]);
    std::fs::write(dir.path().join("build.gradle"), "plugins { id 'java' }").unwrap();
    let (_, stdout) = run_tk(dir.path(), &["--list"]);
    assert!(stdout.contains("gradle: build.gradle - ") && !stdout.contains("start"), "{stdout}");
}

#[test]
fn test_bazel() {
    for file in ["MODULE.bazel", "REPO.bazel", "WORKSPACE.bazel", "WORKSPACE", "BUILD.bazel", "BUILD"] {
        let dir = create_project(&[file], &["bazel"]);
        let (_, stdout) = run_tk(dir.path(), &["--list"]);
        assert!(stdout.contains(&format!("bazel: {file} - ")), "{stdout}");
        assert_executed(dir.path(), &["build"], "bazel executed: build //...");
        // the file is reported if the command is not available
        let dir = create_project(&[file], &[]);
        for (args, exit_code) in [("build", 1), ("--doctor", 1)] {
            let (code, stdout) = run_tk(dir.path(), &[args]);
            assert_eq!(code, exit_code, "{stdout}");
            assert!(stdout.contains(&format!("command not available for {file}\n")), "{stdout}");
        }
    }
}

#[test]
fn test_requirements_with_uv() {
    // uv is used if it's possible, and pip is not necessary
    for commands in [&["uv"][..], &["uv", "pip"]] {
        let dir = create_project(&["requirements.txt"], commands);
        std::fs::create_dir(dir.path().join(".venv")).unwrap();
        for (task, command) in [
            ("install", "uv executed: pip install -r requirements.txt"),
            ("update", "uv executed: pip install -U -r requirements.txt"),
            ("deps", "uv executed: pip list"),
            ("outdated", "uv executed: pip list --outdated"),
        ] {
            assert_executed(dir.path(), &[task], command);
        }
        let (_, stdout) = run_tk(dir.path(), &["--doctor"]);
        assert!(!stdout.contains("requirements.txt"), "{stdout}");
    }
}

#[test]
fn test_requirements_with_pip() {
    // no uv, or no virtual environment for it
    for (commands, has_venv) in [(&["pip"][..], true), (&["pip", "uv"], false)] {
        let dir = create_project(&["requirements.txt"], commands);
        if has_venv {
            std::fs::create_dir(dir.path().join(".venv")).unwrap();
        }
        assert_executed(dir.path(), &["install"], "pip executed: install -r requirements.txt");
        assert_executed(dir.path(), &["outdated"], "pip executed: list --no-python-version-warning --outdated");
    }
    let dir = create_project(&["requirements.txt"], &["uv"]);
    for (args, exit_code) in [("install", 1), ("--doctor", 1)] {
        let (code, stdout) = run_tk(dir.path(), &[args]);
        assert_eq!(code, exit_code, "{stdout}");
        assert!(stdout.contains("command not available for requirements.txt. uv("), "{stdout}");
    }
}
