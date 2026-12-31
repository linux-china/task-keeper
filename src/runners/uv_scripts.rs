use crate::command_utils::{CommandOutput, run_command_with_env_vars};
use crate::common::pyproject::{PyProjectToml, python_command};
use crate::common::pyproject_toml_has_tool;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::{IntoReport, Report, ResultExt};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use toml::Value;
use which::{which, which_in};

/// implement feature from https://rye.astral.sh/guide/pyproject/#toolryescripts
pub fn is_available() -> bool {
    pyproject_toml_has_tool("rye")
}

pub fn is_command_available() -> bool {
    which("uv").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let mut tasks = vec![];
    if let Ok(pyproject) = PyProjectToml::get_default_project() {
        if let Some(scripts) = pyproject.get_uv_scripts() {
            scripts.iter().for_each(|(name, description)| {
                tasks.push(task!(name, "uvs", description));
            });
        }
    }
    Ok(tasks)
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let project = PyProjectToml::get_default_project()
        .change_context(KeeperError::FailedToRunTasks("failed to parse pyproject.toml".to_owned()))?;
    let script = find_script(&project, task)?;
    check_script(&project, &script, &[task.to_owned()])?;
    invoke_script(&project, &script, task_args, global_args, verbose)
}

/// Find script by name from `[tool.rye.scripts]`
fn find_script(pyproject: &PyProjectToml, script_name: &str) -> Result<Script, Report<KeeperError>> {
    let script_value = pyproject
        .get_uv_script(script_name)
        .ok_or_else(|| KeeperError::TaskNotFound(script_name.to_owned()).into_report())?;
    get_script_cmd(&script_value)
        .map_err(|reason| script_error(&format!("invalid script definition: {}, {}", script_name, reason)))
}

/// Find the script executed by an item of a chain: that in `[tool.rye.scripts]`, or a command in the virtual environment,
/// such as `ruff check`. If both have the name, rye executes the latter, but the former is what tk lists by the name.
fn find_chained_script(pyproject: &PyProjectToml, command: &[String]) -> Result<Script, Report<KeeperError>> {
    let script_name = command.first().ok_or_else(|| script_error("empty command in chain"))?;
    if pyproject.get_uv_script(script_name).is_some() {
        return find_script(pyproject, script_name);
    }
    let venv_bin = pyproject.venv_bin_path();
    // with the extension on Windows, such as `ruff.exe`
    which_in(script_name, Some(&venv_bin), &venv_bin).map(Script::External).map_err(|_| {
        script_error(&format!(
            "`{}` in chain is neither in [tool.rye.scripts] nor in {}",
            script_name,
            venv_bin.display()
        ))
    })
}

/// Check all scripts of a chain before the first one is executed, otherwise it stops halfway because of a typo.
///
/// `chain` holds the names of the scripts, from the outermost one to the given one, to detect a recursive chain.
fn check_script(pyproject: &PyProjectToml, script: &Script, chain: &[String]) -> Result<(), Report<KeeperError>> {
    match script {
        Script::Call(entry, ..) => call_args(entry, &[], &[]).map(|_| ()),
        Script::Cmd(args, ..) if args.is_empty() => Err(script_error("script has no arguments")),
        Script::Cmd(..) | Script::External(_) => Ok(()),
        Script::Chain(commands) if commands.is_empty() => {
            Err(script_error("Please supply at least one command to chain"))
        }
        Script::Chain(commands) => commands.iter().try_for_each(|command| {
            let script = find_chained_script(pyproject, command)?;
            let script_name = &command[0];
            if chain.contains(script_name) {
                return Err(script_error(&format!("recursive chain: {} -> {}", chain.join(" -> "), script_name)));
            }
            check_script(pyproject, &script, &[chain, std::slice::from_ref(script_name)].concat())
        }),
    }
}

fn script_error(message: &str) -> Report<KeeperError> {
    KeeperError::FailedToRunTasks(message.to_owned()).into_report()
}

type EnvVars = HashMap<String, String>;
type EnvFile = Option<PathBuf>;

/// A reference to a script
#[derive(Clone, Debug)]
pub enum Script {
    /// Call python module entry
    Call(String, EnvVars, EnvFile),
    /// A command alias
    Cmd(Vec<String>, EnvVars, EnvFile),
    /// Path of a command in the virtual environment, which is only for items of a chain
    External(PathBuf),
    /// A multi-script execution: script name and its arguments
    Chain(Vec<Vec<String>>),
}

