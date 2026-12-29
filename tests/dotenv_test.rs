//! `.env` is loaded first, and then overridden by `.env.{profile}`. Neither of them overrides
//! variables which are already set, such as `PORT=9000 tk start`
#![cfg(unix)]

use dotenvx_rs::common::public_key_of_private_key;
use dotenvx_rs::encrypt_dotenvx_item;
use std::path::Path;
use std::process::{Command, Stdio};

/// `name=value` of the variables, and the name only if it's not set
const SHOW: &str = "for name in COMMON DB PORT; do printenv $name >/dev/null && \
                    echo \"$name=$(printenv $name)\" || echo $name; done";

fn command(program: &str, dir: &Path, env_vars: &[(&str, &str)]) -> Command {
    let mut command = Command::new(program);
    command.current_dir(dir).env("HOME", dir).stdin(Stdio::null());
    for name in [
        // the profile
        "NODE_ENV",
        "RUN_ENV",
        "APP_ENV",
        "SPRING_PROFILES_ACTIVE",
        "MISE_ENV",
        "STELA_ENV",
        "SECRETSPEC_PROFILE",
        // the tests may be run by tk with notifications enabled
        "TK_TASK_ID",
        "TK_REPORTED_TASK_ID",
        "S3_BUCKET",
        "NATS_URL",
        "COMMON",
        "DB",
        "PORT",
    ] {
        command.env_remove(name);
    }
    command.envs(env_vars.iter().copied());
    command
}

/// Variables of a command executed by tk, separated by spaces
fn show(dir: &Path, env_vars: &[(&str, &str)]) -> String {
    output(command(env!("CARGO_BIN_EXE_tk"), dir, env_vars).args(["--", "sh", "-c", SHOW]))
}

fn output(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{:?}", output);
    let stdout = String::from_utf8(output.stdout).unwrap();
    stdout.lines().filter(|line| !line.starts_with("[tk]")).collect::<Vec<_>>().join(" ")
}

fn write_files(dir: &Path, files: &[(&str, &str)]) {
    for (name, content) in files {
        std::fs::write(dir.join(name), content).unwrap();
    }
}

#[test]
fn test_profile_overrides_dotenv() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let dotenv = "COMMON=1\nDB=dev\n";
    write_files(root, &[(".env", dotenv), (".env.production", "DB=prod\nPORT=80\n")]);
    assert_eq!(show(root, &[]), "COMMON=1 DB=dev PORT");
    // no file for the profile
    assert_eq!(show(root, &[("NODE_ENV", "staging")]), "COMMON=1 DB=dev PORT");
    // the profile is given by the process, or by `.env`
    for (name, value) in [
        ("NODE_ENV", "production"),
        ("APP_ENV", "production"),
        ("SPRING_PROFILES_ACTIVE", "production,metrics"),
    ] {
        write_files(root, &[(".env", dotenv)]);
        assert_eq!(show(root, &[(name, value)]), "COMMON=1 DB=prod PORT=80", "{name}");
        write_files(root, &[(".env", &format!("{dotenv}{name}={value}\n"))]);
        assert_eq!(show(root, &[]), "COMMON=1 DB=prod PORT=80", "{name}");
    }
    // `.env` is optional
    std::fs::remove_file(root.join(".env")).unwrap();
    assert_eq!(show(root, &[("NODE_ENV", "production")]), "COMMON DB=prod PORT=80");
}

#[test]
fn test_variables_of_process_are_not_overridden() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_files(root, &[(".env", "COMMON=1\nDB=dev\nPORT=8000\n"), (".env.production", "DB=prod\n")]);
    assert_eq!(show(root, &[("PORT", "9000")]), "COMMON=1 DB=dev PORT=9000");
    let production = ("NODE_ENV", "production");
    assert_eq!(show(root, &[production, ("PORT", "9000")]), "COMMON=1 DB=prod PORT=9000");
    assert_eq!(show(root, &[production, ("DB", "mine")]), "COMMON=1 DB=mine PORT=8000");
    // set to empty on purpose
    assert_eq!(show(root, &[production, ("DB", "")]), "COMMON=1 DB= PORT=8000");
    // the last one of duplicate names is used, as before
    write_files(root, &[(".env", "DB=a\nDB=b\n")]);
    assert_eq!(show(root, &[]), "COMMON DB=b PORT");
}

#[test]
fn test_profile_of_process_takes_precedence() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_files(
        root,
        &[(".env", "NODE_ENV=development\n"), (".env.development", "DB=dev\n"), (".env.production", "DB=prod\n")],
    );
    assert_eq!(show(root, &[]), "COMMON DB=dev PORT");
    // `APP_ENV` too, although `NODE_ENV` is checked before it
    for name in ["NODE_ENV", "APP_ENV"] {
        assert_eq!(show(root, &[(name, "production")]), "COMMON DB=prod PORT", "{name}");
    }
}

