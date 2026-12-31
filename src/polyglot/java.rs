use std::env;
use std::path::{Path, PathBuf};
use crate::managers::{gradle, maven};
use crate::polyglot::PATH_SEPARATOR;
use crate::polyglot::sdkman::read_sdkmanrc;
use crate::polyglot::sdk::{
    describe_not_found, find_installed, find_mismatch, get_command_version, read_version_file, warn_not_found,
};

/// Vendors of GraalVM in SDKMAN: `21.0.2-graalce`
const GRAALVM_VENDORS: [&str; 6] = ["graal", "graalce", "grl", "gln", "mandrel", "nik"];
/// Vendors whose versions are those of GraalVM, not Java: `23.1.13.1+1-nik` is Java 21.
/// `grl` and `gln` are not available in SDKMAN anymore, but may have been installed.
const GRAALVM_VERSION_VENDORS: [&str; 4] = ["grl", "gln", "mandrel", "nik"];

pub fn is_available() -> bool {
    env::current_dir()
        .map(|dir| {
            [".java-version", ".sdkmanrc", "pom.xml", "build.gradle.kts", "build.gradle"]
                .iter()
                .any(|name| dir.join(name).exists())
        })
        .unwrap_or(false)
}

/// JDK version in `.java-version`
fn read_java_version_file() -> Option<String> {
    // `1.8` is used by jenv
    Some(strip_legacy_prefix(&read_version_file(".java-version")?).to_owned())
}

/// `1.8` is Java 8, and `1.8.0_392` is `8.0_392`
fn strip_legacy_prefix(version: &str) -> &str {
    version.strip_prefix("1.").unwrap_or(version)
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

/// `java.version` is the property of Spring Boot, and the others are those of the compiler plugin of Maven.
/// The next one is used if it's not a number, such as `${jdk.version}`.
fn extract_java_version_from_pom(xml: &str) -> Option<String> {
    let xml = maven::remove_comments(xml);
    let extract = |property: &str| extract_java_version(&xml, &format!("<{}>", property), &format!("</{}", property));
    if let Some(version) = extract("java.version") {
        return Some(version);
    }
    match extract("maven.compiler.release") {
        // JDK 8 doesn't have `--release`, so it's for newer JDKs to compile for Java 8
        Some(release) if release.parse::<u32>().is_ok_and(|release| release < 9) => None,
        Some(release) => Some(release),
        None => extract("maven.compiler.source"),
    }
}

/// Both `JavaLanguageVersion.of(21)` and `JavaLanguageVersion.of("21")` are valid.
fn extract_java_version_from_gradle(code: &str) -> Option<String> {
    extract_java_version(&gradle::remove_comments(code), "JavaLanguageVersion.of(", ")")
}

/// Java version between `start` and the first `end` after it, which may be quoted.
/// It's `8` for `1.8`, and `None` if `end` is missing, or it's not a number.
fn extract_java_version(text: &str, start: &str, end: &str) -> Option<String> {
    let (_, rest) = text.split_once(start)?;
    let (java_version, _) = rest.split_once(end)?;
    let java_version = java_version.trim();
    let java_version = ['"', '\'']
        .into_iter()
        .find_map(|quote| java_version.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(java_version);
    let java_version = strip_legacy_prefix(java_version);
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
            return find_sdkman_jdk(&java_candidates_home, java_version);
        }
    }
    None
}

/// The latest JDK of the version in `candidates/java` of SDKMAN, whose directories are `<version>-<vendor>`
fn find_sdkman_jdk(candidates_home: &Path, required: &str) -> Option<PathBuf> {
    let find = |version_of: &dyn Fn(&str) -> Option<String>| {
        find_installed(candidates_home, required, version_of).into_iter().next()
    };
    let name_version = |name: &str| name.split('-').next().map(str::to_owned);
    find(&|name| name_version(name).filter(|_| !is_vendor_of(name, &GRAALVM_VERSION_VENDORS)))
        .or_else(|| find(&|name| get_java_version(candidates_home, name)))
        // The version of GraalVM is allowed too, but only the full one, such as `22.2.r17`: `22` is Java 22
        .or_else(|| find(&|name| name_version(name).filter(|version| version == required)))
}

