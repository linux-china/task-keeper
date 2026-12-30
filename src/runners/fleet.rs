use crate::command_utils::{is_command_available, place_args, run_command_with_env_vars, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::{managers, task};
use colored::Colorize;
use error_stack::{IntoReport, Report, ResultExt};
use jsonc_parser::parse_to_serde_value;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetRunJson {
    pub configurations: Vec<Configuration>,
}

// https://www.jetbrains.com/help/fleet/run-configurations.html
#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Configuration {
    pub name: String,
    #[serde(rename = "type")]
    pub type_value: String,
    pub program: Option<String>,
    pub command: Option<String>,
    pub scripts: Option<String>,
    pub working_dir: Option<String>,
    pub environment: Option<HashMap<String, String>>,
    pub args: Option<Vec<String>>,
    pub tasks: Option<Vec<String>>,
    pub script_path: Option<String>,
    pub arguments: Option<Vec<String>>,
    pub command_arguments: Option<Vec<String>>,
    pub parameters: Option<Vec<String>>,
    pub app_options: Option<Vec<String>>,
    pub cargo_args: Option<Vec<String>>,
    pub cargo_extra_args: Option<Vec<String>>,
    pub go_exec_path: Option<String>,
    pub params: Option<Vec<String>>,
    pub build_params: Option<Vec<String>>,
    pub main_class: Option<String>,
    pub file: Option<String>,
    // docker
    pub image_id_or_name: Option<String>,
    pub run_options: Option<String>,
    // fastapi
    pub module: Option<String>,
    pub application: Option<String>,
}

impl Configuration {
    #[allow(dead_code)]
    pub fn new_command(name: &str, command: &str, args: &[String]) -> Self {
        Configuration {
            name: name.to_owned(),
            type_value: "command".to_owned(),
            program: Some(command.to_owned()),
            args: Some(args.to_vec()),
            ..Default::default()
        }
    }

    pub fn formatted_name(&self) -> String {
        str::replace(&self.name, " ", "-")
    }

    pub fn cargo_full_args(&self) -> Vec<String> {
        let mut full_args = vec![];
        if let Some(ref args) = self.cargo_args {
            full_args.extend(args.iter().cloned());
        }
        if let Some(ref args) = self.cargo_extra_args {
            full_args.extend(args.iter().cloned());
        }
        full_args
    }

    pub fn python_full_args(&self) -> Vec<String> {
        let mut full_args = vec![];
        if let Some(ref script_path) = self.file {
            full_args.push(script_path.to_string());
        }
        if let Some(ref arguments) = self.arguments {
            full_args.extend(arguments.iter().cloned());
        }
        full_args
    }
}

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join(".fleet").join("run.json").exists())
        .unwrap_or(false)
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    Ok(parse_run_json()?
        .configurations
        .iter()
        .map(|configuration| {
            let description = if &configuration.type_value == "command" {
                configuration.program.clone().unwrap_or_default()
            } else {
                configuration.type_value.clone()
            };
            task!(&configuration.formatted_name(), "fleet", description)
        })
        .collect())
}

fn parse_run_json() -> Result<FleetRunJson, Report<KeeperError>> {
    let data = std::env::current_dir()
        .map(|dir| dir.join(".fleet").join("run.json"))
        .map(|path| std::fs::read_to_string(path).unwrap_or("{}".to_owned()))
        .change_context(KeeperError::InvalidFleetRunJson)?;
    let json_value = parse_to_serde_value::<serde_json::Value>(&data, &Default::default())
        .change_context(KeeperError::InvalidFleetRunJson)?;
    serde_json::from_value::<FleetRunJson>(json_value).change_context(KeeperError::InvalidFleetRunJson)
}

pub fn run_task(
    task_name: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let run_json = parse_run_json()?;
    let result = run_json
        .configurations
        .iter()
        .find(|configuration| configuration.formatted_name() == task_name);
    if let Some(configuration) = result {
        run_configuration(configuration, &[task_args, global_args].concat(), verbose)
    } else {
        Err(KeeperError::TaskNotFound(task_name.to_owned()).into_report())
    }
}

/// `task_args` are given by users of tk, and passed to the program after its own arguments.
fn run_configuration(
    configuration: &Configuration,
    task_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let command_name = get_command_name(configuration);
    if command_name.is_empty() {
        return Err(KeeperError::FailedToRunTasks(format!(
            "no program for fleet configuration '{}' of type '{}'",
            configuration.name, configuration.type_value
        ))
        .into_report());
    }
    match configuration.type_value.as_str() {
        "maven" | "maven-run" => managers::warn_ignored_wrapper("mvnw"),
        "gradle" => managers::warn_ignored_wrapper("gradlew"),
        _ => {}
    }
    let args = get_full_args(&command_name, configuration, task_args)?;
    let args: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    if is_command_available(&command_name) {
        Ok(run_command_with_env_vars(
            &command_name,
            &args,
            &configuration.working_dir,
            &configuration.environment,
            verbose,
        )?)
    } else {
        println!(
            "{}",
            format!("{} is not available", command_name).bold().red()
        );
        Err(KeeperError::CommandNotFound(command_name).into_report())
    }
}

