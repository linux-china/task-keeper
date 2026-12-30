//! Load `.env` files for tk and sq

use colored::Colorize;
use dotenvx_rs::common::{
    find_env_file_path, find_private_key, get_private_key_name, get_profile_name_from_env, get_profile_name_from_file,
};
use dotenvx_rs::{decrypt_dotenvx_item, dotenvx, raw_env};
use std::cell::{Cell, LazyCell};
use std::collections::HashSet;
use std::env;
use std::fs::File;
use std::path::Path;

/// The same as [`try_load_env`], and print a warning for each invalid file
pub fn load_env(other_files: &[&str]) {
    for problem in try_load_env(other_files) {
        // `tk` or `sq`
        let label = concat!("[", env!("CARGO_BIN_NAME"), "] Warning:");
        eprintln!("{} {}", label.bold().yellow(), problem);
    }
}

/// Load `.env`, `other_files` in the current directory, and `.env.{profile}`. A file overrides the
/// ones before it, but variables of the process, such as `PORT=9000 tk start`, are never overridden.
///
/// `.env` and `.env.{profile}` are searched from the current directory to the root directory.
/// The profile is given by `NODE_ENV`, `APP_ENV`, `SPRING_PROFILES_ACTIVE` etc. of the process, or
/// of the files loaded before.
///
/// Invalid files are ignored, and the reasons are returned.
pub fn try_load_env(other_files: &[&str]) -> Vec<String> {
    let mut problems = Vec::new();
    // the current directory may have been deleted
    let Ok(current_dir) = env::current_dir() else {
        return problems;
    };
    // `.env` may set another variable for the profile, such as `NODE_ENV` for `APP_ENV=test tk start`
    let process_profile = get_profile_name_from_env();
    let mut loaded = HashSet::new();
    let mut load = |path: &Path| {
        if let Err(reason) = load_file(path, &mut loaded) {
            // the full path if it's in a parent directory
            let file = path.strip_prefix(&current_dir).unwrap_or(path);
            problems.push(format!("{} is ignored: {}", file.display(), reason));
        }
    };
    if let Some(path) = find_env_file_path(&current_dir, ".env") {
        load(&path);
    }
    for path in other_files.iter().map(|name| current_dir.join(name)).filter(|path| path.is_file()) {
        load(&path);
    }
    if let Some(profile) = process_profile.or_else(get_profile_name_from_env)
        && let Some(path) = find_env_file_path(&current_dir, &format!(".env.{}", profile))
    {
        load(&path);
    }
    problems
}

/// Set variables of the file, unless they are set by the process. `loaded` has names of the
/// variables set by files. Nothing is set if the file is invalid, and the reason is returned.
fn load_file(path: &Path, loaded: &mut HashSet<String>) -> Result<(), String> {
    for (name, value) in read_file(path, loaded)? {
        if loaded.contains(&name) || env::var_os(&name).is_none() {
            unsafe {
                env::set_var(&name, value);
            }
            loaded.insert(name);
        }
    }
    Ok(())
}

/// `${HOST}` is the variable of the process, then the one above in the same file, and then the one of
/// the files loaded before. dotenvx-rs can't tell the first from the last, because both of them are
/// in the environment, so it only decrypts values here.
fn read_file(path: &Path, loaded: &HashSet<String>) -> Result<Vec<(String, String)>, String> {
    let decrypted = dotenvx::from_path_iter(path).map_err(|_| find_problem(path))?;
    let mut entries = decrypted.iter().enumerate();
    // number of the entries above the current one
    let above = Cell::new(0);
    let lookup = |name: &str| {
        let overridden =
            loaded.contains(name) && decrypted.iter().take(above.get()).any(|(key, _)| key == name);
        if overridden { None } else { env::var(name).ok() }
    };
    // called for each entry, before variables in its value are looked up
    let decrypted_value = |_: &str, raw_value: &str| {
        let Some((index, (_, value))) = entries.next() else {
            return Ok(None);
        };
        above.set(index);
        Ok(raw_value.starts_with("encrypted:").then(|| value.clone()))
    };
    let file = File::open(path).map_err(|err| err.to_string())?;
    raw_env::parse_expanded(file, lookup, decrypted_value).map_err(|_| find_problem(path))
}

