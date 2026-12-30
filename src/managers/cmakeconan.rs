use crate::command_utils::{quote_path, run_command_line, run_command_line_with_args, CommandOutput};
use crate::common::find_file;
use crate::errors::KeeperError;
use error_stack::{IntoReport, Report};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use which::which;

const DEBUG_DIR: &str = "cmake-build-debug";
const RELEASE_DIR: &str = "cmake-build-release";
const BINARY_DIR_VAR: &str = "CMAKE_BINARY_DIR";

/// The file by which the project is detected
pub fn find_project_file() -> Option<&'static str> {
    find_file(&["CMakeLists.txt", "conanfile.txt"])
}

pub fn is_available() -> bool {
    find_project_file().is_some()
}

pub fn is_command_available() -> bool {
    which("cmake").is_ok()
}

pub fn get_task_command_map() -> HashMap<String, String> {
    get_task_command_map_of(
        Path::new("."),
        &get_build_dir(DEBUG_DIR),
        &get_build_dir(RELEASE_DIR),
    )
}

fn get_task_command_map_of(
    dir: &Path,
    cmake_binary_dir: &str,
    release_binary_dir: &str,
) -> HashMap<String, String> {
    let mut task_command_map = HashMap::new();
    task_command_map.insert(
        "compile".to_string(),
        get_configure_command(dir, cmake_binary_dir, "Debug"),
    );
    let cmake_binary_dir = quote_path(cmake_binary_dir);
    let release_binary_dir = quote_path(release_binary_dir);
    task_command_map.insert(
        "build".to_string(),
        format!("cmake --build {}", cmake_binary_dir),
    );
    task_command_map.insert(
        "release".to_string(),
        // `--config` is for multi-config generators, such as Visual Studio and Xcode,
        // which ignore `CMAKE_BUILD_TYPE`
        format!("cmake --build {} --config Release", release_binary_dir),
    );
    task_command_map.insert(
        "test".to_string(),
        // multi-config generators don't run any test without `-C`, and others ignore it
        format!("ctest --test-dir {} -C Debug", cmake_binary_dir),
    );
    task_command_map.insert(
        "clean".to_string(),
        format!("cmake --build {} --target clean", cmake_binary_dir),
    );
    if has_conanfile(dir) {
        task_command_map.insert("install".to_string(), get_conan_install_command(&cmake_binary_dir, "Debug"));
        task_command_map.insert("deps".to_string(), "conan graph info .".to_string());
    }
    task_command_map
}

pub fn run_task(
    task: &str,
    args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let task_command_map = get_task_command_map();
    let Some(command_line) = task_command_map.get(task) else {
        return Err(KeeperError::ManagerTaskNotFound(
            task.to_owned(),
            "cmake".to_string()
        ).into_report());
    };
    let project_dir = Path::new(".");
    // if a step fails, the caller reports the failure and its exit code
    let prepared = match task {
        "build" => configure_debug(project_dir, verbose)?,
        // `ctest` doesn't build the tests
        "test" => configure_debug(project_dir, verbose)?
            .and_then(|| run_command_line(&task_command_map["build"], verbose))?,
        "release" => configure_release(project_dir, verbose)?,
        "clean" => {
            let build_dir = get_build_dir(DEBUG_DIR);
            if !is_configured(&project_dir.join(&build_dir)) {
                println!("[tk] nothing to clean: {} is not configured", build_dir);
                return Ok(CommandOutput::default());
            }
            CommandOutput::default()
        }
        _ => CommandOutput::default(),
    };
    prepared.and_then(|| run_command_line_with_args(command_line, args, verbose))
}

/// Build type is chosen when configuring, and the directory given by `CMAKE_BINARY_DIR` is shared by Debug and Release,
/// so always configure it.
fn configure_debug(dir: &Path, verbose: bool) -> Result<CommandOutput, Report<KeeperError>> {
    let build_dir = get_build_dir(DEBUG_DIR);
    if get_custom_build_dir().is_some()
        || !is_configured(&dir.join(&build_dir))
        || find_new_toolchain(dir, &build_dir, "Debug").is_some()
    {
        return run_command_line(&get_configure_command(dir, &build_dir, "Debug"), verbose);
    }
    Ok(CommandOutput::default())
}

