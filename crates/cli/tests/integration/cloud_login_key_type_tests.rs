#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests keep fixture setup concise"
)]

//! `fallow cloud login --key-type` and `--key-out` against a mock device flow.
//!
//! A key of type `live`, `ingest` or `server_ingest` goes only to the file of
//! `--key-out`. The CLI never prints it and never stores it in the credential
//! store.

use std::net::TcpListener;
use std::path::Path;

use crate::common::parse_json;
use crate::inspect_cloud_tests::{DEVICE_START, Env, project, run_with, serve};

const LIVE_KEY: &str = "fallow_live_k1_fromlogin";
const LIVE_TOKEN: &str = r#"{"data":{"licenseJwt":"jwt","apiKey":{"id":"key_2","key":"fallow_live_k1_fromlogin","prefix":"fallow_live_k1_fro","type":"live","name":"deploy (fallow cloud login, live)"}}}"#;

fn env<'a>(api_url: &'a str, home: &'a Path) -> Env<'a> {
    Env {
        api_url: Some(api_url),
        api_key: None,
        home,
    }
}

/// A listener that accepts no connection, so a test can prove that the CLI
/// did not send a request.
fn silent_endpoint() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    (listener, endpoint)
}

fn assert_no_connection(listener: &TcpListener) {
    assert!(
        matches!(listener.accept(), Err(err) if err.kind() == std::io::ErrorKind::WouldBlock),
        "the CLI must not call the API"
    );
}