//todo: add support for other types: spring-boot
fn get_command_name(configuration: &Configuration) -> String {
    match configuration.type_value.as_str() {
        "cargo" => "cargo".to_owned(),
        "maven" | "maven-run" => managers::maven::get_mvn_command().to_string(),
        "gradle" => managers::gradle::get_gradle_command().to_string(),
        "docker-run" => "docker".to_owned(),
        "python" => "python".to_owned(),
        "flask" => "python".to_owned(),
        "fastapi" => "python".to_owned(),
        "node" => "node".to_owned(),
        "npm" => "npm".to_owned(),
        "php" => "php".to_owned(),
        "go" => configuration
            .go_exec_path
            .clone()
            .unwrap_or("go".to_owned()),
        "command" => configuration.program.clone().unwrap_or_default(),
        _ => "".to_owned(),
    }
}

/// Arguments of the configuration and those given by users of tk.
fn get_full_args(
    command_name: &str,
    configuration: &Configuration,
    task_args: &[&str],
) -> Result<Vec<String>, Report<KeeperError>> {
    let to_strings = |args: &[&str]| args.iter().map(|arg| arg.to_string()).collect::<Vec<String>>();
    if configuration.type_value == "maven-run" {
        // the program gets its arguments by `exec.args`, and Maven would take them as its own
        let mut configuration = configuration.clone();
        configuration.args.get_or_insert_default().extend(to_strings(task_args));
        return get_command_args(&configuration);
    }
    let mut args = get_command_args(configuration)?;
    let command_and_args = [&[command_name.to_owned()], &args[..]].concat();
    args.extend(to_strings(&place_args(&command_and_args, task_args)));
    Ok(args)
}

fn get_command_args(configuration: &Configuration) -> Result<Vec<String>, Report<KeeperError>> {
    let args = match configuration.type_value.as_str() {
        "command" => configuration.args.clone().unwrap_or_default(),
        "cargo" => configuration.cargo_full_args(),
        "maven" | "gradle" => configuration.tasks.clone().unwrap_or_default(),
        "maven-run" => {
            let mut args = vec![
                "compile".to_owned(),
                "exec:java".to_owned(),
                format!(
                    "-Dexec.mainClass={}",
                    configuration.main_class.clone().unwrap_or_default()
                ),
            ];
            if let Some(program_args) = configuration.args.as_ref().filter(|args| !args.is_empty()) {
                let program_args: Vec<String> =
                    program_args.iter().map(|arg| quote_exec_arg(arg)).collect();
                args.push(format!("-Dexec.args={}", program_args.join(" ")));
            }
            args
        }
        "docker-run" => {
            if let Some(run_options_text) = &configuration.run_options {
                let options = shlex::split(run_options_text).ok_or_else(|| {
                    KeeperError::FailedToRunTasks(format!(
                        "invalid runOptions for fleet configuration '{}': {}",
                        configuration.name, run_options_text
                    ))
                })?;
                let mut args = vec!["run".to_owned()];
                args.extend(options);
                args.push(configuration.image_id_or_name.clone().unwrap_or_default());
                args
            } else {
                vec![
                    "run".to_owned(),
                    configuration.image_id_or_name.clone().unwrap_or_default(),
                ]
            }
        }
        "python" => configuration.python_full_args().clone(),
        "flask" => {
            let mut args = vec!["-m".to_owned(), "flask".to_owned(), "run".to_owned()];
            args.extend(configuration.arguments.clone().unwrap_or_default());
            args
        }
        "fastapi" => {
            // uvicorn requires `module:application`, such as `main:app`
            let module_and_app = [&configuration.module, &configuration.application]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(":");
            let mut args = vec!["-m".to_owned(), "uvicorn".to_owned(), module_and_app];
            args.extend(configuration.arguments.clone().unwrap_or_default());
            args
        }
        "php" => {
            let mut args = vec![];
            if let Some(file) = &configuration.file {
                args.push(file.clone());
            }
            args.extend(configuration.arguments.clone().unwrap_or_default());
            args
        }
        "go" => configuration.build_params.clone().unwrap_or_default(),
        "node" => {
            let mut args = vec![];
            if let Some(file) = &configuration.file {
                args.push(file.clone());
            }
            args.extend(configuration.app_options.clone().unwrap_or_default());
            args
        }
        "npm" => {
            let mut args = vec![];
            if let Some(command) = &configuration.command {
                args.push(command.clone());
                args.extend(configuration.command_arguments.clone().unwrap_or_default());
            } else if let Some(scripts) = &configuration.scripts {
                args.push("run".to_owned());
                args.push(scripts.clone());
            }
            args
        }
        _ => vec![],
    };
    Ok(args)
}

