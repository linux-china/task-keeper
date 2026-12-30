use crate::command_utils::{describe_failure, exit_code, CommandOutput, SigpipeIgnoredGuard};
use crate::errors::KeeperError;
use anyhow::Context;
use error_stack::Report;
use minio::s3::builders::ObjectContent;
use minio::s3::creds::StaticProvider;
use minio::s3::http::BaseUrl;
use minio::s3::multimap_ext::Multimap;
use minio::s3::types::typed_parameters::Region;
use minio::s3::{MinioClient, MinioClientBuilder};
use serde::{Deserialize, Serialize};
use std::env;
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Set for child processes to the `TK_TASK_ID` that is already reported by this process
const REPORTED_TASK_ID: &str = "TK_REPORTED_TASK_ID";

/// A service that doesn't respond should not block tk, whose task is already finished
const NOTIFICATION_TIMEOUT: Duration = Duration::from_secs(30);

/// Bytes per second. Uploading a large output may take longer than `NOTIFICATION_TIMEOUT`.
const MIN_UPLOAD_SPEED: usize = 1024 * 1024;

/// `TK_TASK_ID` if notifications should be sent by this process
static TASK_ID: OnceLock<String> = OnceLock::new();

/// Tasks finished by this process, whose outputs are saved to the same S3 object
static FINISHED_TASKS: Mutex<Vec<FinishedTask>> = Mutex::new(Vec::new());

#[derive(Serialize, Deserialize, Debug)]
struct Notification {
    task_id: String,
    command_name: String,
    command_args: Vec<String>,
    status: i32,
    stdout: Option<String>,
    stderr: Option<String>,
}

struct FinishedTask {
    name: String,
    status: i32,
    output: String,
}

/// Enable notifications if `TK_TASK_ID` is set. It should be called after `.env` is loaded, and before any task.
///
/// Tasks inherit `TK_TASK_ID`, and tk called by a task doesn't send notifications for the same ID again,
/// because its output is part of the task's output. Another ID given by the task is still reported.
pub fn init_notification() {
    // an empty value is the same as unset, e.g. `TK_TASK_ID= tk hello`
    let Some(task_id) = env::var("TK_TASK_ID").ok().filter(|task_id| !task_id.is_empty()) else {
        return;
    };
    if env::var(REPORTED_TASK_ID).is_ok_and(|reported| reported == task_id) {
        return;
    }
    unsafe {
        env::set_var(REPORTED_TASK_ID, &task_id);
    }
    let _ = TASK_ID.set(task_id);
}

pub fn is_notification_enabled() -> bool {
    TASK_ID.get().is_some()
}

/// Send the result of a finished task or command, or the reason why it can't be run, if notifications are enabled.
/// Failures of sending are printed to stderr, and the exit code of tk is not affected.
pub fn send_notification(
    result: &Result<CommandOutput, Report<KeeperError>>,
    command_name: &str,
    command_args: &[&str],
) {
    let Some(task_id) = TASK_ID.get() else {
        return;
    };
    let (status, stdout, stderr) = match result {
        Ok(output) => (exit_code(&output.status), output.stdout.clone(), output.stderr.clone()),
        Err(err) => {
            let (stdout, stderr) = describe_failure(err);
            // the exit code of tk for such a task
            (1, stdout, Some(stderr))
        }
    };
    // Create a notification object
    let notification = Notification {
        task_id: task_id.clone(),
        command_name: command_name.to_string(),
        command_args: command_args.iter().map(|s| s.to_string()).collect(),
        status,
        stdout,
        stderr,
    };
    // a connection closed by the server is an error, and it should not terminate tk by SIGPIPE
    let _sigpipe = SigpipeIgnoredGuard::new();
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        // save to OSS
        if env::var("S3_BUCKET").is_ok() {
            save_oss(&notification).await.unwrap_or_else(|err| {
                // no `eprintln!`, which panics if stderr is closed and SIGPIPE is ignored
                let _ = writeln!(std::io::stderr(), "Failed to save to OSS: {}", describe_error(&err));
            });
        }
        // Send the notification asynchronously
        if let Ok(nats_url) = env::var("NATS_URL") {
            send_nats_message(&nats_url, &notification, NOTIFICATION_TIMEOUT)
                .await
                .unwrap_or_else(|err| {
                    let _ = writeln!(std::io::stderr(), "Failed to send NATS message: {}", describe_error(&err));
                });
        }
    });
    // dropping the runtime waits for its blocking operations without limit, such as resolving the host name
    rt.shutdown_background();
}

