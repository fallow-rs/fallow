#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! Credential headers of the CI provider requests, and what happens to them
//! when the provider API answers with a redirect.

use std::io::Write;
use std::net::TcpListener;
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::common::fallow_bin;
use crate::http_stub::{accept_within, read_request};

const GITLAB_TOKEN: &str = "glpat-provider-auth-test";
const GITHUB_TOKEN: &str = "ghp-provider-auth-test";

/// A stub that answers every request with `respond(request)` until the
/// returned flag is set. The thread returns every request that it read.
struct Stub {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: thread::JoinHandle<Vec<String>>,
}

impl Stub {
    fn start(respond: impl Fn(&str) -> String + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub");
        let port = listener.local_addr().expect("local addr").port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            let mut requests = Vec::new();
            while !stop_flag.load(Ordering::SeqCst) {
                let Some(mut stream) = accept_within(&listener, Duration::from_millis(100)) else {
                    continue;
                };
                let request = read_request(&mut stream);
                let response = respond(&request);
                requests.push(request);
                stream
                    .write_all(response.as_bytes())
                    .expect("write response");
            }
            requests
        });
        Self { port, stop, handle }
    }

    fn requests(self) -> Vec<String> {
        self.stop.store(true, Ordering::SeqCst);
        self.handle.join().expect("stub thread")
    }
}

fn request_path(request: &str) -> &str {
    request.split_whitespace().nth(1).unwrap_or("/")
}

fn has_header(request: &str, name: &str, value: &str) -> bool {
    request.lines().any(|line| {
        line.split_once(':').is_some_and(|(key, rest)| {
            key.trim().eq_ignore_ascii_case(name) && rest.trim() == value
        })
    })
}

fn json_list(extra_headers: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{extra_headers}\
         Content-Length: 2\r\nConnection: close\r\n\r\n[]"
    )
}

fn unauthorized() -> String {
    refusal("401 Unauthorized", "")
}

