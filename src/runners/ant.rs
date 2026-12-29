use error_stack::{Report, ResultExt};
use crate::command_utils::{run_command, CommandOutput};
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use serde::Deserialize;
use which::which;

#[derive(Deserialize, Debug, Default)]
struct Project {
    #[serde(rename = "@name")]
    pub name: Option<String>,
    #[serde(rename = "target")]
    pub targets: Option<Vec<Target>>,
}

#[derive(Deserialize, Debug, Default)]
struct Target {
    #[serde(rename = "@name")]
    pub name: String,
    #[serde(rename = "@description")]
    pub description: Option<String>,
}

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("build.xml").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which("ant").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    Ok(parse_build_xml()?
        .targets
        .map(|targets| {
            targets
                .into_iter()
                .map(|target| {
                    task!(
                        &target.name.clone(),
                        "ant",
                        &target.description.clone().unwrap_or("".to_owned())
                    )
                })
                .collect()
        })
        .unwrap_or_else(|| vec![]))
}

fn parse_build_xml() -> Result<Project, Report<KeeperError>> {
    let data = std::env::current_dir()
        .map(|dir| dir.join("build.xml"))
        .and_then(std::fs::read_to_string)
        .change_context(KeeperError::InvalidBuildXml)?;
    parse_project(&data)
}

fn parse_project(xml: &str) -> Result<Project, Report<KeeperError>> {
    // targets can be separated by other elements, such as `<property>` or `<path>`
    serde_xml_rs::SerdeXml::new()
        .overlapping_sequences(true)
        .from_str(xml)
        .change_context(KeeperError::InvalidBuildXml)
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    _global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    //args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command("ant", &args, verbose)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_separated_targets() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<project name="demo" default="init">
    <property name="src" location="src"/>
    <target name="init" description="prepare">
        <echo>init</echo>
    </target>
    <path id="cp">
        <pathelement location="lib"/>
    </path>
    <target name="compile" depends="init">
        <property name="mode" value="debug"/>
        <echo>compile</echo>
    </target>
    <!-- targets of other projects are not listed -->
    <ant antfile="other.xml"><target name="other"/></ant>
    <target name="dist" depends="compile" description="build dist"/>
</project>"#;
        let targets: Vec<(String, Option<String>)> = parse_project(xml)
            .unwrap()
            .targets
            .unwrap()
            .into_iter()
            .map(|target| (target.name, target.description))
            .collect();
        assert_eq!(
            targets,
            [
                ("init".to_owned(), Some("prepare".to_owned())),
                ("compile".to_owned(), None),
                ("dist".to_owned(), Some("build dist".to_owned())),
            ]
        );
        // no targets
        let xml = r#"<project name="demo"><property name="src" location="src"/></project>"#;
        assert!(parse_project(xml).unwrap().targets.is_none());
    }

    #[test]
    fn test_parse() {
        if let Ok(tasks) = list_tasks() {
            println!("{:?}", tasks);
        }
    }

    #[test]
    fn test_run() {
        if let Ok(output) = run_task("compile", &[], &[], true) {
            let status_code = output.status.code().unwrap_or(0);
            println!("exit code: {}", status_code);
        }
    }
}
