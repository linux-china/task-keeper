//! CMake tasks, executed with stubs of `cmake` and `conan`
#![cfg(unix)]

mod common;

use common::{interrupt, INTERRUPTED, SERVER};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// Like CMake: a failed configuration leaves `CMakeCache.txt` only, and `--build` requires `Makefile`.
const CMAKE: &str = r#"#!/bin/sh
echo "cmake $*" >> "$LOG"
if [ "$1" = "-B" ]; then
  mkdir -p "$2"
  case "$*" in
    *CMAKE_TOOLCHAIN_FILE=*) echo "CMAKE_TOOLCHAIN_FILE:FILEPATH=x" > "$2/CMakeCache.txt" ;;
    *) touch "$2/CMakeCache.txt" ;;
  esac
  [ ! -e broken ] && touch "$2/Makefile"
else
  [ -e "$2/Makefile" ]
fi
"#;

const CONAN: &str = r#"#!/bin/sh
for arg; do
  case "$arg" in
    --output-folder=*) dir="${arg#*=}"; mkdir -p "$dir"; touch "$dir/conan_toolchain.cmake" ;;
  esac
done
"#;

fn create_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("CMakeLists.txt"), "").unwrap();
    std::fs::write(dir.path().join("conanfile.txt"), "").unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for (name, script) in [("cmake", CMAKE), ("conan", CONAN)] {
        std::fs::write(bin.join(name), script).unwrap();
        std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

/// Command to run the task, and executed cmake commands are saved to `cmake.log`.
fn tk(dir: &Path, task: &str) -> Command {
    let log = dir.join("cmake.log");
    std::fs::write(&log, "").unwrap();
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap());
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    command
        .arg(task)
        .current_dir(dir)
        .env("PATH", path)
        .env("LOG", &log)
        .env("HOME", dir)
        .env_remove("TK_TASK_ID")
        .env_remove("CMAKE_BINARY_DIR");
    command
}

fn executed(dir: &Path) -> Vec<String> {
    let commands = std::fs::read_to_string(dir.join("cmake.log")).unwrap();
    commands.lines().map(str::to_string).collect()
}

/// Run the task, and return whether it succeeds and the executed cmake commands.
fn run_tk(dir: &Path, task: &str, binary_dir: Option<&str>) -> (bool, Vec<String>) {
    let mut command = tk(dir, task);
    if let Some(binary_dir) = binary_dir {
        command.env("CMAKE_BINARY_DIR", binary_dir);
    }
    let output = command.output().unwrap();
    (output.status.success(), executed(dir))
}

const CONFIGURE: &str = "cmake -B cmake-build-debug -DCMAKE_BUILD_TYPE=Debug";
const TOOLCHAIN: &str = "-DCMAKE_TOOLCHAIN_FILE=cmake-build-debug/conan_toolchain.cmake";
const BUILD: &str = "cmake --build cmake-build-debug";

#[test]
fn test_build_after_conan_install() {
    let project = create_project();
    let dir = project.path();
    assert!(run_tk(dir, "install", None).0);
    let configure = format!("{} {}", CONFIGURE, TOOLCHAIN);
    assert_eq!(run_tk(dir, "build", None), (true, vec![configure, BUILD.to_string()]));
    // configured already
    assert_eq!(run_tk(dir, "build", None), (true, vec![BUILD.to_string()]));
}

#[test]
fn test_conan_install_after_build() {
    let project = create_project();
    let dir = project.path();
    assert!(run_tk(dir, "build", None).0);
    assert!(run_tk(dir, "install", None).0);
    let configure = format!("{} {} --fresh", CONFIGURE, TOOLCHAIN);
    assert_eq!(run_tk(dir, "build", None), (true, vec![configure, BUILD.to_string()]));
    assert_eq!(run_tk(dir, "build", None), (true, vec![BUILD.to_string()]));
}

#[test]
fn test_build_after_failed_configuration() {
    let project = create_project();
    let dir = project.path();
    std::fs::write(dir.join("broken"), "").unwrap();
    assert_eq!(run_tk(dir, "build", None), (false, vec![CONFIGURE.to_string()]));
    std::fs::remove_file(dir.join("broken")).unwrap();
    assert_eq!(
        run_tk(dir, "build", None),
        (true, vec![CONFIGURE.to_string(), BUILD.to_string()])
    );
}

/// Steps of Gradle, Meson and uv scripts are executed in the same way.
#[test]
fn test_ctrl_c_during_configuration() {
    let project = create_project();
    let dir = project.path();
    std::fs::write(dir.join("bin/cmake"), format!("#!/bin/sh\necho \"cmake $*\" >> \"$LOG\"\n{SERVER}\n")).unwrap();
    let output = interrupt(dir, &mut tk(dir, "build"));
    assert_eq!(executed(dir), [CONFIGURE], "{output:?}");
    assert_eq!(output.status.code(), Some(130), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), INTERRUPTED);
}

#[test]
fn test_cmake_binary_dir() {
    let project = create_project();
    let dir = project.path();
    // the default directory is irrelevant
    std::fs::create_dir(dir.join("cmake-build-debug")).unwrap();
    // the build type is changed by the other task, so configure every time
    for (task, build_type, build) in [
        ("build", "Debug", "cmake --build _build"),
        ("release", "Release", "cmake --build _build --config Release"),
        ("build", "Debug", "cmake --build _build"),
    ] {
        let configure = format!("cmake -B _build -DCMAKE_BUILD_TYPE={}", build_type);
        assert_eq!(
            run_tk(dir, task, Some("_build")),
            (true, vec![configure, build.to_string()])
        );
    }
}

#[test]
fn test_cmake_binary_dir_with_spaces() {
    let project = create_project();
    let dir = project.path();
    let toolchain = "-DCMAKE_TOOLCHAIN_FILE=my build/conan_toolchain.cmake";
    for (task, commands) in [
        ("compile", vec!["cmake -B my build -DCMAKE_BUILD_TYPE=Debug".to_string()]),
        ("install", vec![]),
        (
            "build",
            vec![
                format!("cmake -B my build -DCMAKE_BUILD_TYPE=Debug {} --fresh", toolchain),
                "cmake --build my build".to_string(),
            ],
        ),
        ("clean", vec!["cmake --build my build --target clean".to_string()]),
    ] {
        assert_eq!(run_tk(dir, task, Some("my build")), (true, commands), "{}", task);
        // it's a single argument
        assert!(dir.join("my build/Makefile").exists() && !dir.join("my").exists(), "{}", task);
    }
    assert!(dir.join("my build/conan_toolchain.cmake").exists());
}

#[test]
fn test_empty_cmake_binary_dir() {
    let project = create_project();
    let dir = project.path();
    let commands = vec![CONFIGURE.to_string(), BUILD.to_string()];
    assert_eq!(run_tk(dir, "build", Some("")), (true, commands));
    // configured already, and the directory is not shared with `release`
    assert_eq!(run_tk(dir, "build", Some("")), (true, vec![BUILD.to_string()]));
}

/// `~` is not expanded in `.env` or quotes, and it must not be a directory of the project.
#[test]
fn test_cmake_binary_dir_in_home() {
    let project = create_project();
    let dir = project.path();
    assert!(run_tk(dir, "build", Some("~/my build")).0);
    assert!(dir.join("my build/Makefile").exists() && !dir.join("~").exists());
}
