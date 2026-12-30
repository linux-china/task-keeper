use crate::command_utils::{
    CommandOutput, run_command, run_command_line_with_args, split_command_line,
};
use crate::common::find_file;
use crate::common::version::{get_wrapper_version, is_older};
use crate::errors::KeeperError;
use crate::managers::warn_ignored_wrapper;
use error_stack::{IntoReport, Report, ResultExt};
use regex::{Captures, Regex};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use which::which;

/// Gradle version installed by `self-update`
const GRADLE_VERSION: &str = "9.9.4";

/// The file by which the project is detected. A project with several modules may have the settings only.
pub fn find_project_file() -> Option<&'static str> {
    find_file(&["build.gradle.kts", "build.gradle", "settings.gradle.kts", "settings.gradle"])
}

pub fn is_available() -> bool {
    find_project_file().is_some()
}

pub fn is_command_available() -> bool {
    which(get_gradle_command()).is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    let gradle_command = get_gradle_command();
    task_command_map.insert(
        "install".to_string(),
        format!(
            "{} --refresh-dependencies classes dependencies",
            gradle_command
        ),
    );
    task_command_map.insert(
        "compile".to_string(),
        format!("{} classes testClasses", gradle_command),
    );
    task_command_map.insert("build".to_string(), format!("{} assemble", gradle_command));
    if let Some(start_command) = get_start_command_line() {
        task_command_map.insert("start".to_string(), start_command);
    }
    task_command_map.insert("test".to_string(), format!("{} test", gradle_command));
    task_command_map.insert(
        "deps".to_string(),
        format!("{} dependencies", gradle_command),
    );
    task_command_map.insert("doc".to_string(), format!("{} javadoc", gradle_command));
    task_command_map.insert("clean".to_string(), format!("{} clean", gradle_command));
    task_command_map.insert(
        "update".to_string(),
        format!("{} dependencyUpdates", gradle_command),
    );
    task_command_map.insert(
        "outdated".to_string(),
        format!("{} dependencyUpdates", gradle_command),
    );
    task_command_map.insert(
        "sbom".to_string(),
        format!("{} cyclonedxDirectBom", gradle_command),
    );
    task_command_map.insert(
        "skills".to_string(),
        format!("{} extractSkillsJars", gradle_command),
    );
    if let Ok(properties) = std::fs::read_to_string("gradle/wrapper/gradle-wrapper.properties") {
        if let Some(command_line) = get_self_update_command_line(gradle_command, &properties) {
            task_command_map.insert("self-update".to_string(), command_line);
        }
    }
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    warn_ignored_wrapper("gradlew");
    if let Some(command_line) = get_task_command_map().get(task) {
        if task == "update" || task == "outdated" {
            let script = include_bytes!("./gradle_scripts/init-versions.gradle");
            let extra_args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            run_with_init_script(
                command_line,
                "init-versions.gradle",
                script,
                &extra_args,
                verbose,
            )
        } else if task == "sbom" {
            let script = include_bytes!("./gradle_scripts/init-cyclonedx.gradle");
            let extra_args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            run_with_init_script(
                command_line,
                "init-cyclonedx.gradle",
                script,
                &extra_args,
                verbose,
            )
        } else if task == "skills" {
            let script = include_bytes!("./gradle_scripts/init-skillsjars.gradle");
            run_with_init_script(
                command_line,
                "init-skillsjars.gradle",
                script,
                &skills_args(args),
                verbose,
            )
        } else if task == "self-update" {
            // if it fails, the caller reports the failure and its exit code
            run_command_line_with_args(command_line, args, verbose)?.and_then(|| {
                let gradle_command = get_gradle_command();
                // download new gradle; the wrapper files are generated again, so the same options are required
                run_command_line_with_args(&format!("{} :wrapper", gradle_command), args, verbose)
            })
        } else {
            run_command_line_with_args(command_line, args, verbose)
        }
    } else {
        Err(KeeperError::ManagerTaskNotFound(task.to_owned(), "gradle".to_string()).into_report())
    }
}

