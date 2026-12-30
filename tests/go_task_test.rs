//! File names and wildcard tasks of go-task, and Taskwarrior, whose command is `task` too
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// File names supported by go-task, in its order of precedence
const TASK_FILES: [&str; 8] = [
    "Taskfile.yml",
    "taskfile.yml",
    "Taskfile.yaml",
    "taskfile.yaml",
    "Taskfile.dist.yml",
    "taskfile.dist.yml",
    "Taskfile.dist.yaml",
    "taskfile.dist.yaml",
];

/// Lists tasks like go-task 3.55.0, or prints its arguments, such as `task[start:web]`.
const FAKE_GO_TASK: &str = "#!/bin/sh
if [ \"$1\" = --list-all ]; then
cat <<'END'
task: Available tasks for this project:
* hello:              Say hi
* start:*:            Start a service      (aliases: s:*)
END
else
printf task; for arg in \"$@\"; do printf '[%s]' \"$arg\"; done; echo
fi
";

/// Behaves like Taskwarrior 2.6.2 without `~/.taskrc`: only `--version` without other arguments is not a filter.
const FAKE_TASKWARRIOR: &str = "#!/bin/sh
if [ \"$*\" = --version ]; then echo 2.6.2; exit; fi
echo \"$*\" >> taskwarrior.log
echo 'Cannot proceed without rc file.'
exit 2
";

fn install(path: &Path, script: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn create_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    for (file, content) in files {
        std::fs::write(project.path().join(file), content).unwrap();
    }
    // `go-task` is preferred to `task`, which may be installed in /usr/bin
    install(&project.path().join("bin/go-task"), FAKE_GO_TASK);
    project
}

fn tk_command(project: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    command
        .args(args)
        .current_dir(project)
        .env("HOME", project)
        .env("PATH", format!("{}:/usr/bin:/bin", project.join("bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null());
    command
}

fn run_tk(project: &Path, args: &[&str]) -> Output {
    tk_command(project, args).output().unwrap()
}

/// Outputs of the executed tasks, without the lines printed by tk
fn task_outputs(output: &Output) -> Vec<String> {
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.lines().filter(|line| !line.contains("[tk] execute ")).map(str::to_owned).collect()
}

#[test]
fn test_file_names() {
    for file in TASK_FILES {
        let project = create_project(&[(file, "")]);
        let output = run_tk(project.path(), &["--list"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        // the file name in a case-insensitive file system may be another one
        assert!(stdout.to_lowercase().contains(&format!("task: {} - ", file.to_lowercase())), "{file}: {stdout}");
        assert_eq!(task_outputs(&run_tk(project.path(), &["hello"])), ["task[hello]"], "{file}");
    }
}

#[test]
fn test_precedence_of_file_names() {
    let project = create_project(&TASK_FILES.map(|file| (file, "")));
    for file in TASK_FILES {
        // already removed in a case-insensitive file system
        if !project.path().join(file).exists() {
            continue;
        }
        let output = run_tk(project.path(), &["--list"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains(&format!("task: {file} - ")), "{file}: {stdout}");
        std::fs::remove_file(project.path().join(file)).unwrap();
    }
}

#[test]
fn test_wildcard_tasks() {
    let project = create_project(&[("Taskfile.yml", ""), ("Procfile", "web: echo web\n")]);
    let run = |args: &[&str]| run_tk(project.path(), args);
    assert_eq!(task_outputs(&run(&["start:api"])), ["task[start:api]"]);
    // the alias is a wildcard too
    assert_eq!(task_outputs(&run(&["s:api"])), ["task[s:api]"]);
    assert_eq!(
        task_outputs(&run(&["start:api", "hello", "-", "PORT=80", "x"])),
        ["task[start:api][PORT=80][--][x]", "task[hello][PORT=80][--][x]"]
    );
    // nothing is executed for names that are not matched, or not a task name of go-task
    for name in ["start", "restart:api", "start:a=b"] {
        let output = run(&["hello", name]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("[tk] execute "), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("no tasks found: {name}")), "{output:?}");
    }
}

/// `start:web` is a script of package.json, so `start:*` isn't executed in addition to it.
#[test]
fn test_exact_name_takes_precedence() {
    let project = create_project(&[("Taskfile.yml", ""), ("package.json", r#"{"scripts": {"start:web": "vite"}}"#)]);
    install(&project.path().join("bin/npm"), "#!/bin/sh\necho npm\n");
    assert_eq!(task_outputs(&run_tk(project.path(), &["start:web"])), ["npm"]);
    assert_eq!(task_outputs(&run_tk(project.path(), &["-r", "task", "start:web"])), ["task[start:web]"]);
}

/// go-task prints colors if the environment variable `CI` or `FORCE_COLOR` is set, even if the output is not a terminal.
/// Tasks were not found in this case, so `tk clean` ran `cargo clean`.
#[test]
fn test_colored_task_list() {
    let project = create_project(&[("Taskfile.yml", ""), ("Cargo.toml", "")]);
    // colors of go-task 3.55.0
    let go_task = "#!/bin/sh
if [ \"$1\" != --list-all ]; then echo \"task $*\"; exit; fi
if [ -n \"$CI$FORCE_COLOR\" ]; then
cat <<'END'
\x1b[0mtask: Available tasks for this project:
\x1b[0m\x1b[33m* \x1b[0m\x1b[32mclean\x1b[0m\x1b[0m:      Clean: all\x1b[0m\x1b[36m      (aliases: c)\x1b[0m
END
else
echo '* clean:      Clean: all      (aliases: c)'
fi
";
    install(&project.path().join("bin/go-task"), go_task);
    install(&project.path().join("bin/cargo"), "#!/bin/sh\necho \"cargo $*\"\n");
    let run = |env: Option<(&str, &str)>, args: &[&str]| {
        tk_command(project.path(), args).env_remove("CI").env_remove("FORCE_COLOR").envs(env).output().unwrap()
    };
    let list = run(None, &["--list"]);
    assert!(String::from_utf8_lossy(&list.stdout).contains("Clean: all"), "{list:?}");
    for env in [None, Some(("CI", "true")), Some(("FORCE_COLOR", "1"))] {
        assert_eq!(task_outputs(&run(env, &["clean"])), ["task clean"], "{env:?}");
        assert_eq!(task_outputs(&run(env, &["c"])), ["task c"], "{env:?}");
        assert_eq!(run(env, &["--list"]).stdout, list.stdout, "{env:?}");
    }
}

/// go-task is not installed, so its tasks are not available, but it's not a failure of `Taskfile.yml`.
#[test]
fn test_taskwarrior_is_not_go_task() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    std::fs::write(dir.join("Taskfile.yml"), "").unwrap();
    std::fs::write(dir.join("Cargo.toml"), "").unwrap();
    install(&dir.join("bin/task"), FAKE_TASKWARRIOR);
    install(&dir.join("bin/cargo"), "#!/bin/sh\necho \"cargo $*\"\n");
    // go-task may be installed in /usr/bin, and /bin may be a link to it
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tk"))
            .args(args)
            .current_dir(dir)
            .env("HOME", dir)
            .env("PATH", dir.join("bin"))
            .env_remove("TK_TASK_ID")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let missing = "task(https://taskfile.dev) command not available for Taskfile.yml. `task` of Taskwarrior can't run it";
    for args in [&["clean"][..], &["--list"], &["--doctor"]] {
        let output = run(args);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains(missing), "{args:?}: {output:?}");
        assert!(!stdout.contains("failed to list tasks"), "{args:?}: {output:?}");
        assert_eq!(output.status.success(), args != ["--doctor"], "{args:?}: {output:?}");
        assert_eq!(stdout.contains("\ncargo clean\n"), args == ["clean"], "{args:?}: {output:?}");
    }
    // Taskwarrior would ask to create `~/.taskrc`, or execute hooks
    assert!(!dir.join("taskwarrior.log").exists());
}

/// Taskwarrior is before go-task in PATH, and the command of both is `task`.
#[test]
fn test_go_task_after_taskwarrior() {
    // the outputs of `--version` of go-task before and since 3.43.0
    for version in ["Task version: v3.4.2 (h1:DRATD5qavWC5FqpopJ/JcCelOMakFtGS7CubdZ/FiQY=)", "3.55.0"] {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path();
        std::fs::write(dir.join("Taskfile.yml"), "").unwrap();
        install(&dir.join("bin/task"), FAKE_TASKWARRIOR);
        let go_task = FAKE_GO_TASK
            .replacen("#!/bin/sh\n", &format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo '{version}'; exit; fi\n"), 1);
        install(&dir.join("go/task"), &go_task);
        let output = Command::new(env!("CARGO_BIN_EXE_tk"))
            .arg("hello")
            .current_dir(dir)
            .env("HOME", dir)
            // `cat` of the stub is from /bin
            .env("PATH", format!("{}:{}:/bin", dir.join("bin").display(), dir.join("go").display()))
            .env_remove("TK_TASK_ID")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(task_outputs(&output), ["task[hello]"], "{version}");
        assert!(!dir.join("taskwarrior.log").exists(), "{version}");
    }
}
