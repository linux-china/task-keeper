//! Notifications of `TK_TASK_ID`, received by fake S3 and NATS servers
#![cfg(unix)]

mod common;

use common::{interrupt, INTERRUPTED, SERVER};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Received = Arc<Mutex<Vec<String>>>;

/// Start a server on a random port, and return its address and what it receives.
fn start_server(handle: fn(TcpStream, &Received)) -> (String, Received) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let received = Received::default();
    let server_received = received.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let received = server_received.clone();
            std::thread::spawn(move || handle(stream.unwrap(), &received));
        }
    });
    (address, received)
}

/// Record `<path> <status> <command>\n<body>` of uploaded objects.
fn handle_s3(stream: TcpStream, received: &Received) {
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    loop {
        let mut request = String::new();
        if reader.read_line(&mut request).unwrap_or(0) == 0 {
            return;
        }
        let mut headers = std::collections::HashMap::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            match line.trim_end().split_once(':') {
                Some((name, value)) => headers.insert(name.to_lowercase(), value.trim().to_string()),
                None => break,
            };
        }
        let mut body = vec![0; headers["content-length"].parse().unwrap()];
        reader.read_exact(&mut body).unwrap();
        received.lock().unwrap().push(format!(
            "{} {} {}\n{}",
            request.split(' ').nth(1).unwrap(),
            headers["x-amz-meta-status"],
            headers["x-amz-meta-command"],
            String::from_utf8(body).unwrap()
        ));
        writer
            .write_all(b"HTTP/1.1 200 OK\r\nETag: \"1\"\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
    }
}

/// Record `<task_id> <command_name> <status>` of published messages.
fn handle_nats(stream: TcpStream, received: &Received) {
    serve_nats(stream, |payload| {
        let message: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(message["truncated"], false);
        received.lock().unwrap().push(format!(
            "{} {} {}",
            message["task_id"].as_str().unwrap(),
            message["command_name"].as_str().unwrap(),
            message["status"]
        ));
    });
}

/// Record JSON of published messages.
fn handle_nats_json(stream: TcpStream, received: &Received) {
    serve_nats(stream, |payload| received.lock().unwrap().push(payload));
}

fn serve_nats(stream: TcpStream, on_message: impl Fn(String)) {
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    let info = r#"INFO {"server_id":"1","version":"2.10.0","max_payload":1048576,"proto":1}"#;
    writer.write_all(format!("{}\r\n", info).as_bytes()).unwrap();
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        if line.starts_with("PING") {
            writer.write_all(b"PONG\r\n").unwrap();
        } else if line.starts_with("PUB task-keeper ") {
            let size: usize = line.split_whitespace().last().unwrap().parse().unwrap();
            let mut payload = vec![0; size + 2];
            reader.read_exact(&mut payload).unwrap();
            payload.truncate(size);
            on_message(String::from_utf8(payload).unwrap());
        }
        line.clear();
    }
}

/// Run tk with `TK_TASK_ID=id1` in a directory with tasks of README.md, VS Code, uvs and CMake.
fn run_tk(args: &[&str], env_vars: &[(&str, &str)]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    tk(dir.path(), args, env_vars).output().unwrap()
}

/// Command of `run_tk`, and the tasks are created in the directory
fn tk(dir: &Path, args: &[&str], env_vars: &[(&str, &str)]) -> Command {
    write_tasks(dir);
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap());
    let mut command = Command::new(env!("CARGO_BIN_EXE_tk"));
    // the tests may be run by tk with notifications enabled
    for name in ["TK_REPORTED_TASK_ID", "S3_BUCKET", "S3_REGION", "S3_VIRTUAL_STYLE", "NATS_URL"] {
        command.env_remove(name);
    }
    command
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("PATH", path)
        .env_remove("CMAKE_BINARY_DIR")
        .env("NO_PROXY", "*")
        .env("TK", env!("CARGO_BIN_EXE_tk"))
        .env("TK_TASK_ID", "id1")
        .envs(env_vars.iter().copied());
    command
}