/// `None` if the wrapper already uses `GRADLE_VERSION` or a newer one, or its version is unknown:
/// `wrapper --gradle-version` would downgrade it.
fn get_self_update_command_line(gradle_command: &str, wrapper_properties: &str) -> Option<String> {
    get_wrapper_version(wrapper_properties, "gradle")
        .filter(|version| is_older(version, GRADLE_VERSION))
        .map(|_| {
            format!(
                "{} wrapper --gradle-version={}",
                gradle_command, GRADLE_VERSION
            )
        })
}

/// Write the init script to a unique temp file, and run gradle with `--init-script <path>` as separate arguments,
/// so that paths with spaces and quoted task arguments are passed to gradle unchanged.
/// The temp file keeps the script's extension (Gradle picks the DSL by it) and is removed after gradle exits.
fn run_with_init_script(
    command_line: &str,
    script_name: &str,
    script: &[u8],
    extra_args: &[String],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let script_path = std::path::Path::new(script_name);
    let prefix = script_path
        .file_stem()
        .map(|stem| format!("{}-", stem.to_string_lossy()))
        .unwrap_or_default();
    let suffix = script_path
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let write_error = || KeeperError::FailedToRunTasks(format!("failed to write {}", script_name));
    let mut temp_file = tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(&suffix)
        .tempfile()
        .change_context_lazy(write_error)?;
    temp_file
        .write_all(script)
        .and_then(|_| temp_file.flush())
        .change_context_lazy(write_error)?;
    let mut args = split_command_line(command_line)
        .filter(|parts| !parts.is_empty())
        .ok_or_else(|| {
            KeeperError::FailedToRunTasks(format!("invalid command line: '{}'", command_line))
                .into_report()
        })?;
    let program = args.remove(0);
    args.push("--init-script".to_owned());
    args.push(temp_file.path().to_string_lossy().to_string());
    args.extend(extra_args.iter().cloned());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run_command(&program, &args, verbose)
}

/// Arguments for `extractSkillsJars`: `-Ddir=`, `--dir=` and `-dir=` are converted to the project property `-Pdir=`,
/// and the default dir is `.agents/skills`.
fn skills_args(task_args: &[&str]) -> Vec<String> {
    if task_args.is_empty() {
        return vec!["-Pdir=.agents/skills".to_owned()];
    }
    task_args
        .iter()
        .map(|arg| {
            ["-Ddir=", "--dir=", "-dir="]
                .iter()
                .find_map(|prefix| arg.strip_prefix(prefix))
                .map(|dir| format!("-Pdir={}", dir))
                .unwrap_or_else(|| arg.to_string())
        })
        .collect()
}

/// Wrapper of the project, or `gradle` in PATH if there is no wrapper or it's not executable.
pub fn get_gradle_command() -> &'static str {
    if cfg!(windows) {
        let wrapper_available = std::env::current_dir()
            .map(|dir| dir.join("gradlew.bat").exists())
            .unwrap_or(false);
        if wrapper_available {
            ".\\gradlew.bat"
        } else {
            "gradle.bat"
        }
    } else {
        if which("./gradlew").is_ok() {
            "./gradlew"
        } else {
            "gradle"
        }
    }
}

fn get_gradle_build_file() -> &'static str {
    let gradle_with_kotlin = std::env::current_dir()
        .map(|dir| dir.join("build.gradle.kts").exists())
        .unwrap_or(false);
    if gradle_with_kotlin {
        "build.gradle.kts"
    } else {
        "build.gradle"
    }
}

fn get_start_command_line() -> Option<String> {
    let dir = std::env::current_dir().ok()?;
    let build_file = get_gradle_build_file();
    let build_code = std::fs::read_to_string(dir.join(build_file)).ok()?;
    // the version catalog is in the root project, which may be a parent directory
    let version_catalog = dir
        .ancestors()
        .find_map(|dir| std::fs::read_to_string(dir.join("gradle/libs.versions.toml")).ok())
        .unwrap_or_default();
    let plugins = get_plugins(&build_code, build_file.ends_with(".kts"), &version_catalog);
    get_start_task(&plugins).map(|task| format!("{} {}", get_gradle_command(), task))
}

/// Spring Boot and Quarkus are first, because they are also used together with the `application` plugin.
fn get_start_task(plugins: &HashSet<String>) -> Option<&'static str> {
    [
        ("org.springframework.boot", "bootRun"),
        ("io.quarkus", "--console=plain quarkusDev"),
        ("application", "run"),
    ]
    .into_iter()
    .find(|(plugin, _)| plugins.contains(*plugin))
    .map(|(_, task)| task)
}

