use crate::command_utils::{capture_task_list, run_command, CommandOutput};
use crate::common::find_file_ignore_case;
use crate::errors::KeeperError;
use crate::models::Task;
use crate::task;
use error_stack::Report;
use which::which;

/// File names supported by gulp-cli 3.1, in its order of precedence. Their case is ignored.
const TASK_FILES: &[&str] = &[
    "gulpfile.js",
    "gulpfile.babel.js", "gulpfile.babel.jsx", "gulpfile.babel.ts", "gulpfile.babel.tsx",
    "gulpfile.esbuild.js", "gulpfile.esbuild.jsx", "gulpfile.esbuild.ts", "gulpfile.esbuild.tsx",
    "gulpfile.cjs", "gulpfile.coffee", "gulpfile.coffee.md", "gulpfile.esm.js", "gulpfile.jsx",
    "gulpfile.litcoffee", "gulpfile.mdx", "gulpfile.mjs",
    "gulpfile.sucrase.js", "gulpfile.sucrase.jsx", "gulpfile.sucrase.ts", "gulpfile.sucrase.tsx",
    "gulpfile.swc.js", "gulpfile.swc.jsx", "gulpfile.swc.ts", "gulpfile.swc.tsx",
    "gulpfile.ts", "gulpfile.tsx",
];

/// Find the task file in the current directory, which is the one used by gulp.
pub fn find_task_file() -> Option<&'static str> {
    find_file_ignore_case(TASK_FILES)
}

pub fn is_available() -> bool {
    find_task_file().is_some()
}

pub fn is_command_available() -> bool {
    which("gulp").is_ok()
}

pub fn list_tasks() -> Result<Vec<Task>, Report<KeeperError>> {
    let jake_tasks_output = capture_task_list("gulp", &["--tasks-simple"])?;
    let tasks: Vec<Task> = jake_tasks_output
        .lines()
        .map(|line| {
            let task_name = line.trim().to_owned();
            task!(task_name, "gulp")
        })
        .collect();
    Ok(tasks)
}

pub fn run_task(
    task: &str,
    task_args: &[&str],
    global_args: &[&str],
    verbose: bool,
) -> Result<CommandOutput, Report<KeeperError>> {
    let mut args = vec![];
    args.extend(global_args);
    args.push(task);
    args.extend(task_args);
    run_command("gulp", &args, verbose)
}
