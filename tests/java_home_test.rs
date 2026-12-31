//! `JAVA_HOME` for tasks: which JDK runs the build tool
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

const INSTALLED_JDK: &str = ".sdkman/candidates/java/11.0.2-tem";
const TOOLCHAIN: (&str, &str) = ("build.gradle.kts", "languageVersion = JavaLanguageVersion.of(11)");

fn write_script(path: &Path, script: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn write_jdk(java: &Path, version: &str) {
    write_script(java, &format!("echo 'openjdk version \"{version}\" 2025-07-15' >&2"));
}

/// A project with JDK 11 installed by SDKMAN, whose build tools print `JAVA_HOME` and `GRAALVM_HOME`
fn create_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (file, content) in files {
        std::fs::write(dir.path().join(file), content).unwrap();
    }
    for command in ["gradle", "mvn"] {
        write_script(&dir.path().join("fake-bin").join(command), "echo \"JAVA_HOME=[$JAVA_HOME] GRAALVM_HOME=[$GRAALVM_HOME]\"");
    }
    write_jdk(&dir.path().join(INSTALLED_JDK).join("bin/java"), "11.0.2");
    dir
}

/// Run `tk build`, and return its stdout and stderr.
fn run_build(dir: &Path, java_home: Option<&str>) -> (String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    command
        .arg("build")
        .current_dir(dir)
        .env("HOME", dir)
        // no other directories, which may have a real JDK
        .env("PATH", dir.join("fake-bin"))
        .env_remove("JAVA_HOME")
        .env_remove("GRAALVM_HOME")
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null());
    match java_home {
        Some("") => command.env("JAVA_HOME", ""),
        Some(java_home) => command.env("JAVA_HOME", dir.join(java_home)),
        None => &mut command,
    };
    let output = command.output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{stdout}");
    (stdout, String::from_utf8(output.stderr).unwrap())
}

/// Value of the variable printed by the build tool, relative to the project
fn get_variable(dir: &Path, stdout: &str, name: &str) -> String {
    let (_, value) = stdout.split_once(&format!("{name}=[")).expect(stdout);
    let (value, _) = value.split_once(']').unwrap();
    value.strip_prefix(&format!("{}/", dir.display())).unwrap_or(value).to_owned()
}

/// Run `tk build`, and return `JAVA_HOME` of the build tool, relative to the project.
fn get_java_home(dir: &Path, java_home: Option<&str>) -> String {
    let (stdout, stderr) = run_build(dir, java_home);
    assert_eq!(stderr, "", "{stdout}");
    get_variable(dir, &stdout, "JAVA_HOME")
}

/// The toolchain is for compiling, and the JDK for it may be too old to run Gradle.
#[test]
fn test_gradle_toolchain_keeps_default_jdk() {
    for file in ["build.gradle", "build.gradle.kts"] {
        let dir = create_project(&[(file, TOOLCHAIN.1)]);
        write_jdk(&dir.path().join("jdk21/bin/java"), "21.0.8");
        assert_eq!(get_java_home(dir.path(), Some("jdk21")), "jdk21", "{file}");
        // `java` in PATH
        write_jdk(&dir.path().join("fake-bin/java"), "21.0.8");
        assert_eq!(get_java_home(dir.path(), None), "", "{file}");
        assert_eq!(get_java_home(dir.path(), Some("")), "", "{file}");
    }
}

/// Gradle can't be started without any JDK, so that of the toolchain is better than nothing.
#[test]
fn test_gradle_toolchain_without_default_jdk() {
    for (code, java_home) in [
        ("JavaLanguageVersion.of(11)", INSTALLED_JDK),
        ("JavaLanguageVersion.of(\"11\")", INSTALLED_JDK),
        ("// JavaLanguageVersion.of(11)", ""),
    ] {
        let dir = create_project(&[("build.gradle.kts", code)]);
        assert_eq!(get_java_home(dir.path(), None), java_home, "{code}");
    }
    let dir = create_project(&[TOOLCHAIN]);
    // the directory doesn't exist
    assert_eq!(get_java_home(dir.path(), Some("removed-jdk")), INSTALLED_JDK);
    // `java` of macOS without JDK exists, but fails
    write_script(&dir.path().join("fake-bin/java"), "echo 'Unable to locate a Java Runtime.' >&2; exit 1");
    assert_eq!(get_java_home(dir.path(), None), INSTALLED_JDK);
}

/// `1.8` is Java 8, whose directory is `8.0.x`.
#[test]
fn test_java_8_of_pom() {
    let jdk8 = ".sdkman/candidates/java/8.0.392-tem";
    for (property, version, java_home) in [
        ("java.version", "8", jdk8),
        ("java.version", "1.8", jdk8),
        ("maven.compiler.source", "1.8", jdk8),
        ("maven.compiler.source", "11", INSTALLED_JDK),
        ("maven.compiler.release", "11", INSTALLED_JDK),
        // JDK 8 doesn't support it
        ("maven.compiler.release", "8", "jdk21"),
    ] {
        let dir = create_project(&[("pom.xml", &format!("<project><{property}>{version}</{property}></project>"))]);
        write_jdk(&dir.path().join(jdk8).join("bin/java"), "1.8.0_392");
        write_jdk(&dir.path().join("jdk21/bin/java"), "21.0.8");
        assert_eq!(get_java_home(dir.path(), Some("jdk21")), java_home, "{property} {version}");
    }
}

