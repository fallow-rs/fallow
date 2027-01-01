//! Retry behavior of the Fallow Cloud upload commands: a transient failure
//! gets a retry, and a permanent failure does not.

use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use tempfile::TempDir;

use crate::common::{commit_all, fallow_bin, git};
use crate::http_stub::{accept_within, header, read_request};

const TEST_TOKEN: &str = "test-upload-retry-secret";
const INVENTORY_OK: &str = r#"{"data":{"id":"finv_test","functionCount":1,"blobSize":1}}"#;
const STATIC_FINDINGS_OK: &str = r#"{"data":{"gitSha":"abcdef123456","count":1}}"#;

fn project() -> TempDir {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name":"upload-retry","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("src/index.ts"),
        "export const main = (): number => 1;\nexport const unused = (): number => 2;\n",
    )
    .unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    commit_all(dir.path(), "initial");
    dir
}

fn upload_command(root: &Path, subcommand: &str, endpoint: &str) -> Command {
    let mut command = Command::new(fallow_bin());
    command
        .current_dir(root)
        .args([
            "coverage",
            subcommand,
            "--project-id",
            "owner/repo",
            "--git-sha",
            "abcdef123456",
            "--api-endpoint",
            endpoint,
        ])
        .env("FALLOW_API_KEY", TEST_TOKEN)
        .env_remove("FALLOW_API_RETRIES")
        .env_remove("FALLOW_API_RETRY_DELAY")
        .env_remove("VERCEL")
        .env_remove("VERCEL_DEPLOYMENT_ID");
    command
}

fn reply(status_line: &str, extra_headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\n{extra_headers}\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn source_map_command(root: &Path, endpoint: &str) -> Command {
    std::fs::create_dir_all(root.join("dist")).unwrap();
    std::fs::write(root.join("dist/app.js"), "main();\n").unwrap();
    std::fs::write(
        root.join("dist/app.js.map"),
        r#"{"version":3,"file":"app.js","sources":["../src/index.ts"],"names":[],"mappings":"AAAA"}"#,
    )
    .unwrap();
    let mut command = Command::new(fallow_bin());
    command
        .current_dir(root)
        .args([
            "coverage",
            "upload-source-maps",
            "--repo",
            "owner/repo",
            "--git-sha",
            "abcdef123456",
            "--endpoint",
            endpoint,
        ])
        .env("FALLOW_API_KEY", TEST_TOKEN)
        .env_remove("FALLOW_API_RETRIES")
        .env_remove("FALLOW_API_RETRY_DELAY")
        .env_remove("VERCEL")
        .env_remove("VERCEL_DEPLOYMENT_ID");
    command
}

/// Serve the scripted replies in order until the command exits, then report
/// how many requests arrived. A request past the script gets no reply.
fn run_against_script(
    script: Vec<String>,
    command_for: impl FnOnce(&str) -> Command,
) -> (Output, usize) {
    let (output, requests) = capture_against_script(script, command_for);
    (output, requests.len())
}

/// [`run_against_script`] that returns the text of each request.
fn capture_against_script(
    script: Vec<String>,
    command_for: impl FnOnce(&str) -> Command,
) -> (Output, Vec<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let mut command = command_for(&endpoint);
    let exited = Arc::new(AtomicBool::new(false));
    let server_exited = Arc::clone(&exited);
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        loop {
            // A connection of the exited command is already in the backlog,
            // so one more accept after the exit counts it.
            let done = server_exited.load(Ordering::SeqCst);
            match accept_within(&listener, Duration::from_millis(50)) {
                Some(mut stream) => {
                    requests.push(read_request(&mut stream));
                    if let Some(response) = script.get(requests.len() - 1) {
                        stream.write_all(response.as_bytes()).unwrap();
                    }
                }
                None if done => return requests,
                None => {}
            }
        }
    });
    let output = command.output().unwrap();
    exited.store(true, Ordering::SeqCst);
    let requests = server.join().unwrap();
    (output, requests)
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn transient_then_ok(ok_body: &str) -> Vec<String> {
    vec![
        reply(
            "503 Service Unavailable",
            "Retry-After: 0\r\n",
            r#"{"error":{"code":"unavailable","message":"try again"}}"#,
        ),
        reply(
            "429 Too Many Requests",
            "Retry-After: 0\r\n",
            r#"{"error":{"code":"rate_limited","message":"slow down"}}"#,
        ),
        reply("201 Created", "", ok_body),
    ]
}