/// Quote an argument in `exec.args` if necessary. It's not parsed by shell, but by exec-maven-plugin:
/// arguments are separated by spaces, both kinds of quotes are supported, and backslash is literal.
fn quote_exec_arg(arg: &str) -> String {
    if arg.contains(|c: char| c.is_whitespace() || c == '\'' || c == '"') {
        format!("'{}'", arg.replace('\'', r#"'"'"'"#))
    } else {
        arg.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse() {
        println!("exits: {}", is_available());
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_docker_run_options() {
        let get_args = |run_options: Option<&str>| {
            get_command_args(&Configuration {
                name: "redis".to_owned(),
                type_value: "docker-run".to_owned(),
                image_id_or_name: Some("redis:7".to_owned()),
                run_options: run_options.map(str::to_owned),
                ..Default::default()
            })
        };
        assert_eq!(get_args(None).unwrap(), ["run", "redis:7"]);
        assert_eq!(
            get_args(Some("--rm -e \"A=b c\"")).unwrap(),
            ["run", "--rm", "-e", "A=b c", "redis:7"]
        );
        let error = get_args(Some("--rm -e \"A=b c")).unwrap_err();
        assert!(error.to_string().contains("redis"), "{}", error);
    }

    #[test]
    fn test_maven_run_args() {
        let get_args = |args: Option<&[&str]>| {
            get_command_args(&Configuration {
                type_value: "maven-run".to_owned(),
                main_class: Some("demo.Main".to_owned()),
                args: args.map(|args| args.iter().map(|arg| arg.to_string()).collect()),
                ..Default::default()
            })
            .unwrap()
        };
        let command = ["compile", "exec:java", "-Dexec.mainClass=demo.Main"];
        assert_eq!(get_args(None), command);
        assert_eq!(get_args(Some(&[])), command);
        // no quotes around all arguments, otherwise they are a single argument
        assert_eq!(get_args(Some(&["a", "b", "c"]))[3], "-Dexec.args=a b c");
        assert_eq!(
            get_args(Some(&["a b", r"C:\dir\", "it's", r#"say "hi""#]))[3],
            r#"-Dexec.args='a b' C:\dir\ 'it'"'"'s' 'say "hi"'"#
        );
    }

    #[test]
    fn test_fastapi_args() {
        let get_args = |module: Option<&str>, application: Option<&str>| {
            get_command_args(&Configuration {
                type_value: "fastapi".to_owned(),
                module: module.map(str::to_owned),
                application: application.map(str::to_owned),
                arguments: Some(vec!["--reload".to_owned()]),
                ..Default::default()
            })
            .unwrap()
        };
        let command = ["-m", "uvicorn", "main:app", "--reload"];
        assert_eq!(get_args(Some("main"), Some("app")), command);
        assert_eq!(get_args(Some("main:app"), None), command);
    }

    #[test]
    fn test_full_args() {
        let get_args = |configuration: serde_json::Value| {
            let configuration: Configuration = serde_json::from_value(configuration).unwrap();
            let command_name = get_command_name(&configuration);
            get_full_args(&command_name, &configuration, &["--name", "a b"]).unwrap()
        };
        for (configuration, expected) in [
            (
                serde_json::json!({"name": "a", "type": "command", "program": "echo", "args": ["x"]}),
                vec!["x", "--name", "a b"],
            ),
            (
                serde_json::json!({"name": "a", "type": "python", "file": "a.py", "arguments": ["x"]}),
                vec!["a.py", "x", "--name", "a b"],
            ),
            // arguments of the container
            (
                serde_json::json!({"name": "a", "type": "docker-run", "imageIdOrName": "redis", "runOptions": "--rm"}),
                vec!["run", "--rm", "redis", "--name", "a b"],
            ),
            (
                serde_json::json!({"name": "a", "type": "npm", "scripts": "build"}),
                vec!["run", "build", "--", "--name", "a b"],
            ),
            (
                serde_json::json!({"name": "a", "type": "npm", "command": "install"}),
                vec!["install", "--name", "a b"],
            ),
            (
                serde_json::json!({"name": "a", "type": "maven-run", "mainClass": "Main", "args": ["x"]}),
                vec!["compile", "exec:java", "-Dexec.mainClass=Main", "-Dexec.args=x --name 'a b'"],
            ),
        ] {
            assert_eq!(get_args(configuration), expected);
        }
    }

    #[test]
    fn test_run() {
        run_task("my-ip", &[], &[], false).unwrap();
    }

    #[test]
    fn test_run_configuration() {
        let configuration =
            Configuration::new_command("my-ip", "curl", &["https://httpbin.org/ip".to_owned()]);
        run_configuration(&configuration, &[], true).unwrap();
    }
}
