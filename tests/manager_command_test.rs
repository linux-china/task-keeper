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

/// Missing commands of other package managers don't matter if one is given by `--runner`
#[test]
fn test_only_given_manager_is_checked() {
    // `mix` is not installed
    let dir = create_project(&["go.mod", "main.go", "mix.exs"], &["go"]);
    let problem = "command not available for mix.exs";
    let (code, stdout) = run_tk(dir.path(), &["-r", "go", "build"]);
    assert_eq!((code, stdout.as_str()), (0, "[tk] execute build from go\ngo executed: build\n"));
    // it's still reported without `--runner`, and for mix itself
    let (code, stdout) = run_tk(dir.path(), &["build"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains(problem), "{stdout}");
    let output = tk_command(dir.path(), &["-r", "mix", "build"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains(problem), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("mix manager not available"), "{output:?}");
    // `Cargo.toml` doesn't exist, and `mix` is not the reason
    let output = tk_command(dir.path(), &["-r", "cargo", "build"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("cargo manager not available"), "{output:?}");
}

/// `go build` and `go get -u` fail without Go files in the current directory, such as only `cmd/app/main.go`.
#[test]
fn test_go_packages_in_subdirectories() {
    let dir = create_project(&["go.mod"], &["go"]);
    std::fs::create_dir_all(dir.path().join("cmd/app")).unwrap();
    std::fs::write(dir.path().join("cmd/app/main.go"), "").unwrap();
    for (args, command) in [
        (&["build"][..], "go executed: build ./..."),
        (&["compile"], "go executed: build ./..."),
        // flags after packages are not supported by `go build` and `go get`
        (&["build", "-o", "bin/"], "go executed: build -o bin/ ./..."),
        (&["build", "-", "./cmd/app"], "go executed: build ./cmd/app"),
        (&["release"], "go executed: build -ldflags -s -w -o bin/ ./..."),
        // the last `-o` is used by Go
        (&["release", "-o", "dist/"], "go executed: build -ldflags -s -w -o bin/ -o dist/ ./..."),
        (&["release", "-", "./cmd/app"], "go executed: build -ldflags -s -w -o bin/ ./cmd/app"),
        (&["update"], "go executed: get -u ./..."),
        (&["update", "-t"], "go executed: get -u -t ./..."),
        (&["update", "-t", "example.com/a"], "go executed: get -u -t example.com/a"),
    ] {
        assert_executed(dir.path(), args, command);
    }
    let (_, stdout) = run_tk(dir.path(), &["--list"]);
    for command in ["go build ./...", "go build -ldflags \"-s -w\" -o bin/ ./...", "go get -u ./..."] {
        assert!(stdout.contains(&format!("{command}\n")), "{command}: {stdout}");
    }

    // the executable is generated by `go build` only
    std::fs::write(dir.path().join("main.go"), "").unwrap();
    assert_executed(dir.path(), &["build"], "go executed: build");
    assert_executed(dir.path(), &["build", "-v"], "go executed: build -v");
    assert_executed(dir.path(), &["release"], "go executed: build -ldflags -s -w");
    assert_executed(dir.path(), &["update"], "go executed: get -u ./...");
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
        assert!(stdout.contains("\ngo executed: get -u ./...\n"), "{stdout}");
    }
}

#[test]
fn test_composer_with_scripts() {
    let dir = create_project(&[], &["composer"]);
    let composer_json = r#"{"scripts": {"build": "echo hi", "doc": ["echo a", "echo b"], "clean": "rm -rf build"}}"#;
    std::fs::write(dir.path().join("composer.json"), composer_json).unwrap();
    let (_, stdout) = run_tk(dir.path(), &["--list"]);
    for (task, available) in [("build", true), ("doc", true), ("clean", true), ("start", false), ("test", false)] {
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

/// Descriptions are the commands, not their JSON strings
#[test]
fn test_composer_script_descriptions() {
    let dir = create_project(&[], &["composer"]);
    let composer_json = r#"{"scripts": {"class": "MyVendor\\MyClass::run", "one": "php -r \"echo 1;\""}}"#;
    std::fs::write(dir.path().join("composer.json"), composer_json).unwrap();
    let (_, stdout) = run_tk(dir.path(), &["--list"]);
    assert!(stdout.contains("-- class : MyVendor\\MyClass::run\n"), "{stdout}");
    assert!(stdout.contains("-- one : php -r \"echo 1;\"\n"), "{stdout}");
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
fn test_maven_start() {
    let web = "<dependency>\n<artifactId>spring-boot-starter-web</artifactId>\n</dependency>";
    for (dependencies, goal) in [(web.to_owned(), "spring-boot:run"), (format!("<!--\n{web}\n-->"), "exec:java")] {
        let dir = create_project(&[], &["mvn"]);
        let xml = format!("<project><dependencies>{dependencies}</dependencies></project>");
        std::fs::write(dir.path().join("pom.xml"), xml).unwrap();
        assert_executed(dir.path(), &["start"], &format!("mvn executed: {goal}"));
    }
}

/// The build directory is that configured by Meson. CMake generates `compile_commands.json` too.
#[test]
fn test_meson_build_dir() {
    let dir = create_project(&["meson.build"], &["meson"]);
    let dir = dir.path();
    std::fs::write(dir.join("fake-bin/meson"), "#!/bin/sh\nprintf '<%s>' \"$@\"\necho\n").unwrap();
    std::fs::create_dir(dir.join("a")).unwrap();
    std::fs::write(dir.join("a/compile_commands.json"), "[]").unwrap();
    for (task, command) in [
        ("sync", ""),
        ("compile", "<compile><-C><builddir>\n"),
        ("build", "<compile><-C><builddir>\n"),
        ("test", "<test><-C><builddir>\n"),
    ] {
        let expected = format!("[tk] execute {task} from meson\n<setup><builddir>\n{command}");
        assert_eq!(run_tk(dir, &[task]), (0, expected));
    }

    std::fs::create_dir_all(dir.join("my build/meson-private")).unwrap();
    std::fs::write(dir.join("my build/meson-private/coredata.dat"), "").unwrap();
    for (args, command) in [
        (&["sync"][..], "<setup><my build>"),
        (&["compile"], "<compile><-C><my build>"),
        (&["build", "--clean"], "<compile><-C><my build><--clean>"),
        (&["test", "-", "a b"], "<test><-C><my build><a b>"),
    ] {
        let expected = format!("[tk] execute {} from meson\n{command}\n", args[0]);
        assert_eq!(run_tk(dir, args), (0, expected));
    }
    let (_, stdout) = run_tk(dir, &["--list"]);
    assert!(stdout.contains("meson compile -C 'my build'\n"), "{stdout}");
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

/// `bazel test //... //foo:bar` tests everything, and `bazel build -c opt` builds nothing.
#[test]
fn test_bazel_targets() {
    let dir = create_project(&["MODULE.bazel"], &["bazel"]);
    for (args, command) in [
        (&["test"][..], "test //..."),
        (&["test", "-", "//foo:bar"], "test //foo:bar"),
        (&["test", "--test_output=all", "//foo:bar"], "test --test_output=all //foo:bar"),
        (&["build", "--", "//foo:bar"], "build //foo:bar"),
        (&["build", "-c", "opt"], "build //... -c opt"),
        (&["build", "-c", "opt", "--", "//foo:bar"], "build -c opt //foo:bar"),
        (&["build", "--", "--", "-//foo:bar"], "build //... -- -//foo:bar"),
        (&["install", "-", ":bar"], "fetch :bar"),
        (&["deps"], "query --notool_deps --noimplicit_deps deps(//...)"),
        (&["deps", "--output=graph"], "query --notool_deps --noimplicit_deps deps(//...) --output=graph"),
    ] {
        assert_executed(dir.path(), args, &format!("bazel executed: {command}"));
    }
}

/// `cargo make` refuses private tasks, and `clean` of an extended makefile should not be `cargo clean`.
#[test]
fn test_cargo_make() {
    let dir = create_project(&["Cargo.toml"], &["cargo", "cargo-make"]);
    let makefile = "extend = \"common.toml\"\n[tasks.hello]\n[tasks.setup]\nprivate = true\n[tasks.old]\ndisabled = true\n";
    std::fs::write(dir.path().join("Makefile.toml"), makefile).unwrap();
    std::fs::write(dir.path().join("common.toml"), "[tasks.clean]\ndescription = \"Clean all\"\n").unwrap();
    let (code, stdout) = run_tk(dir.path(), &["--summary"]);
    assert_eq!((code, stdout.split_whitespace().collect::<Vec<_>>()), (0, vec!["clean", "hello"]));
    for (args, command) in [
        (&["clean"][..], "cargo executed: make clean"),
        // the reason is displayed by cargo-make
        (&["setup"], "cargo executed: make setup"),
        (&["setup", "--", "--allow-private"], "cargo executed: make --allow-private setup"),
        (&["build"], "cargo executed: build"),
    ] {
        assert_executed(dir.path(), args, command);
    }

    // `clean` may be in the missing file
    std::fs::remove_file(dir.path().join("common.toml")).unwrap();
    let output = tk_command(dir.path(), &["clean"]).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stdout.contains("TK-206001: failed to parse common.toml: No such file or directory"), "{stdout}");
    assert!(!stdout.contains("cargo executed"), "{stdout}");
}

/// `blood pkg fetch` fails without `package.lock`, which is in the root of the workspace for its members.
#[test]
fn test_blood_install() {
    let dir = create_project(&["package.blood"], &["blood"]);
    let root = dir.path();
    assert_executed(root, &["install"], "blood executed: pkg lock");
    assert_executed(root, &["install", "--frozen"], "blood executed: pkg lock --frozen");
    let (_, stdout) = run_tk(root, &["--list"]);
    assert!(stdout.contains("blood pkg lock\n"), "{stdout}");
    std::fs::write(root.join("package.lock"), "").unwrap();
    assert_executed(root, &["install"], "blood executed: pkg fetch");
    assert_executed(root, &["install", "--offline"], "blood executed: pkg fetch --offline");
    let (_, stdout) = run_tk(root, &["--list"]);
    assert!(stdout.contains("blood pkg fetch\n"), "{stdout}");

    let member = root.join("libs/app");
    std::fs::create_dir_all(&member).unwrap();
    std::fs::write(member.join("package.blood"), "").unwrap();
    let assert_member = |command: &str| {
        let output = tk_command(&member, &["install"]).env("PATH", root.join("fake-bin")).output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(stdout, format!("[tk] execute install from blood\nblood executed: {command}\n"));
    };
    // the parent directory is another package, not a workspace
    assert_member("pkg lock");
    std::fs::write(root.join("workspace.blood"), "").unwrap();
    assert_member("pkg fetch");
    // only the nearest workspace is used
    std::fs::write(root.join("libs/workspace.blood"), "").unwrap();
    assert_member("pkg lock");
}

/// `xmake install` installs build artifacts to the system, and `xmake update` updates xmake itself.
#[test]
fn test_xmake_dependencies() {
    let dir = create_project(&["xmake.lua"], &["xmake"]);
    for (args, command) in [
        (&["install"][..], "xmake executed: require"),
        (&["install", "-y"], "xmake executed: require -y"),
        (&["update"], "xmake executed: require --upgrade"),
        (&["update", "-y"], "xmake executed: require --upgrade -y"),
        (&["self-update"], "xmake executed: update"),
    ] {
        assert_executed(dir.path(), args, command);
    }
    let (_, stdout) = run_tk(dir.path(), &["--list"]);
    for command in ["xmake require", "xmake require --upgrade", "xmake update"] {
        assert!(stdout.contains(&format!("{command}\n")), "{command}: {stdout}");
    }
    assert!(!stdout.contains("xmake install"), "{stdout}");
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
    // `uv sync` doesn't work without pyproject.toml, so `uv.toml` doesn't replace requirements.txt
    let dir = create_project(&["requirements.txt", "uv.toml"], &["pip"]);
    assert_executed(dir.path(), &["install"], "pip executed: install -r requirements.txt");
    let dir = create_project(&["requirements.txt"], &["uv"]);
    for (args, exit_code) in [("install", 1), ("--doctor", 1)] {
        let (code, stdout) = run_tk(dir.path(), &[args]);
        assert_eq!(code, exit_code, "{stdout}");
        assert!(stdout.contains("command not available for requirements.txt. uv("), "{stdout}");
    }
}

/// A package of a monorepo has no lock file, but `npm install` in it breaks `node_modules` of pnpm, for example.
#[test]
fn test_package_of_monorepo() {
    let package_json = r#"{"scripts": {"build": "tsc", "hello": "echo hi"}}"#;
    let berry_lock = "__metadata:\n  version: 8\n";
    for (files, manager, update) in [
        (&[("pnpm-workspace.yaml", "packages: ['packages/*']"), ("pnpm-lock.yaml", "")][..], "pnpm", "update"),
        (&[("package.json", r#"{"workspaces": ["packages/*"]}"#), ("bun.lock", "")], "bun", "update"),
        (&[("package.json", r#"{"workspaces": ["packages/*"]}"#), ("package-lock.json", "")], "npm", "update"),
        // the version of Yarn is that of the root too
        (&[("package.json", r#"{"workspaces": ["packages/*"]}"#), ("yarn.lock", "")], "yarn", "upgrade"),
        (&[("package.json", r#"{"workspaces": ["packages/*"]}"#), ("yarn.lock", berry_lock)], "yarn", "up -R *"),
        (&[(".git", "gitdir: x"), ("package.json", r#"{"packageManager": "yarn@4.9.2"}"#)], "yarn", "up -R *"),
        // the lock file belongs to something else
        (&[("yarn.lock", "")], "npm", "update"),
    ] {
        let dir = create_project(&[], &["npm", "pnpm", "yarn", "bun"]);
        for (file, content) in files {
            std::fs::write(dir.path().join(file), content).unwrap();
        }
        let package = dir.path().join("packages/a");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("package.json"), package_json).unwrap();
        let run_in_package = |args: &[&str]| {
            let output = tk_command(dir.path(), args).current_dir(&package).output().unwrap();
            assert!(output.status.success(), "{files:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        for (args, command) in [
            (&["install"][..], "install"),
            (&["update"], update),
            // by the task runner
            (&["hello"], "run hello"),
        ] {
            let stdout = run_in_package(args);
            assert!(stdout.ends_with(&format!("\n{manager} executed: {command}\n")), "{files:?}: {stdout}");
        }
        let stdout = run_in_package(&["--list"]);
        assert!(stdout.contains(&format!("  {manager}: package.json")), "{files:?}: {stdout}");
        assert!(stdout.contains(&format!("{manager} run build\n")), "{files:?}: {stdout}");
    }
}

/// `prebuild` and `postbuild` are executed with `build` by some package managers. They are not listed in this case,
/// but can still be executed by name.
#[test]
fn test_hook_scripts() {
    let scripts = r#""scripts": {"prebuild": "a", "build": "b", "postbuild": "c", "preview": "d"}"#;
    let hidden = "build preview";
    let listed = "build postbuild prebuild preview";
    for (package_manager, command, summary) in [
        ("npm@10.9.3", "npm", hidden),
        ("yarn@1.22.22", "yarn", hidden),
        ("bun@1.3.0", "bun", hidden),
        ("pnpm@10.18.0", "pnpm", hidden),
        // they are normal scripts
        ("yarn@4.9.2", "yarn", listed),
        ("pnpm@8.15.9", "pnpm", listed),
    ] {
        let dir = create_project(&[], &[command]);
        let package_json = format!(r#"{{"packageManager": "{package_manager}", {scripts}}}"#);
        std::fs::write(dir.path().join("package.json"), package_json).unwrap();
        let (_, stdout) = run_tk(dir.path(), &["-r", "npm", "--summary"]);
        let mut names: Vec<&str> = stdout.split_whitespace().collect();
        names.sort();
        assert_eq!(names.join(" "), summary, "{package_manager}");
        for script in ["prebuild", "build", "postbuild"] {
            assert_executed(dir.path(), &[script], &format!("{command} executed: run {script}"));
        }
        let output = tk_command(dir.path(), &["prepreview"]).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("no tasks found: prepreview"), "{output:?}");
    }
}

/// `uv tool install poetry` installs it to `~/.local/bin`, which may not be in PATH.
#[test]
fn test_poetry_installed_by_uv() {
    let pyproject = "[tool.poetry]\nname = 'demo'\n[tool.poetry.scripts]\nserve = 'demo:main'\n";
    for commands in [&[][..], &["poetry"]] {
        let dir = create_project(&[], commands);
        std::fs::write(dir.path().join("pyproject.toml"), pyproject).unwrap();
        // the home directory may have spaces
        let home = dir.path().join("my home");
        let poetry = home.join(".local/bin/poetry");
        std::fs::create_dir_all(poetry.parent().unwrap()).unwrap();
        std::fs::write(&poetry, "#!/bin/sh\necho poetry of uv executed: \"$@\"\n").unwrap();
        std::fs::set_permissions(&poetry, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (args, expected) in [
            // both the task runner and the package manager use the same one
            (&["serve"][..], "poetry of uv executed: run serve\n"),
            (&["install"], "poetry of uv executed: install\n"),
            (&["install", "--with", "a b"], "poetry of uv executed: install --with a b\n"),
            (&["--doctor"], "Success: no problems found, and you are a nice developer :)\n"),
        ] {
            let output = tk_command(dir.path(), args).env("HOME", &home).output().unwrap();
            let stdout = String::from_utf8(output.stdout).unwrap();
            assert!(output.status.success() && stdout.ends_with(expected), "{args:?}: {stdout}");
        }
    }
    // not installed at all
    let dir = create_project(&[], &[]);
    std::fs::write(dir.path().join("pyproject.toml"), pyproject).unwrap();
    for args in ["install", "--doctor"] {
        let (code, stdout) = run_tk(dir.path(), &[args]);
        assert_eq!(code, 1, "{stdout}");
        assert!(stdout.contains("poetry(https://python-poetry.org/) command not available"), "{stdout}");
    }
}

/// Only build artifacts of the project are removed, not the cache shared by all projects of the user.
#[test]
fn test_poetry_clean() {
    let dir = create_project(&[], &["poetry"]);
    let dir = dir.path();
    std::fs::write(dir.join("pyproject.toml"), "[tool.poetry]\nname = 'demo'\n").unwrap();
    let (_, stdout) = run_tk(dir, &["--list"]);
    assert!(stdout.contains("clean : rm -rf dist\n"), "{stdout}");
    let dist = dir.join("dist");
    let create_dist = || {
        std::fs::create_dir_all(dist.join("sub")).unwrap();
        std::fs::write(dist.join("demo-0.1.0.tar.gz"), "").unwrap();
    };
    let executed = "[tk] execute clean from poetry\n";

    create_dist();
    assert_eq!(run_tk(dir, &["clean"]), (0, executed.to_owned()));
    assert!(!dist.exists());
    assert!(dir.join("pyproject.toml").exists());
    assert_eq!(run_tk(dir, &["clean"]), (0, format!("{executed}[tk] nothing to clean: dist doesn't exist\n")));

    // arguments are never ignored
    create_dist();
    let output = tk_command(dir, &["clean", "--all"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("arguments [\"--all\"] are not supported by 'rm -rf dist'"), "{stderr}");
    assert!(dist.join("demo-0.1.0.tar.gz").exists());

    // files out of the project are kept
    let shared = dir.join("shared");
    std::fs::rename(&dist, &shared).unwrap();
    std::os::unix::fs::symlink(&shared, &dist).unwrap();
    assert_eq!(run_tk(dir, &["clean"]), (0, executed.to_owned()));
    assert!(dist.symlink_metadata().is_err());
    assert!(shared.join("demo-0.1.0.tar.gz").exists());

    // the reason is displayed if it fails
    std::fs::write(&dist, "").unwrap();
    let output = tk_command(dir, &["clean"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("dist can't be removed: "), "{output:?}");
}

/// `composer clear-cache` clears the cache shared by all projects of the user.
#[test]
fn test_composer_clean_without_script() {
    let dir = create_project(&["go.mod", "main.go"], &["composer", "go"]);
    std::fs::write(dir.path().join("composer.json"), "{}").unwrap();
    let (code, stdout) = run_tk(dir.path(), &["clean"]);
    assert_eq!((code, stdout.as_str()), (0, "[tk] execute clean from go\ngo executed: clean\n"));
    std::fs::remove_file(dir.path().join("go.mod")).unwrap();
    let (code, stdout) = run_tk(dir.path(), &["clean"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(!stdout.contains("executed"), "{stdout}");
}