#[test]
fn inventory_upload_retries_transient_statuses_and_reports_the_successful_attempt() {
    let project = project();
    let (output, served) = run_against_script(transient_then_ok(INVENTORY_OK), |endpoint| {
        upload_command(project.path(), "upload-inventory", endpoint)
    });
    let stderr = stderr_of(&output);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(served, 3, "{stderr}");
    // `Retry-After: 0` replaces the default backoff of 2 s and 4 s.
    assert_eq!(stderr.matches("retrying in 0s").count(), 2, "{stderr}");
    assert!(stderr.contains("attempt 1/3 failed (HTTP 503)"), "{stderr}");
    assert!(stderr.contains("attempt 2/3 failed (HTTP 429)"), "{stderr}");
    assert!(stderr.contains("succeeded on attempt 3/3"), "{stderr}");
    assert!(!stderr.contains(TEST_TOKEN));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("attempt"),
        "retry notes go to stderr: {stdout}"
    );
}

#[test]
fn static_findings_upload_retries_transient_statuses() {
    let project = project();
    let (output, served) = run_against_script(transient_then_ok(STATIC_FINDINGS_OK), |endpoint| {
        upload_command(project.path(), "upload-static-findings", endpoint)
    });
    let stderr = stderr_of(&output);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(served, 3, "{stderr}");
    assert!(stderr.contains("succeeded on attempt 3/3"), "{stderr}");
}

#[test]
fn inventory_upload_to_a_closed_port_exits_7_after_every_attempt() {
    let project = project();
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let output = upload_command(project.path(), "upload-inventory", &closed)
        .env("FALLOW_API_RETRY_DELAY", "0")
        .output()
        .unwrap();
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(7), "{stderr}");
    assert!(
        stderr.contains("attempt 1/3 failed (network error"),
        "{stderr}"
    );
    assert!(
        stderr.contains("attempt 2/3 failed (network error"),
        "{stderr}"
    );
    assert!(!stderr.contains("attempt 3/3 failed"), "{stderr}");
}

#[test]
fn upload_retries_respect_fallow_api_retries() {
    let project = project();
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let output = upload_command(project.path(), "upload-static-findings", &closed)
        .env("FALLOW_API_RETRY_DELAY", "0")
        .env("FALLOW_API_RETRIES", "1")
        .output()
        .unwrap();
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(7), "{stderr}");
    assert!(!stderr.contains("retrying"), "{stderr}");
}

/// A permanent failure gets one request. The zero retry delay makes a wrong
/// retry arrive at once, inside the window of the extra-request check.
fn assert_no_retry(subcommand: &str, status_line: &str, body: &str, exit_code: i32) {
    let project = project();
    let (output, served) = run_against_script(vec![reply(status_line, "", body)], |endpoint| {
        let mut command = upload_command(project.path(), subcommand, endpoint);
        command.env("FALLOW_API_RETRY_DELAY", "0");
        command
    });
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(exit_code), "{stderr}");
    assert_eq!(served, 1, "{stderr}");
    assert!(!stderr.contains("retrying"), "{stderr}");
}

#[test]
fn inventory_upload_does_not_retry_a_validation_error() {
    assert_no_retry(
        "upload-inventory",
        "400 Bad Request",
        r#"{"error":{"code":"invalid_request","message":"bad payload"}}"#,
        10,
    );
}

#[test]
fn static_findings_upload_does_not_retry_an_auth_error() {
    assert_no_retry(
        "upload-static-findings",
        "401 Unauthorized",
        r#"{"error":{"code":"unauthorized","message":"bad key"}}"#,
        12,
    );
}