/// Error with its causes; messages of the clients often include that of the cause already.
fn describe_error(err: &anyhow::Error) -> String {
    let mut text = String::new();
    for cause in err.chain().map(|cause| cause.to_string()) {
        if text.is_empty() {
            text = cause;
        } else if !text.contains(&cause) {
            text.push_str(": ");
            text.push_str(&cause);
        }
    }
    text
}

async fn with_timeout<T>(
    timeout: Duration,
    operation: impl Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    tokio::time::timeout(timeout, operation)
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("not finished in {} seconds", timeout.as_secs_f32())))
}

async fn send_nats_message(nats_url: &str, notification: &Notification, timeout: Duration) -> anyhow::Result<()> {
    with_timeout(timeout, async {
        let client = async_nats::connect(nats_url).await?;
        client
            .publish("task-keeper", serde_json::to_vec(notification)?.into())
            .await?;
        client.flush().await?;
        Ok(())
    })
    .await
}

/// Save outputs of all finished tasks, because the object name is the same for `tk a b`.
/// The status is that of the first failed task, which is the exit code of tk. It may not be the last one,
/// because `tk outdated` continues with other package managers.
async fn save_oss(notification: &Notification) -> anyhow::Result<()> {
    let (names, status, text) = {
        let mut tasks = FINISHED_TASKS.lock().unwrap();
        tasks.push(FinishedTask {
            name: notification.command_name.clone(),
            status: notification.status,
            output: [&notification.stdout, &notification.stderr]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect(),
        });
        let names: Vec<&str> = tasks.iter().map(|task| task.name.as_str()).collect();
        (names.join(" "), first_failure(&tasks), join_outputs(&tasks))
    };
    let s3_bucket = required_env("S3_BUCKET")?;
    let minio_client = create_oss_client()?;
    // the prefix is required, otherwise the request is refused by the client
    let mut user_metadata = Multimap::new();
    user_metadata.insert("x-amz-meta-status".to_string(), status.to_string());
    user_metadata.insert("x-amz-meta-command".to_string(), encode_metadata(&names));
    let timeout = NOTIFICATION_TIMEOUT + Duration::from_secs((text.len() / MIN_UPLOAD_SPEED) as u64);
    upload(&minio_client, &s3_bucket, &notification.task_id, text, user_metadata, timeout).await
}

async fn upload(
    client: &MinioClient,
    bucket: &str,
    object: &str,
    text: String,
    user_metadata: Multimap,
    timeout: Duration,
) -> anyhow::Result<()> {
    let request = client
        .put_object_content(bucket, object, ObjectContent::from(text))?
        .content_type("text/plain".to_string())
        .user_metadata(Some(user_metadata))
        .build();
    with_timeout(timeout, async {
        request.send().await?;
        Ok(())
    })
    .await
}

/// Status of the first failed task, or 0 if all tasks are successful.
fn first_failure(tasks: &[FinishedTask]) -> i32 {
    tasks.iter().map(|task| task.status).find(|status| *status != 0).unwrap_or(0)
}

/// Output of the only task as it is, or outputs of all tasks with their names as titles.
fn join_outputs(tasks: &[FinishedTask]) -> String {
    if let [task] = tasks {
        return task.output.clone();
    }
    let mut text = String::new();
    for task in tasks {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("[tk] execute {}\n{}", task.name, task.output));
    }
    text
}

