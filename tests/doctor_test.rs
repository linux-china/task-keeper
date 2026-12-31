//! `tk --doctor`: each problem is reported and counted once, and the exit code is 1 if there is any
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// Task files and project files: file, its content, the reported command, and the program to install
const REQUIREMENTS: &[(&str, &str, &str, &str)] = &[
    // task runners
    ("build.xml", "", "ant", "ant"),
    ("Rakefile", "", "rake", "rake"),
    ("jakefile.js", "", "jake", "jake"),
    ("gulpfile.js", "", "gulp", "gulp"),
    ("Gruntfile.js", "", "grunt", "grunt"),
    ("tasks.py", "", "invoke", "invoke"),
    ("Taskfile.yml", "", "task", "go-task"),
    ("Makefile.toml", "", "cargo-make", "cargo-make"),
    ("justfile", "", "just", "just"),
    ("Makefile", "", "make", "make"),
    ("GNUmakefile", "", "make", "make"),
    ("deno.json", "", "deno", "deno"),
    ("jbang-catalog.json", "", "jbang", "jbang"),
    ("pyproject.toml", "[tool.poe]", "poe", "poe"),
    ("Taskfile.ts", "", "bun", "bun"),
    ("Argcfile.sh", "", "argc", "argc"),
    ("Amberfile", "", "amber", "amber"),
    ("nurfile", "", "nur", "nur"),
    ("queries.sql", "", "usql", "usql"),
    // both task runners and package managers
    ("package.json", "{}", "npm", "npm"),
    ("package.json", r#"{"packageManager": "pnpm@9.0.0"}"#, "pnpm", "pnpm"),
    ("composer.json", "{}", "composer", "composer"),
    ("pyproject.toml", "[tool.poetry]", "poetry", "poetry"),
    ("pyproject.toml", "[tool.uv]\n[tool.rye]", "uv", "uv"),
    // package managers
    ("pom.xml", "", "maven", "mvn"),
    ("build.gradle", "", "gradle", "gradle"),
    ("build.sbt", "", "sbt", "sbt"),
    // `bld` without execute permission is in `wrapper_test.rs`
    ("bld.bat", "", "bld", "../bld"),
    ("Cargo.toml", "", "cargo", "cargo"),
    ("Gemfile", "", "bundle", "bundle"),
    ("go.mod", "", "go", "go"),
    ("CMakeLists.txt", "", "cmake", "cmake"),
    ("meson.build", "", "meson", "meson"),
    ("Package.swift", "", "swift", "swift"),
    ("MODULE.bazel", "", "bazel", "bazel"),
    ("Pipfile", "", "pipenv", "pipenv"),
    ("requirements.txt", "", "pip", "pip"),
    ("uv.lock", "", "uv", "uv"),
    ("project.clj", "", "lein", "lein"),
    ("rebar.config", "", "rebar3", "rebar3"),
    ("mix.exs", "", "mix", "mix"),
    ("pubspec.yaml", "", "dart", "dart"),
    ("build.zig", "", "zig", "zig"),
    ("xmake.lua", "", "xmake", "xmake"),
];

fn create_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("fake-bin")).unwrap();
    for (file, content) in files {
        std::fs::write(dir.path().join(file), content).unwrap();
    }
    dir
}

