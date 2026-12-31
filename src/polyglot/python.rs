use crate::polyglot::PATH_SEPARATOR;
use crate::polyglot::sdk::{find_installed, find_mismatch, get_command_version, read_version_file, warn_not_found};
use std::env;
use std::path::Path;
use std::path::PathBuf;

pub fn is_available() -> bool {
    env::current_dir()
        .map(|dir| dir.join(".python-version").exists())
        .unwrap_or(false)
}

pub fn get_default_version() -> Option<String> {
    read_version_file(".python-version")
}

pub fn find_sdk_home() -> Option<PathBuf> {
    if let Some(python_version) = get_default_version() {
        #[cfg(windows)]
        let home_dir = dirs_sys::known_folder_profile().unwrap();
        #[cfg(not(windows))]
        let home_dir = dirs_sys::home_dir().unwrap();
        // find python from uv
        if let Some(python_versions_dir) = uv_python_dir(&home_dir) {
            let installed = find_installed(&python_versions_dir, &python_version, uv_version);
            if let Some(path) = installed.into_iter().next() {
                return Some(path);
            }
        }
        // find python from pyenv, or pyenv-win on Windows
        let pyenv_root = if cfg!(windows) {
            home_dir.join(".pyenv").join("pyenv-win")
        } else {
            home_dir.join(".pyenv")
        };
        let pyenv_versions_dir = pyenv_root.join("versions");
        // it could be the name of a virtualenv, such as `3.11.9/envs/demo`
        let python_home = pyenv_versions_dir.join(&python_version);
        if python_home.exists() {
            return Some(python_home);
        }
        return find_installed(&pyenv_versions_dir, &python_version, |name| Some(name.to_owned()))
            .into_iter()
            .next();
    }
    None
}

/// Version in a directory name of uv: `3.13.2` for `cpython-3.13.2-linux-x86_64-gnu`
fn uv_version(name: &str) -> Option<String> {
    name.strip_prefix("cpython-")?.split('-').next().map(str::to_owned)
}

/// uv's managed Python install directory: `%APPDATA%\uv\python` on Windows, `~/.local/share/uv/python` elsewhere
fn uv_python_dir(home_dir: &Path) -> Option<PathBuf> {
    if let Ok(dir) = env::var("UV_PYTHON_INSTALL_DIR") {
        return Some(PathBuf::from(dir));
    }
    if cfg!(windows) {
        dirs::data_dir().map(|dir| dir.join("uv").join("python"))
    } else {
        Some(home_dir.join(".local").join("share").join("uv").join("python"))
    }
}

/// Whether the project has a virtual environment, whose Python is used instead of the one in `.python-version`
fn has_venv() -> bool {
    env::current_dir()
        .map(|dir| dir.join("venv").exists() || dir.join(".venv").exists())
        .unwrap_or(false)
}

pub fn init_env() {
    if has_venv() {
        return;
    }
    if let Some(python_home) = find_sdk_home() {
        reset_python_home(&python_home);
    } else if let Some(python_version) = get_default_version() {
        warn_not_found("Python", &python_version, get_system_version());
    }
}

/// Tell why Python is not the required one, in the same cases as `init_env` warns.
pub fn find_problem() -> Option<String> {
    let python_version = get_default_version()?;
    if has_venv() || find_sdk_home().is_some() {
        return None;
    }
    find_mismatch("Python", &python_version, get_system_version())
        .map(|problem| format!("{} (required by .python-version)", problem))
}

/// Version of Python in PATH
fn get_system_version() -> Option<String> {
    // `python3` could be a stub of Microsoft Store on Windows
    let command_name = if cfg!(windows) { "python" } else { "python3" };
    get_command_version(command_name, "--version", "Python ")
}

fn reset_python_home(python_home_path: &PathBuf) {
    if let Ok(path) = env::var("PATH") {
        // Windows: python.exe lives in the home dir itself, tools in `Scripts`
        let bin_paths = if cfg!(windows) {
            vec![python_home_path.clone(), python_home_path.join("Scripts")]
        } else {
            vec![python_home_path.join("bin")]
        };
        let mut new_path = path;
        for bin_path in bin_paths {
            new_path = format!("{}{}{}", bin_path.to_string_lossy(), PATH_SEPARATOR, new_path);
        }
        unsafe {
            env::set_var("PATH", new_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_init_env() {
        init_env();
        println!("PATH: {}", env::var("PATH").unwrap());
    }

    #[test]
    fn test_find_uv_python() {
        let dir = tempfile::tempdir().unwrap();
        for version in ["3.11.9", "3.11.10", "3.13", "3.13.2", "3.13.2+freethreaded", "3.15.0a2"] {
            let name = format!("cpython-{}-linux-x86_64-gnu", version);
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        let find = |required: &str| {
            let path = find_installed(dir.path(), required, uv_version).into_iter().next()?;
            uv_version(path.file_name()?.to_str()?)
        };
        assert_eq!(find("3.11").as_deref(), Some("3.11.10"));
        assert_eq!(find("3.11.1"), None);
        assert_eq!(find("3.13").as_deref(), Some("3.13.2"));
        assert_eq!(find("3").as_deref(), Some("3.13.2"));
        assert_eq!(find("3.15").as_deref(), Some("3.15.0a2"));
    }
}
