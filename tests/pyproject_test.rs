//! Tools are detected by the keys of `pyproject.toml`, not by similar text
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Create a command that prints its name and arguments, and exits with the code.
fn install(bin: &Path, command: &str, exit_code: i32) {
    std::fs::create_dir_all(bin).unwrap();
    let script = bin.join(command);
    std::fs::write(&script, format!("#!/bin/sh\necho {command} \"$@\"\nexit {exit_code}\n")).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Run tk in a project with the given `pyproject.toml`, and only `commands` are installed.
fn run_tk(pyproject: &str, commands: &[&str], args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    run_tk_in(dir.path(), pyproject, commands, args)
}

fn run_tk_in(root: &Path, pyproject: &str, commands: &[&str], args: &[&str]) -> Output {
    let bin = root.join("fake-bin");
    for command in commands {
        install(&bin, command, 0);
    }
    std::fs::write(root.join("pyproject.toml"), pyproject).unwrap();
    Command::new(env!("CARGO_BIN_EXE_tk"))
        .args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env_remove("TK_TASK_ID")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

#[test]
fn test_poe_is_not_reported_for_poetry_project() {
    let pyproject = "[tool.poetry]\nname = 'demo'\n[tool.poetry.scripts]\nserve = 'demo:main'\n";
    for args in [&["--list"][..], &["--doctor"], &["serve"], &["install"]] {
        let output = run_tk(pyproject, &["poetry"], args);
        assert!(output.status.success(), "{args:?} {output:?}");
        assert!(!stdout(&output).contains("poethepoet"), "{args:?} {output:?}");
    }
    let output = run_tk(pyproject, &["poetry"], &["serve"]);
    assert!(stdout(&output).contains("poetry run serve"), "{output:?}");
}

#[test]
fn test_similar_names_and_comments_are_not_detected() {
    for pyproject in [
        "[tool.poetry-dynamic-versioning]\nenable = true\n",
        "[tool.uv-dynamic-versioning]\nvcs = 'git'\n",
        "# [tool.poetry]\n# [tool.poe.tasks]\n# [tool.uv]\n",
    ] {
        let output = run_tk(pyproject, &["poetry", "poe", "uv"], &["--list"]);
        assert_eq!(
            stdout(&output).trim(),
            "No task runner or project management tool found!",
            "{pyproject} {output:?}"
        );
        assert!(output.stderr.is_empty(), "{pyproject} {output:?}");
    }
}

#[test]
fn test_invalid_file_is_reported_once() {
    let pyproject = "[tool.poetry]\nname = 'demo\n";
    for args in [&["--list"][..], &["--list", "--json"], &["--doctor"], &["install"]] {
        let output = run_tk(pyproject, &["poetry"], args);
        let stderr = stderr(&output);
        assert_eq!(stderr.matches("pyproject.toml is ignored").count(), 1, "{args:?} {output:?}");
        assert!(stderr.contains("line 2"), "{args:?} {output:?}");
    }
    let output = run_tk(pyproject, &["poetry"], &["--list", "--json"]);
    assert!(serde_json::from_slice::<serde_json::Value>(&output.stdout).is_ok(), "{output:?}");
    let output = run_tk(pyproject, &["poetry"], &["--doctor"]);
    assert!(stdout(&output).contains("1 problems found!"), "{output:?}");
}

/// Numbers and booleans were ignored, and `$PORT` was empty
#[test]
fn test_env_of_rye_scripts() {
    let script = |env: &str| {
        format!("[tool.rye.scripts]\nserve = {{ cmd = ['sh', '-c', 'echo $PORT $DEBUG $RATIO'], env = {env} }}\n")
    };
    let output = run_tk(&script("{ PORT = 8000, DEBUG = true, RATIO = 1.5 }"), &["uv"], &["serve"]);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout(&output).ends_with("\n8000 true 1.5\n"), "{output:?}");
    // the script is not executed without the variable
    let output = run_tk(&script("{ PORT = [8000], DEBUG = true }"), &["uv"], &["serve"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!stdout(&output).contains("true"), "{output:?}");
    let reason = "invalid script definition: serve, `PORT` in `env` must be a string, number or boolean, not array";
    assert!(stderr(&output).contains(reason), "{output:?}");
}

/// `env` had priority over `env-file`, unlike rye
#[test]
fn test_env_file_of_rye_scripts_overrides_env() {
    let dir = tempfile::tempdir().unwrap();
    let env_file = dir.path().join("my.env");
    std::fs::write(&env_file, "BOTH=file\nFILE=file\n").unwrap();
    let pyproject = format!(
        "[tool.rye.scripts]\nserve = {{ cmd = ['sh', '-c', 'echo $BOTH $FILE $ENV'], env-file = '{}', \
            env = {{ BOTH = 'env', ENV = 'env' }} }}\nall = {{ chain = ['serve'] }}\n",
        env_file.display()
    );
    for script in ["serve", "all"] {
        let output = run_tk(&pyproject, &["uv"], &[script]);
        assert!(output.status.success(), "{script} {output:?}");
        assert!(stdout(&output).ends_with("\nfile file env\n"), "{script} {output:?}");
    }
}

/// Commands in `.venv/bin` were not found, after the scripts before them had been executed
#[test]
fn test_chain_of_rye_scripts_with_commands_in_venv() {
    let pyproject = "[tool.rye.scripts]\none = 'echo one'\nsame = 'echo script'\n\
        all = { chain = ['one', \"mytool --flag 'a b'\", ['failed', 'x'], 'one'] }\n\
        nested = { chain = ['same', 'all'] }\n";
    let dir = tempfile::tempdir().unwrap();
    let venv_bin = dir.path().join(".venv/bin");
    for (command, exit_code) in [("mytool", 0), ("same", 0), ("failed", 3)] {
        install(&venv_bin, command, exit_code);
    }
    // the chain is stopped by the failure, and its exit code is that of the command
    for (task, expected) in [
        ("all", "one --last\nmytool --flag a b --last\nfailed x --last\n"),
        // a script takes precedence over the command of the same name
        ("nested", "script --last\none --last\nmytool --flag a b --last\nfailed x --last\n"),
    ] {
        let output = run_tk_in(dir.path(), pyproject, &["uv"], &[task, "--last"]);
        assert_eq!(output.status.code(), Some(3), "{output:?}");
        assert!(stdout(&output).ends_with(&format!("execute {task} from uvs\n{expected}")), "{output:?}");
    }
}

/// Nothing is executed if any item of the chain is invalid
#[test]
fn test_invalid_chain_of_rye_scripts() {
    let pyproject = |chain: &str| {
        format!(
            "[tool.rye.scripts]\none = 'echo one'\nbad-call = {{ call = 'demo:' }}\nempty = []\n\
            bad-chain = {{ chain = ['one', 'no-such-tool'] }}\nall = {{ chain = ['one', {chain}] }}\n"
        )
    };
    let dir = tempfile::tempdir().unwrap();
    // not executable, as `activate` of virtual environments
    install(&dir.path().join(".venv/bin"), "activate", 0);
    let activate = dir.path().join(".venv/bin/activate");
    std::fs::set_permissions(&activate, std::fs::Permissions::from_mode(0o644)).unwrap();
    for (chain, reason) in [
        ("'no-such-tool --flag'", "`no-such-tool` in chain is neither in [tool.rye.scripts] nor in "),
        // it's only in PATH, as in rye
        ("'uv sync'", "`uv` in chain is neither in [tool.rye.scripts] nor in "),
        ("'activate'", "`activate` in chain is neither in [tool.rye.scripts] nor in "),
        ("'bad-chain'", "`no-such-tool` in chain is neither in [tool.rye.scripts] nor in "),
        ("'bad-call'", "Python callable must be in the form"),
        ("'empty'", "script has no arguments"),
        ("''", "empty command in chain"),
        ("'all'", "recursive chain: all -> all"),
    ] {
        let output = run_tk_in(dir.path(), &pyproject(chain), &["uv"], &["all"]);
        assert_eq!(output.status.code(), Some(1), "{chain} {output:?}");
        assert_eq!(stdout(&output).trim_end(), "[tk] execute all from uvs", "{chain} {output:?}");
        assert!(stderr(&output).contains(reason), "{chain} {output:?}");
    }
}

/// Descriptions were TOML values, such as `"Say hi"` with quotes, and `""` for `shell`
#[test]
fn test_descriptions_and_private_tasks_of_poe() {
    let pyproject = "[tool.poe.tasks]\nhello = { help = 'Say hi', cmd = 'echo hi' }\n\
        check = { shell = 'echo a | cat' }\nall = ['hello', '_build']\n_build = 'echo private'\n";
    let output = run_tk(pyproject, &["poe"], &["--list"]);
    let stdout_text = stdout(&output);
    let tasks: Vec<&str> =
        stdout_text.lines().filter_map(|line| line.trim().strip_prefix("-- ")).collect();
    assert_eq!(tasks, ["all : hello && _build", "check : echo a | cat", "hello : Say hi"], "{output:?}");
    let output = run_tk(pyproject, &["poe"], &["all"]);
    assert!(stdout(&output).ends_with("\npoe all\n"), "{output:?}");
    // poe refuses to execute it too
    let output = run_tk(pyproject, &["poe"], &["_build"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr(&output).contains("no tasks found: _build"), "{output:?}");
}
