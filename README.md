Task Keeper
=================
tk(Task Keeper) is a tool to manage tasks from different task files,
such as `Makefile`,`justfile`, `package.json` , `deno.json` etc.,
and call tasks from different project management tools,
such as `Apache Maven`, `Gradle`, `Cargo` and `npm` etc.

![Task Keeper](./screenshot.png)

**Bonus**: sq(Squirrel) is a command-line snippets keeper to manage cli snippets.

# Features

* List tasks from different task files: `tk --list`
* Invoke task: `tk task_name`
* Invoke task from a runner: `tk --runner=npm start`
* .env and [dotenvx](https://dotenvx.com/) support by default: `tk --no-dotenv` to disable
* `--doctor` support: check your system for potential problems to run tasks. The exit code is 1 if there is any problem, so it
  can be used in CI. Suggestions are not problems
* Execute command line: `tk -- node hello.js` with a correct language version and PATH
* Notification: save task output to OSS or send notification to NATS server

# How to get started?

* Install by cargo: `cargo install task-keeper` (or `cargo binstall task-keeper`)
* Mac: `brew tap linux-china/tap; brew install task-keeper`
* Using [nix](https://nix.dev/):
    * try without installing: `nix shell github:linux-china/task-keeper`
    * install: e.g. `nix profile install github:linux-china/task-keeper`
* Download pre-built binary from [GitHub Releases](https://github.com/linux-china/task-keeper/releases)

After installation, execute `tk --help` for usage. Some commands as following:

* list tasks: `tk --list`
* list tasks as JSON for IDE plugins or scripts: `tk --list --json`. If tasks of a runner can't be listed, such as for a syntax
  error in `justfile`, the reason is printed to stderr, and the exit code is still 0. So is `tk --summary`, which lists names only
* execute task: `tk task_name`

`tk task_name` lists tasks of all task runners first, because the task is executed by each runner that has it. Some runners
execute a command for it, such as `cargo xtask --help` or `rake -AT`. These commands are executed at the same time, so the
slowest one decides how long it takes. Please use `tk -r make task_name` to skip other runners.

Pick and run a task with [fzf](https://github.com/junegunn/fzf) and [jq](https://jqlang.org/):

```shell
tk --list --json | jq -r '.runners[].tasks[] | "\(.command)\t\(.description)" | split("\n")[0]' | fzf | cut -f1 | sh
```

# Why task keeper?

Sorry, I got lost in different task files and management tools, and sometimes I even cannot remember how to run them.

* Find tasks: `Makefile`,`justfile`, `package.json`, `deno.json`, `Taskfile.yml`, `tasks.py`, `README.md` etc., and
  too many task files to check tasks.
* Run task: `just taskName`, `npm run task_name`, `deno task task_name`, `composer run-script task_name` etc
* Check outdated deps: `mvn versions:display-dependency-updates`, `./gradlew dependencyUpdates`, `npm outdated` etc
* Build project: `mvn -DskipTests package`, `./gradlew assemble`, `cargo build` etc

Too many differences, I want to save my brain and keyboard, and you know MacBook keyboard's price tag is $400+.

# Task runners support

* make(GNUmakefile, makefile, Makefile): https://www.gnu.org/software/make/manual/make.html, [Modern Make](https://github.com/tj/mmake) support
* ant(build.xml): https://ant.apache.org/
* npm(package.json): https://docs.npmjs.com/cli/v8/using-npm/scripts
* jake(jakefile.js): https://jakejs.com , task arguments supported: `tk greet - Bob Hi` or `tk 'greet[Bob,Hi]'`
* deno(deno.json, deno.jsonc): https://deno.land/manual/tools/task_runner
* composer(composer.json): https://getcomposer.org/doc/articles/scripts.md
* just(justfile, .justfile): https://github.com/casey/just , modules and aliases supported: `tk a::b::hello`. Private recipes are not listed
* rake(Rakefile, Rakefile.rb): https://ruby.github.io/rake/ , task arguments supported: `tk 'greet[Bob,Hi]'`
* invoke(tasks.py): https://www.pyinvoke.org/
* task(Taskfile.yml): https://github.com/go-task/task  https://www.sobyte.net/post/2022-04/taskfile/
* cargo-make(Makefile.toml):  https://github.com/sagiegurari/cargo-make
* JBang(jbang-catalog.json): https://www.jbang.dev/documentation/guide/latest/alias_catalogs.html
* proc(Procfile): https://devcenter.heroku.com/articles/procfile . `PORT` is 8000 if it's not set, unless the command has its
  own default value, such as `${PORT:-5000}`
* Bun Shell(Taskfile.ts): https://bun.sh/docs/runtime/shell
* usql(queries.sql): https://github.com/xo/usql/
* Markdown(README.md): shell code block support
* task.sh: vanilla shell script, `tk --init shell` to create one. Tasks are listed by executing `./task.sh` without arguments,
  which should only print a line such as `commands: start, stop`. The script is not executed if it doesn't contain `commands:`
* VS Code Tasks(.vscode/tasks.json): https://code.visualstudio.com/docs/editor/tasks . `shell`, `process`, `npm`, `cargo`
  (rust-analyzer) and `cppbuild` (C/C++) tasks are supported. Other types are not listed, and refused if they are executed by
  name. Tasks in `dependsOn` are executed first, in parallel unless `dependsOrder` is `sequence`. Tasks with `hide` are
  not listed, but they can be executed by name. Shell tasks are run by `sh`, or `cmd` on Windows, unless `options.shell` is
  given. As in VS Code, `args` of the shell should contain `-c`, such as `{"executable": "bash", "args": ["-c"]}`.
  `command` of `process` tasks is a program, whose path may contain spaces. If there is no such program, it's taken as a
  command line, such as `cargo build`, which VS Code doesn't support
* zed Tasks: https://zed.dev/docs/tasks . They are run by `sh`, or `cmd` on Windows, unless `shell` is given, such as
  `{"program": "bash"}`
* poe: batteries included task runner that works well with pyproject.toml https://github.com/nat-n/poethepoet .
  Private tasks, such as `_build`, are not listed, because poe refuses to execute them directly
* uvs: `[tool.rye.scripts]` in `pyproject.toml` https://rye.astral.sh/guide/pyproject/#toolryescripts . uv is required, but rye
  is not. Items of `chain` are other scripts, or commands in `.venv`, such as `{ chain = ["lint", "pytest -v"] }`. They are
  checked first, and nothing is executed if any of them is not found
* argc: a Bash-based command runner https://github.com/sigoden/argc
* Amber: A language compiled to bsh/zsh/ksh https://amber-lang.com/
* nur: a task runner based on nu shell https://github.com/ddanier/nur
* cargo-xtask: https://github.com/linux-china/xtask-demo
* go-xtask: https://github.com/linux-china/xtask-go-demo
* grunt(Gruntfile.js, Gruntfile.coffee etc.): https://gruntjs.com/
* gulp(gulpfile.js, gulpfile.mjs, gulpfile.ts, gulpfile.babel.js etc.): https://gulpjs.com/

### Bun Shell - Taskfile.ts

[Bun Shell](https://bun.sh/docs/runtime/shell) is a nice feature from Bun to make shell scripting with JavaScript &
TypeScript fun.

Now Task Keeper support `Taskfile.ts` with Bun Shell, and you can use the following code to run tasks:

```typescript
import {$} from "bun";

export async function hello() {
    await $`echo Hello World!`;
}

export async function list_js() {
    await $`ls *.js`;
}
```

Then execute `tk hello` to run the task with Bun Shell.

For more, please refer [bunt.js](./src/runners/stubs/bunt.js)

# .env files

`tk` loads the following files to run tasks, and a file overrides the ones before it. `sq` does the same, except for `.flaskenv`.

1. `.env`
2. `.flaskenv`: in the current directory only
3. `.env.{profile}`: such as `.env.production` for `NODE_ENV=production`

`.env` and `.env.{profile}` are searched from the current directory to the root directory. The profile is given by `NODE_ENV`,
`RUN_ENV`, `APP_ENV`, `SPRING_PROFILES_ACTIVE`, `MISE_ENV`, `STELA_ENV` or `SECRETSPEC_PROFILE`, and they can be set in `.env` too.

Environment variables that are already set are never overridden: `PORT=9000 tk start` works even if `.env` has `PORT=8000`,
and secrets from CI are kept. It also means that `PATH` in `.env` is ignored.

# Language version detection and PATH

Task Keeper uses `.java-version`, `.node-version`, `.python-version`  files to detect a language version and bound with
local installed SDK.

To make task runner run tasks smoothly, Task Keeper will append the following directories to `PATH` automatically:

* `node_modules/.bin`
* `venv/bin` or `.venv/bin`
* `vendor/bin`
* `bin`
* `.bin`

For example, if you use Python virtual env to manage your project, Task Keeper will add `venv/bin` to `PATH`
automatically, and you don't need to do anything.

```
hello:
  python hello.py
```

**Tips**: you can use double dash to run command with language detection and correct `PATH`,
such as `tk -- mvn spring-boot:run`. To make life easy, and you can use `alias e='tk --'` to create an alias,
then you can run `e mvn spring-boot:run` to run your project.

# Package manager support

### Common tasks for all package managers:

* init: create a project by manager `mvn archetype:generate`, `npm init`, `cargo new xxx` etc
* install: install all dependencies `npm install`, `dependency:resolve`
* compile: compile source code, not available for some script languages
* build: cargo: `tk build -- --release`, maven: `mvn -DskipTests clean package`, npm: `npm run build`
* start: start project `go run .`
* test: run test npm: `npm test`, maven: `mvn test`, cargo: `cargo test`, go: `go test ./...`
* doc: generate documentation `mvn javadoc:javadoc`
* deps: list all dependencies
* clean: clean build artifacts, maven: `mvn clean`, cargo: `cargo clean`
* outdated: display outdated dependencies `go list -u -m all`. All package managers of the project are executed, even if one of
  them fails, because npm, pnpm, Yarn 1, Bundler and Hex exit with 1 if there are outdated dependencies. The exit code of `tk` is
  that of the first failure
* update: update outdated dependencies `go get -u ./...`

**Attention**: if package manager's task name is in a task runner, and task keeper will not execute package manager's
command. If tasks of a runner can't be listed, such as for a syntax error in `justfile`, `tk clean` fails instead of executing
`cargo clean`, because `justfile` may have its own `clean`. Please use `tk -r cargo clean` in this case.

### Apache Maven

Available

### [Kotlin Toolchain](https://kotlin-toolchain.org)

Available

### Gradle

Available.

- `start`: available if the build file has the plugin of Spring Boot(`bootRun`), Quarkus(`quarkusDev`) or `application`(`run`).
  Aliases, such as `alias(libs.plugins.spring.boot)`, are looked up in `gradle/libs.versions.toml`
- `sbom`: generated CycloneDX files under `build/reports/cyclonedx-direct`

### Sbt

Please add [sbt-updates](https://github.com/rtimush/sbt-updates) and DependencyTreePlugin as global plugins.
`$HOME/.sbt/1.0/plugins/plugins.sbt` with the following code:

```
addSbtPlugin("com.timushev.sbt" % "sbt-updates" % "0.6.3")
addDependencyTreePlugin
```

### bld

Available.

[bld](https://rife2.com/bld) is a new build system that allows you to write your build logic in pure Java.

### npm

Available

* If `npm-check` command available, `npm-check -u` will be used as `outdated` task.
* `yarn`, `pnpm`, `bun` support: detected by `packageManager` of `package.json`, or the lock file. For a package of a monorepo,
  they are looked up in parent directories until the root of the workspace or the Git repository, and the nearest one is used.
* Hooks, such as `prebuild` and `postbuild` of `build`, are not listed, but `tk prebuild` works. They are listed for Yarn 2+, and
  pnpm 8 or earlier declared by `packageManager`, which don't execute them with `build` by default.

### Cargo

Available. Please install `cargo-tree`, `cargo-outdated`.

### Blood

Available. Please refer [Blood](https://blood-lang.org/)

`tk install` runs `blood pkg fetch`, or `blood pkg lock` if there is no `package.lock`, which creates it and fetches
dependencies too. For a member of a workspace, `package.lock` is next to `workspace.blood`.

### Composer

Available. `build`, `start`, `test`, `doc` and `clean` require the script with the same name in `composer.json`, but `start` is
always available for Laravel(`artisan`) and CodeIgniter(`spark`).

Scripts of Composer's events, such as `post-install-cmd`, are not listed. Arguments are passed to the script:
`tk test --filter=Foo` runs `composer run-script test -- --filter=Foo`.

### Bundler

Available

### Go Module

Available. `tk test` runs tests of all packages by `go test ./...`. If packages are given, only they are tested, such as
`tk test - ./pkg` or `tk test -v ./pkg`. Flags for a single package, such as `-fuzz`, require it: `tk test - . -fuzz FuzzFoo`.

### CMake

Available. If `conanfile.txt` or `conanfile.py` detected, `install` and `deps` tasks are available with [Conan 2](https://conan.io).

Default build directory is `cmake-build-debug`, and `cmake-build-release` for `tk release`. You can override both by
`CMAKE_BINARY_DIR=_build tk build`. An empty value is the same as unset, and `~/` is expanded.

`tk build` configures the project first if necessary, and always if `CMAKE_BINARY_DIR` is set, because the directory is
shared with `tk release`. If `conan_toolchain.cmake` is generated in the build directory by `tk install`, it's used as the
toolchain file. A directory configured without it is configured from scratch by `cmake --fresh`, which requires CMake 3.24
and drops options given before, such as `-DFOO=ON`.

`tk install` is for `tk build`. `tk release` installs dependencies of Conan by itself, and builds missing packages from source:
`conan install . -s build_type=Release --output-folder=cmake-build-release --build=missing`. It's executed again only if
`conanfile.txt`, `conanfile.py` or `conan.lock` is modified, and not at all if Conan isn't installed, or the directory is
configured with your own `CMAKE_TOOLCHAIN_FILE`. For other options, such as a profile, please execute `conan install` with the
same `build_type` and `--output-folder` before `tk release`.

`tk test` builds the project like `tk build`, and then runs `ctest --test-dir cmake-build-debug -C Debug`, which requires CMake
3.20. Arguments are passed to `ctest`, such as `tk test --output-on-failure`.

### Meson

Available. The build directory is the subdirectory configured by `meson setup`. If there are more, `builddir` is preferred, and
then the first one by name. If there is none, `builddir` is configured first.

### xmake

Available. `tk install` installs packages of `add_requires` by `xmake require`, and `tk update` upgrades them by
`xmake require --upgrade`. xmake asks for confirmation, so please use `tk install -y` without a terminal, such as in CI.

Please run `xmake install` directly to install the build artifacts, `/usr/local` by default on Linux and macOS.

### Swift

Available. Please install [swift-outdated](https://github.com/kiliankoe/swift-outdated) for `outdated` operation,
and add [swift-docc-plugin](https://github.com/swiftlang/swift-docc-plugin) to `Package.swift` for `doc` operation.

### Bazel

Available if `MODULE.bazel`, `REPO.bazel`, `WORKSPACE.bazel`, `WORKSPACE`, `BUILD.bazel` or `BUILD` detected.

All targets `//...` are used by default. If targets are given, only they are used, such as `tk test - //foo:bar`.

### Python

Available with the following tools:

* [poe](https://github.com/nat-n/poethepoet): `[tool.poe]` detected in `pyproject.toml`
* [uv](https://github.com/astral-sh/uv): if `uv.lock` or `[tool.uv]` detected in `pyproject.toml`
* [Poetry](https://python-poetry.org/): if `[tool.poetry]` detected in `pyproject.toml`. Without it, `poetry.lock` or
  `build-backend = "poetry.core.masonry.api"` is detected if the project doesn't use uv or pipenv. `tk clean` removes `dist/`,
  the output directory of `poetry build`
* [Invoke](https://www.pyinvoke.org/index.html): a Python library for managing shell-oriented subprocesses and
  organizing executable Python code into CLI-invokable tasks.
* [pipenv](https://pipenv.pypa.io/en/latest/)
* requirements.txt: by `uv pip` if `uv` is installed and `.venv` exists, otherwise by `pip`. It's ignored if the project uses uv,
  Poetry or pipenv

You can use `uv` to install these tools:

- `uv tool install poethepoet`
- `uv tool install poetry`
- `uv tool install invoke`

They are found in `~/.local/bin` even if it's not in `PATH`, and preferred to those in `PATH`.

### Lein

Available.

Please set up antq for outdated dependencies. `$HOME/.lein/profiles.clj`

```clojure
{
 :user
 {:dependencies [[com.github.liquidz/antq "RELEASE"]]
  :aliases {"outdated" ["run" "-m" "antq.core"]}
 }
}
```

### Mix package manager

Available.

### Rebar3 package manager

Available.

### Dart package manager

Available.

### Zig Build System

Available.

### task - Taskfile.yml

if you use JetBrains IDE to edit Taskfile.yml, please add `$schema` comment on top of Taskfile.yml for completion.

```yaml
# $schema: https://taskfile.dev/schema.json
version: '3'

tasks:
  hello:
    cmds:
      - echo 'Hello World from Task!'
    silent: true
```

Task options and params are available as `{{.CLI_ARGS}}`, and leading `NAME=value` params are variables:
`tk hello - NAME=Jackie --option1` runs `task hello NAME=Jackie -- --option1`.

All file names of go-task are supported, such as `taskfile.yml` and `Taskfile.dist.yml`. Wildcard tasks are supported too:
`tk start:web` runs the task `start:*`, if no task runner has a task named `start:web`.

The command is `go-task`, or `task` if it's not found. `task` of [Taskwarrior](https://taskwarrior.org/) is ignored.

### Amber - Amberfile

```
/// hello task
pub fun hello() {
  echo("hello")
}

/// world task
pub fun world() {
  echo("world")
}
```

### xtask for Rust and Golang

* cargo-xtask: https://github.com/linux-china/xtask-demo . The alias `xtask` is required, such as in `.cargo/config.toml`,
  because tasks are executed by `cargo xtask`
* go-xtask: https://github.com/linux-china/xtask-go-demo . `xtask/main.go` is required, and it can use other files in `xtask`

### usql with  queries.sql

You can run [usql](https://github.com/xo/usql/) with `queries.sql`:

```sql
-- DSN_URL=sqlite://demo.sqlite3

-- QUERY all_users
SELECT * FROM users;

-- QUERY get_user :one
SELECT * FROM users WHERE id = 1;
```

The database can also be given by the environment variable `DSN_URL`, or `DSN_URL` in `.env`, which overrides the one in
`queries.sql`. Its password is printed as `***` by `--verbose`.

Values of named parameters, such as `:name`, are asked for in the terminal:

```sql
-- QUERY find_users
SELECT * FROM users WHERE name = :name LIMIT :size;
```

They are passed as strings, such as `'Alice'`, which are converted by the database. If it doesn't convert them, please use
`CAST`, such as `length(name) > CAST(:min AS INTEGER)` for SQLite. Integers after `LIMIT`, `OFFSET`, `FETCH FIRST`,
`FETCH NEXT` and `TOP` are not quoted, because `LIMIT '10'` is a syntax error in MySQL.

SQL Types support now:

- QUERY: query data
- EXEC: update data
- MIGRATE: schema migration

The case of types and blanks before `--` are ignored, so `-- exec purge` is a header too. It should follow a statement that
ends with `;`, and only options such as `:one` are allowed after the name, otherwise it may be a comment, such as
`-- query active users only`. `-- EXEC purge` without blanks before it is always a header.

If a comment looks like a header, such as `-- EXCE purge`, or `-- exec purge` in the middle of a statement, a warning is
displayed, and the task that contains it is not executed, because the SQL after it may belong to another task.

### Tasks from README.md

Task keeper will parse README.md and extract tasks with the following code block format:

~~~markdown
```shell {#task_name}
curl https://httpbin.org/ip
```
~~~

The task name runs up to a blank or `}`, so names such as `{#db:migrate}` and `{#docs.build}` are supported. Separate
classes and attributes with a space: `{#task_name .deno desc="my task"}`.

Now only `shell`, `sh`, `bash`, `javascript` and `typescript` are supported. `bash` blocks are run by `bash`, and those of
`shell` and `sh` by `sh`.

Run JavaScript/TypeScript by `node`, `deno` or `bun`:

~~~markdown
```javascript {#task_name .deno}
console.log("hello world");
```
~~~

Without one of these classes, `bun` is used if it's installed, otherwise `node`. Other classes, such as `.copy`, are
ignored.

# Task options/params and global options

* Multiple tasks: `tk clean build`. All names are checked first, and nothing is executed if any task is not found
* Task options: `tk hello --name linux_china`
* Task params: `tk hello - Jackie --option1`, use `-` to separate task params
* Global options for command:  `tk hello -name Jack -- --verbose`, use `--` double dash to separate global options

Arguments are passed to the task, or refused with an error if it's impossible, but never ignored:

* Procfile, VS Code, Zed tasks: both are appended to the command of the task, and `--` is inserted for npm, such as
  `npm run build -- --watch`. They are refused if the command line is not a single command, such as `a | b` or `a && b`, and
  by VS Code tasks that only run `dependsOn`. Dependencies don't get them
* Code blocks of README.md: `$1`, `$2` and `$@` in shell, `process.argv` in Node.js and Bun, `Deno.args` in Deno, and arguments
  of `main` in Java. Global options are those of `sh`, `bash`, `node`, `deno run`, `bun run` or `jbang run`, such as
  `tk hello -- --allow-net` for Deno
* Taskfile.ts: arguments of the function, such as `export async function hello(name: string)` for `tk hello - Jackie`
* Amberfile: arguments of the function, whose type should be `Text`
* jake: arguments before the first option are those of the task, so `tk greet - Bob Hi --quiet` runs
  `jake greet[Bob,Hi] --quiet`. `name=value` is an environment variable, as in jake. Arguments with `,` or `[` are refused,
  because jake can't escape them

# Todo

## Task Runners

* mask(maskfile.md): https://github.com/jacobdeichert/mask
* Pants Build System: https://github.com/pantsbuild/pants
* [Jake](https://github.com/AstraBert/jake): Make-like task executor for Unix OS

# Package Managers

* realize(.realize.yaml): https://github.com/oxequa/realize

# Version detection

Task Keeper will detect a version configuration file and adjust the environment variables to run tasks.

Versions are compared by parts, and the `v` prefix is optional: `20.1` matches `20.1.0`, but not `20.10.0`.
If several installed versions match, the latest one is used, and pre-releases are used only if there is no other one.
If the version is not found, and the default one in `PATH` doesn't match either, a warning is printed, and tasks run with the default one.

### Python

`.python-version` is used for version management for [pyenv](https://github.com/pyenv/pyenv).

### Java

`.java-version` is used for version management, and values as following:

* 17: OpenJDK distributed by https://adoptium.net/
* 21.0.2-graalce: GraalVM, and `GRAALVM_HOME` is set too

Task Keeper will try to find Java from `$HOME/.jbang/cache/jdks` or `$HOME/.sdkman/candidates/java/`.

Some distributions of GraalVM are named by the version of GraalVM: `23.1.13.1+1-nik` is Java 21, so it's used for `21`, not `23`,
if no other JDK 21 is installed by SDKMAN.

Without `.java-version` and `.sdkmanrc`, `<java.version>`, `<maven.compiler.release>` or `<maven.compiler.source>` in
`pom.xml` is used, and `1.8` is Java 8. The toolchain in `build.gradle` or `build.gradle.kts` is the JDK to compile, not to run
Gradle, so it's used only if neither `JAVA_HOME` nor `java` in `PATH` is available.

`.sdkmanrc` support, and set HOME and PATH environment variables automatically. Please refer https://sdkman.io/usage#env
for detail.

### Node.js

`.node-version` is used for Node.js version management, and values as following:

* 18: match a major version of Node.js
* 16.16.0: match version of Node.js

Task Keeper will try to find Node from `$HOME/.nvm/versions/node` or `$HOME/.volta/tools/image/node`.

# sq(Squirrel)

sq is a command-line snippets keeper to manage cli snippets, and it's based on Just command runner.

- List snippets: `sq list`
- Add snippet: `sq add snippet_name`. The command is saved literally, and `{{` is escaped as `{{{{`. Please use `sq edit` for just features, such as parameters and `{{name}}` interpolation.
- Edit snippet: `sq edit snippet_name`. sq uses `EDITOR` environment variable to open snippets justfile, and arguments are supported, such as `EDITOR="code --wait"`.
- Run snippet: `sq snippet_name`. Snippets run in the current directory, and `{{justfile_directory()}}` is `$HOME/.tk`.

Snippets justfile: `$HOME/.tk/snippets.just`.

# Shell completion

- sq: `sq completion <shell>`, and zsh/PowerShell completion includes snippet names. `sq completion --oh-my-zsh` installs zsh completion as oh-my-zsh plugin.

# Notification

Please set `TK_TASK_ID` for task unique name, and Task Keeper will send notification when the task finished,
including the command line after double dash, such as `tk -- npm run build`.
If the task can't be started, such as a missing command, the status is 1 and the reason is in `stderr`.

Passwords of URLs are replaced with `***` in arguments and outputs, such as `postgres://user:***@host/db`, but the output in
your terminal is not changed. Other secrets, such as tokens or `--password xxx`, are not detected, so please don't print them.

* NATS: `NATS_URL` environment variable to set NATS server URL, and `task-keeper` as subject. One message for each task.
  If the message is larger than `max_payload` of the server, 1 MB by default, only the end of `stdout` and `stderr` is kept, and
  `truncated` is `true`.
* Output saved on OSS: `TK_TASK_ID` environment variable to set OSS object name, such as `tasks/random-uuid`.
  With multiple tasks, such as `tk lint test`, the object contains outputs of all tasks.
  Exit code of the first failed task, or 0, and task names are saved as metadata `x-amz-meta-status` and `x-amz-meta-command`.
    - `S3_ENDPOINT_URL`: such as `http://minio.example.com:9000`
    - `S3_ACCESS_KEY`: access key for S3
    - `S3_SECRET_KEY`: access secret for S3
    - `S3_BUCKET`: bucket name for S3
    - `S3_REGION`: region for S3, such as `us-east-1`
    - `S3_VIRTUAL_STYLE`: `true` or `1` to use virtual-hosted-style requests. You don't need to set this for MinIO,
      or for AWS and Aliyun OSS(`*.aliyuncs.com`), which use virtual-hosted-style requests automatically.
      Please set it for other services that don't accept path-style requests.

If notification fails, the reason is printed to stderr, and the exit code is still that of the task.
A service that doesn't respond is given up after 30 seconds, or longer for uploading more than 1 MB of output.

If a task starts a server in the background, please redirect its output to a file, such as `server > server.log 2>&1 &`.
Otherwise the server is terminated when it prints anything after `tk` exits, because its output is read by `tk`.

If a task calls `tk` again, no notification is sent for the inner tasks, because their output is part of the task's
output. Please set another `TK_TASK_ID` for the inner `tk` if you want it.

**Tips**: Notification is useful for CI/CD.

# How to add a new task runner?

* Create a new Ruts file in `src/runners` directory, such as `myrunner.rs`
* Add the runner to `RUNNERS` in `src/runners/mod.rs`, which is used to list and run tasks, and by `tk --doctor`
* Add the runner to `run_task`, `get_runner_file_name` and `get_runner_web_url` in the same file

# References

* The Ultimate Guide to Gemfile and
  Gemfile.lock: https://blog.saeloun.com/2022/08/16/understanding_gemfile_and_gemfile_lock
* Your Makefiles are wrong: https://tech.davis-hansson.com/p/make/
* Learn Makefiles With the tastiest examples: https://makefiletutorial.com/
* Taskfile: a modern alternative to Makefile - https://itnext.io/taskfile-a-modern-alternative-to-makefile-6b3f545f77bd
* Task Runner Census 2025: https://aleyan.com/blog/2025-task-runners-census/
* [vstask](https://lib.rs/crates/vstask): A command-line tool to run VS Code tasks from the terminal.

# Task scripts demo in Markdown

```shell {#demo}
$ curl https://httpbin.org/get
$ curl -X POST https://httpbin.org/post
```

```shell {#myip desc="get my internet ip address"}
curl --silent https://httpbin.org/ip | jq '.origin'
```

```shell {#demo2}
curl https://httpbin.org/ip \
    --user-agent "Task Keeper/0.1.0" \
    --silent
curl https://httpbin.org/headers
```

```typescript {#js2 .deno}
let name: string = "linux_china";
console.log(name);
```
