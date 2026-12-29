use std::env;
use std::path::PathBuf;
use crate::polyglot::PATH_SEPARATOR;
use crate::polyglot::sdkman::read_sdkmanrc;
use crate::polyglot::sdk::{find_installed, get_command_version, read_version_file, warn_not_found};

pub fn is_available() -> bool {
    let current_dir = env::current_dir().unwrap();
    current_dir.join(".java-version").exists()
        || current_dir.join(".sdkmanrc").exists()
        || current_dir.join("pom.xml").exists()
        || current_dir.join("build.gradle.kts").exists()
        || current_dir.join("build.gradle").exists()
}

/// JDK version in `.java-version` or `.sdkmanrc`
fn get_required_version() -> Option<String> {
    if let Some(version) = read_version_file(".java-version") {
        // `1.8` is Java 8, and used by jenv
        return Some(version.strip_prefix("1.").unwrap_or(&version).to_string());
    } else if let Ok(map) = read_sdkmanrc() {
        // an invalid file is reported by sdkman
        return map
            .get("java")
            .filter(|version| !version.is_empty())
            .map(|version| version.to_string());
    }
    None
}

pub fn get_default_version() -> Option<String> {
    if let Some(version) = get_required_version() {
        return Some(version);
    } else if let Ok(xml) = std::fs::read_to_string("pom.xml") {
        return extract_java_version_from_pom(&xml);
    } else if let Ok(code) = std::fs::read_to_string("build.gradle.kts") {
        return extract_java_version_from_gradle(&code);
    } else if let Ok(code) = std::fs::read_to_string("build.gradle") {
        return extract_java_version_from_gradle(&code);
    }
    None
}

fn extract_java_version_from_pom(xml: &str) -> Option<String> {
    extract_java_version(xml, "<java.version>", "</java.version")
}

fn extract_java_version_from_gradle(code: &str) -> Option<String> {
    extract_java_version(code, "JavaLanguageVersion.of(", ")")
}

/// Java version between `start` and the first `end` after it. `None` if `end` is missing, or it's not a number.
fn extract_java_version(text: &str, start: &str, end: &str) -> Option<String> {
    let (_, rest) = text.split_once(start)?;
    let (java_version, _) = rest.split_once(end)?;
    let java_version = java_version.trim();
    java_version
        .parse::<u32>()
        .is_ok()
        .then(|| java_version.to_string())
}

pub fn find_sdk_home() -> Option<PathBuf> {
    if let Some(text) = get_default_version() {
        let java_version = text.trim();
        if let Some(java_home) = dirs::home_dir()
            .map(|dir| {
                dir.join(".jbang").join("cache").join("jdks").join(java_version)
            })
            .filter(|dir| dir.exists()) {
            return Some(java_home);
        }
        if let Some(java_candidates_home) = dirs::home_dir()
            .map(|dir| {
                dir.join(".sdkman").join("candidates").join("java")
            })
            .filter(|dir| dir.exists()) {
            // directory name is `<version>-<vendor>`
            return find_installed(&java_candidates_home, java_version, |name| name.split('-').next())
                .into_iter()
                .next();
        }
    }
    None
}

pub fn init_env() {
    if let Some(java_home) = find_sdk_home() {
        reset_java_home(&java_home);
    } else if let Some(java_version) = get_required_version() {
        // no warning for pom.xml and build.gradle: newer JDKs can compile for the version in them
        warn_not_found("JDK", &java_version, get_system_version());
    }
}

/// Version of the JDK used by Maven and Gradle: `JAVA_HOME` first, then `java` in PATH
fn get_system_version() -> Option<String> {
    let java = match env::var("JAVA_HOME") {
        Ok(java_home) if !java_home.is_empty() => {
            PathBuf::from(java_home).join("bin").join("java").to_string_lossy().to_string()
        }
        _ => "java".to_owned(),
    };
    let version = get_command_version(&java, "-version", "version \"")?;
    // Java 8 is `1.8.0_392`
    Some(version.strip_prefix("1.").unwrap_or(&version).to_string())
}

fn reset_java_home(java_home_path: &PathBuf) {
    let java_home = java_home_path.to_string_lossy().to_string();
    unsafe {
        env::set_var("JAVA_HOME", &java_home);
    }
    if java_home.contains("-grl") {
        unsafe {
            env::set_var("GRAALVM_HOME", &java_home);
        }
    }
    if let Ok(path) = env::var("PATH") {
        let java_bin_path = java_home_path.join("bin").to_string_lossy().to_string();
        unsafe {
            env::set_var("PATH", format!("{}{}{}", java_bin_path, PATH_SEPARATOR, path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_init_env() {
        init_env();
        println!("JAVA_HOME: {}", env::var("JAVA_HOME").unwrap());
        println!("PATH: {}", env::var("PATH").unwrap());
    }

    #[test]
    fn test_extract_java_version_from_pom() {
        let xml = r#"
            <project>
                <properties>
                    <java.version>11</java.version>
                </properties>
            </project>
            "#;
        assert_eq!(Some("11".to_string()), extract_java_version_from_pom(xml));
        // the closing tag in the comment is before the opening one
        let xml = "<!-- </java.version> --><java.version>21</java.version>";
        assert_eq!(Some("21".to_string()), extract_java_version_from_pom(xml));
        for xml in ["", "<java.version>", "<java.version>21\n</properties>", "</java.version><java.version>21"] {
            assert_eq!(None, extract_java_version_from_pom(xml), "{}", xml);
        }
    }

    #[test]
    fn test_extract_java_version_from_gradle() {
        let code = r#"
            plugins {
                id("java")
            }
            java {
                toolchain {
                    languageVersion.set(JavaLanguageVersion.of(11))
                }
            }
        "#;
        assert_eq!(Some("11".to_string()), extract_java_version_from_gradle(code));
        for code in ["", "JavaLanguageVersion.of(", "JavaLanguageVersion.of(21\n}", "JavaLanguageVersion.of(javaVersion)"] {
            assert_eq!(None, extract_java_version_from_gradle(code), "{}", code);
        }
    }
}