/// Java version of a JDK installed by SDKMAN: `21.0.8` for `21.0.8-tem`, and `17.0.4` or `17` for `22.2.r17-grl`
fn get_java_version(candidates_home: &Path, name: &str) -> Option<String> {
    let version = name.split('-').next()?;
    if !is_vendor_of(name, &GRAALVM_VERSION_VENDORS) {
        return Some(version.to_owned());
    }
    let java_version = std::fs::read_to_string(candidates_home.join(name).join("release"))
        .ok()
        .and_then(|release| parse_java_version_of_release(&release))
        // GraalVM of Java 8 doesn't have `JAVA_VERSION` in `release`
        .or_else(|| Some(version.rsplit_once(".r")?.1.to_owned()));
    Some(java_version.unwrap_or_else(|| version.to_owned()))
}

/// `17.0.4` for `JAVA_VERSION="17.0.4"` in the `release` file of a JDK
fn parse_java_version_of_release(release: &str) -> Option<String> {
    let version = release.lines().find_map(|line| line.strip_prefix("JAVA_VERSION="))?;
    let version = strip_legacy_prefix(version.trim().trim_matches('"'));
    (!version.is_empty()).then(|| version.to_owned())
}

/// Whether the vendor in the directory name `<version>-<vendor>` is one of `vendors`
fn is_vendor_of(name: &str, vendors: &[&str]) -> bool {
    name.rsplit_once('-').is_some_and(|(_, vendor)| vendors.contains(&vendor))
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
    Some(strip_legacy_prefix(&version).to_owned())
}

