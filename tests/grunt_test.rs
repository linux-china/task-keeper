//! Wrapped descriptions in the task list of Grunt
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Lists tasks like Grunt 1.6.3, or prints its arguments. Lines are padded with spaces by Grunt, so `|` is their end.
const FAKE_GRUNT: &str = "#!/bin/sh
if [ \"$1\" != --help ]; then echo \"grunt $*\"; exit; fi
tr -d '|' <<'END'
Grunt: The JavaScript Task Runner (v1.6.3)

Available tasks
         build  Compile all the sources of the project, minify them, and       |
                clean everything in the dist directory.                        |
                                                                               |
                test them after that.                                          |
          lint  Check the style                                                |

Tasks run in the order specified.
END
";

fn install(path: &Path, script: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn run_tk(project: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(project)
        .env("HOME", project)
        .env("PATH", format!("{}:/usr/bin:/bin", project.join("bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

/// The first words of wrapped lines were taken as tasks, so `tk clean` ran `grunt clean`, and tasks after an empty line of
/// a description were not found, so `tk lint` ran the one of another tool.
#[test]
fn test_wrapped_descriptions() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    std::fs::write(dir.join("Gruntfile.js"), "").unwrap();
    std::fs::write(dir.join("Cargo.toml"), "").unwrap();
    install(&dir.join("bin/grunt"), FAKE_GRUNT);
    install(&dir.join("bin/cargo"), "#!/bin/sh\necho \"cargo $*\"\n");

    let output = run_tk(dir, &["-r", "grunt", "--list"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let tasks: Vec<&str> = stdout.lines().filter_map(|line| line.trim().strip_prefix("-- ")).collect();
    assert_eq!(tasks.len(), 2, "{output:?}");
    assert!(tasks[0].starts_with("build : Compile all the sources of the project, minify them, and"), "{output:?}");
    assert_eq!(tasks[1], "lint : Check the style", "{output:?}");

    for (task, expected) in
        [("build", "grunt build"), ("lint", "grunt lint"), ("clean", "cargo clean"), ("test", "cargo test")]
    {
        let output = run_tk(dir, &[task]);
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let outputs: Vec<&str> = stdout.lines().filter(|line| !line.contains("[tk] execute ")).collect();
        assert_eq!(outputs, [expected], "{output:?}");
    }
}
