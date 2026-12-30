//! Task files are detected by all names supported by the runner, and the found one is displayed
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// Runner, output of its command to list tasks, and its task files: the file, and the displayed name
const RUNNERS: &[(&str, &str, &[(&str, &str)])] = &[
    (
        "rake",
        "rake hello  # Say hi",
        &[
            ("Rakefile", "Rakefile"),
            ("rakefile", "rakefile"),
            ("Rakefile.rb", "Rakefile.rb"),
            ("rakefile.rb", "rakefile.rb"),
        ],
    ),
    (
        "gulp",
        "hello",
        &[
            ("gulpfile.js", "gulpfile.js"),
            ("Gulpfile.js", "gulpfile.js"),
            ("gulpfile.mjs", "gulpfile.mjs"),
            ("GulpFile.mjs", "gulpfile.mjs"),
            ("gulpfile.cjs", "gulpfile.cjs"),
            ("gulpfile.ts", "gulpfile.ts"),
            ("gulpfile.babel.js", "gulpfile.babel.js"),
        ],
    ),
    (
        "grunt",
        "Available tasks\n  hello  Say hi\n",
        &[
            ("Gruntfile.js", "Gruntfile.js"),
            ("gruntfile.js", "Gruntfile.js"),
            ("Gruntfile.coffee", "Gruntfile.coffee"),
            ("GruntFile.coffee", "Gruntfile.coffee"),
            ("Gruntfile.cjs", "Gruntfile.cjs"),
            ("Gruntfile.ts", "Gruntfile.ts"),
        ],
    ),
];

/// Files that are not used by the runners
const OTHER_FILES: &[&str] = &["Rakefile.txt", "gulpfile", "gulpfile.js.map", "my-gulpfile.js", "Gruntfile", "Gruntfile.md"];

/// Create a project with the file and commands of all runners
fn create_project(file: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(file), "").unwrap();
    std::fs::create_dir(dir.path().join("fake-bin")).unwrap();
    for (command, output, _) in RUNNERS {
        let path = dir.path().join("fake-bin").join(command);
        std::fs::write(&path, format!("#!/bin/sh\ncat <<'END'\n{output}\nEND\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

fn run_tk(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.join("fake-bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (output.status.code(), String::from_utf8_lossy(&output.stdout).to_string())
}

/// Runners and their files from `tk --list --json`
fn list_runners(dir: &Path) -> Vec<(String, String)> {
    let (_, stdout) = run_tk(dir, &["--list", "--json"]);
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let text = |value: &serde_json::Value| value.as_str().unwrap().to_owned();
    json["runners"].as_array().unwrap().iter().map(|item| (text(&item["name"]), text(&item["file"]))).collect()
}

#[test]
fn test_task_files() {
    for (runner, _, files) in RUNNERS {
        for (file, displayed) in *files {
            let dir = create_project(file);
            assert_eq!(list_runners(dir.path()), [(runner.to_string(), displayed.to_string())], "{file}");
            let (code, stdout) = run_tk(dir.path(), &["hello"]);
            assert_eq!(code, Some(0), "{file}: {stdout}");
            assert!(stdout.contains(&format!("[tk] execute hello from {runner}")), "{file}: {stdout}");
            // the missing command is reported with the name of the file
            std::fs::remove_file(dir.path().join("fake-bin").join(runner)).unwrap();
            let (code, stdout) = run_tk(dir.path(), &["--doctor"]);
            assert_eq!(code, Some(1), "{file}: {stdout}");
            assert!(stdout.contains(displayed), "{file}: {stdout}");
        }
    }
}

#[test]
fn test_other_files() {
    for file in OTHER_FILES {
        let dir = create_project(file);
        assert!(list_runners(dir.path()).is_empty(), "{file}");
    }
}