fn refusal(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn redirect(status: &str, location: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

fn target_args(provider: &str) -> [&'static str; 4] {
    match provider {
        "gitlab" => ["--mr", "7", "--project-id", "group/repo"],
        _ => ["--pr", "7", "--repo", "owner/repo"],
    }
}

/// Run `ci post-pr-comment --dry-run` for one provider against `api_url`.
fn dry_run_comment(provider: &str, api_url: &str) -> Output {
    let dir = tempfile::tempdir().expect("tempdir");
    let body = dir.path().join("comment.md");
    std::fs::write(&body, "<!-- fallow-id: summary -->\nnew body").expect("write body");
    ci_command(provider, "post-pr-comment", api_url)
        .args(["--marker-id", "summary", "--dry-run", "--body"])
        .arg(&body)
        .output()
        .expect("run fallow post-pr-comment")
}

/// Run `ci post-review` or `ci reconcile-review` with an empty review.
fn review(provider: &str, subcommand: &str, api_url: &str) -> Output {
    let dir = tempfile::tempdir().expect("tempdir");
    let envelope = dir.path().join("envelope.json");
    std::fs::write(
        &envelope,
        r#"{"event":"COMMENT","body":"Review body","comments":[]}"#,
    )
    .expect("write envelope");
    ci_command(provider, subcommand, api_url)
        .arg("--envelope")
        .arg(&envelope)
        .output()
        .expect("run fallow ci review command")
}

fn ci_command(provider: &str, subcommand: &str, api_url: &str) -> Command {
    let mut command = Command::new(fallow_bin());
    command
        .args(["--format", "json", "--quiet", "ci", subcommand])
        .args(["--provider", provider])
        .args(target_args(provider))
        .args(["--api-url", api_url])
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_RETRIES", "1")
        .env_remove("FALLOW_BOT_LOGIN")
        .env("GITLAB_TOKEN", GITLAB_TOKEN)
        .env("GH_TOKEN", GITHUB_TOKEN)
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost");
    command
}

fn describe(output: &Output) -> String {
    format!(
        "exit {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn gitlab_requests_send_the_token_as_a_bearer_authorization() {
    let bearer = format!("Bearer {GITLAB_TOKEN}");
    let stub = Stub::start(move |request| {
        if has_header(request, "authorization", &bearer) {
            json_list("X-Next-Page: \r\n")
        } else {
            unauthorized()
        }
    });

    let output = dry_run_comment("gitlab", &format!("http://127.0.0.1:{}", stub.port));
    let requests = stub.requests();

    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    assert!(!requests.is_empty(), "{}", describe(&output));
    for request in &requests {
        assert!(
            !request.to_ascii_lowercase().contains("private-token"),
            "{request}"
        );
    }
}

/// A redirect to another host is followed, but the target gets no token.
#[test]
fn a_redirect_to_another_host_receives_no_provider_token() {
    for (provider, token) in [("gitlab", GITLAB_TOKEN), ("github", GITHUB_TOKEN)] {
        let target = Stub::start(|_| json_list("X-Next-Page: \r\n"));
        let target_port = target.port;
        let first = Stub::start(move |request| {
            let path = request_path(request);
            redirect(
                "302 Found",
                &format!("http://localhost:{target_port}{path}"),
            )
        });

        let output = dry_run_comment(provider, &format!("http://127.0.0.1:{}", first.port));
        let first_requests = first.requests();
        let target_requests = target.requests();

        assert!(
            !first_requests.is_empty(),
            "{provider}: {}",
            describe(&output)
        );
        assert!(
            first_requests.iter().all(|request| request.contains(token)),
            "{provider}: the first host gets the token"
        );
        assert!(
            !target_requests.is_empty(),
            "{provider}: the redirect is followed. {}",
            describe(&output)
        );
        for request in &target_requests {
            assert!(!request.contains(token), "{provider}: {request}");
        }
    }
}

/// GitHub answers a request for a renamed repository with a 301 to the new
/// path on the same host. The request follows it with the token.
#[test]
fn a_same_host_redirect_keeps_the_authorization() {
    let bearer = format!("Bearer {GITHUB_TOKEN}");
    let target = Stub::start(move |request| {
        if has_header(request, "authorization", &bearer) {
            json_list("")
        } else {
            unauthorized()
        }
    });
    let target_port = target.port;
    let first = Stub::start(move |request| {
        let path = request_path(request);
        redirect(
            "301 Moved Permanently",
            &format!("http://127.0.0.1:{target_port}{path}"),
        )
    });

    let output = dry_run_comment("github", &format!("http://127.0.0.1:{}", first.port));
    let _ = first.requests();
    let target_requests = target.requests();

    assert_eq!(output.status.code(), Some(0), "{}", describe(&output));
    assert!(!target_requests.is_empty(), "{}", describe(&output));
}

/// A refused token exits 3, as in the cloud commands. A rate limit and a
/// server error stay network failures. A provider that repeats the token in
/// its answer does not bring it into the output.
#[test]
fn a_refused_token_exits_3_and_is_not_printed() {
    for (provider, token) in [("gitlab", GITLAB_TOKEN), ("github", GITHUB_TOKEN)] {
        for (status, reason, exit_code) in [
            ("401 Unauthorized", "Bad credentials", 3),
            ("403 Forbidden", "Insufficient scope", 3),
            ("403 Forbidden", "API rate limit exceeded", 7),
            ("403 Forbidden", "Too many requests", 7),
            ("403 Forbidden\r\nX-RateLimit-Remaining: 0", "Denied", 7),
            ("403 Forbidden\r\nRetry-After: 30", "Denied", 7),
            ("500 Internal Server Error", "Oops", 7),
        ] {
            let escaped = token.replacen('-', "%2D", 1).replacen('_', "\\u005f", 1);
            let body = format!(
                r#"{{"message":"{reason}: {token}, {escaped}, Bearer {}"}}"#,
                &token[..8]
            );
            let stub = Stub::start(move |_| refusal(status, &body));
            let api_url = format!("http://127.0.0.1:{}", stub.port);
            let outputs = [
                dry_run_comment(provider, &api_url),
                review(provider, "post-review", &api_url),
                review(provider, "reconcile-review", &api_url),
            ];
            stub.requests();
            for output in outputs {
                let text = describe(&output);
                assert_eq!(output.status.code(), Some(exit_code), "{provider}: {text}");
                assert!(
                    text.contains(&format!("{reason}: ***, ***, Bearer ***")),
                    "{text}"
                );
                assert!(!text.contains(token), "{text}");
                let json: serde_json::Value =
                    serde_json::from_slice(&output.stdout).expect("one JSON document");
                assert_eq!(json["exit_code"], exit_code);
                assert_eq!(json["code"], "FALLOW_CI_DEDUP_LOOKUP_FAILED");
            }
        }
    }
}

fn github_runner_stub(head_sha: &'static str) -> Stub {
    Stub::start(move |request| {
        let path = request_path(request);
        if path.ends_with("/check-runs") {
            let body = format!(
                r#"{{"id":1,"name":"Fallow","head_sha":"{head_sha}","html_url":"https://ghe.example/check/1"}}"#
            );
            format!(
                "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        } else if path.ends_with("/graphql") {
            let body = r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"pageInfo":{"hasNextPage":false,"endCursor":null},"nodes":[]}}}}}"#;
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        } else {
            json_list("")
        }
    })
}

