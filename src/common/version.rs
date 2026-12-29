use regex::Regex;

/// Version of the distribution used by the Gradle or Maven wrapper, such as `9.9.4` or `4.0.0-rc-4`.
/// It's read from the file name in `distributionUrl`: `<name>-<version>-bin.zip`.
/// `None` if the distribution is another one, such as Maven Daemon, or has no version in its name.
pub fn get_wrapper_version(wrapper_properties: &str, name: &str) -> Option<String> {
    let properties = java_properties::read(wrapper_properties.as_bytes()).ok()?;
    let file_name = properties.get("distributionUrl")?.rsplit('/').next()?;
    let pattern = format!(
        r"{}-(\d[^/]*?)(?:-(?:bin|all|src))?\.(?:zip|tar\.gz)",
        regex::escape(name)
    );
    let version = Regex::new(&pattern).unwrap().captures(file_name)?;
    Some(version[1].to_owned())
}

/// Whether `version` is older than `release`, which is a final release such as `9.9.4`.
/// Versions are compared by number, and a pre-release is older than its final release: `9.9.4-rc-1` < `9.9.4`.
pub fn is_older(version: &str, release: &str) -> bool {
    let (numbers, qualifier) = split_version(version);
    let (release_numbers, _) = split_version(release);
    numbers < release_numbers || (numbers == release_numbers && !qualifier.is_empty())
}

/// Whether it's a pre-release or development version, such as `0.16.0-dev-4736`
pub fn is_pre_release(version: &str) -> bool {
    !split_version(version).1.is_empty()
}

/// Numbers of the version without trailing zeros, because `9.9` and `9.9.0` are the same,
/// and the qualifier after them, which is empty for a final release.
pub fn split_version(version: &str) -> (Vec<u64>, &str) {
    let end = version
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(version.len());
    let mut numbers: Vec<u64> = version[..end]
        .split('.')
        .filter_map(|number| number.parse().ok())
        .collect();
    while numbers.last() == Some(&0) {
        numbers.pop();
    }
    (numbers, &version[end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_get_wrapper_version() {
        let version = |url: &str, name: &str| {
            let properties = format!("# gradle-1.0-bin.zip\nzipStoreBase=X\ndistributionUrl={}\n", url);
            get_wrapper_version(&properties, name)
        };
        let gradle = r"https\://services.gradle.org/distributions/gradle-";
        for (file, expected) in [
            ("9.9.4-bin.zip", "9.9.4"),
            ("10.1-all.zip", "10.1"),
            ("10.1-rc-1-bin.zip", "10.1-rc-1"),
            ("9.1.zip", "9.1"),
        ] {
            let url = format!("{}{}", gradle, file);
            assert_eq!(version(&url, "gradle").as_deref(), Some(expected));
        }
        let maven = "https://repo.maven.apache.org/maven2/org/apache/maven";
        assert_eq!(
            version(
                &format!("{}/apache-maven/4.0.0-rc-4/apache-maven-4.0.0-rc-4-bin.zip", maven),
                "apache-maven"
            )
            .as_deref(),
            Some("4.0.0-rc-4")
        );
        // Maven Daemon must not be replaced by Maven
        assert_eq!(
            version(
                &format!("{}/daemon/maven-mvnd/1.0.2/maven-mvnd-1.0.2-bin.zip", maven),
                "apache-maven"
            ),
            None
        );
        assert_eq!(version("https://example.com/gradle-latest.zip", "gradle"), None);
        assert_eq!(get_wrapper_version("", "gradle"), None);
    }

    #[test]
    fn test_is_older() {
        for version in ["9.9.3", "9.9", "8.14.3", "9.10.1-rc-1", "9.9.4-milestone-2"] {
            assert!(is_older(version, "9.10.1"), "{}", version);
        }
        for version in ["9.10.1", "9.10.2", "9.11", "10.0", "10.1-rc-1", "9.10.1.1"] {
            assert!(!is_older(version, "9.10.1"), "{}", version);
        }
        assert!(!is_older("9.9.0", "9.9"));
        assert!(!is_older("9.9", "9.9.0"));
    }

    #[test]
    fn test_is_pre_release() {
        assert!(is_pre_release("0.16.0-dev-4736"));
        assert!(!is_pre_release("0.15.0"));
    }
}