/// Command and arguments from a command line or an array, the same as rye.
fn get_command_and_args(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(command_line) => shlex::split(command_line),
        Value::Array(arr) => Some(
            arr.iter()
                .map(|item| item.as_str().map(str::to_owned).unwrap_or_else(|| item.to_string()))
                .collect(),
        ),
        _ => None,
    }
}

/// Environment variables from `env`. Numbers and booleans are converted to strings, such as `PORT = 8000`,
/// and other types are reported by the name of the variable, instead of being ignored.
fn parse_env_vars(env: &Value) -> Result<EnvVars, String> {
    let Value::Table(env_table) = env else {
        return Err(format!("`env` must be a table, not {}", env.type_str()));
    };
    env_table
        .iter()
        .map(|(name, value)| match value {
            Value::String(text) => Ok((name.clone(), text.clone())),
            Value::Integer(_) | Value::Float(_) | Value::Boolean(_) => Ok((name.clone(), value.to_string())),
            _ => Err(format!("`{}` in `env` must be a string, number or boolean, not {}", name, value.type_str())),
        })
        .collect()
}

/// Parse the definition of a script, or return the reason why it's invalid.
pub fn get_script_cmd(toml_value: &Value) -> Result<Script, String> {
    let env_vars = toml_value.get("env").map_or_else(|| Ok(EnvVars::new()), parse_env_vars)?;
    parse_script_cmd(toml_value, env_vars).ok_or_else(|| "unsupported value or unclosed quotes".to_owned())
}