#[test]
fn a_live_login_writes_the_key_only_to_the_key_out_file() {
    let (dir, home) = project();
    let (endpoint, captured, handle) = serve(vec![
        (200, DEVICE_START.to_owned()),
        (200, LIVE_TOKEN.to_owned()),
    ]);
    let key_out = home.path().join("live.key");
    let key_out_arg = key_out.to_str().unwrap();
    let login = run_with(
        &[
            "cloud",
            "login",
            "--machine-name",
            "ci-box",
            "--key-type",
            "live",
            "--key-name",
            "deploy",
            "--key-out",
            key_out_arg,
        ],
        dir.path(),
        &env(&endpoint, home.path()),
        |_| {},
    );
    handle.join().expect("server joins");
    assert_eq!(login.code, 0, "stderr={}", login.stderr);
    assert!(
        !login.stdout.contains(LIVE_KEY) && !login.stderr.contains(LIVE_KEY),
        "the key is never printed"
    );
    assert!(
        login.stderr.contains("Wrote a live API key") && login.stderr.contains(key_out_arg),
        "{}",
        login.stderr
    );

    assert_eq!(
        std::fs::read_to_string(&key_out).unwrap(),
        format!("{LIVE_KEY}\n")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&key_out).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "key file mode");
    }
    assert!(
        !home.path().join(".config/fallow/credentials").exists(),
        "the live key is not stored as the login key"
    );

    let request = captured.lock().unwrap()[0].replace(char::is_whitespace, "");
    assert!(request.contains(r#""keyType":"live""#), "{request}");
    assert!(request.contains(r#""keyName":"deploy""#), "{request}");
    assert!(request.contains(r#""machineName":"ci-box""#), "{request}");
}

#[test]
fn a_json_login_without_a_terminal_stops_before_the_device_request() {
    let (dir, home) = project();
    let (listener, endpoint) = silent_endpoint();
    let key_out = home.path().join("live.key");
    for key_args in [
        &[][..],
        &["--key-type", "live", "--key-out", key_out.to_str().unwrap()][..],
    ] {
        let login = run_with(
            &[&["cloud", "login", "--format", "json"], key_args].concat(),
            dir.path(),
            &env(&endpoint, home.path()),
            |_| {},
        );
        assert_eq!(login.code, 2, "stderr={}", login.stderr);
        let error = parse_json(&login);
        assert_eq!(error["error"], true);
        assert_eq!(error["exit_code"], 2);
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("in a terminal"), "{message}");
        assert!(message.contains("FALLOW_API_KEY"), "{message}");
    }
    assert!(!key_out.exists());
    assert_no_connection(&listener);
}

#[test]
fn a_live_login_without_key_out_stops_before_the_device_request() {
    let (dir, home) = project();
    let (listener, endpoint) = silent_endpoint();
    for key_type in ["live", "ingest", "server_ingest"] {
        let login = run_with(
            &["cloud", "login", "--key-type", key_type],
            dir.path(),
            &env(&endpoint, home.path()),
            |_| {},
        );
        assert_eq!(login.code, 2, "{key_type}: stderr={}", login.stderr);
        assert!(login.stderr.contains("--key-out"), "{}", login.stderr);
    }
    assert_no_connection(&listener);
}

#[test]
fn key_out_refuses_a_path_that_exists() {
    let (dir, home) = project();
    let (listener, endpoint) = silent_endpoint();
    let key_out = home.path().join("live.key");
    std::fs::write(&key_out, "earlier key\n").unwrap();
    let login = run_with(
        &[
            "cloud",
            "login",
            "--key-type",
            "live",
            "--key-out",
            key_out.to_str().unwrap(),
        ],
        dir.path(),
        &env(&endpoint, home.path()),
        |_| {},
    );
    assert_eq!(login.code, 2, "stderr={}", login.stderr);
    assert!(login.stderr.contains("already exists"), "{}", login.stderr);
    assert_eq!(std::fs::read_to_string(&key_out).unwrap(), "earlier key\n");
    assert_no_connection(&listener);
}

#[cfg(unix)]
#[test]
fn key_out_in_a_read_only_folder_stops_before_the_device_request() {
    use std::os::unix::fs::PermissionsExt as _;
    let (dir, home) = project();
    let (listener, endpoint) = silent_endpoint();
    let folder = home.path().join("locked");
    std::fs::create_dir(&folder).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let key_out = folder.join("live.key");
    let login = run_with(
        &[
            "cloud",
            "login",
            "--key-type",
            "live",
            "--key-out",
            key_out.to_str().unwrap(),
        ],
        dir.path(),
        &env(&endpoint, home.path()),
        |_| {},
    );
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(login.code, 2, "stderr={}", login.stderr);
    assert!(
        login.stderr.contains("cannot create --key-out"),
        "{}",
        login.stderr
    );
    assert_no_connection(&listener);
}

#[test]
fn a_login_without_a_key_removes_the_key_out_file() {
    let (dir, home) = project();
    let refused = r#"{"data":{"licenseJwt":"jwt","apiKeyError":{"code":"owner_required","message":"Only an organization owner can create an API key."}}}"#;
    let (endpoint, _captured, handle) = serve(vec![
        (200, DEVICE_START.to_owned()),
        (200, refused.to_owned()),
    ]);
    let key_out = home.path().join("live.key");
    let login = run_with(
        &[
            "cloud",
            "login",
            "--key-type",
            "live",
            "--key-out",
            key_out.to_str().unwrap(),
        ],
        dir.path(),
        &env(&endpoint, home.path()),
        |_| {},
    );
    handle.join().expect("server joins");
    assert_eq!(login.code, 2, "stderr={}", login.stderr);
    assert!(
        login.stderr.contains("organization owner"),
        "{}",
        login.stderr
    );
    assert!(!key_out.exists(), "the empty key file is removed");
}

#[test]
fn a_key_of_another_type_is_not_saved() {
    let (dir, home) = project();
    let ingest = LIVE_TOKEN.replace(r#""type":"live""#, r#""type":"ingest""#);
    let (endpoint, _captured, handle) = serve(vec![(200, DEVICE_START.to_owned()), (200, ingest)]);
    let key_out = home.path().join("ingest.key");
    let login = run_with(
        &[
            "cloud",
            "login",
            "--machine-name",
            "ci-box",
            "--key-type",
            "ingest",
            "--key-out",
            key_out.to_str().unwrap(),
        ],
        dir.path(),
        &env(&endpoint, home.path()),
        |_| {},
    );
    handle.join().expect("server joins");
    assert_eq!(login.code, 2, "stderr={}", login.stderr);
    assert!(!login.stderr.contains(LIVE_KEY), "the key is never printed");
    assert!(
        login.stderr.contains("fallow cloud login (ci-box, ingest)"),
        "{}",
        login.stderr
    );
    assert!(!key_out.exists());
}