/// `tk install` is for Debug, so dependencies of Release are installed here. Without Conan, they may be found by CMake.
fn configure_release(dir: &Path, verbose: bool) -> Result<CommandOutput, Report<KeeperError>> {
    let build_dir = get_build_dir(RELEASE_DIR);
    let mut installed = CommandOutput::default();
    if needs_conan_install(dir, &build_dir, "Release") && which("conan").is_ok() {
        let install = get_conan_install_command(&quote_path(&build_dir), "Release");
        installed = run_command_line(&format!("{} --build=missing", install), verbose)?;
    }
    // the toolchain file is found after the installation
    installed.and_then(|| run_command_line(&get_configure_command(dir, &build_dir, "Release"), verbose))
}

fn has_conanfile(dir: &Path) -> bool {
    dir.join("conanfile.txt").exists() || dir.join("conanfile.py").exists()
}

fn get_conan_install_command(quoted_build_dir: &str, build_type: &str) -> String {
    format!("conan install . -s build_type={} --output-folder={}", build_type, quoted_build_dir)
}

/// Check whether dependencies of the build type are missing in the build directory, or older than `conanfile.txt`.
/// If the user configured it with another toolchain file, dependencies are up to the user.
fn needs_conan_install(dir: &Path, build_dir: &str, build_type: &str) -> bool {
    if !has_conanfile(dir) {
        return false;
    }
    if let Some(cached) = get_cached_toolchain(dir, build_dir) {
        let generated = ["Debug", "Release"].map(|build_type| get_conan_toolchains(build_dir, build_type));
        if !is_any_of(&cached, dir, &generated.concat()) {
            return false;
        }
    }
    let Some(toolchain) = find_conan_toolchain(dir, build_dir, build_type) else {
        return true;
    };
    let toolchain = dir.join(toolchain);
    // The toolchain file in a shared directory may be generated for the other build type only. The presets have
    // `"CMAKE_BUILD_TYPE": "Release"`, or `"configuration": "Release"` for multi-config generators.
    let presets = std::fs::read_to_string(toolchain.with_file_name("CMakePresets.json")).unwrap_or_default();
    if !presets.contains(&format!("\"{}\"", build_type)) {
        return true;
    }
    let modified = |path: &Path| path.metadata().and_then(|metadata| metadata.modified()).ok();
    let installed_at = modified(&toolchain);
    ["conanfile.txt", "conanfile.py", "conan.lock"]
        .iter()
        .any(|file| modified(&dir.join(file)) > installed_at)
}

fn get_build_dir(default_dir: &str) -> String {
    get_custom_build_dir().unwrap_or_else(|| default_dir.to_string())
}

/// The directory given by `CMAKE_BINARY_DIR`. An empty value is the same as unset.
fn get_custom_build_dir() -> Option<String> {
    let build_dir = std::env::var(BINARY_DIR_VAR).ok().filter(|dir| !dir.trim().is_empty())?;
    Some(expand_home(build_dir, dirs::home_dir()))
}

/// `~/` is not expanded by shells in quotes or `.env`, and CMake would create a directory named `~`.
fn expand_home(path: String, home: Option<PathBuf>) -> String {
    match (path.strip_prefix("~/"), home.as_deref().and_then(Path::to_str)) {
        (Some(child), Some(home)) => format!("{}/{}", home, child),
        _ => path,
    }
}

fn get_configure_command(dir: &Path, build_dir: &str, build_type: &str) -> String {
    let mut command = format!("cmake -B {} -DCMAKE_BUILD_TYPE={}", quote_path(build_dir), build_type);
    if let Some(toolchain) = find_new_toolchain(dir, build_dir, build_type) {
        command.push_str(&format!(" -DCMAKE_TOOLCHAIN_FILE={}", quote_path(&toolchain)));
        // CMake only reads the toolchain file when configuring for the first time
        if dir.join(build_dir).join("CMakeCache.txt").exists() {
            command.push_str(" --fresh");
        }
    }
    command
}

