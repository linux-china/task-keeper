use std::env;
use std::path::PathBuf;
use crate::managers::gradle::remove_comments;
use crate::polyglot::PATH_SEPARATOR;
use crate::polyglot::sdkman::read_sdkmanrc;
use crate::polyglot::sdk::{
    describe_not_found, find_installed, find_mismatch, get_command_version, read_version_file, warn_not_found,
};

pub fn is_available() -> bool {
    let current_dir = env::current_dir().unwrap();
    current_dir.join(".java-version").exists()
        || current_dir.join(".sdkmanrc").exists()
        || current_dir.join("pom.xml").exists()
        || current_dir.join("build.gradle.kts").exists()
        || current_dir.join("build.gradle").exists()
}

/// JDK version in `.java-version`
fn read_java_version_file() -> Option<String> {
    let version = read_version_file(".java-version")?;
    // `1.8` is Java 8, and used by jenv
    Some(version.strip_prefix("1.").unwrap_or(&version).to_string())
}

/// JDK version in `.java-version` or `.sdkmanrc`
fn get_required_version() -> Option<String> {
    read_java_version_file().or_else(|| {
        // an invalid file is reported by sdkman
        read_sdkmanrc().ok()?.remove("java").filter(|version| !version.is_empty())
    })
}

/// Java version of `pom.xml` or `build.gradle`, and the name of the file. Only the first existing file is used.
fn get_build_version() -> Option<(&'static str, String)> {
    let extractors: [(&'static str, fn(&str) -> Option<String>); 3] = [
        ("pom.xml", extract_java_version_from_pom),
        ("build.gradle.kts", extract_java_version_from_gradle),
        ("build.gradle", extract_java_version_from_gradle),
    ];
    let (file, version) = extractors
        .into_iter()
        .find_map(|(file, extract)| Some((file, extract(&std::fs::read_to_string(file).ok()?))))?;
    Some((file, version?))
}

pub fn get_default_version() -> Option<String> {
    get_required_version().or_else(|| get_build_version().map(|(_, version)| version))
}

fn extract_java_version_from_pom(xml: &str) -> Option<String> {
    extract_java_version(xml, "<java.version>", "</java.version")
}

/// Both `JavaLanguageVersion.of(21)` and `JavaLanguageVersion.of("21")` are valid.
fn extract_java_version_from_gradle(code: &str) -> Option<String> {
    extract_java_version(&remove_comments(code), "JavaLanguageVersion.of(", ")")
}

/// Java version between `start` and the first `end` after it, which may be quoted.
/// `None` if `end` is missing, or it's not a number.
fn extract_java_version(text: &str, start: &str, end: &str) -> Option<String> {
    let (_, rest) = text.split_once(start)?;
    let (java_version, _) = rest.split_once(end)?;
    let java_version = java_version.trim();
    let java_version = ['"', '\'']
        .into_iter()
        .find_map(|quote| java_version.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(java_version);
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

/// Whether the version is only that of the toolchain of Gradle. It's the JDK to compile, and Gradle finds it by itself,
/// but `JAVA_HOME` is the JDK to run Gradle: Gradle 9 requires JDK 17, even if the toolchain is 11.
fn is_toolchain_version() -> bool {
    get_required_version().is_none() && get_build_version().is_some_and(|(file, _)| file != "pom.xml")
}

/// Whether Gradle can be started with `JAVA_HOME` or `java` in PATH
fn is_default_jdk_available() -> bool {
    match env::var_os("JAVA_HOME") {
        Some(java_home) if !java_home.is_empty() => {
            which::which(PathBuf::from(java_home).join("bin").join("java")).is_ok()
        }
        // `/usr/bin/java` of macOS exists without any JDK, so it should be executed
        _ => get_system_version().is_some(),
    }
}

pub fn init_env() {
    if let Some(java_home) = find_sdk_home() {
        // the JDK of the toolchain is only better than nothing
        if !is_toolchain_version() || !is_default_jdk_available() {
            reset_java_home(&java_home);
        }
    } else if let Some(java_version) = get_required_version() {
        // no warning for pom.xml and build.gradle: newer JDKs can compile for the version in them
        warn_not_found("JDK", &java_version, get_system_version());
    }
}

/// Tell why the JDK is not suitable for the project. `java` of `.sdkmanrc` is checked by sdkman.
pub fn find_problem() -> Option<String> {
    let java_version = get_default_version()?;
    if find_sdk_home().is_some() {
        return None;
    }
    if read_java_version_file().is_some() {
        return find_mismatch("JDK", &java_version, get_system_version())
            .map(|problem| format!("{} (required by .java-version)", problem));
    }
    if get_required_version().is_some() {
        return None;
    }
    let (file, required) = get_build_version()?;
    find_older_jdk(&required, get_system_version()).map(|problem| format!("{} (required by {})", problem, file))
}

/// The version of `pom.xml` and `build.gradle` is the lowest one: newer JDKs can compile for it.
fn find_older_jdk(required: &str, system_version: Option<String>) -> Option<String> {
    let major = |version: &str| -> Option<u32> {
        // early access versions are `27-ea`
        version.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
    };
    if system_version.as_deref().and_then(major) >= Some(major(required)?) {
        return None;
    }
    Some(describe_not_found("JDK", &format!("{} or later", required), system_version))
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
    fn test_find_older_jdk() {
        let find = |required: &str, system_version: Option<&str>| {
            find_older_jdk(required, system_version.map(str::to_owned))
        };
        for (required, system_version) in [("21", "21.0.8"), ("21", "25.0.5.1"), ("8", "8.0_392"), ("27", "27-ea"), ("9", "21")] {
            assert_eq!(find(required, Some(system_version)), None, "{required} {system_version}");
        }
        assert_eq!(find("21", Some("17.0.9")).unwrap(), "JDK 21 or later not found, using 17.0.9 instead");
        assert_eq!(find("21", Some("8.0_392")).unwrap(), "JDK 21 or later not found, using 8.0_392 instead");
        assert_eq!(find("21", None).unwrap(), "JDK 21 or later not found");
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
        for code in [
            "JavaLanguageVersion.of(\"21\")",
            "JavaLanguageVersion.of( '21' )",
            "// JavaLanguageVersion.of(11)\nJavaLanguageVersion.of(21)",
            "/* JavaLanguageVersion.of(11)\n */ JavaLanguageVersion.of(/* LTS */ 21)",
            "url = \"https://a.b\"; JavaLanguageVersion.of(21)",
        ] {
            assert_eq!(Some("21".to_string()), extract_java_version_from_gradle(code), "{}", code);
        }
        for code in [
            "",
            "JavaLanguageVersion.of(",
            "JavaLanguageVersion.of(21\n}",
            "JavaLanguageVersion.of(javaVersion)",
            "JavaLanguageVersion.of(\"21)",
            "JavaLanguageVersion.of(\"\")",
            "// JavaLanguageVersion.of(11)",
            "/*\n JavaLanguageVersion.of(11)\n */",
        ] {
            assert_eq!(None, extract_java_version_from_gradle(code), "{}", code);
        }
    }
}
