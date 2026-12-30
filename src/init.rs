//! Create task files by `tk --init`

use crate::runners::justfile;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;

struct TaskFile {
    name: &'static str,
    content: &'static str,
    executable: bool,
}

const fn file(name: &'static str, content: &'static str) -> TaskFile {
    TaskFile { name, content, executable: false }
}

const fn script(name: &'static str, content: &'static str) -> TaskFile {
    TaskFile { name, content, executable: true }
}

/// Files to create for the runner. It's empty if the runner is not supported.
fn task_files(runner: &str) -> Vec<TaskFile> {
    match runner {
        "shell" => vec![script("task.sh", include_str!("./templates/task.sh"))],
        "make" => vec![file("Makefile", include_str!("./templates/Makefile"))],
        "just" => vec![script("justfile", justfile::template())],
        "jbang" => vec![file("jbang-catalog.json", include_str!("./templates/jbang-catalog.json"))],
        "vscode" => vec![file(".vscode/tasks.json", include_str!("./templates/tasks.json"))],
        "pipenv" => vec![file("Pipfile", include_str!("./templates/Pipfile"))],
        "deno" => vec![
            file("deno.json", include_str!("./templates/deno.json")),
            file("import_map.json", include_str!("./templates/import_map.json")),
        ],
        "argc" => vec![script("Argcfile.sh", include_str!("./templates/Argcfile.sh"))],
        "nur" => vec![file("nurfile", include_str!("./templates/nurfile"))],
        _ => vec![],
    }
}

/// Create task files of the runner in the current directory, and return their names, such as
/// `deno.json and import_map.json`. Existing files are never changed: it fails, and no file is created.
pub fn create_task_files(runner: &str) -> Result<String, String> {
    let files = task_files(runner);
    if files.is_empty() {
        return Err(format!("creating task file for {} is not supported", runner));
    }
    // check all files first, otherwise some of them are created before the failure
    let existing_names: Vec<&str> =
        files.iter().map(|file| file.name).filter(|name| exists(Path::new(name))).collect();
    if !existing_names.is_empty() {
        let verb = if existing_names.len() == 1 { "exists" } else { "exist" };
        return Err(format!("{} already {}", existing_names.join(" and "), verb));
    }
    for file in &files {
        create_file(file).map_err(|err| format!("failed to create {}: {}", file.name, err))?;
    }
    Ok(files.iter().map(|file| file.name).collect::<Vec<_>>().join(" and "))
}

/// Unlike `Path::exists`, it's true for broken symbolic links too, which `create_new` refuses.
fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Create the file and its directory. It fails if the file exists, even if it was created just now by others.
fn create_file(file: &TaskFile) -> io::Result<()> {
    let path = Path::new(file.name);
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if file.executable {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o755);
    }
    let result = options.open(path)?.write_all(file.content.as_bytes());
    if result.is_err() {
        // incomplete, such as no space left, and it would be refused as an existing file next time
        let _ = std::fs::remove_file(path);
    }
    result
}