/// Find the toolchain file generated by `conan install`, unless the build directory already has one,
/// which is remembered by CMake and may be chosen by the user.
fn find_new_toolchain(dir: &Path, build_dir: &str, build_type: &str) -> Option<String> {
    if let Some(cached) = get_cached_toolchain(dir, build_dir) {
        // `cmake_layout` has one for each build type, and a shared directory may be configured with that of the other
        let other_type = if build_type == "Debug" { "Release" } else { "Debug" };
        if is_any_of(&cached, dir, &get_conan_toolchains(build_dir, build_type))
            || !is_any_of(&cached, dir, &get_conan_toolchains(build_dir, other_type))
        {
            return None;
        }
    }
    find_conan_toolchain(dir, build_dir, build_type)
}

fn find_conan_toolchain(dir: &Path, build_dir: &str, build_type: &str) -> Option<String> {
    get_conan_toolchains(build_dir, build_type)
        .into_iter()
        .find(|toolchain| dir.join(toolchain).exists())
}

/// Paths of the toolchain file, which depend on the layout in `conanfile.txt`
fn get_conan_toolchains(build_dir: &str, build_type: &str) -> [String; 3] {
    [
        format!("{}/conan_toolchain.cmake", build_dir),
        // `cmake_layout` of Conan, for single-config and multi-config generators
        format!("{}/build/{}/generators/conan_toolchain.cmake", build_dir, build_type),
        format!("{}/build/generators/conan_toolchain.cmake", build_dir),
    ]
}

/// The toolchain file which the build directory is configured with
fn get_cached_toolchain(dir: &Path, build_dir: &str) -> Option<PathBuf> {
    let cache = std::fs::read(dir.join(build_dir).join("CMakeCache.txt")).ok()?;
    String::from_utf8_lossy(&cache)
        .lines()
        .find_map(|line| line.strip_prefix("CMAKE_TOOLCHAIN_FILE:")?.split_once('='))
        .map(|(_, toolchain)| dir.join(toolchain))
}

/// Compare existing files, because the path saved by CMake is absolute.
fn is_any_of(file: &Path, dir: &Path, candidates: &[String]) -> bool {
    file.canonicalize().map_or(false, |file| {
        candidates
            .iter()
            .any(|candidate| dir.join(candidate).canonicalize().map_or(false, |candidate| candidate == file))
    })
}

