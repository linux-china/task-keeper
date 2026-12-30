//! CMake tasks, executed with stubs of `cmake`, `ctest` and `conan`
#![cfg(unix)]

mod common;

use common::{interrupt, INTERRUPTED, SERVER};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime};

/// Like CMake: a failed configuration leaves `CMakeCache.txt` only, and `--build` requires `Makefile`.
const CMAKE: &str = r#"#!/bin/sh
echo "cmake $*" >> "$LOG"
if [ "$1" = "-B" ]; then
  mkdir -p "$2"
  case "$*" in
    *CMAKE_TOOLCHAIN_FILE=*)
      toolchain="${*#*CMAKE_TOOLCHAIN_FILE=}"
      echo "CMAKE_TOOLCHAIN_FILE:FILEPATH=$PWD/${toolchain% --fresh}" > "$2/CMakeCache.txt" ;;
    *) touch "$2/CMakeCache.txt" ;;
  esac
  [ ! -e broken ] && touch "$2/Makefile"
else
  [ -e "$2/Makefile" ]
fi
"#;

/// Like CTest: tests must be built.
const CTEST: &str = r#"#!/bin/sh
echo "ctest $*" >> "$LOG"
[ -e "$2/Makefile" ]
"#;

/// Like Conan: `cmake_layout` has a directory for each build type, and the presets are for the last one.
const CONAN: &str = r#"#!/bin/sh
echo "conan $*" >> "$LOG"
[ -e conan-broken ] && exit 6
for arg; do
  case "$arg" in
    build_type=*) build_type="${arg#*=}" ;;
    --output-folder=*) dir="${arg#*=}" ;;
  esac
done
grep -q cmake_layout conanfile.txt && dir="$dir/build/$build_type/generators"
mkdir -p "$dir"
echo "{\"CMAKE_BUILD_TYPE\": \"$build_type\"}" > "$dir/CMakePresets.json"
touch "$dir/conan_toolchain.cmake"
"#;