/// Metadata is sent as HTTP headers and only ASCII is portable, so other characters are percent-encoded.
fn encode_metadata(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b' '..=b'~' if b != b'%' => (b as char).to_string(),
            _ => format!("%{:02X}", b),
        })
        .collect()
}

fn required_env(name: &str) -> anyhow::Result<String> {
    env::var(name).with_context(|| name.to_string())
}

fn is_true(value: &str) -> bool {
    value == "1" || value.eq_ignore_ascii_case("true")
}

fn create_oss_client() -> anyhow::Result<MinioClient> {
    let s3_endpoint_url = required_env("S3_ENDPOINT_URL")?;
    let s3_access_key = required_env("S3_ACCESS_KEY")?;
    let s3_secret_key = required_env("S3_SECRET_KEY")?;

    let mut base_url = s3_endpoint_url
        .parse::<BaseUrl>()
        .context("S3_ENDPOINT_URL")?;
    if let Ok(region) = env::var("S3_REGION") {
        base_url.region = Region::new(region).context("S3_REGION")?;
    }
    // already enabled by the client for endpoints of AWS and Aliyun OSS
    if env::var("S3_VIRTUAL_STYLE").is_ok_and(|value| is_true(&value)) {
        base_url.virtual_style = true;
    }

    let static_provider = StaticProvider::new(&s3_access_key, &s3_secret_key, None);
    let client = MinioClientBuilder::new(base_url)
        .provider(Some(static_provider))
        .build()?;
    Ok(client)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_true() {
        for value in ["1", "true", "TRUE", "True"] {
            assert!(is_true(value), "{}", value);
        }
        for value in ["", "0", "false", "2"] {
            assert!(!is_true(value), "{}", value);
        }
    }

    #[test]
    fn test_describe_error() {
        let err = anyhow::anyhow!("refused").context("IO error: refused").context("S3");
        assert_eq!(describe_error(&err), "S3: IO error: refused");
    }

    #[tokio::test]
    async fn test_services_without_response() {
        // connections are accepted by the system, and nothing is sent back
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let timeout = Duration::from_millis(200);
        let start = std::time::Instant::now();

        let mut base_url: BaseUrl = format!("http://{}", address).parse().unwrap();
        base_url.region = Region::new("us-east-1").unwrap();
        let client = MinioClientBuilder::new(base_url)
            .provider(Some(StaticProvider::new("access", "secret", None)))
            .build()
            .unwrap();
        let result = upload(&client, "bucket", "id1", "output".to_owned(), Multimap::new(), timeout).await;
        assert_eq!(result.unwrap_err().to_string(), "not finished in 0.2 seconds");

        let notification = Notification {
            task_id: "id1".to_owned(),
            command_name: "hello".to_owned(),
            command_args: vec![],
            status: 0,
            stdout: None,
            stderr: None,
        };
        let result = send_nats_message(&address, &notification, timeout).await;
        assert_eq!(result.unwrap_err().to_string(), "not finished in 0.2 seconds");
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn test_join_outputs() {
        let task = |name: &str, output: &str| FinishedTask {
            name: name.to_string(),
            status: 0,
            output: output.to_string(),
        };
        assert_eq!(join_outputs(&[task("a", "1")]), "1");
        assert_eq!(
            join_outputs(&[task("a", "1"), task("b", ""), task("b", "2\n")]),
            "[tk] execute a\n1\n[tk] execute b\n[tk] execute b\n2\n"
        );
    }

    #[test]
    fn test_encode_metadata() {
        assert_eq!(encode_metadata("npm run build:prod"), "npm run build:prod");
        assert_eq!(encode_metadata("构建 100%\n"), "%E6%9E%84%E5%BB%BA 100%25%0A");
    }
}