fn run_github_runner_ci(api_url: &str, args: &[&str]) -> Output {
    Command::new(fallow_bin())
        .args(["--format", "json", "--quiet", "ci"])
        .args(args)
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env("FALLOW_API_RETRIES", "1")
        .env_remove("FALLOW_BOT_LOGIN")
        .env_remove("GITHUB_GRAPHQL_URL")
        .env("GH_TOKEN", GITHUB_TOKEN)
        .env("GITHUB_API_URL", api_url)
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("no_proxy", "127.0.0.1,localhost")
        .output()
        .expect("run fallow ci command")
}

fn write_github_runner_fixtures(dir: &std::path::Path) -> (String, String, String) {
    let body = dir.join("comment.md");
    std::fs::write(&body, "<!-- fallow-id: summary -->\nnew body").expect("write body");
    let envelope = dir.join("envelope.json");
    std::fs::write(
        &envelope,
        r#"{"event":"COMMENT","body":"Review body","comments":[]}"#,
    )
    .expect("write envelope");
    let decision = dir.join("decision.json");
    std::fs::write(
        &decision,
        r#"{"schema":"fallow.pr-decision.v1","title":"Fallow","conclusion":"success","gates":[],"annotations":[],"details":{"summary_markdown":"All clear."}}"#,
    )
    .expect("write decision");
    (
        body.to_str().unwrap().to_owned(),
        envelope.to_str().unwrap().to_owned(),
        decision.to_str().unwrap().to_owned(),
    )
}

#[test]
fn github_commands_use_the_api_address_of_the_runner() {
    let head_sha = "0123456789abcdef0123456789abcdef01234567";
    let stub = github_runner_stub(head_sha);
    let api_url = format!("http://127.0.0.1:{}", stub.port);
    let dir = tempfile::tempdir().expect("tempdir");
    let (body_str, env_str, decision_str) = write_github_runner_fixtures(dir.path());
    let commands: [(&str, &[&str]); 4] = [
        (
            "post-pr-comment",
            &[
                "post-pr-comment",
                "--provider",
                "github",
                "--pr",
                "7",
                "--repo",
                "owner/repo",
                "--marker-id",
                "summary",
                "--dry-run",
                "--body",
                &body_str,
            ],
        ),
        (
            "post-review",
            &[
                "post-review",
                "--provider",
                "github",
                "--pr",
                "7",
                "--repo",
                "owner/repo",
                "--envelope",
                &env_str,
            ],
        ),
        (
            "reconcile-review",
            &[
                "reconcile-review",
                "--provider",
                "github",
                "--pr",
                "7",
                "--repo",
                "owner/repo",
                "--envelope",
                &env_str,
            ],
        ),
        (
            "post-check-run",
            &[
                "post-check-run",
                "--provider",
                "github",
                "--decision",
                &decision_str,
                "--repo",
                "owner/repo",
                "--head-sha",
                head_sha,
            ],
        ),
    ];

    for (label, args) in commands {
        let output = run_github_runner_ci(&api_url, args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{label}: {}",
            describe(&output)
        );
    }

    let requests = stub.requests();
    for expected_path in [
        "/issues/7/comments",
        "/pulls/7/comments",
        "/graphql",
        "/check-runs",
    ] {
        assert!(
            requests
                .iter()
                .any(|req| request_path(req).contains(expected_path)),
            "expected a request matching {expected_path}, got:\n{}",
            requests.join("\n---\n")
        );
    }
}