#[test]
fn test_references() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let production = [("NODE_ENV", "production")];
    write_files(root, &[(".env", "PORT=8000\nDB=dev:${PORT}\n")]);
    // the variable above in the same file, instead of the one in `.env`
    write_files(root, &[(".env.production", "PORT=80\nDB=prod:${PORT}\n")]);
    assert_eq!(show(root, &production), "COMMON DB=prod:80 PORT=80");
    // the variable in `.env`, because it's not defined yet
    write_files(root, &[(".env.production", "DB=prod:${PORT}\nPORT=${PORT}1\nCOMMON=${PORT}\n")]);
    assert_eq!(show(root, &production), "COMMON=80001 DB=prod:8000 PORT=80001");
    // the variable of the process
    write_files(root, &[(".env.production", "PORT=80\nDB=prod:${PORT}\n")]);
    assert_eq!(show(root, &[production[0], ("PORT", "9000")]), "COMMON DB=prod:9000 PORT=9000");
}

#[test]
fn test_parent_directories_and_flaskenv() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = root.join("app");
    std::fs::create_dir(&app).unwrap();
    write_files(root, &[(".env", "COMMON=1\nDB=dev\nPORT=1\n"), (".env.production", "DB=prod\n")]);
    // only used in the current directory
    write_files(root, &[(".flaskenv", "COMMON=root\n")]);
    write_files(&app, &[(".flaskenv", "DB=flask\nPORT=2\n")]);
    assert_eq!(show(&app, &[]), "COMMON=1 DB=flask PORT=2");
    assert_eq!(show(&app, &[("NODE_ENV", "production")]), "COMMON=1 DB=prod PORT=2");
    assert_eq!(show(&app, &[("PORT", "3")]), "COMMON=1 DB=flask PORT=3");
}

#[test]
fn test_encrypted_values() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (dev_key, prod_key) = ("11".repeat(32), "22".repeat(32));
    let public_key = |key: &str| public_key_of_private_key(key).unwrap();
    let encrypt = |key: &str, text: &str| encrypt_dotenvx_item(&public_key(key), text).unwrap();
    let dotenv = format!(
        "DOTENV_PUBLIC_KEY={}\nCOMMON={}\nDB={}\n",
        public_key(&dev_key),
        encrypt(&dev_key, "a$b"),
        encrypt(&dev_key, "dev")
    );
    let production = format!(
        "DOTENV_PUBLIC_KEY_PRODUCTION={}\nDB=\"{}\"\nPORT=${{DB}}:${{COMMON}}\n",
        public_key(&prod_key),
        encrypt(&prod_key, "prod")
    );
    let keys = format!("DOTENV_PRIVATE_KEY={dev_key}\nDOTENV_PRIVATE_KEY_PRODUCTION={prod_key}\n");
    write_files(root, &[(".env", &dotenv), (".env.production", &production), (".env.keys", &keys)]);
    assert_eq!(show(root, &[]), "COMMON=a$b DB=dev PORT");
    assert_eq!(show(root, &[("NODE_ENV", "production")]), "COMMON=a$b DB=prod PORT=prod:a$b");
}

#[test]
fn test_no_dotenv() {
    let dir = tempfile::tempdir().unwrap();
    write_files(dir.path(), &[(".env", "DB=dev\n"), (".env.production", "DB=prod\n")]);
    let mut tk = command(env!("CARGO_BIN_EXE_tk"), dir.path(), &[("NODE_ENV", "production")]);
    assert_eq!(output(tk.args(["--no-dotenv", "--", "sh", "-c", SHOW])), "COMMON DB PORT");
}

/// The script loads `.env` by itself
#[test]
fn test_template_of_task_sh() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let tk = |env_vars: &[(&str, &str)], args: &[&str]| {
        output(command(env!("CARGO_BIN_EXE_tk"), root, env_vars).args(args))
    };
    tk(&[], &["--init", "shell"]);
    let script = std::fs::read_to_string(root.join("task.sh")).unwrap();
    let script = script.replace("echo \"starting...\"", SHOW);
    write_files(root, &[("task.sh", &script)]);
    write_files(root, &[(".env", "COMMON=1\nDB=dev\nPORT=8000\n"), (".env.production", "DB=prod\n")]);
    let start = ["-r", "shell", "start"];
    assert_eq!(tk(&[], &start), "COMMON=1 DB=dev PORT=8000");
    let env_vars = [("NODE_ENV", "production"), ("PORT", "9000")];
    assert_eq!(tk(&env_vars, &start), "COMMON=1 DB=prod PORT=9000");
}

#[test]
fn test_sq() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".tk")).unwrap();
    write_files(&root.join(".tk"), &[("snippets.just", &format!("show:\n  @{SHOW}\n"))]);
    write_files(root, &[(".env", "COMMON=1\nDB=dev\nPORT=8000\n"), (".env.production", "DB=prod\n")]);
    let sq = |env_vars| output(command(env!("CARGO_BIN_EXE_sq"), root, env_vars).arg("show"));
    assert_eq!(sq(&[]), "COMMON=1 DB=dev PORT=8000");
    assert_eq!(sq(&[("NODE_ENV", "production"), ("PORT", "9000")]), "COMMON=1 DB=prod PORT=9000");
}