fn parse_script_cmd(toml_value: &Value, env_vars: EnvVars) -> Option<Script> {
    match toml_value {
        Value::String(_) | Value::Array(_) => {
            Some(Script::Cmd(get_command_and_args(toml_value)?, env_vars, None))
        }
        Value::Table(table) => {
            // relative to the project root, and loaded when the script runs
            let env_file: EnvFile = table.get("env-file").and_then(Value::as_str).map(PathBuf::from);
            if let Some(cmd) = table.get("cmd") {
                Some(Script::Cmd(get_command_and_args(cmd)?, env_vars, env_file))
            } else if let Some(call) = table.get("call") {
                match call {
                    Value::String(call_text) => {
                        let callable = call_text.to_string();
                        return Some(Script::Call(callable, env_vars, env_file));
                    }
                    _ => None,
                }
            } else if let Some(chain) = table.get("chain") {
                match chain {
                    Value::Array(chain_arr) => {
                        // an invalid item makes the script invalid, rather than being skipped
                        let commands = chain_arr
                            .iter()
                            .map(get_command_and_args)
                            .collect::<Option<Vec<Vec<String>>>>()?;
                        Some(Script::Chain(commands))
                    }
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Environment variables for the script's process only, so they never leak into the next tasks:
/// variables from `env`, overridden by `env-file`, the same as `load_env_vars` of rye.
fn script_env_vars(env_vars: &EnvVars, env_file: &EnvFile) -> Result<Option<EnvVars>, Report<KeeperError>> {
    let mut all_env_vars = env_vars.clone();
    if let Some(env_file_path) = env_file {
        let env_file_path = std::env::current_dir()
            .map(|dir| dir.join(env_file_path))
            .unwrap_or_else(|_| env_file_path.clone());
        let entries = dotenvx_rs::dotenvx::from_path_iter(&env_file_path).change_context(
            KeeperError::FailedToRunTasks(format!("failed to load env file: {}", env_file_path.display())),
        )?;
        all_env_vars.extend(entries);
    }
    Ok(if all_env_vars.is_empty() { None } else { Some(all_env_vars) })
}

/// Python interpreter's arguments to run a `call` script: `global_args` are options of the interpreter,
/// and `task_args` are available as `sys.argv[1:]`.
fn call_args(entry: &str, task_args: &[&str], global_args: &[&str]) -> Result<Vec<String>, Report<KeeperError>> {
    let mut args: Vec<String> = global_args.iter().map(|arg| arg.to_string()).collect();
    if let Some((module, func)) = entry.split_once(':') {
        if module.is_empty() || func.is_empty() {
            return Err(script_error(
                "Python callable must be in the form <module_name>:<callable_name> or <module_name>",
            ));
        }
        let call = if !func.contains('(') {
            format!("{func}()")
        } else {
            func.to_string()
        };
        args.push("-c".to_owned());
        args.push(format!("import sys, {module} as _1; sys.exit(_1.{call})"));
    } else {
        args.push("-m".to_owned());
        args.push(entry.to_owned());
    }
    args.extend(task_args.iter().map(|arg| arg.to_string()));
    Ok(args)
}

/// The script should be checked by `check_script`.
fn invoke_script(
    pyproject: &PyProjectToml,
    script: &Script,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    match script {
        Script::Call(entry, env_vars, env_file) => {
            let args = call_args(entry, task_args, global_args)?;
            let env_vars = script_env_vars(env_vars, env_file)?;
            let real_args: Vec<&str> = args.iter().map(String::as_str).collect();
            let py = pyproject.venv_python_path();
            run_command_with_env_vars(&py.to_string_lossy(), &real_args, &None, &env_vars, verbose)
        }
        Script::External(path) => {
            let args = [global_args, task_args].concat();
            run_command_with_env_vars(&path.to_string_lossy(), &args, &None, &None, verbose)
        }
        Script::Cmd(script_args, env_vars, env_file) => {
            let env_vars = script_env_vars(env_vars, env_file)?;
            if is_python_file(&script_args[0]) {
                let args: Vec<&str> = script_args.into_iter().map(String::as_str).collect();
                let mut real_args: Vec<&str> = vec![];
                real_args.extend(global_args);
                real_args.extend(args);
                real_args.extend(task_args);
                run_command_with_env_vars(python_command(), &real_args, &None, &env_vars, verbose)
            } else {
                let args: Vec<&str> = script_args[1..].iter().map(String::as_str).collect();
                let mut real_args: Vec<&str> = vec![];
                real_args.extend(global_args);
                real_args.extend(args);
                real_args.extend(task_args);
                let command_name = &script_args[0];
                run_command_with_env_vars(command_name, &real_args, &None, &env_vars, verbose)
            }
        }
        Script::Chain(commands) => {
            let mut output = CommandOutput::default();
            for command in commands {
                let script_cmd = find_chained_script(pyproject, command)?;
                let mut sub_args: Vec<&str> = command[1..].iter().map(String::as_str).collect();
                sub_args.extend(task_args);
                output =
                    output.and_then(|| invoke_script(pyproject, &script_cmd, &sub_args, global_args, verbose))?;
                // stop the chain on first failure, and let caller report the exit code
                if !output.status.success() {
                    break;
                }
            }
            Ok(output)
        }
    }
}

/// Python file relative to the project root, which is executed by Python interpreter.
/// Other files, such as `./build.sh`, are executed directly.
fn is_python_file(command_name: &str) -> bool {
    let path = Path::new(command_name);
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("py")) && path.is_file()
}

pub fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::prelude::MetadataExt;
        path.metadata().is_ok_and(|x| x.mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    {
        ["com", "exe", "bat", "cmd"]
            .iter()
            .any(|x| path.with_extension(x).is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runners::test_helper::describe;

    #[test]
    fn test_list_task() {
        let expected =
            [("all", ""), ("hello", "echo 'hello'"), ("hello-world", ""), ("python-version", "python3 --version")];
        assert_eq!(describe(&list_tasks().unwrap()), expected);
    }

    #[test]
    fn test_get_script() {
        let project = PyProjectToml::get_default_project().unwrap();
        let script_value = project.get_uv_script("hello-world").unwrap();
        assert_eq!(script_value.get("call").and_then(Value::as_str), Some("builtins:print('Hello World!')"));
    }

    #[test]
    fn test_invoke_cmd_script() {
        let project = PyProjectToml::get_default_project().unwrap();
        let script_value = project.get_uv_script("python-version").unwrap();
        let script = get_script_cmd(&script_value).unwrap();
        assert!(invoke_script(&project, &script, &[], &[], true).unwrap().status.success());
    }

    #[test]
    #[ignore]
    fn test_invoke_call_script() {
        let project = PyProjectToml::get_default_project().unwrap();
        let script_value = project.get_uv_script("hello-world").unwrap();
        let script = get_script_cmd(&script_value).unwrap();
        assert!(invoke_script(&project, &script, &[], &[], true).unwrap().status.success());
    }

    #[test]
    #[ignore]
    fn test_invoke_chain_script() {
        let project = PyProjectToml::get_default_project().unwrap();
        let script_value = project.get_uv_script("all").unwrap();
        let script = get_script_cmd(&script_value).unwrap();
        assert!(invoke_script(&project, &script, &[], &[], true).unwrap().status.success());
    }

    fn parse_project(text: &str) -> PyProjectToml {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn test_parse_env_file() {
        let project = parse_project(
            r#"
[tool.rye.scripts]
serve = { cmd = "flask run", env-file = ".env.dev", env = { PORT = "8000" } }
"#,
        );
        match get_script_cmd(&project.get_uv_script("serve").unwrap()) {
            Ok(Script::Cmd(_, env_vars, env_file)) => {
                assert_eq!(env_file, Some(PathBuf::from(".env.dev")));
                assert_eq!(env_vars.get("PORT").map(String::as_str), Some("8000"));
            }
            other => panic!("unexpected script: {:?}", other),
        }
    }

    #[test]
    fn test_parse_env_vars() {
        let parse = |env: &str| parse_env_vars(&toml::from_str::<Value>(env).unwrap()["env"]);
        let env_vars = parse("env = { PORT = 8000, DEBUG = true, RATIO = 1.0, NAME = '', TEXT = '08' }").unwrap();
        for (name, value) in [("PORT", "8000"), ("DEBUG", "true"), ("RATIO", "1.0"), ("NAME", ""), ("TEXT", "08")] {
            assert_eq!(env_vars.get(name).map(String::as_str), Some(value), "{}", name);
        }
        assert_eq!(env_vars.len(), 5);
        for (env, reason) in [
            ("env = { A = 'a', HOSTS = ['a', 'b'] }", "`HOSTS` in `env` must be a string, number or boolean, not array"),
            ("env = { DB = { PORT = 1 } }", "`DB` in `env` must be a string, number or boolean, not table"),
            ("env = { DAY = 2026-12-30 }", "`DAY` in `env` must be a string, number or boolean, not datetime"),
            ("env = 'PORT=8000'", "`env` must be a table, not string"),
        ] {
            assert_eq!(parse(env).unwrap_err(), reason);
        }
    }

    #[test]
    fn test_script_env_vars() {
        let dir = tempfile::tempdir().unwrap();
        let env_file = dir.path().join(".env.test");
        std::fs::write(&env_file, "FROM_FILE=file\nPORT=1\n").unwrap();
        let env_vars = EnvVars::from([
            ("PORT".to_owned(), "8000".to_owned()),
            ("FROM_ENV".to_owned(), "env".to_owned()),
        ]);
        // an absolute path is kept by `join`
        let all_env_vars = script_env_vars(&env_vars, &Some(env_file)).unwrap().unwrap();
        assert_eq!(all_env_vars.get("FROM_FILE").map(String::as_str), Some("file"));
        // the env file overrides `env`, and other variables of `env` are kept
        assert_eq!(all_env_vars.get("PORT").map(String::as_str), Some("1"));
        assert_eq!(all_env_vars.get("FROM_ENV").map(String::as_str), Some("env"));
        // nothing is set on tk's own process
        assert!(std::env::var("FROM_FILE").is_err());
        assert!(script_env_vars(&EnvVars::new(), &None).unwrap().is_none());
        assert!(script_env_vars(&EnvVars::new(), &Some(dir.path().join("missing"))).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn test_env_not_leaked() {
        let project = parse_project(
            r#"
[tool.rye.scripts]
with-env = { cmd = ["sh", "-c", "test \"$TK_UV_SCRIPT_ENV\" = yes"], env = { TK_UV_SCRIPT_ENV = "yes" } }
"#,
        );
        let script = get_script_cmd(&project.get_uv_script("with-env").unwrap()).unwrap();
        let output = invoke_script(&project, &script, &[], &[], false).unwrap();
        assert!(output.status.success());
        assert!(std::env::var("TK_UV_SCRIPT_ENV").is_err());
    }

    #[test]
    fn test_recursive_chain() {
        let project = parse_project(
            r#"
[tool.rye.scripts]
self-loop = { chain = ["self-loop"] }
a = { chain = ["b"] }
b = { chain = ["a"] }
"#,
        );
        for (name, expected) in [("self-loop", "self-loop -> self-loop"), ("a", "a -> b -> a")] {
            let script = get_script_cmd(&project.get_uv_script(name).unwrap()).unwrap();
            let message = format!("{:?}", check_script(&project, &script, &[name.to_owned()]).unwrap_err());
            assert!(message.contains(expected), "{}", message);
        }
    }

    fn parse_script(project: &PyProjectToml, name: &str) -> Option<Script> {
        get_script_cmd(&project.get_uv_script(name).unwrap()).ok()
    }

    #[test]
    fn test_parse_command_and_args() {
        let project = parse_project(
            r#"
[tool.rye.scripts]
line = "echo 'say \"hi\"' x"
array = ["echo", "say \"hi\"", "'x'", 1, true]
table = { cmd = ["echo", "say \"hi\"", "'x'", 1, true] }
invalid = { cmd = "echo 'oops" }
"#,
        );
        let expected: &[(&str, &[&str])] = &[
            ("line", &["echo", "say \"hi\"", "x"]),
            ("array", &["echo", "say \"hi\"", "'x'", "1", "true"]),
            ("table", &["echo", "say \"hi\"", "'x'", "1", "true"]),
        ];
        for (name, expected) in expected {
            match parse_script(&project, name) {
                Some(Script::Cmd(args, _, _)) => assert_eq!(&args, expected, "{}", name),
                other => panic!("unexpected script: {:?}", other),
            }
        }
        assert!(parse_script(&project, "invalid").is_none());
    }

    #[test]
    fn test_parse_chain() {
        let project = parse_project(
            r#"
[tool.rye.scripts]
all = { chain = ["fmt", "lint --fix 'a b'", ["test", "-k", "say \"hi\""]] }
invalid = { chain = ["fmt", "lint 'oops"] }
"#,
        );
        match parse_script(&project, "all") {
            Some(Script::Chain(commands)) => assert_eq!(
                commands,
                vec![vec!["fmt"], vec!["lint", "--fix", "a b"], vec!["test", "-k", "say \"hi\""]]
            ),
            other => panic!("unexpected script: {:?}", other),
        }
        // the invalid item is reported, instead of running the others only
        assert!(parse_script(&project, "invalid").is_none());
    }

    #[test]
    fn test_call_args() {
        assert_eq!(
            call_args("pkg.cli", &["--port", "a b"], &["-X", "dev"]).unwrap(),
            vec!["-X", "dev", "-m", "pkg.cli", "--port", "a b"]
        );
        assert_eq!(
            call_args("pkg.cli:main", &["--port"], &[]).unwrap(),
            vec!["-c", "import sys, pkg.cli as _1; sys.exit(_1.main())", "--port"]
        );
        assert_eq!(
            call_args("pkg.cli:main('k')", &[], &[]).unwrap(),
            vec!["-c", "import sys, pkg.cli as _1; sys.exit(_1.main('k'))"]
        );
        assert!(call_args("pkg.cli:", &[], &[]).is_err());
    }

    #[test]
    fn test_is_python_file() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["main.py", "build.sh", "tool"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let is_python = |name: &str| is_python_file(&dir.path().join(name).to_string_lossy());
        assert!(is_python("main.py"));
        assert!(!is_python("build.sh"));
        assert!(!is_python("tool"));
        assert!(!is_python("missing.py"));
    }

    #[test]
    #[cfg(unix)]
    fn test_chain_args() {
        // arguments of the chain item come first, then those of the task
        let project = parse_project(
            r#"
[tool.rye.scripts]
check = ["sh", "-c", "test \"$*\" = \"--fix a b --last\" && test $# = 3", "sh"]
array = { chain = [["check", "--fix", "a b"]] }
line = { chain = ["check --fix 'a b'"] }
"#,
        );
        for name in ["array", "line"] {
            let script = parse_script(&project, name).unwrap();
            let output = invoke_script(&project, &script, &["--last"], &[], false).unwrap();
            assert!(output.status.success(), "{}", name);
        }
    }

    #[test]
    fn test_run_task() {
        let task_name = "hello";
        assert!(run_task(task_name, &[], &[], true).unwrap().status.success());
    }
}