fn write_tasks(dir: &Path) {
    let tasks = [
        ("a", "echo out-a"),
        ("b", "echo out-b >&2; exit 3"),
        ("same-id", "$TK a"),
        ("other-id", "TK_TASK_ID=id2 $TK a"),
        // 1.4 MB, and more in JSON because of line breaks
        ("large", "yes 日志 | head -n 200000; echo end; echo reason >&2; exit 3"),
    ];
    let text: String = tasks
        .iter()
        .map(|(name, code)| format!("```shell {{#{}}}\n{}\n```\n\n", name, code))
        .collect();
    // executed by stdin of the stub, which prints it
    let text = text + "```javascript {#js .node}\nconsole.log(1)\n```\n";
    std::fs::write(dir.join("README.md"), text).unwrap();
    std::fs::create_dir(dir.join(".vscode")).unwrap();
    let vscode_tasks = r#"{"tasks": [
        {"label": "vs-build", "type": "shell", "command": "echo out-build", "dependsOn": ["vs-gen"]},
        {"label": "vs-gen", "type": "shell", "command": "echo out-gen"},
        {"label": "vs-missing", "type": "process", "command": "tk-no-such-command", "dependsOn": ["vs-gen"]}
    ]}"#;
    std::fs::write(dir.join(".vscode/tasks.json"), vscode_tasks).unwrap();
    let scripts = r#"