fn reset_java_home(java_home_path: &Path) {
    let java_home = java_home_path.to_string_lossy().to_string();
    unsafe {
        env::set_var("JAVA_HOME", &java_home);
    }
    let is_graalvm = java_home_path
        .file_name()
        .is_some_and(|name| is_vendor_of(&name.to_string_lossy(), &GRAALVM_VENDORS));
    if is_graalvm {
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
        // it's not changed if the required version is not installed
        let expected = find_sdk_home().map(PathBuf::into_os_string).or_else(|| env::var_os("JAVA_HOME"));
        init_env();
        assert_eq!(env::var_os("JAVA_HOME"), expected);
    }

    #[test]
    fn test_find_sdkman_jdk() {
        let dir = tempfile::tempdir().unwrap();
        // `JAVA_VERSION` in `release` of real distributions, and `None` if it's missing
        for (name, java_version) in [
            ("17.0.12-graal", Some("17.0.12")),
            ("19.3.6.r8-grl", None),
            ("22.2.r17-grl", Some("17.0.4")),
            ("23.0.14.1+1-nik", Some("17.0.21.1")),
            ("23.1.0.0-mandrel", Some("21")),
            ("24.0.0.0-mandrel", Some("22")),
            ("24.0.2.0-oracle", Some("24.0.2")),
            ("25.6.5.1-graalce", Some("25.0.5.1")),
            ("25.0.5.1+2-tem", Some("25.0.5.1")),
        ] {
            let jdk = dir.path().join(name);
            std::fs::create_dir(&jdk).unwrap();
            let java_version = java_version.map_or(String::new(), |version| format!("JAVA_VERSION=\"{version}\"\n"));
            std::fs::write(jdk.join("release"), format!("OS_NAME=\"Linux\"\n{java_version}")).unwrap();
        }
        // without `release`
        std::fs::create_dir(dir.path().join("22.1.0.1.r11-gln")).unwrap();
        std::fs::create_dir(dir.path().join("26.0.1.0-mandrel")).unwrap();
        for (required, expected) in [
            ("8", Some("19.3.6.r8-grl")),
            ("11", Some("22.1.0.1.r11-gln")),
            // the directory whose name is the Java version is preferred
            ("17", Some("17.0.12-graal")),
            ("17.0.21", Some("23.0.14.1+1-nik")),
            ("17.0.4", Some("22.2.r17-grl")),
            ("17.0.12", Some("17.0.12-graal")),
            ("21", Some("23.1.0.0-mandrel")),
            ("22", Some("24.0.0.0-mandrel")),
            ("24", Some("24.0.2.0-oracle")),
            ("25", Some("25.6.5.1-graalce")),
            ("26", Some("26.0.1.0-mandrel")),
            // versions of GraalVM
            ("22.2.r17", Some("22.2.r17-grl")),
            ("22.2.r17-grl", Some("22.2.r17-grl")),
            ("23.0.14.1+1", Some("23.0.14.1+1-nik")),
            ("19", None),
            ("22.1", None),
            ("22.2", None),
            ("23", None),
            ("23.1", None),
        ] {
            assert_eq!(find_sdkman_jdk(dir.path(), required), expected.map(|name| dir.path().join(name)), "{required}");
        }
    }

    #[test]
    fn test_parse_java_version_of_release() {
        for (release, version) in [
            ("IMPLEMENTOR=\"BellSoft\"\nJAVA_VERSION=\"21.0.13.1\"\nJAVA_VERSION_DATE=\"2026-11-17\"\n", Some("21.0.13.1")),
            ("JAVA_VERSION=\"22\"\r\n", Some("22")),
            ("JAVA_VERSION=\"1.8.0_392\"\n", Some("8.0_392")),
            ("JAVA_VERSION=\"\"\n", None),
            ("JAVA_VERSION_DATE=\"2026-11-17\"\nGRAALVM_VERSION=19.3.6\n", None),
            ("", None),
        ] {
            assert_eq!(parse_java_version_of_release(release).as_deref(), version, "{release}");
        }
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
        for xml in [
            "<!-- <java.version>8</java.version> -->\n<java.version>21</java.version>",
            "<!--\n<java.version>8</java.version>\n-->\n<maven.compiler.release>21</maven.compiler.release>",
            "<java.version><!-- LTS -->21<!-- not 25 --></java.version>",
        ] {
            assert_eq!(Some("21".to_string()), extract_java_version_from_pom(xml), "{}", xml);
        }
        for xml in [
            "",
            "<java.version>",
            "<java.version>21\n</properties>",
            "</java.version><java.version>21",
            "<!-- <java.version>8</java.version> -->",
        ] {
            assert_eq!(None, extract_java_version_from_pom(xml), "{}", xml);
        }
    }

    #[test]
    fn test_extract_java_version_from_properties_of_pom() {
        for (properties, version) in [
            (&[("java.version", "1.8")][..], Some("8")),
            (&[("java.version", " 1.8 ")], Some("8")),
            (&[("java.version", "1.8.0")], None),
            (&[("java.version", "1.")], None),
            (&[("maven.compiler.release", "17")], Some("17")),
            (&[("maven.compiler.source", "1.8"), ("maven.compiler.target", "1.8")], Some("8")),
            (&[("maven.compiler.source", "11"), ("maven.compiler.release", "17")], Some("17")),
            (&[("maven.compiler.release", "17"), ("java.version", "21")], Some("21")),
            (&[("maven.compiler.release", "${java.version}"), ("java.version", "21")], Some("21")),
            (&[("java.version", "${jdk}"), ("maven.compiler.release", "${jdk}"), ("maven.compiler.source", "11")], Some("11")),
            (&[("maven.compiler.target", "11")], None),
            // JDK 9 or later is required
            (&[("maven.compiler.source", "1.8"), ("maven.compiler.release", "8")], None),
            (&[("java.version", "1.8"), ("maven.compiler.release", "8")], Some("8")),
        ] {
            let xml: String = properties.iter().map(|(name, value)| format!("<{name}>{value}</{name}>\n")).collect();
            assert_eq!(extract_java_version_from_pom(&xml).as_deref(), version, "{xml}");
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