/// The directory may be created by `conan install`, and a failed configuration leaves `CMakeCache.txt`,
/// so look for the files generated at the end. `cmake_install.cmake` is generated by all generators, unless
/// `CMAKE_SKIP_INSTALL_RULES` is set.
fn is_configured(build_dir: &Path) -> bool {
    std::fs::read_dir(build_dir).map_or(false, |entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name == "cmake_install.cmake"
                || name == "Makefile"
                || name == "build.ninja"
                || [".sln", ".slnx", ".xcodeproj"].iter().any(|ext| name.ends_with(ext))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conan_tasks_depend_on_conanfile() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("CMakeLists.txt"), "").unwrap();
        let commands = get_task_command_map_of(dir.path(), "debug", "release");
        assert!(!commands.contains_key("install"));
        assert!(!commands.contains_key("deps"));
        assert_eq!(commands["build"], "cmake --build debug");
        assert_eq!(commands["release"], "cmake --build release --config Release");
        assert_eq!(commands["test"], "ctest --test-dir debug -C Debug");
        for file in ["conanfile.txt", "conanfile.py"] {
            let conan_file = dir.path().join(file);
            std::fs::write(&conan_file, "").unwrap();
            let commands = get_task_command_map_of(dir.path(), "debug", "release");
            assert_eq!(
                commands["install"],
                "conan install . -s build_type=Debug --output-folder=debug"
            );
            assert_eq!(commands["deps"], "conan graph info .");
            std::fs::remove_file(&conan_file).unwrap();
        }
    }

    #[test]
    fn test_expand_home() {
        for (path, expected) in [("~/out", "/home/me/out"), ("~", "~"), ("~me/out", "~me/out"), ("a/~/b", "a/~/b")] {
            assert_eq!(expand_home(path.to_string(), Some("/home/me".into())), expected);
        }
        assert_eq!(expand_home("~/out".to_string(), None), "~/out");
    }

    #[test]
    fn test_is_configured() {
        let dir = tempfile::tempdir().unwrap();
        let build_dir = dir.path().join("debug");
        assert!(!is_configured(&build_dir));
        // left by `conan install` and a failed configuration
        std::fs::create_dir_all(build_dir.join("CMakeFiles")).unwrap();
        std::fs::write(build_dir.join("conan_toolchain.cmake"), "").unwrap();
        std::fs::write(build_dir.join("CMakeCache.txt"), "").unwrap();
        assert!(!is_configured(&build_dir));
        for file in ["cmake_install.cmake", "Makefile", "build.ninja", "app.sln", "app.slnx", "app.xcodeproj"] {
            std::fs::write(build_dir.join(file), "").unwrap();
            assert!(is_configured(&build_dir), "{}", file);
            std::fs::remove_file(build_dir.join(file)).unwrap();
        }
    }

    #[test]
    fn test_needs_conan_install() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        assert!(!needs_conan_install(dir, "out", "Release"));
        std::fs::write(dir.join("conanfile.py"), "").unwrap();
        assert!(needs_conan_install(dir, "out", "Release"));
        std::fs::create_dir(dir.join("out")).unwrap();
        std::fs::write(dir.join("out/conan_toolchain.cmake"), "").unwrap();
        // generated by Conan 2.36 for single-config and multi-config generators
        for (presets, expected) in [
            (r#"{"name": "conan-debug", "cacheVariables": {"CMAKE_BUILD_TYPE": "Debug"}}"#, true),
            (r#"{"name": "conan-release", "cacheVariables": {"CMAKE_BUILD_TYPE": "Release"}}"#, false),
            (r#"[{"configuration": "Debug"}]"#, true),
            (r#"[{"configuration": "Debug"}, {"configuration": "Release"}]"#, false),
            (r#"{"CMAKE_BUILD_TYPE": "RelWithDebInfo"}"#, true),
        ] {
            std::fs::write(dir.join("out/CMakePresets.json"), presets).unwrap();
            assert_eq!(needs_conan_install(dir, "out", "Release"), expected, "{}", presets);
        }
    }

    #[test]
    fn test_configure_with_conan_toolchain() {
        for (build_type, toolchain) in [
            ("Debug", "out/conan_toolchain.cmake"),
            ("Debug", "out/build/Debug/generators/conan_toolchain.cmake"),
            ("Release", "out/build/Release/generators/conan_toolchain.cmake"),
            ("Release", "out/build/generators/conan_toolchain.cmake"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let dir = dir.path();
            let configure = format!("cmake -B out -DCMAKE_BUILD_TYPE={}", build_type);
            assert_eq!(get_configure_command(dir, "out", build_type), configure);
            std::fs::create_dir_all(dir.join(toolchain).parent().unwrap()).unwrap();
            std::fs::write(dir.join(toolchain), "").unwrap();
            let with_toolchain = format!("{} -DCMAKE_TOOLCHAIN_FILE={}", configure, toolchain);
            assert_eq!(get_configure_command(dir, "out", build_type), with_toolchain);
            // configured without the toolchain file
            let cache = dir.join("out/CMakeCache.txt");
            std::fs::write(&cache, "CMAKE_BUILD_TYPE:STRING=Debug\n").unwrap();
            assert_eq!(
                get_configure_command(dir, "out", build_type),
                format!("{} --fresh", with_toolchain)
            );
            // the toolchain file in the cache is kept
            std::fs::write(&cache, "CMAKE_TOOLCHAIN_FILE:FILEPATH=/my.cmake\n").unwrap();
            assert_eq!(get_configure_command(dir, "out", build_type), configure);
        }
    }
}
