use crate::command_utils::resolve_program;
use crate::common::text::read_text;
use crate::common::version::split_version;
use colored::Colorize;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Required version in a version file, such as `.node-version`, without the `v` prefix.
/// `None` if the file has no version, or requires `system`, which is the one in PATH for pyenv and nodenv.
pub fn read_version_file(file_name: &str) -> Option<String> {
    parse_version_file(&read_text(file_name).ok()?)
}

/// Only the first version is used: pyenv allows several ones, and the first one is the default.
fn parse_version_file(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .filter(|version| *version != "system")
        .map(|version| strip_v(version).to_owned())
}

/// `20.10.0` for `v20.10.0`, but names such as `venv` are not changed.
pub fn strip_v(version: &str) -> &str {
    version
        .strip_prefix('v')
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(version)
}

/// Compare versions by parts: `20.1` matches `20.1.0`, but not `20.10.0`.
fn matches_version(required: &str, version: &str) -> bool {
    let mut parts = version.split('.');
    required.split('.').all(|part| parts.next() == Some(part))
}

/// Directories of installed SDKs in `versions_dir` that match the required version, and the latest one is the first.
/// Pre-releases and variants, such as `27.ea.9` and `3.14.0+freethreaded`, are after all others.
///
/// `version_of` gets the version from a directory name, such as `21.0.8` from `21.0.8-tem`.
/// The full directory name can be required as well.
pub fn find_installed(
    versions_dir: &Path,
    required: &str,
    version_of: impl Fn(&str) -> Option<String>,
) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(versions_dir) else {
        return vec![];
    };
    let mut installed = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let version = version_of(&name)?;
            // `is_dir` is false for broken links as well
            if (matches_version(required, &version) || required == name) && entry.path().is_dir() {
                Some((sort_key(&version), name))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    // the name makes the order stable for the same version from different vendors
    installed.sort_by(|a, b| b.cmp(a));
    installed
        .into_iter()
        .map(|(_, name)| versions_dir.join(name))
        .collect()
}

type SortKey = (bool, Vec<u64>, Vec<(String, u64)>);

/// Final release or not, version numbers, and parts of the qualifier, so `27.ea.9` is before `27.ea.12`.
fn sort_key(version: &str) -> SortKey {
    let (numbers, qualifier) = split_version(version);
    let mut parts = vec![];
    let mut rest = qualifier;
    while !rest.is_empty() {
        let (text, after) = rest.split_at(rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len()));
        let (number, after) = after.split_at(after.find(|c: char| !c.is_ascii_digit()).unwrap_or(after.len()));
        parts.push((text.to_owned(), number.parse().unwrap_or(0)));
        rest = after;
    }
    (qualifier.is_empty(), numbers, parts)
}

/// Version printed by a command after `prefix`, such as `22.19.0` in `v22.19.0` printed by `node --version`.
pub fn get_command_version(command_name: &str, arg: &str, prefix: &str) -> Option<String> {
    let output = Command::new(resolve_program(command_name)).arg(arg).output().ok()?;
    if !output.status.success() {
        return None;
    }
    // `java -version` prints to stderr
    let text = [output.stdout, output.stderr].concat();
    parse_command_version(&String::from_utf8_lossy(&text), prefix)
}

fn parse_command_version(text: &str, prefix: &str) -> Option<String> {
    let (_, version) = text.split_once(prefix)?;
    version
        .split(|c: char| c.is_whitespace() || c == '"')
        .next()
        .filter(|version| !version.is_empty())
        .map(str::to_owned)
}

/// Tell that the required version is not found, and tasks run with the default version.
/// `None` if the default version matches: it could be installed by other tools, such as Homebrew, mise or asdf.
pub fn find_mismatch(language: &str, required: &str, default_version: Option<String>) -> Option<String> {
    match default_version {
        Some(version) if matches_version(required, &version) => None,
        default_version => Some(describe_not_found(language, required, default_version)),
    }
}

pub fn describe_not_found(language: &str, required: &str, default_version: Option<String>) -> String {
    let default_version = default_version.map_or(String::new(), |version| format!(", using {} instead", version));
    format!("{} {} not found{}", language, required, default_version)
}

pub fn warn_not_found(language: &str, required: &str, default_version: Option<String>) {
    if let Some(problem) = find_mismatch(language, required, default_version) {
        eprintln!("{} {}", "[tk] Warning:".bold().yellow(), problem);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_version_file() {
        for (text, expected) in [
            ("v20.10.0\n", Some("20.10.0")),
            ("20\r\n", Some("20")),
            ("# pinned\n\n 3.13 \n3.12\n", Some("3.13")),
            ("21.0.8-tem", Some("21.0.8-tem")),
            ("venv", Some("venv")),
            ("system\n", None),
            (" \n", None),
            ("", None),
        ] {
            assert_eq!(parse_version_file(text).as_deref(), expected, "{:?}", text);
        }
    }

    #[test]
    fn test_matches_version() {
        for (required, version) in [
            ("20", "20.10.0"),
            ("20.10", "20.10.0"),
            ("20.10.0", "20.10.0"),
            ("27", "27.ea.12"),
        ] {
            assert!(matches_version(required, version), "{} {}", required, version);
        }
        for (required, version) in [
            ("20.1", "20.10.0"),
            ("2", "20.10.0"),
            ("3.11.1", "3.11.10"),
            ("3.16.0", "3.16.0a2"),
            ("21.0.0", "21.0.0-rc.1"),
            ("20.10.0", "20.10"),
            ("", "20.10.0"),
        ] {
            assert!(!matches_version(required, version), "{} {}", required, version);
        }
    }

    #[test]
    fn test_find_installed() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "17.0.2-tem",
            "17.0.12-tem",
            "17.0.9-zulu",
            "27.ea.12-open",
            "27.ea.9-open",
            "28.ea.1-open",
            "28.0.1-tem",
        ] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("17.0.99-tem"), "").unwrap();
        let find = |required: &str| {
            find_installed(dir.path(), required, |name| name.split('-').next().map(str::to_owned))
                .into_iter()
                .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(find("17"), ["17.0.12-tem", "17.0.9-zulu", "17.0.2-tem"]);
        assert_eq!(find("17.0.9"), ["17.0.9-zulu"]);
        assert_eq!(find("17.0.2-tem"), ["17.0.2-tem"]);
        assert_eq!(find("27"), ["27.ea.12-open", "27.ea.9-open"]);
        assert_eq!(find("28"), ["28.0.1-tem", "28.ea.1-open"]);
        for required in ["17.0.1", "1", "", "17.0.2-zulu"] {
            assert!(find(required).is_empty(), "{:?}", required);
        }
        assert!(find_installed(&dir.path().join("none"), "17", |name| Some(name.to_owned())).is_empty());
    }

    #[test]
    fn test_parse_command_version() {
        assert_eq!(parse_command_version("v22.19.0\n", "v").as_deref(), Some("22.19.0"));
        assert_eq!(parse_command_version("Python 3.12.3\n", "Python ").as_deref(), Some("3.12.3"));
        let java = "Picked up JAVA_TOOL_OPTIONS: -Xmx512m\nopenjdk version \"21.0.8\" 2025-07-15\n";
        assert_eq!(parse_command_version(java, "version \"").as_deref(), Some("21.0.8"));
        assert_eq!(parse_command_version("", "v"), None);
    }
}