/// Why the file can't be loaded, with the number of the first invalid line.
///
/// Errors of dotenvx-rs are not displayed: they have no line number, and contain the line or its value,
/// which may be a secret. The name isn't displayed either, because the line may be a part of a value,
/// such as that of a private key without quotes.
fn find_problem(path: &Path) -> String {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => return err.to_string(),
    };
    let describe = |offset: usize, reason: &str| {
        let line = bytes[..offset].iter().filter(|byte| **byte == b'\n').count() + 1;
        format!("line {}: {}", line, reason)
    };
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(err) => return describe(err.valid_up_to(), "not valid UTF-8"),
    };
    let profile = path.file_name().and_then(|name| name.to_str()).and_then(get_profile_name_from_file);
    let private_key = LazyCell::new(|| {
        let public_key = raw_env::from_read_iter(text.as_bytes())
            .map_while(Result::ok)
            .find(|(name, _)| name.starts_with("DOTENV_PUBLIC_KEY"))
            .map(|(_, value)| value);
        find_private_key(public_key.as_deref(), &profile, Some(path)).ok()
    });
    // skip the BOM
    let mut offset = text.len() - text.trim_start_matches('\u{feff}').len();
    while offset < text.len() {
        let Some((length, value)) = parse_first_entry(&text[offset..]) else {
            return describe(offset, describe_syntax_error(&text[offset..]));
        };
        let entry = &text[offset..offset + length];
        if raw_env::parse_expanded(entry.as_bytes(), |_| None, |_, _| Ok(None)).is_err() {
            return describe(offset, "invalid `$`, please use `${NAME}` for a variable, or `\\$` for the character");
        }
        if value.starts_with("encrypted:") {
            let Some(private_key) = private_key.as_deref() else {
                let key_name = get_private_key_name(&profile);
                return describe(offset, &format!("no valid {} to decrypt the value", key_name));
            };
            if decrypt_dotenvx_item(private_key, &value).is_err() {
                return describe(offset, "failed to decrypt the value");
            }
        }
        offset += length;
    }
    "failed to parse it".to_owned()
}

/// Length and value of the first entry, which may have several lines, such as a private key in quotes.
/// The value of a comment or a blank line is empty. `None` if the entry is invalid.
fn parse_first_entry(text: &str) -> Option<(usize, String)> {
    let mut line_ends = text.match_indices('\n').map(|(index, _)| index + 1).chain([text.len()]);
    line_ends.find_map(|end| {
        let entry = raw_env::parse_str(&text[..end]).ok()?.pop();
        Some((end, entry.map(|(_, value)| value).unwrap_or_default()))
    })
}

/// `text` starts with the invalid line
fn describe_syntax_error(text: &str) -> &'static str {
    let line = text.lines().next().unwrap_or_default();
    let is_valid_name = |name: &str| raw_env::parse_str(&format!("{name}=")).is_ok();
    if line.split_once('=').is_some_and(|(name, _)| is_valid_name(name)) {
        "invalid value, please quote or escape spaces, quotes and `\\`"
    } else {
        "not `NAME=value`, or the name has characters other than letters, digits, `_` and `.`"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(content: &[u8]) -> String {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".env");
        std::fs::write(&path, content).unwrap();
        read_file(&path, &HashSet::new()).unwrap_err()
    }

    /// Files with an invalid line, its number, and the beginning of the reason
    #[test]
    fn test_find_problem() {
        let (syntax, value, reference) = ("not `NAME=value`", "invalid value", "invalid `$`");
        for (content, line, reason) in [
            ("APP_NAME=My App", 1, value),
            ("A=1\nB=it's\nC=2\n", 2, value),
            ("B=\"C:\\dir\"", 1, value),
            // spaces at the end of the file
            ("A=1\nB=2 ", 2, value),
            ("export A=1\nexport B=a b\n", 2, value),
            ("A=1\nB=\"it is $5\"\n", 2, reference),
            ("A=1\nB=\"http://$A\"\nC=a b\n", 2, reference),
            ("MY-VAR=3", 1, syntax),
            ("B", 1, syntax),
            ("B: 2", 1, syntax),
            ("B: a=b", 1, syntax),
            ("=2", 1, syntax),
            // comments, blank lines, and values with several lines
            ("# it's\n\n  \nA=1 # it's\nB=a b\n", 5, value),
            ("A=\"x\n# y\n\nz\"\nB=a b\n", 5, value),
            // the first line of the value
            ("A=1\nB='x\ny' z\nC=3\n", 2, value),
            ("A=1\r\nB=a b\r\n", 2, value),
            ("\u{feff}A=中 文\n", 1, value),
            ("A=\"中文\n二\"\nB=中 文\n", 3, value),
        ] {
            let problem = problem(content.as_bytes());
            assert!(problem.starts_with(&format!("line {line}: {reason}")), "{content:?}: {problem}");
        }
        assert_eq!(problem(b"A=1\nB=\xff\n"), "line 2: not valid UTF-8");
        // UTF-16, such as `echo A=1 > .env` of Windows PowerShell
        assert_eq!(problem(b"\xff\xfeA\0=\x001\0"), "line 1: not valid UTF-8");
    }

    #[test]
    fn test_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let reason = read_file(&dir.path().join(".env"), &HashSet::new()).unwrap_err();
        assert!(!reason.is_empty() && !reason.starts_with("line"), "{reason}");
    }
}
