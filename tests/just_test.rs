//! Submodules, aliases and private recipes of just
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Dumps recipes like just 1.59.0, or prints its arguments, such as `just[--unstable][build]`.
const FAKE_JUST: &str = r#"#!/bin/sh
if [ "$2" = --dump ]; then
cat <<'END'
{
  "aliases": {"b": {"attributes": [], "name": "b", "target": "build"}},
  "recipes": {
    "_setup": {"attributes": [], "doc": null, "name": "_setup", "private": true},
    "build": {"attributes": [], "doc": "Build it", "name": "build", "private": false},
    "clean": {"attributes": ["private"], "doc": null, "name": "clean", "private": true}
  },
  "modules": {
    "a": {
      "aliases": {}, "recipes": {},
      "modules": {
        "c": {
          "aliases": {"d": {"attributes": [], "name": "d", "target": "deep"}},
          "recipes": {"deep": {"attributes": [], "doc": null, "name": "deep", "private": false}},
          "modules": {}
        }
      }
    }
  }
}
END
else
printf just; for arg in "$@"; do printf '[%s]' "$arg"; done; echo
fi
"#;

fn create_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("justfile"), "").unwrap();
    std::fs::create_dir(project.path().join("bin")).unwrap();
    let tool = project.path().join("bin/just");
    std::fs::write(&tool, FAKE_JUST).unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    project
}

fn run_tk(project: &Path, args: &[&str]) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(project)
        .env("HOME", project)
        .env("PATH", format!("{}:/usr/bin:/bin", project.join("bin").display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn test_list() {
    let project = create_project();
    assert_eq!(stdout(&run_tk(project.path(), &["--summary"])), "a::c::d a::c::deep b build\n");

    let list = stdout(&run_tk(project.path(), &["--list"]));
    let tasks: Vec<&str> = list.lines().filter_map(|line| line.strip_prefix("    -- ")).collect();
    let expected = ["build : Build it", "b : Alias for build", "a::c::deep", "a::c::d : Alias for a::c::deep"];
    assert_eq!(tasks, expected, "{list}");

    let json: serde_json::Value = serde_json::from_slice(&run_tk(project.path(), &["--list", "--json"]).stdout).unwrap();
    let tasks = json["runners"][0]["tasks"].as_array().unwrap();
    let names: Vec<&str> = tasks.iter().map(|task| task["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["build", "b", "a::c::deep", "a::c::d"], "{json}");
}

/// Private recipes are not listed, but they can be executed by name as with just.
#[test]
fn test_run() {
    let project = create_project();
    for name in ["build", "b", "a::c::deep", "a::c::d", "_setup", "clean"] {
        let output = stdout(&run_tk(project.path(), &[name, "-", "x"]));
        assert!(output.ends_with(&format!("\njust[--unstable][{name}][x]\n")), "{name}: {output}");
    }
}

/// Nothing is displayed for a justfile with private recipes only, instead of an empty list.
#[test]
fn test_private_recipes_only() {
    let project = create_project();
    let json = r#"{"recipes": {"_setup": {"name": "_setup", "doc": null, "private": true}}}"#;
    std::fs::write(project.path().join("bin/just"), format!("#!/bin/sh\necho '{json}'\n")).unwrap();
    let list = stdout(&run_tk(project.path(), &["--list"]));
    assert!(!list.contains("just"), "{list}");
}