fn create_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("CMakeLists.txt"), "").unwrap();
    std::fs::write(dir.path().join("conanfile.txt"), "").unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for (name, script) in [("cmake", CMAKE), ("ctest", CTEST), ("conan", CONAN)] {
        std::fs::write(bin.join(name), script).unwrap();
        std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

/// Command to run the task, and executed commands are saved to `commands.log`.
fn tk(dir: &Path, task: &str) -> Command {
    let log = dir.join("commands.log");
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
    let commands = std::fs::read_to_string(dir.join("commands.log")).unwrap();
    commands.lines().map(str::to_string).collect()
}

/// Run the task, and return whether it succeeds and the executed commands.
fn run_tk(dir: &Path, task: &str, binary_dir: Option<&str>) -> (bool, Vec<String>) {
    let mut command = tk(dir, task);
    if let Some(binary_dir) = binary_dir {
        command.env("CMAKE_BINARY_DIR", binary_dir);
    }
    let output = command.output().unwrap();
    (output.status.success(), executed(dir))
}

fn commands(commands: &[&str]) -> Vec<String> {
    commands.iter().map(|command| command.to_string()).collect()
}

const CONFIGURE: &str = "cmake -B cmake-build-debug -DCMAKE_BUILD_TYPE=Debug";
const TOOLCHAIN: &str = "-DCMAKE_TOOLCHAIN_FILE=cmake-build-debug/conan_toolchain.cmake";
const BUILD: &str = "cmake --build cmake-build-debug";
const TEST: &str = "ctest --test-dir cmake-build-debug -C Debug";
const INSTALL_RELEASE: &str =
    "conan install . -s build_type=Release --output-folder=cmake-build-release --build=missing";
const CONFIGURE_RELEASE: &str = "cmake -B cmake-build-release -DCMAKE_BUILD_TYPE=Release";
const BUILD_RELEASE: &str = "cmake --build cmake-build-release --config Release";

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

/// `tk install` is for Debug only.
#[test]
fn test_release_installs_dependencies() {
    let project = create_project();
    let dir = project.path();
    assert!(run_tk(dir, "install", None).0);
    let toolchain = "cmake-build-release/conan_toolchain.cmake";
    let configure = format!("{CONFIGURE_RELEASE} -DCMAKE_TOOLCHAIN_FILE={toolchain}");
    // a failed installation is not ignored
    std::fs::write(dir.join("conan-broken"), "").unwrap();
    assert_eq!(run_tk(dir, "release", None), (false, commands(&[INSTALL_RELEASE])));
    std::fs::remove_file(dir.join("conan-broken")).unwrap();
    assert_eq!(
        run_tk(dir, "release", None),
        (true, commands(&[INSTALL_RELEASE, &configure, BUILD_RELEASE]))
    );
    assert_eq!(run_tk(dir, "release", None), (true, commands(&[CONFIGURE_RELEASE, BUILD_RELEASE])));
    // conanfile.txt is modified after the installation
    let installed = std::fs::File::options().write(true).open(dir.join(toolchain)).unwrap();
    installed.set_modified(SystemTime::now() - Duration::from_secs(60)).unwrap();
    assert_eq!(
        run_tk(dir, "release", None),
        (true, commands(&[INSTALL_RELEASE, CONFIGURE_RELEASE, BUILD_RELEASE]))
    );
    assert_eq!(run_tk(dir, "release", None), (true, commands(&[CONFIGURE_RELEASE, BUILD_RELEASE])));
}

/// Conan is not required: dependencies may be installed in another way.
#[test]
fn test_release_without_conan() {
    let release = commands(&[CONFIGURE_RELEASE, BUILD_RELEASE]);
    let project = create_project();
    let dir = project.path();
    std::fs::remove_file(dir.join("bin/conan")).unwrap();
    let mut command = tk(dir, "release");
    command.env("PATH", format!("{}:/usr/bin:/bin", dir.join("bin").display()));
    assert!(command.output().unwrap().status.success());
    assert_eq!(executed(dir), release);

    let project = create_project();
    let dir = project.path();
    std::fs::remove_file(dir.join("conanfile.txt")).unwrap();
    assert_eq!(run_tk(dir, "release", None), (true, release.clone()));

    // configured by the user with another toolchain file
    let project = create_project();
    let dir = project.path();
    std::fs::create_dir(dir.join("cmake-build-release")).unwrap();
    std::fs::write(dir.join("my.cmake"), "").unwrap();
    let cache = format!("CMAKE_TOOLCHAIN_FILE:FILEPATH={}/my.cmake\n", dir.display());
    std::fs::write(dir.join("cmake-build-release/CMakeCache.txt"), cache).unwrap();
    assert_eq!(run_tk(dir, "release", None), (true, release));
}

/// The directory has the toolchain file for Debug, but no dependencies of Release.
#[test]
fn test_release_in_shared_directory() {
    let install = "conan install . -s build_type=Release --output-folder=_build --build=missing";
    let configure = |build_type: &str| format!("cmake -B _build -DCMAKE_BUILD_TYPE={build_type}");
    let build = "cmake --build _build";
    let release = "cmake --build _build --config Release";
    for layout in [false, true] {
        let project = create_project();
        let dir = project.path();
        let toolchain = |build_type: &str| match layout {
            true => format!(" -DCMAKE_TOOLCHAIN_FILE=_build/build/{build_type}/generators/conan_toolchain.cmake"),
            false => " -DCMAKE_TOOLCHAIN_FILE=_build/conan_toolchain.cmake".to_string(),
        };
        // the toolchain file in the cache is for the other build type
        let switch = |build_type: &str| match layout {
            true => format!("{}{} --fresh", configure(build_type), toolchain(build_type)),
            false => configure(build_type),
        };
        if layout {
            std::fs::write(dir.join("conanfile.txt"), "[layout]\ncmake_layout\n").unwrap();
        }
        assert!(run_tk(dir, "install", Some("_build")).0);
        let debug = configure("Debug") + &toolchain("Debug");
        for (task, expected) in [
            ("build", commands(&[&debug, build])),
            ("release", commands(&[install, &switch("Release"), release])),
            ("release", commands(&[&configure("Release"), release])),
            ("build", commands(&[&switch("Debug"), build])),
            ("release", commands(&[&switch("Release"), release])),
        ] {
            assert_eq!(run_tk(dir, task, Some("_build")), (true, expected), "{task}, layout: {layout}");
        }
    }
}

#[test]
fn test_ctest() {
    let project = create_project();
    let dir = project.path();
    // configured and built first, and arguments are for `ctest`
    let mut command = tk(dir, "test");
    assert!(command.args(["-R", "my test"]).output().unwrap().status.success());
    assert_eq!(executed(dir), [CONFIGURE, BUILD, &format!("{TEST} -R my test")]);
    assert_eq!(run_tk(dir, "test", None), (true, commands(&[BUILD, TEST])));
    // tests are not executed if the build fails
    std::fs::write(dir.join("bin/cmake"), "#!/bin/sh\necho \"cmake $*\" >> \"$LOG\"\nexit 1\n").unwrap();
    assert_eq!(run_tk(dir, "test", None), (false, commands(&[BUILD])));
}

#[test]
fn test_clean_without_configuration() {
    let project = create_project();
    let dir = project.path();
    let output = tk(dir, "clean").output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("nothing to clean: cmake-build-debug is not configured"), "{stdout}");
    assert_eq!(executed(dir), [""; 0]);
    // only has files of Conan
    assert!(run_tk(dir, "install", None).0);
    assert_eq!(run_tk(dir, "clean", None), (true, vec![]));
    assert!(dir.join("cmake-build-debug/conan_toolchain.cmake").exists());
    assert!(run_tk(dir, "build", None).0);
    assert_eq!(run_tk(dir, "clean", None), (true, commands(&[&format!("{BUILD} --target clean")])));
}

#[test]
fn test_cmake_binary_dir() {
    let project = create_project();
    let dir = project.path();
    std::fs::remove_file(dir.join("conanfile.txt")).unwrap();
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
        (
            "install",
            vec!["conan install . -s build_type=Debug --output-folder=my build".to_string()],
        ),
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
