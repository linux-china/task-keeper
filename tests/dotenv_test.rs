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
        // the private keys
        "DOTENV_PRIVATE_KEY",
        "DOTENV_PRIVATE_KEY_PRODUCTION",
        "DOTENVX_DIR",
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

/// `{file} is ignored: line {number}` of the warnings, which never contain the content of the file
fn warnings(command: &mut Command) -> Vec<String> {
    let output = command.output().unwrap();
    // the task is executed
    assert!(output.status.success(), "{:?}", output);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!stderr.to_lowercase().contains("s3cret"), "{stderr}");
    let warnings = stderr.lines().filter_map(|line| line.split_once("] Warning: "));
    warnings.map(|(_, warning)| warning.rsplitn(2, ": ").last().unwrap().to_owned()).collect()
}

#[test]
fn test_invalid_files_are_reported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let tk = |env_vars: &[(&str, &str)]| {
        let mut command = command(env!("CARGO_BIN_EXE_tk"), root, env_vars);
        command.args(["--", "true"]);
        command
    };
    for line in [
        "DB=my s3cret",
        "DB=\"s3cret $5\"",
        "DB=it's3cret",
        "S3CRET-KEY=s3cret",
        "s3cret",
        "DB: s3cret",
        "DB=encrypted:s3cret",
        // the second line of a private key without quotes
        "s3cret/x=",
    ] {
        write_files(root, &[(".env", &format!("COMMON=1\n{line}\nPORT=1\n"))]);
        assert_eq!(warnings(&mut tk(&[])), [".env is ignored: line 2"], "{line}");
        // nothing is set
        assert_eq!(show(root, &[]), "COMMON DB PORT", "{line}");
    }
    std::fs::write(root.join(".env"), b"COMMON=1\nDB=s3cret\xff\n").unwrap();
    assert_eq!(warnings(&mut tk(&[])), [".env is ignored: line 2"]);
    // other files are still loaded
    write_files(root, &[(".flaskenv", "PORT\n"), (".env.production", "DB=prod\n")]);
    let production = [("NODE_ENV", "production")];
    assert_eq!(warnings(&mut tk(&production)), [".env is ignored: line 2", ".flaskenv is ignored: line 1"]);
    assert_eq!(show(root, &production), "COMMON DB=prod PORT");
    // no warnings if the files are valid, missing, or not files
    write_files(root, &[(".env", "COMMON=1\n")]);
    std::fs::remove_file(root.join(".flaskenv")).unwrap();
    assert!(warnings(&mut tk(&production)).is_empty());
    std::fs::remove_file(root.join(".env")).unwrap();
    std::fs::create_dir(root.join(".env")).unwrap();
    std::fs::create_dir(root.join(".flaskenv")).unwrap();
    assert!(warnings(&mut tk(&[])).is_empty());
}

#[test]
fn test_invalid_private_key_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (key, other_key) = ("11".repeat(32), "22".repeat(32));
    let public_key = public_key_of_private_key(&key).unwrap();
    let encrypted = encrypt_dotenvx_item(&public_key, "s3cret").unwrap();
    let dotenv = format!("DOTENV_PUBLIC_KEY={public_key}\nCOMMON=1\nDB={encrypted}\nPORT=encrypted:abcd\n");
    write_files(root, &[(".env", &dotenv)]);
    let problem = |private_key: &str| {
        let mut tk = command(env!("CARGO_BIN_EXE_tk"), root, &[("DOTENV_PRIVATE_KEY", private_key)]);
        let output = tk.args(["--", "true"]).output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(private_key.is_empty() || !stderr.contains(private_key), "{stderr}");
        stderr.trim_end().rsplit_once("is ignored: ").unwrap().1.to_owned()
    };
    for private_key in ["", "invalid", &other_key] {
        assert_eq!(problem(private_key), "line 3: no valid DOTENV_PRIVATE_KEY to decrypt the value", "{private_key}");
    }
    assert_eq!(problem(&key), "line 4: failed to decrypt the value");
}

#[test]
fn test_invalid_files_in_doctor() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = root.join("app");
    std::fs::create_dir(&app).unwrap();
    // the profile is given by `.env`
    write_files(root, &[(".env", "NODE_ENV=production\n"), (".env.production", "PORT=1\nDB=my s3cret\n")]);
    let diagnose = |args: &[&str]| {
        let output = command(env!("CARGO_BIN_EXE_tk"), &app, &[]).args(args).output().unwrap();
        (output.status.code().unwrap(), String::from_utf8(output.stdout).unwrap())
    };
    let (code, stdout) = diagnose(&["--doctor"]);
    let file = root.canonicalize().unwrap().join(".env.production");
    assert!(stdout.contains(&format!("Warning: {} is ignored: line 2: ", file.display())), "{stdout}");
    assert!(stdout.contains("Warning: 1 problems found!") && !stdout.contains("s3cret"), "{stdout}");
    assert_eq!(code, 1);
    let (code, stdout) = diagnose(&["--no-dotenv", "--doctor"]);
    assert_eq!(code, 0, "{stdout}");
}

#[test]
fn test_no_dotenv() {
    let dir = tempfile::tempdir().unwrap();
    write_files(dir.path(), &[(".env", "DB=dev\n"), (".env.production", "DB=prod\n")]);
    let mut tk = command(env!("CARGO_BIN_EXE_tk"), dir.path(), &[("NODE_ENV", "production")]);
    assert_eq!(output(tk.args(["--no-dotenv", "--", "sh", "-c", SHOW])), "COMMON DB PORT");
    // invalid files don't matter
    write_files(dir.path(), &[(".env", "DB\n")]);
    let mut tk = command(env!("CARGO_BIN_EXE_tk"), dir.path(), &[]);
    assert!(warnings(tk.args(["--no-dotenv", "--", "true"])).is_empty());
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
    write_files(root, &[(".env", "COMMON=1\nDB=my s3cret\n")]);
    let mut sq = command(env!("CARGO_BIN_EXE_sq"), root, &[]);
    assert_eq!(warnings(sq.arg("show")), [".env is ignored: line 2"]);
}