#[test]
fn test_java_version_in_comments_of_pom() {
    for (properties, java_home) in [
        ("<!-- <java.version>8</java.version> -->\n<java.version>11</java.version>", INSTALLED_JDK),
        ("<!--\n<java.version>11</java.version>\n-->", "jdk21"),
    ] {
        let dir = create_project(&[("pom.xml", &format!("<project><properties>{properties}</properties></project>"))]);
        write_jdk(&dir.path().join(".sdkman/candidates/java/8.0.392-tem/bin/java"), "1.8.0_392");
        write_jdk(&dir.path().join("jdk21/bin/java"), "21.0.8");
        assert_eq!(get_java_home(dir.path(), Some("jdk21")), java_home, "{properties}");
    }
}

/// These versions are those to run the build tool.
#[test]
fn test_required_jdk_overrides_default_jdk() {
    let pom = ("pom.xml", "<project><java.version>11</java.version></project>");
    for files in [
        &[(".java-version", "11"), TOOLCHAIN][..],
        &[(".sdkmanrc", "java=11.0.2-tem"), TOOLCHAIN],
        &[pom],
        // with BOM
        &[(".java-version", "\u{FEFF}11"), TOOLCHAIN],
        &[(".sdkmanrc", "\u{FEFF}java=11.0.2-tem"), TOOLCHAIN],
    ] {
        let dir = create_project(files);
        write_jdk(&dir.path().join("jdk21/bin/java"), "21.0.8");
        assert_eq!(get_java_home(dir.path(), Some("jdk21")), INSTALLED_JDK, "{files:?}");
    }
}

/// Gradle and Maven plugins of GraalVM find `native-image` in `GRAALVM_HOME`.
#[test]
fn test_graalvm_home() {
    for (name, is_graalvm) in [
        ("21.0.2-graalce", true),
        ("21.0.0.0-graal", true),
        ("22.2.r17-grl", true),
        ("23.1.13.1+1-nik", true),
        ("23.1.0.0-mandrel", true),
        ("21.0.8-tem", false),
    ] {
        for file in [".java-version", ".sdkmanrc"] {
            let content = if file == ".sdkmanrc" { format!("java={name}") } else { name.to_owned() };
            let dir = create_project(&[(file, &content), TOOLCHAIN]);
            let jdk = format!(".sdkman/candidates/java/{name}");
            std::fs::create_dir_all(dir.path().join(&jdk)).unwrap();
            let (stdout, stderr) = run_build(dir.path(), None);
            assert_eq!(stderr, "", "{file} {name}");
            assert_eq!(get_variable(dir.path(), &stdout, "JAVA_HOME"), jdk, "{file}");
            let graalvm_home = if is_graalvm { &jdk } else { "" };
            assert_eq!(get_variable(dir.path(), &stdout, "GRAALVM_HOME"), graalvm_home, "{file} {name}");
        }
    }
    // the vendor is only in the name of the directory
    let dir = create_project(&[(".java-version", "11"), TOOLCHAIN]);
    let home = dir.path().join("my-grl");
    std::fs::create_dir(&home).unwrap();
    for entry in [".java-version", TOOLCHAIN.0, "fake-bin", ".sdkman"] {
        std::fs::rename(dir.path().join(entry), home.join(entry)).unwrap();
    }
    let (stdout, _) = run_build(&home, None);
    assert_eq!(get_variable(&home, &stdout, "JAVA_HOME"), INSTALLED_JDK);
    assert_eq!(get_variable(&home, &stdout, "GRAALVM_HOME"), "");
}

/// The version in the directory name is that of GraalVM, and the names and Java versions are those of real distributions.
#[test]
fn test_java_version_of_graalvm() {
    let graalvm = [
        ("22.2.r17-grl", "17.0.4"),
        ("23.1.13.1+1-nik", "21.0.13.1"),
        ("24.0.0.0-mandrel", "22"),
    ];
    for (required, name) in [
        ("17", "22.2.r17-grl"),
        ("17.0.4", "22.2.r17-grl"),
        ("21", "23.1.13.1+1-nik"),
        ("22", "24.0.0.0-mandrel"),
        // versions of GraalVM
        ("22.2.r17", "22.2.r17-grl"),
        ("22.2.r17-grl", "22.2.r17-grl"),
        ("23.1.13.1+1", "23.1.13.1+1-nik"),
        // not installed
        ("22.2", ""),
        ("23", ""),
        ("24", ""),
    ] {
        let dir = create_project(&[(".java-version", required), TOOLCHAIN]);
        write_jdk(&dir.path().join("jdk25/bin/java"), "25.0.5.1");
        for (name, java_version) in graalvm {
            let jdk = dir.path().join(".sdkman/candidates/java").join(name);
            std::fs::create_dir(&jdk).unwrap();
            std::fs::write(jdk.join("release"), format!("JAVA_VERSION=\"{java_version}\"\n")).unwrap();
        }
        let (stdout, stderr) = run_build(dir.path(), Some("jdk25"));
        let java_home = get_variable(dir.path(), &stdout, "JAVA_HOME");
        if name.is_empty() {
            assert_eq!(java_home, "jdk25", "{required}");
            let warning = format!("JDK {required} not found, using 25.0.5.1 instead");
            assert!(stderr.contains(&warning), "{required}: {stderr}");
        } else {
            assert_eq!(java_home, format!(".sdkman/candidates/java/{name}"), "{required}");
            assert_eq!(stderr, "", "{required}");
        }
    }
}