#[test]
fn inventory_upload_does_not_retry_a_500() {
    assert_no_retry(
        "upload-inventory",
        "500 Internal Server Error",
        r#"{"error":{"code":"internal","message":"broken"}}"#,
        13,
    );
}

#[test]
fn fail_fast_validates_every_source_map_before_the_first_request() {
    let project = project();
    let ok = reply("201 Created", "", r#"{"data":{"fileSize":1}}"#);
    for (fail_fast, expected_requests) in [(true, 0), (false, 1)] {
        let (output, served) = run_against_script(vec![ok.clone()], |endpoint| {
            let mut command = source_map_command(project.path(), endpoint);
            // The valid app.js.map comes first in file order.
            std::fs::write(project.path().join("dist/z.js.map"), "{").unwrap();
            if fail_fast {
                command.arg("--fail-fast");
            }
            command
        });
        let stderr = stderr_of(&output);
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains("z.js.map (not valid JSON"), "{stderr}");
        assert_eq!(served, expected_requests, "{stderr}");
    }
}

#[test]
fn fail_fast_stops_after_the_first_rejected_source_map() {
    let project = project();
    let script = vec![
        reply("201 Created", "", r#"{"data":{"fileSize":1}}"#),
        reply("400 Bad Request", "", "{}"),
    ];
    let (output, served) = run_against_script(script, |endpoint| {
        let mut command = source_map_command(project.path(), endpoint);
        for name in ["b.js.map", "c.js.map"] {
            std::fs::write(project.path().join("dist").join(name), "{}").unwrap();
        }
        command.arg("--fail-fast");
        command
    });
    let stderr = stderr_of(&output);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert_eq!(served, 2, "{stderr}");
    assert!(stderr.contains("1/2 uploaded"), "{stderr}");
    assert!(stderr.contains("b.js.map (server rejected"), "{stderr}");
}

#[test]
fn source_map_upload_uses_the_shared_retry_policy() {
    let project = project();
    let script = vec![
        reply("503 Service Unavailable", "Retry-After: 0\r\n", "{}"),
        reply("201 Created", "", r#"{"data":{"fileSize":1}}"#),
    ];
    let (output, served) = run_against_script(script, |endpoint| {
        source_map_command(project.path(), endpoint)
    });
    let stderr = stderr_of(&output);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(served, 2, "{stderr}");
    assert!(
        stderr.contains("app.js.map: attempt 1/3 failed (HTTP 503)"),
        "{stderr}"
    );
    assert!(
        stderr.contains("app.js.map: upload succeeded on attempt 2/3"),
        "{stderr}"
    );
}

#[test]
fn an_upload_error_does_not_repeat_the_api_key() {
    let project = project();
    let escaped = TEST_TOKEN.replace('-', "\\u002d");
    let encoded = TEST_TOKEN.replace('-', "%2D");
    let failure = format!(
        r#"{{"error":{{"code":"internal","message":"bad key {TEST_TOKEN}, {escaped}, {encoded}, Bearer test-upl"}}}}"#
    );
    // The type mismatch makes the parse error quote the decoded string.
    let malformed = format!(r#"{{"data":"{escaped}"}}"#);
    type BuildCommand = fn(&Path, &str) -> Command;
    let commands: [BuildCommand; 3] = [
        |root, endpoint| upload_command(root, "upload-inventory", endpoint),
        |root, endpoint| upload_command(root, "upload-static-findings", endpoint),
        source_map_command,
    ];
    for build in commands {
        for (status, body, expected) in [
            (
                "500 Internal Server Error",
                &failure,
                "bad key ***, ***, ***, Bearer ***",
            ),
            ("200 OK", &malformed, r#"string "***""#),
        ] {
            let (output, _) = run_against_script(vec![reply(status, "", body)], |endpoint| {
                build(project.path(), endpoint)
            });
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                stderr_of(&output)
            );
            assert!(!output.status.success(), "{text}");
            assert!(text.contains(expected), "{text}");
            assert!(!text.contains(TEST_TOKEN), "{text}");
        }
    }
}

fn cut_body_reply() -> String {
    // The header promises more bytes than the server sends before it closes.
    "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: 200\r\nConnection: close\r\n\r\n{\"data\":"
        .to_owned()
}

#[test]
fn inventory_upload_does_not_retry_a_request_that_may_have_reached_the_server() {
    // An inventory upload also registers a deployment. A late repeat can
    // replace a newer deployment, so only a request that did not reach the
    // server gets a retry.
    let project = project();
    for first in [
        reply(
            "502 Bad Gateway",
            "",
            r#"{"error":{"code":"bad_gateway","message":"upstream"}}"#,
        ),
        cut_body_reply(),
    ] {
        let (output, served) = run_against_script(
            vec![first, reply("201 Created", "", INVENTORY_OK)],
            |endpoint| {
                let mut command = upload_command(project.path(), "upload-inventory", endpoint);
                command.env("FALLOW_API_RETRY_DELAY", "0");
                command
            },
        );
        let stderr = stderr_of(&output);
        assert_eq!(output.status.code(), Some(13), "{stderr}");
        assert_eq!(served, 1, "{stderr}");
        assert!(
            stderr.contains("no retry, because the server may have received the upload"),
            "{stderr}"
        );
    }
}

#[test]
fn static_findings_upload_retries_a_gateway_error_and_a_cut_response_body() {
    let project = project();
    let script = vec![
        reply(
            "504 Gateway Timeout",
            "",
            r#"{"error":{"code":"timeout","message":"upstream"}}"#,
        ),
        cut_body_reply(),
        reply("201 Created", "", STATIC_FINDINGS_OK),
    ];
    let (output, served) = run_against_script(script, |endpoint| {
        let mut command = upload_command(project.path(), "upload-static-findings", endpoint);
        command.env("FALLOW_API_RETRY_DELAY", "0");
        command
    });
    let stderr = stderr_of(&output);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(served, 3, "{stderr}");
    assert!(stderr.contains("attempt 1/3 failed (HTTP 504)"), "{stderr}");
    assert!(
        stderr.contains("attempt 2/3 failed (malformed response body"),
        "{stderr}"
    );
}

fn encodings(requests: &[String]) -> Vec<Option<&str>> {
    requests
        .iter()
        .map(|request| header(head_of(request), "content-encoding"))
        .collect()
}

fn head_of(request: &str) -> &str {
    request.split_once("\r\n\r\n").unwrap().0
}

fn body_of(request: &str) -> &str {
    request.split_once("\r\n\r\n").unwrap().1
}

#[test]
fn only_the_inventory_upload_sends_gzip() {
    let project = project();
    for (subcommand, ok_body, expected) in [
        ("upload-inventory", INVENTORY_OK, Some("gzip")),
        ("upload-static-findings", STATIC_FINDINGS_OK, None),
    ] {
        let (output, requests) =
            capture_against_script(vec![reply("201 Created", "", ok_body)], |endpoint| {
                upload_command(project.path(), subcommand, endpoint)
            });
        assert!(output.status.success(), "{}", stderr_of(&output));
        assert_eq!(encodings(&requests), [expected], "{subcommand}");
    }
}

#[test]
fn inventory_upload_falls_back_to_identity_for_an_endpoint_without_gzip() {
    let project = project();
    let script = vec![
        reply(
            "415 Unsupported Media Type",
            "",
            r#"{"error":{"code":"unsupported_content_encoding","message":"no gzip"}}"#,
        ),
        reply("503 Service Unavailable", "Retry-After: 0\r\n", "{}"),
        reply("201 Created", "", INVENTORY_OK),
    ];
    let (output, requests) = capture_against_script(script, |endpoint| {
        upload_command(project.path(), "upload-inventory", endpoint)
    });
    let stderr = stderr_of(&output);
    assert!(output.status.success(), "{stderr}");
    // The retry after the 503 keeps the encoding that the endpoint accepts.
    assert_eq!(encodings(&requests), [Some("gzip"), None, None], "{stderr}");
    assert_eq!(body_of(&requests[0]), body_of(&requests[1]));
    assert_eq!(
        stderr.matches("does not accept gzip").count(),
        1,
        "{stderr}"
    );
}
