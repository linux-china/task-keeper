//! Load `.env` files for tk and sq

use dotenvx_rs::common::{find_env_file_path, get_profile_name_from_env};
use dotenvx_rs::{dotenvx, raw_env};
use std::cell::Cell;
use std::collections::HashSet;
use std::env;
use std::fs::File;
use std::path::Path;

/// Load `.env`, `other_files` in the current directory, and `.env.{profile}`. A file overrides the
/// ones before it, but variables of the process, such as `PORT=9000 tk start`, are never overridden.
///
/// `.env` and `.env.{profile}` are searched from the current directory to the root directory.
/// The profile is given by `NODE_ENV`, `APP_ENV`, `SPRING_PROFILES_ACTIVE` etc. of the process, or
/// of the files loaded before.
pub fn load_env(other_files: &[&str]) {
    // the current directory may have been deleted
    let Ok(current_dir) = env::current_dir() else {
        return;
    };
    // `.env` may set another variable for the profile, such as `NODE_ENV` for `APP_ENV=test tk start`
    let process_profile = get_profile_name_from_env();
    let mut loaded = HashSet::new();
    if let Some(path) = find_env_file_path(&current_dir, ".env") {
        load_file(&path, &mut loaded);
    }
    for name in other_files {
        load_file(&current_dir.join(name), &mut loaded);
    }
    if let Some(profile) = process_profile.or_else(get_profile_name_from_env)
        && let Some(path) = find_env_file_path(&current_dir, &format!(".env.{}", profile))
    {
        load_file(&path, &mut loaded);
    }
}

/// Set variables of the file, unless they are set by the process. `loaded` has names of the
/// variables set by files. Nothing is set if the file is invalid.
fn load_file(path: &Path, loaded: &mut HashSet<String>) {
    for (name, value) in read_file(path, loaded).unwrap_or_default() {
        if loaded.contains(&name) || env::var_os(&name).is_none() {
            unsafe {
                env::set_var(&name, value);
            }
            loaded.insert(name);
        }
    }
}

/// `${HOST}` is the variable of the process, then the one above in the same file, and then the one of
/// the files loaded before. dotenvx-rs can't tell the first from the last, because both of them are
/// in the environment, so it only decrypts values here.
fn read_file(path: &Path, loaded: &HashSet<String>) -> Option<Vec<(String, String)>> {
    let decrypted = dotenvx::from_path_iter(path).ok()?;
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
    raw_env::parse_expanded(File::open(path).ok()?, lookup, decrypted_value).ok()
}