/// Ids of plugins in the build file:
///
/// - `id 'x'`, `id "x"`, `id('x')` and `id("x")`
/// - `apply plugin: 'x'` and `apply(plugin = "x")`
/// - `alias(libs.plugins.x)`, whose id is in the version catalog
/// - `application` without quotes, which is only for Kotlin DSL
fn get_plugins(build_code: &str, is_kotlin: bool, version_catalog: &str) -> HashSet<String> {
    let build_code = remove_comments(build_code);
    let find_all = |pattern: &str| -> Vec<String> {
        let regex = Regex::new(pattern).unwrap();
        regex.captures_iter(&build_code).map(|captures| captures[1].to_owned()).collect()
    };
    let mut plugins: HashSet<String> =
        find_all(r#"\b(?:id\s*\(?|plugin\s*[:=])\s*["']([^"'\n]+)["']"#).into_iter().collect();
    let aliases = find_all(r"\balias\s*\(?\s*libs\.plugins\.([\w.]+)");
    if !aliases.is_empty() {
        let catalog_plugins = get_catalog_plugins(version_catalog);
        plugins.extend(aliases.iter().filter_map(|alias| catalog_plugins.get(alias).cloned()));
    }
    if is_kotlin {
        let is_application = |block: &String| {
            block.split(|c: char| c.is_whitespace() || c == ';').any(|word| word.trim_matches('`') == "application")
        };
        if find_all(r"\bplugins\s*\{([^}]*)\}").iter().any(is_application) {
            plugins.insert("application".to_owned());
        }
    }
    plugins
}

/// Remove comments, but not `//` and `/*` in strings, such as `"https://repo.example.com"` and `'**/*.java'`.
pub fn remove_comments(build_code: &str) -> String {
    let regex = Regex::new(r#"("(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*')|//[^\n]*|/\*(?s:.*?)\*/"#).unwrap();
    regex
        .replace_all(build_code, |captures: &Captures| {
            captures.get(1).map_or(" ", |string| string.as_str()).to_owned()
        })
        .into_owned()
}

/// Plugins of `gradle/libs.versions.toml`: the name in build files, such as `spring.boot` for `spring-boot`, and the id
fn get_catalog_plugins(version_catalog: &str) -> HashMap<String, String> {
    let catalog: toml::Table = toml::from_str(version_catalog).unwrap_or_default();
    let Some(plugins) = catalog.get("plugins").and_then(|plugins| plugins.as_table()) else {
        return HashMap::new();
    };
    plugins
        .iter()
        .filter_map(|(alias, plugin)| {
            let id = match plugin {
                // `<id>:<version>`
                toml::Value::String(plugin) => plugin.split(':').next(),
                _ => plugin.get("id").and_then(|id| id.as_str()),
            };
            id.map(|id| (alias.replace(['-', '_'], "."), id.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_start_task() {
        const CATALOG: &str = r#"
            [versions]
            boot = "4.0.1"
            [plugins]
            spring-boot = { id = "org.springframework.boot", version.ref = "boot" }
            boot = "org.springframework.boot:4.0.1"
            my_quarkus = { id = "io.quarkus", version = "3.30.0" }
            graal = { id = "org.graalvm.buildtools.native", version = "0.11.0" }
        "#;
        let start_task = |code: &str, is_kotlin: bool| get_start_task(&get_plugins(code, is_kotlin, CATALOG));
        for (plugin, task) in [
            ("org.springframework.boot", "bootRun"),
            ("io.quarkus", "--console=plain quarkusDev"),
            ("application", "run"),
        ] {
            // both Groovy and Kotlin
            for is_kotlin in [false, true] {
                for code in [
                    format!("plugins {{\n    id(\"{plugin}\") version \"1.0\"\n}}\n"),
                    format!("plugins {{ java; id( \"{plugin}\" ) }}"),
                ] {
                    assert_eq!(start_task(&code, is_kotlin), Some(task), "{code}");
                }
            }
            for code in [
                format!("plugins {{\n    id '{plugin}' version '1.0' apply false\n}}\n"),
                format!("plugins {{\n    id \"{plugin}\"\n}}\n"),
                format!("plugins {{\n    id('{plugin}')\n}}\n"),
                format!("apply plugin: '{plugin}'\n"),
                format!("apply(plugin: \"{plugin}\")\n"),
            ] {
                assert_eq!(start_task(&code, false), Some(task), "{code}");
            }
            assert_eq!(start_task(&format!("apply(plugin = \"{plugin}\")\n"), true), Some(task));
        }
        // version catalog
        for (alias, task) in [
            ("spring.boot", Some("bootRun")),
            ("boot", Some("bootRun")),
            ("my.quarkus", Some("--console=plain quarkusDev")),
            ("graal", None),
            ("unknown", None),
        ] {
            for is_kotlin in [false, true] {
                let code = format!("plugins {{\n    alias(libs.plugins.{alias}) apply false\n}}\n");
                assert_eq!(start_task(&code, is_kotlin), task, "{code}");
            }
            assert_eq!(start_task(&format!("plugins {{ alias libs.plugins.{alias} }}"), false), task, "{alias}");
        }
        // `application` without quotes
        for code in ["plugins {\n    java\n    application\n}", "plugins { `application`; java }"] {
            assert_eq!(start_task(code, true), Some("run"), "{code}");
        }
        // Spring Boot and Quarkus are preferred
        assert_eq!(start_task("plugins {\n application\n id(\"org.springframework.boot\")\n}", true), Some("bootRun"));
        for code in [
            "",
            "plugins {\n    java\n}\napplication {\n    mainClass = \"App\"\n}\n",
            "plugins {\n    id(\"com.android.application\")\n    id(\"org.springframework.boot.aot\")\n}\n",
            "plugins {\n    java // application\n    // id(\"io.quarkus\")\n    /* application\n */\n}\n",
            "dependencies {\n    implementation(\"org.springframework.boot:spring-boot:4.0.1\")\n}\n",
        ] {
            assert_eq!(start_task(code, true), None, "{code}");
        }
    }

    #[test]
    fn test_remove_comments() {
        let code = "url 'https://a.b' // x\ninclude '**/*.java' /* y\n */ id \"a\\\"//b\"\n/** z */ id 'c'";
        assert_eq!(remove_comments(code), "url 'https://a.b'  \ninclude '**/*.java'   id \"a\\\"//b\"\n  id 'c'");
    }

    #[test]
    fn test_skills_args() {
        assert_eq!(skills_args(&[]), vec!["-Pdir=.agents/skills"]);
        assert_eq!(skills_args(&["-Ddir=a b"]), vec!["-Pdir=a b"]);
        assert_eq!(skills_args(&["--dir=x"]), vec!["-Pdir=x"]);
        assert_eq!(
            skills_args(&["-dir=x", "--info"]),
            vec!["-Pdir=x", "--info"]
        );
        assert_eq!(skills_args(&["-Pdir=x"]), vec!["-Pdir=x"]);
    }

    #[test]
    fn test_self_update_never_downgrades() {
        let command_line = |version: &str| {
            let properties = format!(
                "distributionUrl=https\\://services.gradle.org/distributions/gradle-{}-bin.zip\n",
                version
            );
            get_self_update_command_line("./gradlew", &properties)
        };
        let expected = format!("./gradlew wrapper --gradle-version={}", GRADLE_VERSION);
        assert_eq!(command_line("8.14.3"), Some(expected));
        assert_eq!(command_line(GRADLE_VERSION), None);
        assert_eq!(command_line("99.1"), None);
        assert_eq!(command_line("99.1-rc-1"), None);
    }

    #[cfg(unix)]
    #[test]
    fn test_run_with_init_script_keeps_arguments() {
        // `sh -c 'script' tk <args>` checks that each argument arrives unchanged
        let check = r#"test "$1" = --init-script && test -f "$2" && test "$3" = "a b""#;
        let command_line = format!("sh -c '{}' tk", check);
        let output = run_with_init_script(
            &command_line,
            "tk test init.gradle",
            b"// test",
            &["a b".to_owned()],
            false,
        )
        .unwrap();
        assert!(output.status.success());
    }
}