[tool.rye.scripts]
one = ["sh", "-c", "echo out-one"]
two = ["sh", "-c", "echo out-two; exit $EXIT_CODE"]
three = ["sh", "-c", "echo out-three"]
missing = ["tk-no-such-command"]
broken = { chain = ["one", "missing"] }
nested = { chain = ["one", "two"] }
all = { chain = ["nested", "three"] }
cancelled = { chain = ["one", "server", "three"] }
"#;
    let scripts = format!("{scripts}server = [\"sh\", \"-c\", \"{SERVER}\"]\n");
    std::fs::write(dir.join("pyproject.toml"), scripts).unwrap();
    std::fs::write(dir.join("CMakeLists.txt"), "").unwrap();
    std::fs::write(dir.join("Gemfile"), "").unwrap();
    std::fs::write(dir.join("pubspec.yaml"), "").unwrap();
    std::fs::write(dir.join("WORKSPACE"), "").unwrap();
    std::fs::create_dir(dir.join("bin")).unwrap();
    // `uv` is only required to be available
    for (name, script) in [
        ("uv", ""),
        ("cmake", "echo cmake $1; exit $EXIT_CODE"),
        ("bundle", "echo out-bundle; exit 1"),
        ("dart", "echo out-dart"),
        ("node", "cat; echo; echo args $@; echo err >&2; exit $EXIT_CODE"),
        // available, but it can't be started
        ("bazel", "#!/no-such-interpreter"),
    ] {
        let path = dir.join("bin").join(name);
        let script = if script.starts_with("#!") { script.to_owned() } else { format!("#!/bin/sh\n{}\n", script) };
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn s3_env_vars(endpoint: &str) -> [(&str, &str); 5] {
    [
        ("S3_BUCKET", "bucket"),
        ("S3_ENDPOINT_URL", endpoint),
        ("S3_ACCESS_KEY", "access"),
        ("S3_SECRET_KEY", "secret"),
        ("S3_REGION", "us-east-1"),
    ]
}

#[test]
fn test_s3_object_has_outputs_of_dependencies() {
    let (address, received) = start_server(handle_s3);
    let endpoint = format!("http://{}", address);
    let output = run_tk(&["vs-build"], &s3_env_vars(&endpoint));
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(
        *received.lock().unwrap(),
        ["/bucket/id1 0 vs-build\nout-gen\nout-build\n"]
    );
}

#[test]
fn test_s3_object_has_outputs_of_all_tasks() {
    let (address, received) = start_server(handle_s3);
    let endpoint = format!("http://{}", address);
    let output = run_tk(&["a", "b"], &s3_env_vars(&endpoint));
    assert_eq!(output.status.code(), Some(3), "{:?}", output);
    assert_eq!(
        *received.lock().unwrap(),
        [
            "/bucket/id1 0 a\nout-a\n",
            "/bucket/id1 3 a b\n[tk] execute a\nout-a\n[tk] execute b\nout-b\n",
        ],
        "{:?}",
        output
    );
}

#[test]
fn test_s3_object_has_outputs_of_all_steps() {
    for (runner, task, exit_code, content) in [
        ("uvs", "all", "0", "out-one\nout-two\nout-three\n"),
        // stopped at the failed step
        ("uvs", "all", "3", "out-one\nout-two\n"),
        // configure, and then build
        ("cmake", "build", "0", "cmake -B\ncmake --build\n"),
        ("cmake", "build", "3", "cmake -B\n"),
    ] {
        let (address, received) = start_server(handle_s3);
        let endpoint = format!("http://{}", address);
        let mut env_vars = s3_env_vars(&endpoint).to_vec();
        env_vars.push(("EXIT_CODE", exit_code));
        let output = run_tk(&["-r", runner, task], &env_vars);
        assert_eq!(output.status.code().unwrap().to_string(), exit_code, "{:?}", output);
        assert_eq!(
            *received.lock().unwrap(),
            [format!("/bucket/id1 {} {}\n{}", exit_code, task, content)],
            "{:?}",
            output
        );
    }
}

/// tk continues with other package managers, and the status is still the exit code of tk
#[test]
fn test_s3_object_has_outputs_of_all_managers() {
    let (address, received) = start_server(handle_s3);
    let endpoint = format!("http://{}", address);
    let output = run_tk(&["outdated"], &s3_env_vars(&endpoint));
    assert_eq!(output.status.code(), Some(1), "{:?}", output);
    assert_eq!(
        *received.lock().unwrap(),
        [
            "/bucket/id1 1 outdated\nout-bundle\n",
            "/bucket/id1 1 outdated outdated\n[tk] execute outdated\nout-bundle\n[tk] execute outdated\nout-dart\n",
        ],
        "{:?}",
        output
    );
}

/// The reason is at the end of the output, after outputs of the previous steps
#[test]
fn test_s3_object_has_reason_of_start_failures() {
    for (args, name, output, command) in [
        (vec!["--", "tk-no-such-command", "x"], "tk-no-such-command", "", r#""tk-no-such-command" "x""#),
        (vec!["missing"], "missing", "", r#""tk-no-such-command""#),
        (vec!["broken"], "broken", "out-one\n", r#""tk-no-such-command""#),
        (vec!["vs-missing"], "vs-missing", "out-gen\n", r#""tk-no-such-command""#),
        // of a package manager
        (vec!["-r", "bazel", "test"], "test", "", r#""bazel" "test" "//...""#),
    ] {
        let (address, received) = start_server(handle_s3);
        let endpoint = format!("http://{}", address);
        let result = run_tk(&args, &s3_env_vars(&endpoint));
        assert_eq!(result.status.code(), Some(1), "{:?}", result);
        let received = received.lock().unwrap();
        assert_eq!(received.len(), 1, "{:?}: {:?}", args, result);
        let prefix = format!("/bucket/id1 1 {}\n{}TK-100500: failed to run tasks: ", name, output);
        assert!(received[0].starts_with(&prefix), "{:?}: {}", args, received[0]);
        let reason = format!("{}: No such file or directory (os error 2)\n", command);
        assert!(received[0].ends_with(&reason), "{:?}: {}", args, received[0]);
    }
}

/// `server` exits with 0, but the task is not finished
#[test]
fn test_s3_object_of_task_stopped_by_ctrl_c() {
    let (address, received) = start_server(handle_s3);
    let endpoint = format!("http://{}", address);
    let dir = tempfile::tempdir().unwrap();
    let output = interrupt(dir.path(), &mut tk(dir.path(), &["cancelled"], &s3_env_vars(&endpoint)));
    assert_eq!(output.status.code(), Some(130), "{:?}", output);
    assert_eq!(String::from_utf8_lossy(&output.stderr), INTERRUPTED);
    let reason = "TK-100504: interrupted, and the remaining tasks are not executed";
    assert_eq!(*received.lock().unwrap(), [format!("/bucket/id1 130 cancelled\nout-one\n{}\n", reason)]);
}

/// Tasks that are not found are never executed, and there is nothing to report
#[test]
fn test_no_message_if_task_is_not_found() {
    let (address, received) = start_server(handle_nats);
    let output = run_tk(&["a", "no-such-task"], &[("NATS_URL", &address)]);
    assert_eq!(output.status.code(), Some(1), "{:?}", output);
    assert!(received.lock().unwrap().is_empty(), "{:?}", received);
}

#[test]
fn test_output_of_code_block_executed_by_stdin() {
    for exit_code in ["0", "3"] {
        let (address, received) = start_server(handle_s3);
        let endpoint = format!("http://{}", address);
        let mut env_vars = s3_env_vars(&endpoint).to_vec();
        env_vars.push(("EXIT_CODE", exit_code));
        let output = run_tk(&["js", "--name", "x"], &env_vars);
        assert_eq!(output.status.code().unwrap().to_string(), exit_code, "{:?}", output);
        assert_eq!(
            *received.lock().unwrap(),
            [format!("/bucket/id1 {} js\nconsole.log(1)\nargs - --name x\nerr\n", exit_code)]
        );
        // still printed by tk
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.ends_with("\nconsole.log(1)\nargs - --name x\n"), "{}", stdout);
    }
}

#[test]
fn test_outputs_of_steps_are_printed_once() {
    let output = run_tk(&["-v", "all"], &[("EXIT_CODE", "0")]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in ["out-one", "out-two", "out-three"] {
        assert_eq!(stdout.lines().filter(|text| *text == line).count(), 1, "{}", stdout);
    }
}

#[test]
fn test_nats_messages() {
    for (args, messages) in [
        (vec!["a", "b"], vec!["id1 a 0", "id1 b 3"]),
        // command line after double dash
        (vec!["--", "sh", "-c", "exit 4"], vec!["id1 sh 4"]),
        // tk called by the task doesn't report the same ID again
        (vec!["same-id"], vec!["id1 same-id 0"]),
        (vec!["other-id"], vec!["id2 a 0", "id1 other-id 0"]),
        // failed to start, and the next task is not executed
        (vec!["missing", "a"], vec!["id1 missing 1"]),
        (vec!["--", "tk-no-such-command"], vec!["id1 tk-no-such-command 1"]),
    ] {
        let (address, received) = start_server(handle_nats);
        let output = run_tk(&args, &[("NATS_URL", &address)]);
        assert_eq!(*received.lock().unwrap(), messages, "{:?} {:?}", args, output);
    }
}

/// Arguments after `--` are used by the task too, such as `tk build -- --release`
#[test]
fn test_all_arguments_are_sent() {
    for (args, command_args) in [
        (vec!["js", "-", "Y=1", "--", "X=2"], vec!["Y=1", "X=2"]),
        (vec!["js", "--", "X=2"], vec!["X=2"]),
        (vec!["js", "--name", "x"], vec!["--name", "x"]),
        (vec!["js"], vec![]),
        // of a package manager
        (vec!["-r", "dart", "deps", "-", "Y=1", "--", "X=2"], vec!["Y=1", "X=2"]),
        (vec!["-r", "dart", "deps", "--", "--json"], vec!["--json"]),
        // passwords are replaced in all of them
        (vec!["js", "--", "postgres://u:s3cret@h/db"], vec!["postgres://u:***@h/db"]),
    ] {
        let (address, received) = start_server(handle_nats_json);
        let output = run_tk(&args, &[("NATS_URL", &address), ("EXIT_CODE", "0")]);
        assert!(output.status.success(), "{:?}: {:?}", args, output);
        // tk may exit before the server has read the message
        let deadline = Instant::now() + Duration::from_secs(5);
        while received.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let received = received.lock().unwrap();
        assert_eq!(received.len(), 1, "{:?}: {:?}", args, output);
        let message: serde_json::Value = serde_json::from_str(&received[0]).unwrap();
        assert_eq!(message["command_args"], serde_json::json!(command_args), "{:?}", args);
    }
}

/// The server refuses messages larger than `max_payload`, and the status was lost
#[test]
fn test_large_output_is_truncated_for_nats() {
    let (nats_address, messages) = start_server(handle_nats_json);
    let (s3_address, objects) = start_server(handle_s3);
    let endpoint = format!("http://{}", s3_address);
    let mut env_vars = s3_env_vars(&endpoint).to_vec();
    env_vars.push(("NATS_URL", &nats_address));
    let output = run_tk(&["large"], &env_vars);
    assert_eq!(output.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("Failed to send"), "{}", stderr);

    let messages = messages.lock().unwrap();
    assert_eq!(messages.len(), 1);
    // as large as possible
    assert!((1048576 - 10..=1048576).contains(&messages[0].len()), "{}", messages[0].len());
    let message: serde_json::Value = serde_json::from_str(&messages[0]).unwrap();
    assert_eq!((&message["status"], &message["truncated"]), (&3.into(), &true.into()));
    assert_eq!(message["stderr"], "reason\n");
    let stdout = message["stdout"].as_str().unwrap();
    assert!(stdout.ends_with("日志\nend\n"), "{:?}", stdout.lines().next_back());
    // the object on S3 has no such limit
    let objects = objects.lock().unwrap();
    assert_eq!(objects.len(), 1);
    assert!(objects[0].len() > 1400000 && objects[0].ends_with("end\nreason\n"), "{}", objects[0].len());
}

/// The output is still printed as it is, but passwords of URLs are not sent to the services
#[test]
fn test_passwords_are_not_sent() {
    let url = "postgres://u:s3cret@h/db";
    let script = r#"echo "out $1"; echo "err $1" >&2; exit 3"#;
    let rake_task = format!("greet[{}]", url);
    for (args, name, command_args) in [
        (vec!["--", "sh", "-c", script, "sh", url], "sh", vec!["-c", script, "sh", "postgres://u:***@h/db"]),
        // arguments of rake and jake are part of the task name
        (vec!["-r", "rake", &rake_task], "greet[postgres://u:***@h/db]", vec![]),
        // not started, and the reason has the command line
        (vec!["--", "tk-no-such-command", url], "tk-no-such-command", vec!["postgres://u:***@h/db"]),
    ] {
        let (nats_address, messages) = start_server(handle_nats_json);
        let (s3_address, objects) = start_server(handle_s3);
        let endpoint = format!("http://{}", s3_address);
        let mut env_vars = s3_env_vars(&endpoint).to_vec();
        env_vars.push(("NATS_URL", &nats_address));
        let dir = tempfile::tempdir().unwrap();
        let mut command = tk(dir.path(), &args, &env_vars);
        std::fs::write(dir.path().join("Rakefile"), "").unwrap();
        let rake = dir.path().join("bin/rake");
        let list_or_run = format!("#!/bin/sh\n[ \"$1\" = -AT ] && echo 'rake greet[url]  # Greet' && exit\n{}\n", script);
        std::fs::write(&rake, list_or_run).unwrap();
        std::fs::set_permissions(&rake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = command.output().unwrap();

        let (messages, objects) = (messages.lock().unwrap(), objects.lock().unwrap());
        assert_eq!((messages.len(), objects.len()), (1, 1), "{:?}: {:?}", args, output);
        assert!(!messages[0].contains("s3cret"), "{}", messages[0]);
        assert!(!objects[0].contains("s3cret"), "{}", objects[0]);
        let message: serde_json::Value = serde_json::from_str(&messages[0]).unwrap();
        assert_eq!(message["command_name"], name);
        assert_eq!(message["command_args"], serde_json::json!(command_args));
        assert!(message["stderr"].as_str().unwrap().contains("postgres://u:***@h/db"), "{}", messages[0]);
        if output.status.code() == Some(3) {
            assert!(message["stdout"].as_str().unwrap().contains("postgres://u:***@h/db"), "{}", messages[0]);
            assert!(objects[0].starts_with(&format!("/bucket/id1 3 {}\nout ", name)), "{}", objects[0]);
            assert!(String::from_utf8_lossy(&output.stdout).contains(url), "{:?}", output);
            assert!(String::from_utf8_lossy(&output.stderr).contains(url), "{:?}", output);
        }
    }
}

#[test]
fn test_failures_are_reported() {
    // nothing listens on the port after the listener is dropped
    let address = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    for (env_vars, message) in [
        (vec![("NATS_URL", address.as_str())], "Failed to send NATS message: "),
        (
            vec![("S3_BUCKET", "bucket")],
            "Failed to save to OSS: S3_ENDPOINT_URL: environment variable not found",
        ),
    ] {
        let output = run_tk(&["a"], &env_vars);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message), "{}", stderr);
        // the task itself is successful
        assert!(output.status.success(), "{:?}", output);
    }
}