/// Install a program, which prints the output to stderr, as `java -version` does.
fn install(dir: &Path, program: &str, output: &str) {
    let path = dir.join("fake-bin").join(program);
    std::fs::write(&path, format!("#!/bin/sh\necho '{output}' >&2\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Run `tk --doctor`, and return the exit code and the reported problems.
fn diagnose(dir: &Path) -> (i32, Vec<String>) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    for name in
        ["JAVA_HOME", "NVM_DIR", "VOLTA_HOME", "FNM_DIR", "UV_PYTHON_INSTALL_DIR", "XDG_DATA_HOME", "TK_TASK_ID"]
    {
        command.env_remove(name);
    }
    let output = command
        .arg("--doctor")
        .current_dir(dir)
        .env("HOME", dir)
        // no other directories, which may have the real commands
        .env("PATH", dir.join("fake-bin"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let mut problems: Vec<String> =
        stdout.lines().filter_map(|line| line.strip_prefix("Warning: ")).map(str::to_owned).collect();
    // the last line is the number of problems
    match problems.pop() {
        Some(summary) => assert_eq!(summary, format!("{} problems found!", problems.len()), "{stdout}"),
        None => assert!(stdout.contains("Success: no problems found"), "{stdout}"),
    }
    (output.status.code().unwrap(), problems)
}

#[test]
fn test_missing_commands() {
    for (file, content, command, program) in REQUIREMENTS {
        let dir = create_project(&[(file, content)]);
        let (code, problems) = diagnose(dir.path());
        assert_eq!((code, problems.len()), (1, 1), "{file}: {problems:?}");
        assert!(problems[0].starts_with(&format!("{command}(http")), "{file}: {problems:?}");
        assert!(problems[0].contains(") command not available for "), "{file}: {problems:?}");
        install(dir.path(), program, "");
        assert_eq!(diagnose(dir.path()), (0, vec![]), "{file}");
    }
}

/// `bld` is a usual name of the build directory, and `kotlin` may be a directory of source code
#[test]
fn test_directories_are_not_wrappers() {
    for (files, directory) in [(&[][..], "bld"), (&[], "bld.bat"), (&[("module.yaml", "")], "kotlin")] {
        let dir = create_project(files);
        std::fs::create_dir(dir.path().join(directory)).unwrap();
        assert_eq!(diagnose(dir.path()), (0, vec![]), "{directory}");
    }
}

/// The command is required by different files, but only one problem should be solved
#[test]
fn test_missing_command_is_counted_once() {
    let bun = [("package.json", "{}"), ("bun.lock", ""), ("Taskfile.ts", "")];
    let uv = [("pyproject.toml", "[tool.rye]"), ("uv.lock", "")];
    for (files, command) in [(&bun[..], "bun("), (&uv, "uv(")] {
        let dir = create_project(files);
        let (code, problems) = diagnose(dir.path());
        assert_eq!((code, problems.len()), (1, 1), "{problems:?}");
        assert!(problems[0].starts_with(command), "{problems:?}");
    }
    // different commands are different problems
    let dir = create_project(&[("Makefile", ""), ("package.json", "{}"), ("xmake.lua", "")]);
    let (code, problems) = diagnose(dir.path());
    assert_eq!((code, problems.len()), (1, 3), "{problems:?}");
}

#[test]
fn test_jdk() {
    let pom = ("pom.xml", "<project><java.version>21</java.version></project>");
    let gradle = ("build.gradle.kts", "JavaLanguageVersion.of(21)");
    let java_version = (".java-version", "21");
    // project files, the version of the installed JDK, and the expected problem
    for (file, jdk, problem) in [
        (pom, Some("21.0.8"), None),
        (pom, Some("25.0.5.1"), None),
        (pom, Some("17.0.9"), Some("JDK 21 or later not found, using 17.0.9 instead (required by pom.xml)")),
        (pom, Some("1.8.0_392"), Some("JDK 21 or later not found, using 8.0_392 instead (required by pom.xml)")),
        (pom, None, Some("JDK 21 or later not found (required by pom.xml)")),
        (gradle, Some("25.0.5.1"), None),
        (gradle, None, Some("JDK 21 or later not found (required by build.gradle.kts)")),
        // the exact version is required
        (java_version, Some("21.0.8"), None),
        (java_version, Some("25.0.5.1"), Some("JDK 21 not found, using 25.0.5.1 instead (required by .java-version)")),
        (java_version, None, Some("JDK 21 not found (required by .java-version)")),
    ] {
        let dir = create_project(&[file]);
        for manager in ["mvn", "gradle"] {
            install(dir.path(), manager, "");
        }
        if let Some(version) = jdk {
            install(dir.path(), "java", &format!("openjdk version \"{version}\" 2025-07-15"));
        }
        let expected: Vec<String> = problem.into_iter().map(str::to_owned).collect();
        assert_eq!(diagnose(dir.path()), (expected.len() as i32, expected), "{file:?} {jdk:?}");
    }
}

#[test]
fn test_installed_jdk_is_found() {
    let dir = create_project(&[(".java-version", "21")]);
    std::fs::create_dir_all(dir.path().join(".sdkman/candidates/java/21.0.8-tem/bin")).unwrap();
    assert_eq!(diagnose(dir.path()), (0, vec![]));
}

/// `.sdkmanrc` is checked for all candidates, and `java` should not be counted again
#[test]
fn test_sdkmanrc() {
    let dir = create_project(&[(".sdkmanrc", "java=21.0.8-tem")]);
    let (code, problems) = diagnose(dir.path());
    assert_eq!((code, problems.len()), (1, 1), "{problems:?}");
    assert!(problems[0].contains("sdk install java 21.0.8-tem"), "{problems:?}");
}

#[test]
fn test_node() {
    for (node, problem) in [
        (Some("v22.19.0"), None),
        (Some("v20.10.0"), Some("Node.js 22 not found, using 20.10.0 instead (required by .node-version)")),
        (None, Some("Node.js 22 not found (required by .node-version)")),
    ] {
        let dir = create_project(&[(".node-version", "v22")]);
        if let Some(version) = node {
            install(dir.path(), "node", version);
        }
        let expected: Vec<String> = problem.into_iter().map(str::to_owned).collect();
        assert_eq!(diagnose(dir.path()), (expected.len() as i32, expected), "{node:?}");
    }
}

#[test]
fn test_python() {
    for (required, python, problem) in [
        ("3.13", Some("3.13.2"), None),
        ("3.5.1", Some("3.12.3"), Some("Python 3.5.1 not found, using 3.12.3 instead (required by .python-version)")),
        ("3.5.1", None, Some("Python 3.5.1 not found (required by .python-version)")),
        // the one in PATH is required
        ("system", None, None),
    ] {
        let dir = create_project(&[(".python-version", required)]);
        if let Some(version) = python {
            install(dir.path(), "python3", &format!("Python {version}"));
        }
        let expected: Vec<String> = problem.into_iter().map(str::to_owned).collect();
        assert_eq!(diagnose(dir.path()), (expected.len() as i32, expected), "{required} {python:?}");
    }
}

/// Python of uv, pyenv and the virtual environment is used, even if the one in PATH doesn't match
#[test]
fn test_installed_python_is_found() {
    for python_home in [
        ".local/share/uv/python/cpython-3.13.2-linux-x86_64-gnu",
        ".pyenv/versions/3.13.2",
        // name of a virtualenv of pyenv
        ".pyenv/versions/3.13",
        "venv",
        ".venv",
    ] {
        let dir = create_project(&[(".python-version", "3.13")]);
        install(dir.path(), "python3", "Python 3.12.3");
        assert_eq!(diagnose(dir.path()).0, 1, "{python_home}");
        std::fs::create_dir_all(dir.path().join(python_home).join("bin")).unwrap();
        assert_eq!(diagnose(dir.path()), (0, vec![]), "{python_home}");
    }
}
