<!-- Keep a Changelog guide -> https://keepachangelog.com -->

# Task Keeper Changelog

## 0.35.8

- Add [Blood language](https://blood-lang.org/) support
- Update to maven wrapper 3.4.0
- Fix secrets leaked in logs: values of environment variables are no longer printed when a command fails to start, such as
  `task.sh` without execute permission, or by `--verbose`
- Fix passwords leaked in logs: passwords of URLs are printed as `***`, such as `postgres://user:***@host/db` of usql. So are
  those in task names, such as `tk 'greet[postgres://user:password@host/db]'` of rake and jake
- Display the cause if a command can't be started, such as `No such file or directory` or `Permission denied`
- usql: ask for `DSN_URL` if it's not set, instead of `no tasks found`. Empty `DSN_URL` is the same as unset
- Fix SQL injection of usql: `\` in values of parameters is escaped for databases with backslash escapes, such as MySQL,
  ClickHouse and Snowflake. `\' OR 1=1 -- ` ended the string before, and `C:\new` was saved with a line break
- usql: support parameters for the number of rows, such as `LIMIT :size OFFSET :start`, with MySQL and MariaDB. `LIMIT '10'`
  was a syntax error. They are replaced by integers now, and other parameters are still strings
- Fix SQL of usql executed by another task, if its header is in lower case, indented or misspelled. With `-- exec purge` after
  `-- QUERY find_users`, `tk find_users` executed `DELETE FROM users` of `purge` too. The case and blanks are ignored now. For
  headers such as `-- EXCE purge`, a warning is displayed, and the task before it is refused
- Gradle and Maven: use `gradle` or `mvn` in PATH if `gradlew` or `mvnw` is not executable, with a warning to run
  `chmod +x gradlew`, instead of `command not found: ./gradlew`. `tk --doctor` reports it too
- Fix panic if any environment variable is not valid UTF-8
- Fix panic if a task or `tk -- <command>` is executed in a directory that has been deleted
- Fix package managers refused if README.md is not UTF-8, such as GBK or UTF-16: `tk build` failed with
  `tasks of markdown can't be listed`. Its tasks are listed too, but a code block with characters that can't be decoded is not
  executed
- Fix npm scripts and package managers refused if `scripts` of package.json has values that are not strings, such as
  `"//": ["comment"]`. They are ignored, as npm does
- Fix files with BOM, which is written by some editors on Windows. package.json, composer.json, deno.json, jbang-catalog.json,
  and tasks.json of VS Code and Zed failed to be parsed. The first task of Procfile, `queries.sql`, Makefile, `Taskfile.ts`,
  Amberfile and README.md was missing, so `tk build` might run `cargo build` instead. Versions in `.java-version`,
  `.node-version` and `.python-version` were not found
- Fix task files taken as empty ones if they can't be read, such as for a character that is not UTF-8, or no permission.
  `tk clean` executed `cargo clean` instead of the script `clean` in package.json. The reason is displayed now, and package
  managers are refused, as for a syntax error. So are composer.json, deno.json, jbang-catalog.json, pyproject.toml, and
  tasks.json of VS Code and Zed
- sq: fix `sq edit <name>` navigating to the wrong line. `sq edit foo` went to `foo-bar:` or the variable `foo := "1"` above it,
  and recipes such as `@foo:` and aliases were not found. If the snippet doesn't exist, it's an error now, and the editor is
  not opened
- sq: fix `sq list` failing if `snippets.just` uses unstable features of just, such as `set lists`, although `sq <name>` worked
- sq: display help if `sq` is executed without arguments, and exit with 2, instead of `Unknown command` with exit code 0
- Fix task names in README.md truncated at `:`, `.` and non-ASCII characters: `{#db:migrate}` is `db:migrate` now, not `db`
- VS Code tasks: run tasks in `dependsOn` first, instead of ignoring them. Compound tasks without `command` are supported too
- VS Code tasks: support `npm` tasks, such as `{"type": "npm", "script": "build"}`
- VS Code tasks: `cargo` tasks of rust-analyzer, such as `{"type": "cargo", "command": "test"}`, run `cargo test`. `command` was
  executed as a program, so it ran `/usr/bin/test`, which may succeed without running any tests
- **Breaking**: VS Code tasks of unknown types, such as `{"type": "deno", "command": "test"}`, are no longer listed, and fail
  with the reason if they are executed, because `command` may not be a program. `shell`, `process`, `npm`, `cargo`, `cppbuild`
  and tasks without `type` are supported
- VS Code tasks: `type` is optional, `command` and `args` can be objects with `value` and `quoting`, and an invalid task no
  longer hides the others
- VS Code tasks: fix `process` tasks whose path contains spaces, such as `"command": "/opt/my app/run"`. It was split into
  `/opt/my` and `app/run`. Command lines, such as `"command": "cargo build"`, are still supported if there is no such program
- VS Code tasks: support `options` of all tasks at the top level of `tasks.json`, such as `cwd` and `env`, instead of ignoring
  them. As in VS Code, they are not used by `npm` tasks, and global `env` is ignored if the task has its own
- VS Code and Zed tasks: support the shell of a task, such as `"options": {"shell": {"executable": "bash", "args": ["-c"]}}`
  and `"shell": {"program": "bash"}`, instead of running it by `sh`, so `[[ a == b ]]` failed. Arguments are quoted for
  PowerShell and cmd too
- VS Code tasks: tasks with `"hide": true` are no longer listed. They can still be executed by name
- Procfile and Zed tasks: support command lines starting with a shell builtin, such as `web: exec gunicorn app:app`. A missing
  command is reported by the shell now, and the exit code is 127 instead of 1
- Procfile: set the environment variable `PORT` to 8000 if it's not set, so `${PORT}` and programs that read `PORT` by
  themselves get it too, unless the command has its own default value, such as `${PORT:-5000}`. Variables such as
  `$PORTAL_URL` are no longer broken
- Procfile: ignore comments, such as `# web: old`. Process names consist of letters, digits, `_` and `-`, as in Heroku
- Zed tasks: support `cwd`, `$ZED_WORKTREE_ROOT` and default values, such as `${ZED_FILE:src/main.rs}`. Variables of the
  editor, such as `$ZED_DIRNAME`, are refused unless they are set as environment variables, instead of being expanded to
  empty strings, which turned `rm -rf $ZED_DIRNAME/out` into `rm -rf /out`
- Pass arguments, such as `tk hello --name x`, to VS Code, Zed and Procfile tasks, code blocks in README.md, and
  functions of `Taskfile.ts` and Amberfile, instead of ignoring them. They are refused with an error if it's impossible, such
  as for the command line `a | b`
- Zed tasks: an invalid task no longer hides the others. It's ignored with a warning, as in VS Code tasks
- Go: `tk test` runs `go test ./...` instead of `go test`, which ignored tests in subdirectories. If packages are given, only
  they are tested, such as `tk test - ./pkg`, which is required by flags for a single package, such as `-fuzz`
- Go: `tk build` runs `go build ./...` if there are no Go files in the current directory, such as only `cmd/app/main.go`,
  instead of failing with `no Go files`
- Go: `tk release` without GoReleaser runs `go build -ldflags "-s -w" -o bin/ ./...` in this case too, so the executables of all
  packages are in `bin`. Please use `tk release -o dist/` for another directory
- Go: `tk update` runs `go get -u ./...` instead of `go get -u`, which ignored dependencies of packages in subdirectories, and
  failed if there are no Go files in the current directory. If packages are given, only they are updated
- Go: `tk start` runs `go run .` instead of `go run main.go`, which failed if the main package has other files
- Composer: `build`, `start`, `test` and `doc` are available only if `composer.json` has the script, as for npm. A missing
  script failed, so `tk build` didn't build the Go, CMake, Swift etc. project in the same directory. `start` of Laravel and
  CodeIgniter is not changed
- go-task: detect all file names supported by go-task, such as `taskfile.yml` and `Taskfile.dist.yaml`, not only
  `Taskfile.yml` and `Taskfile.yaml`
- go-task: run wildcard tasks, such as `tk start:web` for the task `start:*`, instead of `no tasks found`. A task with the
  exact name takes precedence, even if it's from another runner
- go-task: don't take `task` of Taskwarrior as go-task, which failed to list tasks, so `tk clean` was refused for other
  projects in the same directory. go-task is reported as not available now, or used if it's after Taskwarrior in PATH
- go-task: list tasks if the environment variable `CI` or `FORCE_COLOR` is set. go-task prints colors in this case, so no tasks
  were found, and `tk clean` ran the command of the package manager, such as `cargo clean`, instead of the task `clean`
- Grunt: wrapped lines of descriptions are no longer taken as tasks. `tk clean` ran `grunt clean` instead of the command of the
  package manager if a line started with `clean`. Tasks after a description with an empty line are no longer missing, and names
  can contain spaces
- rake, gulp and Grunt: detect more file names supported by them, such as `Rakefile.rb`, `gulpfile.mjs`, `gulpfile.ts`,
  `gulpfile.babel.js` and `Gruntfile.coffee`, instead of `no tasks found`. `Gruntfile` without an extension is no longer
  detected, because Grunt doesn't support it
- just: ignore case of the file name, such as `JUSTFILE` and `.Justfile`, as just does, instead of `no tasks found`
- `tk --list`, `tk --list --json` and `tk --doctor` display the name of the real file, so that editors and scripts can open it.
  It was always `Justfile` for `justfile`, `jakefile.js` for `Jakefile`, `gulpfile.js` for `Gulpfile.js`, `module.yaml` for
  `project.yaml` of Kotlin, `uv.lock` for `pyproject.toml`, `build.gradle` for `settings.gradle`, and
  `CMakeLists.txt, conanfile.txt` for CMake. So were those of argc, Amber, Grunt and bld
- make: detect `GNUmakefile` and `makefile`, and list tasks of the file used by make if there are several ones, instead of
  those of `Makefile`, which failed with `No rule to make target`
- make: display the whole description of mmake, such as `Start the dev server.`, instead of the first word
- jake: run tasks with parameters, such as `tk greet - Bob` or `tk 'greet[Bob]'` for `jake greet[Bob]`, instead of
  `no tasks found`. The name was `greet[name]` with the parameters, which are displayed in the description now
- jake: run tasks if the environment variable `CI` is set, or on Windows. Jake prints colors in this case, which were part of
  the names. Descriptions are no longer truncated at `#`, and other output of the jakefile is no longer listed as tasks
- Markdown: support `bash` code blocks in README.md, which are run by `bash` instead of `sh`
- just: support recipes in nested modules, such as `tk a::c::deep`, and aliases, such as `tk b` for `alias b := build`,
  instead of `no tasks found`
- just: private recipes and aliases, such as `_setup` or those with `[private]`, are no longer listed, as in `just --list`.
  They can still be executed by name
- Composer: list and run scripts such as `pre-commit` and `post-deploy`. Only those of Composer's events are hidden, such as
  `post-install-cmd`, instead of all names with `pre-` or `post-`
- Composer: display commands of scripts without JSON escapes, such as `php -r "echo 1;"` instead of `php -r \"echo 1;\"`
- Composer: pass options to scripts, such as `tk test --filter=Foo`, by `composer run-script test -- --filter=Foo`. Composer
  took them as its own, and failed with `The "--filter" option does not exist`
- xtask for Rust and Go: options are no longer listed as tasks, such as `-h,` and `-V,` from the usage of clap. If the usage has
  sections of commands, such as `Commands:` of clap and `Available Commands:` of cobra, only they are parsed
- xtask for Rust: fix package managers refused if the project has the directory `xtask`, but no alias for `cargo xtask`: `tk build`
  failed with `tasks of xtask can't be listed`
- xtask for Go: run `go run ./xtask` instead of `go run xtask/main.go` if the package has other files, such as `xtask/helper.go`,
  which failed with `undefined: helper`
- bld and Kotlin Toolchain: directories named `bld` or `kotlin` are no longer detected as wrapper scripts, which failed with
  `bld command not available`
- bld and Kotlin Toolchain: suggest `chmod +x bld` if the wrapper script is not executable, instead of
  `bld command not available` or `command not found: ./kotlin`. `tk --doctor` reports it for `kotlin` too
- Gradle: `start` supports more ways to declare the plugins of Spring Boot and Quarkus, such as `id "…"`, `id('…')`,
  `apply plugin: '…'` and `alias(libs.plugins.spring.boot)` of the version catalog, not only `id '…'` for Groovy and `id("…")`
  for Kotlin. Plugins in comments are ignored
- Gradle: add `start` for the `application` plugin, which runs `gradle run`
- **Breaking**: the version of the Gradle toolchain, such as `JavaLanguageVersion.of(11)`, no longer changes `JAVA_HOME` and
  `PATH`, unless there is no other JDK. It's the JDK to compile, and Gradle finds it by itself, but `tk build` used it to run
  Gradle too, which failed because Gradle 9 requires JDK 17. Please use `.java-version` or `.sdkmanrc` for the JDK to run tasks
- Gradle: support `JavaLanguageVersion.of("11")`, and ignore toolchains in comments
- `tk -r just` without task names lists tasks of the given runner only, as `tk -r just --list`, instead of ignoring `-r` and
  loading all runners
- **Breaking**: an unknown runner, such as `tk -r unknown --list`, is reported with all supported names, and the exit code is 1,
  instead of an empty list and 0. `tk -r just --list` without `justfile` displays `No tasks of just found!`. An empty name is
  the same as unset
- `tk -r npm install` no longer displays missing commands of other package managers, such as `mix`
- `tk --summary` and `tk --list --json` display the reason on stderr if tasks can't be listed, such as a syntax error in
  `justfile` or a missing command, instead of ignoring it. Their stdout and exit code are not changed
- README: fix the command to pick and run a task with fzf and jq. Each line of a multi-line description, such as that of a code
  block, was a candidate of fzf, and executed by `sh` if it's selected. Please update it if you copied it, such as to an alias
- npm: use pnpm, Yarn or Bun in packages of a monorepo, such as `packages/a`, if the root of the workspace or the Git repository
  uses it, instead of `npm install`, which created `package-lock.json` and changed `node_modules` of the other one. Please
  delete such a `package-lock.json` in the package, otherwise npm is still used
- npm: hooks, such as `prebuild` and `postbuild` of `build`, can be executed by name, such as `tk prebuild`, instead of
  `no tasks found`. They still aren't listed, except for Yarn 2+ and pnpm 8 or earlier, which don't execute them with `build`
- Poetry: `tk install` and `tk --doctor` find Poetry installed by `uv tool install poetry` even if `~/.local/bin` is not in
  `PATH`, as for running scripts. If there is another one in `PATH`, `tk install` uses that of uv too, as scripts do
- **Breaking**: Poetry and Composer: `tk clean` no longer clears the download cache shared by all projects of the user. For
  Poetry, it removes `dist/`, instead of `poetry cache clear --all .`, which also printed its question endlessly without a
  terminal, such as in CI. For Composer, it's available only if `composer.json` has the script `clean`. Please execute
  `poetry cache clear --all .` or `composer clear-cache` directly to clear the cache
- poe and Poetry: descriptions of tasks are no longer displayed with quotes, such as `"Say hi"`. poe tasks without `help` display
  what they execute, such as `echo a | cat` for `shell` and `lint && test` for `sequence`, instead of `""`
- poe: private tasks, such as `_build`, are no longer listed, as in `poe --help`. poe refuses to execute them directly, so `tk`
  reports `no tasks found`
- Bazel: detect `MODULE.bazel`, `REPO.bazel`, `WORKSPACE.bazel` and `BUILD.bazel` too, not only `WORKSPACE` and `BUILD`
- Bazel: if targets are given, only they are used, such as `tk test - //foo:bar`, instead of `bazel test //... //foo:bar`, which
  tested everything. So do `build` and `install`
- Bazel: `tk deps` works on Windows, where single quotes of `'deps(//...)'` were passed to Bazel
- cargo-make: private and disabled tasks are no longer listed. They can still be executed by name, but cargo-make refuses private
  ones without `--allow-private`, such as `tk setup -- --allow-private`
- cargo-make: list tasks of makefiles given by `extend`, instead of `no tasks found`. `tk clean` ran `cargo clean` if `clean` was
  in such a file. If the file is missing, it's reported, because cargo-make can't run any task in this case
- Ant: list targets of files given by `<import>` and `<include>`, and `<extension-point>`, instead of `no tasks found`.
  `tk clean` ran `cargo clean` if `clean` was in such a file. Names with the prefix, such as `common.clean`, can be executed too.
  If a file can't be found without Ant, such as `${common.dir}/build.xml`, targets are listed by `ant -p -v`, which is slower and
  executes tasks at the top level. If it requires `-Dcommon.dir=...`, please use the environment variable `ANT_ARGS`
- Ant: internal targets, such as `-init`, are no longer listed, because Ant can't execute them: `Unknown argument: -init`
- Maven: support `<java.version>1.8</java.version>` in `pom.xml`, which was ignored, so the default JDK was used even if JDK 8 is
  installed. `maven.compiler.release` and `maven.compiler.source` are supported too if there is no `java.version`, so tasks may
  run with another installed JDK than before. Please use `.java-version` or `.sdkmanrc` to choose a different one
- Maven: ignore comments in `pom.xml`. `<!-- <java.version>8</java.version> -->` was used instead of the version after it, and
  `start` ran `mvn spring-boot:run` even if `spring-boot-starter-web` is commented out
- Set `GRAALVM_HOME` for all distributions of GraalVM in SDKMAN, such as `21.0.2-graalce`, `21.0.0.0-graal`, `23.1.13.1+1-nik` and
  `23.1.0.0-mandrel`, instead of `-grl` only, which is not available anymore
- Fix GraalVM used for a wrong Java version: `22` in `.java-version` matched `22.2.r17-grl`, which is Java 17, and `23` matched
  `23.1.13.1+1-nik`, which is Java 21. They are used for `17` and `21` now, if no other JDK of the version is installed. The full
  version of GraalVM, such as `22.2.r17`, is still supported, but not a part of it, such as `22.2`
- requirements.txt: `pip` is not required if `uv` is installed and `.venv` exists, and `tk outdated` uses `uv` too in this case
- requirements.txt: detect it even if there is `pyproject.toml`, which may only have the configuration of tools, such as
  `[tool.black]`, instead of `no tasks found`. It's still ignored if the project uses uv, Poetry or pipenv
- Poetry: detect projects of Poetry 2 without `[tool.poetry]`, by `poetry.lock` or `build-backend = "poetry.core.masonry.api"`,
  unless the project uses uv or pipenv
- Ant, Bun Shell, Amber and Markdown: pass global options, such as `tk hello -- --verbose`, instead of ignoring them
- **Breaking**: `.env` files no longer override environment variables that are already set, so `PORT=9000 tk start` works if
  `.env` has `PORT=8000`, and secrets from CI are kept. Variables such as `PATH` can't be changed by `.env` any more. `sq` and
  `task.sh` created by `tk --init shell` are changed too, but an existing `task.sh` should be updated by yourself
- `.env.{profile}` overrides `.env` instead of replacing it: with `NODE_ENV=production`, variables in `.env` only were missing
  if `.env.production` exists. `APP_ENV`, `SPRING_PROFILES_ACTIVE` etc. can be set in `.env` too, not only `NODE_ENV`
- Display a warning with the line number if a `.env` file is ignored because of an invalid line, such as `APP_NAME=My App` or an
  encrypted value without the private key, instead of running tasks without its variables silently. The content of the line is
  not displayed, because it may be a secret. So does `sq`, and `tk --doctor` reports it too
- `tk --init` never overwrites existing files, such as `Makefile`, `justfile` or `deno.json`. It fails with exit code 1, also for
  `task.sh`, whose exit code was 0. The reason is displayed if a file can't be created, such as `Permission denied`, instead of
  a panic
- Display the reason if tasks can't be listed, such as a syntax error in `Rakefile` or `justfile`: the command, its exit code and
  a summary of its error output are printed, instead of `no tasks found` or `EOF while parsing a value`
- **Breaking**: `tk clean` fails if tasks of a runner can't be listed, such as for a syntax error in `justfile`, instead of
  executing `cargo clean`, because `justfile` may have its own `clean`. So do other tasks that are only available in package
  managers, such as `install`. Please fix the file, or use `tk -r cargo clean`. Runners that are not installed don't matter
- make: display syntax errors in `Makefile`, instead of listing only targets before the invalid line
- Grunt: display errors of `Gruntfile.js`, instead of a task named `(no`
- `tk outdated` runs all package managers, instead of stopping at the first one with outdated dependencies, such as npm, whose
  exit code is 1 in this case. The exit code of `tk` is that of the first failure, and tasks after `outdated` are not executed
- Ctrl+C stops the remaining tasks too, such as `deploy` of `tk start deploy`, and the exit code is 130. They were executed if
  the running one handled Ctrl+C and exited with 0, as many dev servers do. So were tasks with the same name in other runners
- Ctrl+C stops the next steps of a task in the same way: a VS Code task after its `dependsOn`, `chain` of uv scripts, the build
  after the configuration of CMake and Meson, and `self-update` of Gradle. The status in the notification is 130 too
- SIGTERM and SIGHUP that are sent to `tk` only, such as SIGTERM by `docker stop`, are forwarded to the running task, and `tk`
  waits for it to clean up. The task was still running after `tk` was terminated, and `docker stop` waited until it timed out.
  Commands of shells get the signal too, such as `node server.js` of `cd web && node server.js` or of a script of npm, and the
  remaining tasks are not executed. It's not available on Windows
- Fix tasks stopped by Ctrl+C if SIGINT is ignored, such as those of `tk start &` in a script. They are finished now, the same as
  `make start &`, and so are the remaining tasks
- Commands to list tasks, such as `cargo xtask --help` and `rake -AT`, are executed at the same time, instead of one by one.
  They are executed before any task, so please use `tk -r make hello` to skip those of other runners
- **Breaking**: the exit code of `tk --doctor` is 1 if there is any problem, so it can be used in CI
- `tk --doctor`: check Ant, uv, bld, xmake, and Poetry as package manager too, and count a missing command only once, such as
  `npm` or `composer`. `pnpm`, `yarn` or `bun` is reported instead of `npm` if the project uses it
- `tk --doctor`: accept JDK and Node.js in `PATH` or `JAVA_HOME` if the version matches, as for running tasks. Newer JDKs are
  fine for `pom.xml` and `build.gradle`, and the message tells which file requires the version
- `tk --doctor`: check the Python version of `.python-version` too. It reported no problems, but running tasks warned that the
  version is not found. Projects with `venv` or `.venv` are not checked, because its Python is used
- Notification: `tk` exits if S3 or NATS doesn't respond in 30 seconds, instead of waiting forever
- Notification: `tk` no longer waits for background processes started by the task. Please redirect their output to a file
  if they should run after `tk` exits
- Notification: save outputs of all steps for uvs `chain`, `self-update` of Gradle, and `build` of CMake and Meson, instead
  of the last one only. A failure to configure CMake or Meson is reported too
- Notification: a task or command that can't be started is reported too, with status 1 and the reason in `stderr`
- Notification: save outputs of JavaScript, TypeScript and Java code blocks in README.md, which were missing
- Notification: keep only the end of `stdout` and `stderr` if the message is larger than `max_payload` of the NATS server, 1 MB by
  default, instead of sending nothing. The new field `truncated` is `true` in this case. Outputs saved on S3 are still complete
- Notification: fix passwords leaked to NATS and S3: passwords of URLs in task names, arguments and outputs are replaced with
  `***`, such as `postgres://user:***@host/db`. The output in the terminal is not changed
- Notification: `command_args` includes arguments after `--` too, such as `--release` of `tk build -- --release`, which were missing
- Notification: empty `TK_TASK_ID` is the same as unset
- Fix outputs of uvs `chain` printed twice by `--verbose` with `TK_TASK_ID`
- uvs: support numbers and booleans in `env` of `[tool.rye.scripts]`, such as `env = { PORT = 8000 }`, instead of ignoring them.
  Other types, such as arrays, are reported as an error
- uvs: `chain` of `[tool.rye.scripts]` can contain commands in `.venv`, such as `chain = ["lint", "pytest -v"]`, the same as rye,
  instead of `no tasks found: pytest`. All items are checked first, and nothing is executed if any of them is not found or
  invalid. The items before it were executed
- uvs: `env-file` of `[tool.rye.scripts]` overrides `env` if a variable is in both, the same as rye. `env` was used before
- CMake: `tk build` configures the project if the build directory exists but isn't configured, such as after `tk install` or
  a failed configuration, and respects `CMAKE_BINARY_DIR`
- CMake: use the toolchain file generated by `tk install` with Conan. A directory configured without it is configured again
  with `--fresh`, which requires CMake 3.24
- CMake: support spaces in `CMAKE_BINARY_DIR`, such as `my build`, and an empty value is the same as unset, instead of
  `cmake -B` without a directory. It's no longer expanded by the shell, except for `~/` at the beginning
- CMake: `tk release` of a Conan project runs `conan install` for Release first if necessary, instead of failing because
  dependencies are not found. `tk install` is for Debug only. It's skipped if Conan isn't installed, as before
- CMake: with `cmake_layout` of Conan and `CMAKE_BINARY_DIR`, use the toolchain file for the build type, instead of the first one
- CMake: add `test`, which builds the project and runs `ctest`. `tk test` runs it too if the project has other package managers
- CMake: `tk clean` does nothing if the build directory isn't configured yet, instead of failing
- Meson: use the build directory configured by Meson, instead of the first one with `compile_commands.json`, which may be that
  of CMake. `tk sync` uses the same directory as other tasks, instead of `builddir` always, and spaces in its name are supported
- **Breaking**: Meson: `tk build` runs `meson compile` instead of `meson dist`, which creates a source package for release, and
  fails without Git or Mercurial. Please run `meson dist -C builddir` if you need it
- **Breaking**: xmake: `tk install` runs `xmake require` to install dependencies, instead of `xmake install`, which installs the
  build artifacts to the system, such as `/usr/local`. Please run `xmake install` directly if you need it
- xmake: `tk update` runs `xmake require --upgrade`. Installed packages were not upgraded without `--upgrade`
- invoke: support tasks in namespaces, such as `tk docs.gen`, and aliases. The name of a namespace executes its default task,
  such as `tk docs`. Aliases aren't listed, but can be executed
- invoke: list tasks by the names that can be executed, if they are added by another name, such as
  `ns.add_task(build_docs, "build")`

## 0.35.7 - 2026-11-16

- Update to Maven 3.10.1
- Update to Gradle 9.9.1
- Update Skillsjars for Maven/Gradle
- Update cyclonedx for Gradle

## 0.35.6 - 2026-10-07

- Update to Maven 3.10.0
- Update to Gradle 9.8.0
- Fix bugs reported by LLM: Windows compatible problems, panic fix etc.

## 0.35.5 - 2026-09-03

- Fix `tk outdated` for Gradle project
- Enable ANSI rendering in Windows 

## 0.35.4 - 2026-08-24

- Update stub for `Taskfile.ts` with Bun
- Fix tool.rye.scripts arguments not being passed
- Update to Gradle 9.7.1

## 0.35.3 - 2026-08-02

- Fix Gradle, maven, kotlin wrapper path problem for Windows

## 0.35.2 - 2026-06-10

- Update to Just 1.52.2
- Fix [tool.rye.scripts cmd format with lists fails](https://github.com/linux-china/task-keeper/issues/21)
- Add `Amberfile` support by [Amber Language](https://amber-lang.com/)

Example of `Amberfile`:

```
pub fun hello() {
  echo("hello")
}

pub fun world() {
  echo("world")
}
```

## 0.34.0 - 2026-05-31

- Add [Kotlin Toolchain](https://kotlin-toolchain.org/) support
- Remove Amper support
- Update to Gradle 9.5.1
- Update to Apache Maven 3.9.16
- Update to Just 1.51.0

## 0.33.0 - 2026-03-29

- Add `:xxx` named parameter for `queries.sql`
- Update to gradle 9.4.1
- Update to maven 3.9.14
- Update to just 1.48
- Use `makefile-lossless` to parse Makefile

## 0.32.0 - 2026-03-01

- Optimize `update`, `outdated` and `sbom` for Gradle with init-script and no configuration required now.
- Add `skills` for Maven/Gradle projects to generate [SkillsJars](https://www.skillsjars.com/)

```shell
$ tk skills 
$ # generate all skills under .agents/skill
$ tk skills -Pdir=.qoder/skills
```

## 0.31.0 - 2026-01-12

- Add [usql](https://github.com/xo/usql) support: please create `queries.sql` with the following code:

```sql
-- DSN_URL=duck://./data/demo.db

-- QUERY now
select now();

-- Query all_user
select *
from user;
```

## 0.30.9 - 2025-12-06

- Fix cmake project detection
- VS Code Task enhancement
- Update to amper 0.9.1
- Update to just 1.44

## 0.30.8 - 2025-10-26

- Add `tk sbom` for Maven and Gradle project to generate SBOM with CycloneDX format: `target/application.cdx.json` or
  `build/application.cdx.json`

Please check `$HOME/.gradle/init.d/plugins.gradle` with the following code:

```
initscript {
  repositories {
     gradlePluginPortal()
  }

  dependencies {
     classpath 'com.github.ben-manes:gradle-versions-plugin:0.53.0'
     classpath 'org.cyclonedx.bom:org.cyclonedx.bom.gradle.plugin:3.0.1'
  }
}

allprojects {
  apply plugin: com.github.benmanes.gradle.versions.VersionsPlugin
  apply plugin: org.cyclonedx.gradle.CyclonedxPlugin

  tasks.named("dependencyUpdates").configure {
    // configure the task, for example wrt. resolution strategies
  }
  
  // https://github.com/CycloneDX/cyclonedx-gradle-plugin/tree/master?tab=readme-ov-file#advanced-configuration
  tasks.named("cyclonedxDirectBom").configure {
     jsonOutput.set(file("build/application.cdx.json"))
     projectType = "application"
  }
}
```

## 0.30.7 - 2025-10-19

- Add `[tool.rye.scripts]`: https://rye.astral.sh/guide/pyproject/#toolryescripts

## 0.30.6 - 2025-10-14

- Add `jake`, `grunt`, `gulp` support for JS/TS project

## 0.30.5 - 2025-10-11

- Make bun as default JS/TS engine if no engine assigned for code block

## 0.30.4 - 2025-09-29

- Update to just 1.43.0
- Update to maven-wrapper-plugin 3.3.4

## 0.30.3 - 2025-08-30

- Update to dotenvx 0.4.14 to fix the decrypt issue
- Add dotenvx for `sq`
- rye removed
- Update initial templates

## 0.30.2 - 2025-08-15

- Update to dotenvx 0.4.8

## 0.30.1 - 2025-08-01

- Update to gradle 9.0.0
- Update to dotenvx 0.3

## 0.30.0 - 2025-07-25

- Add [dotenvx](https://dotenvx.com/) support for `.env` encryption file.

## 0.29.3 - 2025-07-20

- Update just to 1.42.3
- Update maven to 3.9.11
- Update gradle to 8.14.3

## 0.29.2 - 2025-07-02

- Fix `build.xml` parse error
- Update just to 1.41.0

## 0.29.1 - 2025-06-10

- Update to amper 0.7.0
- Apache Maven 3.9.10
- Use `minio-rs 0.3.0`

## 0.29.0 - 2025-05-05

- Add notification support: save output to OSS and notify via NATS

## 0.28.2 - 2025-04-01

- Update to amper 0.6.0
- Update to gradle 8.13

## 0.28.1 - 2025-01-12

- List tasks by default instead of help
- Add jsonc support for VS Code, Zed and Fleet

## 0.28.0 - 2025-01-02

- Add support for `invoke`, `poetry` and `poethepoet` installed by uv
- Update to gradle 8.12

## 0.27.0 - 2024-11-15

- Add [poe](https://github.com/nat-n/poethepoet) support if `[tool.poe]` detected in `pyproject.toml`
- Update to gradle 8.11

## 0.26.0 - 2024-11-12

- `self-update` for `amper`
- Use `uv pip list --outdated` to list outdated packages

## 0.25.0 - 2024-10-13

- Add `sq(Squirrel)` command-line snippets keeper: https://github.com/linux-china/task-keeper#sqsquirrel

## 0.24.3 - 2024-10-10

- Create justfile by project type: Cargo, Zig, uv etc.

## 0.24.2 - 2024-10-05

- Update to gradle 8.10.1
- Add `bun.lock` support
- Remove `init` from project manager

## 0.23.0 - 2024-08-21

- Add uv 0.3 support

## 0.22.2 - 2024-08-20

- Update to Gradle 8.10
- Update to Maven 3.9.9

## 0.22.1 - 2024-06-16

- Add release for cargo, cmake, zig etc

## 0.22.0 - 2024-06-09

- Add [Meson Build](https://mesonbuild.com/) support
- Add [xmake](https://xmake.io/) support

## 0.21.0 - 2024-05-23

- Add [amper](https://github.com/JetBrains/amper) standalone support

## 0.20.0 - 2024-05-09

- Add [nur](https://github.com/ddanier/nur) support
- Add [goreleaser](https://goreleaser.com/) support

## 0.19.0 - 2024-04-23

- Add [cargo-xtask](https://github.com/linux-china/xtask-demo) support
- Add [go-xtask](https://github.com/linux-china/xtask-go-demo) support
- Add `tk --init=argc` to create `Argcfile.sh` file
- Update to `maven-wrapper 3.3.0`

## 0.18.0 - 2024-04-17

- Add [argc](https://github.com/sigoden/argc) support
- Some bug fix for fleet

## 0.17.2 - 2024-04-11

- Add `.justfile` support
- Update to Gradle 8.7
- Add `$PORT` for procfile

## 0.17.1 - 2024-04-07

- Add [just module](https://github.com/casey/just?tab=readme-ov-file#modules1190) support
- Auto detect java version from pom.xml, Gradle java toolchain.

## 0.17.0 - 2024-03-19

- Add Zig Build System `build.zig` support: https://ziglang.org/learn/build-system/

## 0.16.0 - 2024-03-14

- Add `.zed/tasks.json` support: https://zed.dev/docs/tasks

## 0.15.1 - 2024-02-24

- Rename `self_update` to `self-update` for Maven/Gradle wrapper
- Add version lasted or not for for Maven/Gradle wrapper
- Add `php`,`flask` and `fastapi` type for Fleet `run.json` support
- Add `start` for Gradle project if `springframework.boot` or `quarkus` detected

## 0.15.0 - 2024-02-22

- Add `self_update` for Maven/Gradle wrapper
- Add [uv](https://github.com/astral-sh/uv) support if uv command detected

## 0.14.0 - 2024-01-23

- Add [Bun Shell](https://bun.sh/docs/runtime/shell) support: create a `Taskfile.ts` with following code:

```typescript
import {$} from "bun";

export async function hello() {
    await $`echo Hello World!`;
}

export async function list_js() {
    await $`ls *.js`;
}
```

Then run `tk hello` to run task with Bun Shell.

## 0.13.2 - 2023-12-10

- Fix bug to parse ID in Markdown Attributes
- Add exit code to run tasks #9
- Docs: add `.python-version` support
- Docs: add `task - Taskfile.yml`

## 0.13.1 - 2023-10-30

- Fix to run task in README.md
- Add Dart's pubspec.yaml support

## 0.12.4 - 2023-09-09

- Add Bun support if `bun.lockb` detected.

## 0.12.3 - 2023-08-29

- Fix to add envs for Command

## 0.12.2 - 2023-04-30

- Introduce PyProjectToml struct for Rye and Poetry

## 0.12.1 - 2023-04-30

- `.python-version` support: find Python from Rye and pyenv
- Rye detection: `requirements.lock` or `[tool.rye]` in `pyproject.toml`

## 0.12.0 - 2023-04-28

- Add [Rye](https://github.com/mitsuhiko/rye) support
- Add [Rye scripts](https://github.com/mitsuhiko/rye#scripts) support
- Add `.venv/bin` in PATH

## 0.11.2 - 2023-04-23

- Introduce Logos to parse Markdown Attributes

## 0.11.1 - 2023-04-22

- Adjust Markdown Attribute parse to support `{#id desc="description"}` format
- Bug fix for `--runner` for `tk -l`

## 0.11.0 - 2023-04-08

- Add Apache Ant support

## 0.10.0 - 2023-03-08

- Add task validation for npm and composer when executing tasks from manager
- Add VS Code `.vscode/tasks.json` support

## 0.9.0 - 2022-12-31

- Add `java`, `jshelllanguage`, `groovy`, `kotlin` support in README.md, example as following:

~~~markdown
```kotlin {#k1}
fun main() {
    println("Hello world!")
}
```
~~~

~~~markdown
```java {#j1}
public class Demo {
    public static void main(String[] args) {
        System.out.println("Hello World!");
    }
}
```
~~~

~~~markdown
```groovy {#g1}
println "hello"
```
~~~

**Note**: Please install [JBang](https://www.jbang.dev/) first.

## 0.8.0 - 2022-10-20

### Add

- JavaScript/TypeScript code block in Markdown supported now: you can assign `.deno` or `.node` as js engine.

~~~markdown
```javascript {#task_name .deno}
console.log("hello world");
```
~~~

## 0.7.1 - 2022-10-11

### Fixed

- Gradle multi projects support

### Adjusted

- Task code block format adjusted: only `shell` and `sh` supported now

~~~markdown
```shell {#task_name}
curl https://httpbin.org/ip
```
~~~

## 0.6.5 - 2022-10-06

### Added

- requirements.txt support
- pipenv support
- Create Pipfile for pipenv: `tk --init=pipenv`

## 0.6.4 - 2022-09-29

### Added

- Update to Clap 4

## 0.6.3 - 2022-09-15

### Added

- Add laravel and CodeIgniter4 support
- Make conan optional for cmake

### Fixed

- Update testCompile to test-compile for Maven
- Fix bug for `tk --init=jbang`

## 0.6.2 - 2022-08-22

### Added

- Add `.node-modules/bin`, `venv/bin`, `bin` and `.bin` to the PATH environment variable.
- Run command line after double dash: `tk -- java --version`

## 0.6.1 - 2022-08-21

### Fixed

- Remove single `-` from task options

## 0.6.0 - 2022-08-20

### Added

- Version Manager for Java `.java-version` : find Java from `$HOME/.jbang/cache/jdks`
  or `$HOME/.sdkman/candidates/java/`
- Version Manager for Node.js `.java-version` : find Node.js from `$HOME/.nvm/versions/node`
  or `$HOME/.volta/tools/image/node`

## 0.5.2 - 2022-08-10

### Added

- packageManager detection for package.json
- Create task file for deno: `tk --init=deno`

## 0.5.1 - 2022-08-09

### Fixed

- Fix Gradle project with Bazel display

## 0.5.0 - 2022-08-10

### Added

- `--doctor` option added to check your system for potential problems to run tasks
- Create task file for jbang, make, just: `tk --init=jbang`, `tk --init=make`, `tk --init=just`
- hex package manager: mix and rebar3 support

## 0.4.0 - 2022-08-09

### Added

- Bazel support
- Poetry support
- Maven & Gradle start for Spring Boot and Quarkus
- Makefile: use mmake if available

## 0.3.0 - 2022-08-08

### Added

- CMake ad Conan support
- Swift package manager support
- [JBang](https://www.jbang.dev/) support: jbang-catalog.json
- Adjust project/package managers' display

## 0.2.0 - 2022-08-07

### Added

- Package Manager support: maven, gradle, sbt, cargo, composer etc
- Composer scripts support
- vanilla shell script task.sh support: use `tk --init=shell` to generate `task.sh` file

### Changed

- Command line with pipes supported in Markdown: `curl --silent https://httpbin.org/ip | jq '.origin'`
- Yarn support: if `"packageManager"` in `package.json` contains `yarn`, then use `yarn run` instead of `npm run`
- Ignore runner whe no tasks found

## 0.1.0 - 2022-08-05

### Added

- Task Runner support: make, npm, deno, just, fleet, Rakefile, invoke, task, cargo-make, proc, markdown
- .env support by default: `tk --no-dotenv` to disable
