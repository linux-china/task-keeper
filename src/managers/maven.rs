use crate::command_utils::{CommandOutput, run_command_line_with_args};
use crate::common::version::{get_wrapper_version, is_older};
use crate::errors::KeeperError;
use crate::managers::warn_ignored_wrapper;
use error_stack::{IntoReport, Report};
use serde::Deserialize;
use std::collections::HashMap;
use which::which;

/// Maven version installed by `self-update`
const MAVEN_VERSION: &str = "3.10.3";

pub fn is_available() -> bool {
    std::env::current_dir()
        .map(|dir| dir.join("pom.xml").exists())
        .unwrap_or(false)
}

pub fn is_command_available() -> bool {
    which(get_mvn_command()).is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    let mvn_command = get_mvn_command();
    task_command_map.insert(
        "install".to_string(),
        format!("{} -U dependency:resolve", mvn_command),
    );
    task_command_map.insert(
        "compile".to_string(),
        format!("{} compile test-compile", mvn_command),
    );
    task_command_map.insert(
        "build".to_string(),
        format!("{} -DskipTests package", mvn_command),
    );
    task_command_map.insert("start".to_string(), get_start_command_line());
    task_command_map.insert("test".to_string(), format!("{} test", mvn_command));
    task_command_map.insert(
        "deps".to_string(),
        format!("{} dependency:tree", mvn_command),
    );
    task_command_map.insert(
        "doc".to_string(),
        format!("{} javadoc:javadoc", mvn_command),
    );
    task_command_map.insert("clean".to_string(), format!("{}  clean", mvn_command));
    task_command_map.insert(
        "update".to_string(),
        format!("{} versions:display-dependency-updates", mvn_command),
    );
    task_command_map.insert(
        "outdated".to_string(),
        format!("{} versions:display-dependency-updates", mvn_command),
    );
    task_command_map.insert(
        "sbom".to_string(),
        format!("{} -DprojectType=application -DoutputName=application.cdx -DoutputFormat=json org.cyclonedx:cyclonedx-maven-plugin:2.9.3:makeAggregateBom", mvn_command),
    );
    task_command_map.insert(
        "skills".to_string(),
        format!("{} com.skillsjars:maven-plugin:0.0.9:extract", mvn_command),
    );
    if let Ok(properties) = std::fs::read_to_string(".mvn/wrapper/maven-wrapper.properties") {
        if let Some(command_line) = get_self_update_command_line(mvn_command, &properties) {
            task_command_map.insert("self-update".to_string(), command_line);
        }
    }
    task_command_map
}

/// `None` if the wrapper already uses `MAVEN_VERSION` or a newer one, such as Maven 4, or its version is unknown:
/// `wrapper:wrapper -Dmaven` would downgrade it.
fn get_self_update_command_line(mvn_command: &str, wrapper_properties: &str) -> Option<String> {
    get_wrapper_version(wrapper_properties, "apache-maven")
        .filter(|version| is_older(version, MAVEN_VERSION))
        .map(|_| {
            format!(
                "{} org.apache.maven.plugins:maven-wrapper-plugin:3.4.0:wrapper -Dmaven={}",
                mvn_command, MAVEN_VERSION
            )
        })
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    warn_ignored_wrapper("mvnw");
    if let Some(command_line) = get_task_command_map().get(task) {
        if task == "skills" {
            let skills_args = skills_args(args);
            let args: Vec<&str> = skills_args.iter().map(String::as_str).collect();
            run_command_line_with_args(command_line, &args, verbose)
        } else {
            run_command_line_with_args(command_line, args, verbose)
        }
    } else {
        Err(KeeperError::ManagerTaskNotFound(task.to_owned(), "maven".to_string()).into_report())
    }
}

/// Arguments for `extract`: `-Pdir=`, `--dir=` and `-dir=` are converted to the user property `-Ddir=`,
/// and the default dir is `.agents/skills`.
fn skills_args(args: &[&str]) -> Vec<String> {
    if args.is_empty() {
        return vec!["-Ddir=.agents/skills".to_owned()];
    }
    args.iter()
        .map(|arg| {
            ["-Pdir=", "--dir=", "-dir="]
                .iter()
                .find_map(|prefix| arg.strip_prefix(prefix))
                .map(|dir| format!("-Ddir={}", dir))
                .unwrap_or_else(|| arg.to_string())
        })
        .collect()
}

/// Wrapper of the project, or `mvn` in PATH if there is no wrapper or it's not executable.
pub fn get_mvn_command() -> &'static str {
    if cfg!(windows) {
        let wrapper_available = std::env::current_dir()
            .map(|dir| dir.join("mvnw.cmd").exists())
            .unwrap_or(false);
        if wrapper_available {
            ".\\mvnw.cmd"
        } else {
            "mvn.cmd"
        }
    } else {
        if which("./mvnw").is_ok() { "./mvnw" } else { "mvn" }
    }
}

fn get_start_command_line() -> String {
    let pom_xml = std::env::current_dir()
        .map(|dir| dir.join("pom.xml"))
        .and_then(std::fs::read_to_string)
        .unwrap_or("<project></project>".to_owned());
    if pom_xml.contains("<artifactId>spring-boot-starter-web</artifactId>")
        || pom_xml.contains("<artifactId>spring-boot-starter-webflux</artifactId>")
        || pom_xml.contains("<artifactId>spring-boot-starter-webmvc</artifactId>")
    {
        format!("{} spring-boot:run", get_mvn_command())
    } else if pom_xml.contains("<artifactId>quarkus-maven-plugin</artifactId>") {
        format!("{} quarkus:dev", get_mvn_command())
    } else {
        format!("{} exec:java", get_mvn_command())
    }
}

#[derive(Deserialize, Debug)]
pub struct Metadata {
    #[serde(rename = "groupId")]
    pub group_id: String,
    #[serde(rename = "artifactId")]
    pub artifact_id: String,
    pub versioning: Versioning,
}
#[derive(Deserialize, Debug)]
pub struct Versioning {
    pub latest: String,
    pub release: String,
    #[serde(rename = "lastUpdated")]
    pub last_updated: String,
    pub versions: Versions,
}

#[derive(Debug, Deserialize)]
pub struct Versions {
    #[serde(rename = "version")]
    pub versions: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_skills_args() {
        assert_eq!(skills_args(&[]), vec!["-Ddir=.agents/skills"]);
        assert_eq!(skills_args(&["-Pdir=a b"]), vec!["-Ddir=a b"]);
        assert_eq!(skills_args(&["--dir=x"]), vec!["-Ddir=x"]);
        assert_eq!(skills_args(&["-dir=x", "-X"]), vec!["-Ddir=x", "-X"]);
        assert_eq!(skills_args(&["-Ddir=x"]), vec!["-Ddir=x"]);
    }

    #[test]
    fn test_self_update_never_downgrades() {
        let command_line = |version: &str| {
            let properties = format!(
                "distributionUrl=https://repo.maven.apache.org/maven2/org/apache/maven/apache-maven/{0}/apache-maven-{0}-bin.zip\n",
                version
            );
            get_self_update_command_line("./mvnw", &properties)
        };
        assert!(
            command_line("3.9.16")
                .unwrap()
                .ends_with(&format!(":wrapper -Dmaven={}", MAVEN_VERSION))
        );
        assert_eq!(command_line(MAVEN_VERSION), None);
        assert_eq!(command_line("4.0.0-rc-4"), None);
        assert_eq!(command_line("99.0.0"), None);
    }
}
