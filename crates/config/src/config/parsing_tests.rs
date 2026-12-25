#[test]
fn version_triple_accepts_exactly_three_numbers() {
    assert_eq!(version_triple("3.21.0"), Some((3, 21, 0)));
    assert_eq!(version_triple("10.0.100"), Some((10, 0, 100)));
    for rejected in ["3.21", "3.21.0.1", "v3.21.0", "3.21.x", "", "3..0"] {
        assert_eq!(version_triple(rejected), None, "{rejected}");
    }
}

#[test]
fn a_release_candidate_meets_the_floor_of_its_release_only() {
    assert!(binary_meets_floor("4.0.0-rc.1", (4, 0, 0)));
    assert!(binary_meets_floor("4.0.0-rc.1", (3, 59, 1)));
    assert!(!binary_meets_floor("4.0.0-rc.1", (4, 0, 1)));
    assert!(!binary_meets_floor("4.0.0-rc.1", (5, 0, 0)));
}

#[test]
fn minimum_version_at_or_below_the_binary_loads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".fallowrc.json");
    // `minimumVersion` names a stable release, also in a release candidate.
    let running = concat!(
        env!("CARGO_PKG_VERSION_MAJOR"),
        ".",
        env!("CARGO_PKG_VERSION_MINOR"),
        ".",
        env!("CARGO_PKG_VERSION_PATCH")
    );
    std::fs::write(
        &path,
        format!(r#"{{"minimumVersion": "{running}", "entry": ["src/main.ts"]}}"#),
    )
    .unwrap();

    let config = FallowConfig::load(&path).expect("current version satisfies its own floor");
    assert_eq!(config.minimum_version.as_deref(), Some(running));
    assert_eq!(config.entry, vec!["src/main.ts".to_string()]);
}

#[test]
fn a_config_written_for_a_newer_binary_names_both_versions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{"minimumVersion": "999.0.0", "someFieldFromTheFuture": true}"#,
    )
    .unwrap();

    let error = FallowConfig::load(&path).expect_err("a newer floor must stop the run");
    let message = error.to_string();
    assert!(
        message.contains("requires fallow 999.0.0 or newer"),
        "{message}"
    );
    assert!(message.contains(env!("CARGO_PKG_VERSION")), "{message}");
    // The version skew is the cause, so the unknown field must not be the
    // headline: that reads like a typo and sends the reader to the wrong fix.
    assert!(!message.contains("unknown field"), "{message}");
}

#[test]
fn circular_dependencies_allow_rejects_an_entry_that_cannot_be_a_cycle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{"circularDependencies": {"allow": [
            ["src/a.ts", "src/b.ts"],
            ["src/a.ts"],
            ["src/a.ts", "./src/b.ts", "src/b.ts"]
        ]}}"#,
    )
    .unwrap();

    let message = FallowConfig::load(&path)
        .expect_err("a one-file entry and a repeated file fail the load")
        .to_string();
    assert!(
        message.contains(
            "circularDependencies.allow[1] lists 1 file; an entry lists the 2 or more files of one cycle"
        ),
        "{message}"
    );
    assert!(
        message.contains(
            "circularDependencies.allow[2] lists 'src/b.ts' more than once; a cycle has each file once"
        ),
        "{message}"
    );
}

#[test]
fn circular_dependencies_allow_accepts_valid_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{"circularDependencies": {"allow": [["src/a.ts", "src/b.ts"]]}}"#,
    )
    .unwrap();
    let config = FallowConfig::load(&path).expect("a valid entry loads");
    assert_eq!(config.circular_dependencies.allow.len(), 1);
}

#[test]
fn an_unknown_field_still_fails_on_a_binary_that_meets_the_floor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{"minimumVersion": "0.1.0", "ignorePaths": ["dist/**"]}"#,
    )
    .unwrap();

    let error = FallowConfig::load(&path).expect_err("a typo is still a typo");
    assert!(error.to_string().contains("unknown field"), "{error}");
}

#[test]
fn a_floor_declared_by_an_extended_base_config_still_applies() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("base.json"),
        r#"{"minimumVersion": "999.0.0", "rules": {"new-check": "off"}}"#,
    )
    .unwrap();
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(&path, r#"{"extends": ["./base.json"]}"#).unwrap();

    let error = FallowConfig::load(&path).expect_err("an inherited floor must stop the run");
    assert!(
        error
            .to_string()
            .contains("requires fallow 999.0.0 or newer"),
        "{error}"
    );
}

#[test]
fn a_malformed_minimum_version_is_a_config_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(&path, r#"{"minimumVersion": "v3.21"}"#).unwrap();

    let error = FallowConfig::load(&path).expect_err("a malformed floor must not be ignored");
    assert!(
        error
            .to_string()
            .contains("minimumVersion must be MAJOR.MINOR.PATCH"),
        "{error}"
    );
}
use super::*;
use crate::CacheConfig;
use crate::config::format::OutputFormat;
use crate::config::rules::Severity;

/// Create a panic-safe temp directory (RAII cleanup via `tempfile::TempDir`).
fn test_dir(_name: &str) -> tempfile::TempDir {
    tempfile::tempdir().expect("create temp dir")
}

#[derive(Debug, Default)]
struct MockRemoteFetcher {
    responses: rustc_hash::FxHashMap<String, serde_json::Value>,
    requests: std::sync::Mutex<Vec<String>>,
}

impl MockRemoteFetcher {
    fn with_response(mut self, url: &str, value: serde_json::Value) -> Self {
        self.responses.insert(url.to_string(), value);
        self
    }
}

impl RemoteExtendsFetcher for MockRemoteFetcher {
    fn fetch(&self, url: &str, _timeout: Duration) -> Result<serde_json::Value, String> {
        self.requests
            .lock()
            .map_err(|error| error.to_string())?
            .push(url.to_string());
        self.responses
            .get(url)
            .cloned()
            .ok_or_else(|| format!("missing mock response for {url}"))
    }
}

/// Both `.fallowrc.json` and `.fallowrc.jsonc` are loaded through
/// [`crate::jsonc::parse_options`], so the published schema has to declare
/// the same dialect. Editors built on the JSON language service read
/// `allowComments` and `allowTrailingCommas` off the root schema object and
/// otherwise report syntax fallow accepts. Asserting against the parser's
/// own options makes the schema and the loader fail together if either one
/// moves.
#[test]
fn json_schema_advertises_the_jsonc_dialect_it_parses() {
    let options = crate::jsonc::parse_options();
    let schema = FallowConfig::json_schema();
    let root = schema.as_object().expect("schema should be an object");

    assert_eq!(
        root.get("allowTrailingCommas")
            .and_then(serde_json::Value::as_bool),
        Some(options.allow_trailing_commas),
        "schema should advertise the parser's trailing-comma support"
    );
    assert_eq!(
        root.get("allowComments")
            .and_then(serde_json::Value::as_bool),
        Some(options.allow_comments),
        "schema should advertise the parser's comment support"
    );
}

#[test]
fn config_format_detection() {
    assert!(matches!(
        ConfigFormat::from_path(Path::new("fallow.toml")),
        ConfigFormat::Toml
    ));
    assert!(matches!(
        ConfigFormat::from_path(Path::new(".fallowrc.json")),
        ConfigFormat::Json
    ));
    assert!(matches!(
        ConfigFormat::from_path(Path::new(".fallowrc.jsonc")),
        ConfigFormat::Json
    ));
    assert!(matches!(
        ConfigFormat::from_path(Path::new(".fallow.toml")),
        ConfigFormat::Toml
    ));
}

#[test]
fn load_json_config_file() {
    let dir = test_dir("json-config");
    let config_path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &config_path,
        r#"{"entry": ["src/index.ts"], "rules": {"unused-export": "warn"}}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&config_path).unwrap();
    assert_eq!(config.entry, vec!["src/index.ts"]);
    assert_eq!(config.rules.unused_exports, Severity::Warn);
}

#[test]
fn explicit_class_member_warning_survives_project_deserialization() {
    for name in ["unused-class-member", "unused-class-member"] {
        let config: FallowConfig =
            serde_json::from_value(serde_json::json!({"rules": {name: "warn"}})).unwrap();
        assert!(config.rules.unused_class_members_configured);
    }
    let config: FallowConfig = serde_json::from_str(r#"{"rules": {}}"#).unwrap();
    assert!(!config.rules.unused_class_members_configured);
}

#[test]
fn load_records_explicit_private_type_leaks_setting() {
    let dir = test_dir("explicit-private-type-leaks");
    let config_path = dir.path().join(".fallowrc.json");
    std::fs::write(&config_path, r#"{"rules": {"private-type-leak": "off"}}"#).unwrap();

    let config = FallowConfig::load(&config_path).unwrap();
    assert_eq!(config.rules.private_type_leaks, Severity::Off);
    assert!(config.rules.private_type_leaks_configured);
}

#[test]
fn load_leaves_defaulted_private_type_leaks_unmarked() {
    let dir = test_dir("defaulted-private-type-leaks");
    let config_path = dir.path().join(".fallowrc.json");
    std::fs::write(&config_path, r#"{"rules": {"unused-export": "warn"}}"#).unwrap();

    let config = FallowConfig::load(&config_path).unwrap();
    assert_eq!(config.rules.private_type_leaks, Severity::Off);
    assert!(!config.rules.private_type_leaks_configured);
}

#[test]
fn tailwind_ignore_patterns_round_trip_as_strings() {
    let dir = test_dir("tailwind-ignore-patterns");
    let path = dir.path().join(".fallowrc.json");
    let patterns = serde_json::json!(["^icon-\\[", "^bg-\\[#abc\\]$"]);
    std::fs::write(
        &path,
        serde_json::json!({"health": {"tailwindIgnorePatterns": patterns}}).to_string(),
    )
    .unwrap();

    let config = FallowConfig::load(&path).unwrap();
    let serialized = serde_json::to_value(&config).unwrap();
    assert_eq!(serialized["health"]["tailwindIgnorePatterns"], patterns);
    let round_tripped: FallowConfig = serde_json::from_value(serialized).unwrap();
    let resolved = round_tripped.resolve(
        dir.path().to_path_buf(),
        OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    assert!(resolved.tailwind_ignore_patterns[0].is_match("icon-[lucide--eye]"));
    assert!(!resolved.tailwind_ignore_patterns[0].is_match("icon-size-[17px]"));
}

#[test]
fn invalid_tailwind_ignore_pattern_names_the_config_entry() {
    let dir = test_dir("invalid-tailwind-ignore-pattern");
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{"health":{"tailwindIgnorePatterns":["^icon-", "["]}}"#,
    )
    .unwrap();

    let error = FallowConfig::load(&path).unwrap_err().to_string();
    assert!(
        error.contains("health.tailwindIgnorePatterns[1]"),
        "{error}"
    );
    assert!(error.contains("regex"), "{error}");
}

#[test]
fn load_jsonc_config_file() {
    let dir = test_dir("jsonc-config");
    let config_path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &config_path,
        r#"{
                "entry": ["src/index.ts"],
                /* Block comment */
                "rules": {
                    "unused-export": "warn"
                }
            }"#,
    )
    .unwrap();

    let config = FallowConfig::load(&config_path).unwrap();
    assert_eq!(config.entry, vec!["src/index.ts"]);
    assert_eq!(config.rules.unused_exports, Severity::Warn);
}

#[test]
fn extends_overlay_overrides_base() {
    let dir = test_dir("extends-overlay");

    std::fs::write(
            dir.path().join("base.json"),
            r#"{"ignoreFindings": ["generated/**"], "rules": {"unused-file": "warn", "unused-export": "off"}}"#,
        )
        .unwrap();
    std::fs::write(
            dir.path().join(".fallowrc.json"),
            r#"{"extends": ["base.json"], "ignoreFindings": ["**/*.test.ts"], "rules": {"unused-file": "error"}}"#,
        )
        .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.ignore_findings, vec!["**/*.test.ts"]);
    assert_eq!(config.rules.unused_files, Severity::Error);
    assert_eq!(config.rules.unused_exports, Severity::Off);
}

#[test]
fn extends_chained() {
    let dir = test_dir("extends-chained");

    std::fs::write(
        dir.path().join("grandparent.json"),
        r#"{"rules": {"unused-file": "off", "unused-export": "warn"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("parent.json"),
        r#"{"extends": ["grandparent.json"], "rules": {"unused-file": "warn"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": ["parent.json"]}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_files, Severity::Warn);
    assert_eq!(config.rules.unused_exports, Severity::Warn);
}

#[test]
fn extends_local_diamond_reuses_resolved_base() {
    let dir = test_dir("extends-local-diamond");
    std::fs::write(
        dir.path().join("base.json"),
        r#"{"ignorePatterns": ["generated/**"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("left.json"),
        r#"{"extends": ["base.json"], "rules": {"unused-file": "warn"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("right.json"),
        r#"{"extends": ["base.json"], "rules": {"unused-export": "off"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": ["left.json", "right.json"]}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.ignore_patterns, vec!["generated/**"]);
    assert_eq!(config.rules.unused_files, Severity::Warn);
    assert_eq!(config.rules.unused_exports, Severity::Off);
}

#[test]
fn extends_circular_detected() {
    let dir = test_dir("extends-circular");

    std::fs::write(dir.path().join("a.json"), r#"{"extends": ["b.json"]}"#).unwrap();
    std::fs::write(dir.path().join("b.json"), r#"{"extends": ["a.json"]}"#).unwrap();

    let result = FallowConfig::load(&dir.path().join("a.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("Circular extends"),
        "Expected circular error, got: {err_msg}"
    );
}

#[test]
fn remote_extends_are_denied_before_fetch_by_default() {
    let dir = test_dir("remote-default-denied");
    let url = "https://config-user:config-password@config.example:8443/base.json?token=config-token#config-fragment";
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        format!(r#"{{"extends": "{url}"}}"#),
    )
    .unwrap();
    let fetcher = Arc::new(MockRemoteFetcher::default().with_response(url, serde_json::json!({})));

    let error = FallowConfig::load_with_options(
        &dir.path().join(".fallowrc.json"),
        ConfigLoadOptions::default().with_remote_fetcher(Arc::<MockRemoteFetcher>::clone(&fetcher)),
    )
    .unwrap_err()
    .to_string();

    assert!(
        error.contains("https://config.example:8443/base.json"),
        "denial must name the URL without secrets"
    );
    for secret in [
        "config-user",
        "config-password",
        "config-token",
        "config-fragment",
    ] {
        assert!(
            !error.contains(secret),
            "denial must not expose a secret value"
        );
    }
    assert!(
        error.contains("--allow-remote-extends"),
        "denial must name the CLI opt-in"
    );
    assert!(
        error.contains("ConfigLoadOptions"),
        "denial must name the library opt-in"
    );
    assert!(
        fetcher.requests.lock().unwrap().is_empty(),
        "denial must happen before fetch"
    );
}

#[test]
fn remote_parent_and_requested_url_secrets_are_redacted_in_errors() {
    let dir = test_dir("remote-error-redaction");
    let parent = "https://parent-user:parent-password@[2001:db8::1]:8443/base.json?token=parent-token#parent-fragment";
    let requested = "http://child-user:child-password@child.example/child.json?token=child-token#child-fragment";
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        format!(r#"{{"extends": "{parent}"}}"#),
    )
    .unwrap();
    let fetcher = Arc::new(
        MockRemoteFetcher::default()
            .with_response(parent, serde_json::json!({"extends": requested})),
    );

    let error = FallowConfig::load_with_options(
        &dir.path().join(".fallowrc.json"),
        ConfigLoadOptions::new(true).with_remote_fetcher(fetcher),
    )
    .unwrap_err()
    .to_string();

    assert!(
        error.contains("http://child.example/child.json"),
        "error must preserve the requested host and path"
    );
    assert!(
        error.contains("https://[2001:db8::1]:8443/base.json"),
        "error must preserve the remote parent host, port, and path"
    );
    for secret in [
        "parent-user",
        "parent-password",
        "parent-token",
        "parent-fragment",
        "child-user",
        "child-password",
        "child-token",
        "child-fragment",
    ] {
        assert!(
            !error.contains(secret),
            "remote error must not expose a secret value"
        );
    }
}

#[test]
fn remote_extends_without_a_fetcher_reports_the_redacted_url() {
    let dir = test_dir("remote-missing-fetcher");
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{"extends":"https://example.com/base.json?token=secret"}"#,
    )
    .unwrap();
    let error = FallowConfig::load_with_options(&path, ConfigLoadOptions::new(true))
        .unwrap_err()
        .to_string();
    assert!(error.contains("with_remote_fetcher"), "{error}");
    assert!(error.contains("https://example.com/base.json"), "{error}");
    assert!(!error.contains("secret"), "{error}");
}

#[test]
fn remote_extends_dispatch_when_explicitly_allowed() {
    let dir = test_dir("remote-explicitly-allowed");
    let url = "https://config.example/base.json";
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        format!(r#"{{"extends": "{url}"}}"#),
    )
    .unwrap();
    let fetcher = Arc::new(
        MockRemoteFetcher::default()
            .with_response(url, serde_json::json!({"rules": {"unused-file": "warn"}})),
    );

    let config = FallowConfig::load_with_options(
        &dir.path().join(".fallowrc.json"),
        ConfigLoadOptions::new(true).with_remote_fetcher(Arc::<MockRemoteFetcher>::clone(&fetcher)),
    )
    .unwrap();

    assert_eq!(config.rules.unused_files, Severity::Warn);
    assert_eq!(*fetcher.requests.lock().unwrap(), vec![url]);
}

#[test]
fn remote_extends_diamond_reuses_mocked_base() {
    let dir = test_dir("remote-diamond");
    let left = "https://config.example/left.json";
    let right = "https://config.example/right.json";
    let base = "https://config.example/base.json";
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        format!(r#"{{"extends": ["{left}", "{right}"]}}"#),
    )
    .unwrap();
    let fetcher = Arc::new(
        MockRemoteFetcher::default()
            .with_response(
                left,
                serde_json::json!({
                    "extends": base,
                    "rules": {"unused-file": "warn"}
                }),
            )
            .with_response(
                right,
                serde_json::json!({
                    "extends": base,
                    "rules": {"unused-export": "off"}
                }),
            )
            .with_response(
                base,
                serde_json::json!({"ignorePatterns": ["generated/**"]}),
            ),
    );

    let config = FallowConfig::load_with_options(
        &dir.path().join(".fallowrc.json"),
        ConfigLoadOptions::new(true).with_remote_fetcher(Arc::<MockRemoteFetcher>::clone(&fetcher)),
    )
    .unwrap();

    assert_eq!(config.ignore_patterns, vec!["generated/**"]);
    assert_eq!(config.rules.unused_files, Severity::Warn);
    assert_eq!(config.rules.unused_exports, Severity::Off);
    assert_eq!(
        fetcher
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| *request == base)
            .count(),
        1,
        "the shared remote base should be fetched once"
    );
}

#[test]
fn remote_extends_active_cycle_still_fails() {
    let dir = test_dir("remote-cycle");
    let first = "https://config.example/first.json";
    let second = "https://config.example/second.json";
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        format!(r#"{{"extends": "{first}"}}"#),
    )
    .unwrap();
    let fetcher = Arc::new(
        MockRemoteFetcher::default()
            .with_response(first, serde_json::json!({"extends": second}))
            .with_response(second, serde_json::json!({"extends": first})),
    );

    let error = FallowConfig::load_with_options(
        &dir.path().join(".fallowrc.json"),
        ConfigLoadOptions::new(true).with_remote_fetcher(fetcher),
    )
    .unwrap_err()
    .to_string();

    assert!(
        error.contains("Circular extends"),
        "unexpected error: {error}"
    );
}

#[test]
fn query_distinct_remote_extends_remain_distinct() {
    let dir = test_dir("remote-query-distinct");
    let first = "https://config.example/base.json?profile=one";
    let second = "https://config.example/base.json?profile=two";
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        format!(r#"{{"extends": ["{first}", "{second}"]}}"#),
    )
    .unwrap();
    let fetcher = Arc::new(
        MockRemoteFetcher::default()
            .with_response(first, serde_json::json!({"rules": {"unused-file": "warn"}}))
            .with_response(
                second,
                serde_json::json!({"rules": {"unused-export": "off"}}),
            ),
    );

    let config = FallowConfig::load_with_options(
        &dir.path().join(".fallowrc.json"),
        ConfigLoadOptions::new(true).with_remote_fetcher(Arc::<MockRemoteFetcher>::clone(&fetcher)),
    )
    .unwrap();

    assert_eq!(config.rules.unused_files, Severity::Warn);
    assert_eq!(config.rules.unused_exports, Severity::Off);
    assert_eq!(*fetcher.requests.lock().unwrap(), vec![first, second]);
}

#[test]
fn extends_missing_file_errors() {
    let dir = test_dir("extends-missing");

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": ["nonexistent.json"]}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("not found"),
        "Expected not found error, got: {err_msg}"
    );
}

#[test]
fn sealed_allows_in_directory_extends() {
    let dir = test_dir("sealed-allows-local");
    std::fs::write(
        dir.path().join("base.json"),
        r#"{"ignorePatterns": ["gen/**"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"sealed": true, "extends": ["./base.json"]}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert!(config.sealed);
    assert_eq!(config.ignore_patterns, vec!["gen/**"]);
}

#[test]
fn load_rejects_invalid_boundary_coverage_allow_unmatched_glob() {
    let dir = test_dir("boundary-coverage-invalid-glob");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"boundaries":{"coverage":{"allowUnmatched":["[invalid"]}}}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("boundaries.coverage.allowUnmatched"),
        "expected coverage field in error, got: {err_msg}"
    );
}

#[test]
fn sealed_rejects_extends_escaping_directory() {
    let dir = test_dir("sealed-rejects-escape");
    let sub = dir.path().join("packages").join("app");
    std::fs::create_dir_all(&sub).unwrap();

    std::fs::write(
        dir.path().join("base.json"),
        r#"{"ignorePatterns": ["dist/**"]}"#,
    )
    .unwrap();
    std::fs::write(
        sub.join(".fallowrc.json"),
        r#"{"sealed": true, "extends": ["../../base.json"]}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&sub.join(".fallowrc.json"));
    assert!(
        result.is_err(),
        "Expected sealed config to reject escaping extends"
    );
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("sealed"),
        "Error must mention sealed: {err_msg}"
    );
    assert!(
        err_msg.contains("outside the config's directory"),
        "Error must explain the constraint: {err_msg}"
    );
}

#[test]
fn sealed_rejects_https_extends() {
    let dir = test_dir("sealed-rejects-https");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"sealed": true, "extends": ["https://example.com/base.json"]}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("sealed"),
        "Error must mention sealed: {err_msg}"
    );
    assert!(
        err_msg.contains("URL extends"),
        "Error must mention URL: {err_msg}"
    );
}

#[test]
fn sealed_rejects_npm_extends() {
    let dir = test_dir("sealed-rejects-npm");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"sealed": true, "extends": ["npm:@scope/config"]}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("sealed"),
        "Error must mention sealed: {err_msg}"
    );
    assert!(
        err_msg.contains("npm extends"),
        "Error must mention npm: {err_msg}"
    );
}

#[test]
fn sealed_false_allows_escaping_extends() {
    let dir = test_dir("sealed-false-allows");
    let sub = dir.path().join("packages").join("app");
    std::fs::create_dir_all(&sub).unwrap();

    std::fs::write(
        dir.path().join("base.json"),
        r#"{"ignorePatterns": ["dist/**"]}"#,
    )
    .unwrap();
    std::fs::write(
        sub.join(".fallowrc.json"),
        r#"{"extends": ["../../base.json"]}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&sub.join(".fallowrc.json")).unwrap();
    assert!(!config.sealed);
    assert_eq!(config.ignore_patterns, vec!["dist/**"]);
}

#[test]
fn extends_string_sugar() {
    let dir = test_dir("extends-string");

    std::fs::write(
        dir.path().join("base.json"),
        r#"{"ignorePatterns": ["gen/**"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "base.json"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.ignore_patterns, vec!["gen/**"]);
}

fn create_npm_package(root: &Path, name: &str, config_json: &str) {
    let pkg_dir = root.join("node_modules").join(name);
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(pkg_dir.join(".fallowrc.json"), config_json).unwrap();
}

fn create_npm_package_with_main(root: &Path, name: &str, main: &str, config_json: &str) {
    let pkg_dir = root.join("node_modules").join(name);
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        format!(r#"{{"name": "{name}", "main": "{main}"}}"#),
    )
    .unwrap();
    std::fs::write(pkg_dir.join(main), config_json).unwrap();
}

#[test]
fn extends_npm_scoped_package() {
    let dir = test_dir("npm-scoped");
    create_npm_package(
        dir.path(),
        "@company/fallow-config",
        r#"{"rules": {"unused-export": "off"}, "ignorePatterns": ["generated/**"]}"#,
    );
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:@company/fallow-config"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_exports, Severity::Off);
    assert_eq!(config.ignore_patterns, vec!["generated/**"]);
}

#[test]
fn extends_npm_with_subpath() {
    let dir = test_dir("npm-subpath");
    let pkg_dir = dir.path().join("node_modules/@company/fallow-config");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("strict.json"),
        r#"{"rules": {"unused-file": "error", "unused-export": "error"}}"#,
    )
    .unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:@company/fallow-config/strict.json"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_files, Severity::Error);
    assert_eq!(config.rules.unused_exports, Severity::Error);
}

#[test]
fn extends_npm_package_json_main() {
    let dir = test_dir("npm-main");
    create_npm_package_with_main(
        dir.path(),
        "fallow-config-acme",
        "config.json",
        r#"{"rules": {"unused-type": "off"}}"#,
    );
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:fallow-config-acme"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_types, Severity::Off);
}

#[test]
fn extends_npm_package_json_exports_object() {
    let dir = test_dir("npm-exports-obj");
    let pkg_dir = dir.path().join("node_modules/@co/cfg");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        r#"{"name": "@co/cfg", "exports": {".": {"default": "./fallow.json"}}}"#,
    )
    .unwrap();
    std::fs::write(pkg_dir.join("fallow.json"), r#"{"entry": ["src/app.ts"]}"#).unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:@co/cfg"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.entry, vec!["src/app.ts"]);
}

#[test]
fn extends_npm_exports_takes_priority_over_main() {
    let dir = test_dir("npm-exports-prio");
    let pkg_dir = dir.path().join("node_modules/my-config");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        r#"{"name": "my-config", "main": "./old.json", "exports": "./new.json"}"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("old.json"),
        r#"{"rules": {"unused-file": "off"}}"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("new.json"),
        r#"{"rules": {"unused-file": "warn"}}"#,
    )
    .unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:my-config"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_files, Severity::Warn);
}

#[test]
fn extends_npm_walk_up_directories() {
    let dir = test_dir("npm-walkup");
    create_npm_package(
        dir.path(),
        "shared-config",
        r#"{"rules": {"unused-file": "warn"}}"#,
    );
    let sub = dir.path().join("packages/app");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(
        sub.join(".fallowrc.json"),
        r#"{"extends": "npm:shared-config"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&sub.join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_files, Severity::Warn);
}

#[test]
fn extends_npm_chained_with_relative() {
    let dir = test_dir("npm-chained");
    let pkg_dir = dir.path().join("node_modules/my-config");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("base.json"),
        r#"{"rules": {"unused-file": "warn"}}"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join(".fallowrc.json"),
        r#"{"extends": ["base.json"], "rules": {"unused-export": "off"}}"#,
    )
    .unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:my-config"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_files, Severity::Warn);
    assert_eq!(config.rules.unused_exports, Severity::Off);
}

#[test]
fn extends_npm_mixed_with_relative_paths() {
    let dir = test_dir("npm-mixed");
    create_npm_package(
        dir.path(),
        "shared-base",
        r#"{"rules": {"unused-file": "off"}}"#,
    );
    std::fs::write(
        dir.path().join("local-overrides.json"),
        r#"{"rules": {"unused-file": "warn"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": ["npm:shared-base", "local-overrides.json"]}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_files, Severity::Warn);
}

#[test]
fn extends_npm_missing_package_errors() {
    let dir = test_dir("npm-missing");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:nonexistent-package"}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("not found"),
        "Expected 'not found' error, got: {err_msg}"
    );
    assert!(
        err_msg.contains("nonexistent-package"),
        "Expected package name in error, got: {err_msg}"
    );
    assert!(
        err_msg.contains("install it"),
        "Expected install hint in error, got: {err_msg}"
    );
}

#[test]
fn extends_npm_no_config_in_package_errors() {
    let dir = test_dir("npm-no-config");
    let pkg_dir = dir.path().join("node_modules/empty-pkg");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(pkg_dir.join("README.md"), "# empty").unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:empty-pkg"}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("No fallow config found"),
        "Expected 'No fallow config found' error, got: {err_msg}"
    );
}

#[test]
fn extends_npm_missing_subpath_errors() {
    let dir = test_dir("npm-missing-sub");
    let pkg_dir = dir.path().join("node_modules/@co/config");
    std::fs::create_dir_all(&pkg_dir).unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:@co/config/nonexistent.json"}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("nonexistent.json"),
        "Expected subpath in error, got: {err_msg}"
    );
}

#[test]
fn extends_npm_empty_specifier_errors() {
    let dir = test_dir("npm-empty");
    std::fs::write(dir.path().join(".fallowrc.json"), r#"{"extends": "npm:"}"#).unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("Empty npm specifier"),
        "Expected 'Empty npm specifier' error, got: {err_msg}"
    );
}

#[test]
fn parse_npm_specifier_unscoped_with_subpath() {
    assert_eq!(
        parse_npm_specifier("my-config/strict.json"),
        ("my-config", Some("strict.json"))
    );
}

#[test]
fn parse_npm_specifier_scoped_with_nested_subpath() {
    assert_eq!(
        parse_npm_specifier("@company/fallow-config/presets/strict.json"),
        ("@company/fallow-config", Some("presets/strict.json"))
    );
}

#[test]
fn extends_npm_subpath_traversal_rejected() {
    let dir = test_dir("npm-traversal-sub");
    let pkg_dir = dir.path().join("node_modules/evil-pkg");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        dir.path().join("secret.json"),
        r#"{"entry": ["stolen.ts"]}"#,
    )
    .unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:evil-pkg/../../secret.json"}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("traversal") || err_msg.contains("not found"),
        "Expected traversal or not-found error, got: {err_msg}"
    );
}

#[test]
fn extends_npm_dotdot_package_name_rejected() {
    let dir = test_dir("npm-dotdot-name");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:../relative"}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("path traversal"),
        "Expected 'path traversal' error, got: {err_msg}"
    );
}

#[test]
fn extends_npm_scoped_without_name_rejected() {
    let dir = test_dir("npm-scope-only");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:@scope"}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("@scope/name"),
        "Expected scoped name format error, got: {err_msg}"
    );
}

#[test]
fn extends_npm_malformed_package_json_errors() {
    let dir = test_dir("npm-bad-pkgjson");
    let pkg_dir = dir.path().join("node_modules/bad-pkg");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(pkg_dir.join("package.json"), "{ not valid json }").unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:bad-pkg"}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("Failed to parse"),
        "Expected parse error, got: {err_msg}"
    );
}

#[test]
fn extends_npm_exports_traversal_rejected() {
    let dir = test_dir("npm-exports-escape");
    let pkg_dir = dir.path().join("node_modules/evil-exports");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        r#"{"name": "evil-exports", "exports": "../../secret.json"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("secret.json"),
        r#"{"entry": ["stolen.ts"]}"#,
    )
    .unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:evil-exports"}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("traversal"),
        "Expected traversal error, got: {err_msg}"
    );
}

#[test]
fn deep_merge_array_overlay_replaces_base() {
    let mut base = serde_json::json!(["a", "b"]);
    deep_merge_json(&mut base, serde_json::json!(["c"]));
    assert_eq!(base, serde_json::json!(["c"]));
}

#[test]
fn deep_merge_nested_object_merge() {
    let mut base = serde_json::json!({
        "level1": {
            "level2": {
                "a": 1,
                "b": 2
            }
        }
    });
    let overlay = serde_json::json!({
        "level1": {
            "level2": {
                "b": 99,
                "c": 3
            }
        }
    });
    deep_merge_json(&mut base, overlay);
    assert_eq!(base["level1"]["level2"]["a"], 1);
    assert_eq!(base["level1"]["level2"]["b"], 99);
    assert_eq!(base["level1"]["level2"]["c"], 3);
}

#[test]
fn find_and_load_returns_none_when_no_config() {
    let dir = test_dir("find-none");
    std::fs::create_dir(dir.path().join(".git")).unwrap();

    let result = FallowConfig::find_and_load(dir.path()).unwrap();
    assert!(result.is_none());
}

#[test]
fn find_and_load_prefers_fallowrc_json_over_jsonc() {
    let dir = test_dir("find-json-vs-jsonc");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"entry": ["from-json.ts"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.jsonc"),
        r#"{"entry": ["from-jsonc.ts"]}"#,
    )
    .unwrap();

    let (config, path) = FallowConfig::find_and_load(dir.path()).unwrap().unwrap();
    assert_eq!(config.entry, vec!["from-json.ts"]);
    assert!(path.ends_with(".fallowrc.json"));
}

#[test]
fn shadowed_config_names_reports_all_lower_when_four_coexist() {
    let dir = test_dir("shadow-all-four");
    for name in CONFIG_NAMES {
        std::fs::write(dir.path().join(name), "").unwrap();
    }
    assert_eq!(shadowed_config_names(dir.path(), 0), &CONFIG_NAMES[1..]);
}

#[test]
fn unset_trust_skips_nested_code_config_and_loads_parent_static_config() {
    let dir = test_dir("unset-skips-code");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{ "entry": ["packages/app/src/index.ts"] }"#,
    )
    .unwrap();
    let app = dir.path().join("packages/app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("fallow.config.ts"), "export default {};\n").unwrap();

    let (config, path) = FallowConfig::find_and_load_with_options(
        &app,
        ConfigLoadOptions::new(false).with_code_config(crate::CodeConfigAccess::Unset),
    )
    .unwrap()
    .expect("root static config loads");
    assert_eq!(config.entry, vec!["src/index.ts"]);
    assert!(path.ends_with(".fallowrc.json"));
}

#[test]
fn discovery_without_repo_marker_accepts_code_config_only_in_start_dir() {
    let dir = test_dir("no-repo-marker-code");
    std::fs::write(dir.path().join("fallow.config.js"), "export default {};\n").unwrap();
    let child = dir.path().join("sub");
    std::fs::create_dir_all(&child).unwrap();

    // Without `.git`/`.hg`/`.svn`, climbing from `child` must NOT pick up
    // `dir/fallow.config.js`.
    assert_eq!(
        FallowConfig::try_find_config_path_with_trust(&child, crate::CodeConfigTrust::Allow)
            .unwrap(),
        None
    );
    // In `dir` itself, the code config IS found.
    assert!(
        FallowConfig::try_find_config_path_with_trust(dir.path(), crate::CodeConfigTrust::Allow)
            .unwrap()
            .is_some_and(|p| p.ends_with("fallow.config.js"))
    );
}

#[test]
fn shadowed_config_names_scoped_to_indices_after_winner() {
    let dir = test_dir("shadow-toml-dottoml");
    std::fs::write(dir.path().join("fallow.toml"), "").unwrap();
    std::fs::write(dir.path().join(".fallow.toml"), "").unwrap();
    assert_eq!(shadowed_config_names(dir.path(), 2), vec![".fallow.toml"]);
}

#[test]
fn find_and_load_warns_when_configs_coexist() {
    let dir = test_dir("coexist-warn");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"entry": ["from-json.ts"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("fallow.toml"),
        "entry = [\"from-toml.ts\"]\n",
    )
    .unwrap();

    let (result, captured) =
        capture_coexisting_config_warnings(|| FallowConfig::find_and_load(dir.path()));

    let (config, path) = result.unwrap().unwrap();
    assert_eq!(config.entry, vec!["from-json.ts"]);
    assert!(path.ends_with(".fallowrc.json"));

    assert_eq!(captured.len(), 1);
    let (chosen, shadowed) = &captured[0];
    assert_eq!(chosen, ".fallowrc.json");
    assert_eq!(shadowed, &vec!["fallow.toml".to_owned()]);
}

#[test]
fn find_and_load_does_not_warn_for_single_config() {
    let dir = test_dir("coexist-none");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"entry": ["only.ts"]}"#,
    )
    .unwrap();

    let (result, captured) =
        capture_coexisting_config_warnings(|| FallowConfig::find_and_load(dir.path()));
    assert!(result.unwrap().is_some());
    assert!(captured.is_empty());
}

#[test]
fn find_and_load_warns_per_directory_independently() {
    let make = |name: &str| {
        let dir = test_dir(name);
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".fallowrc.json"), r#"{"entry": ["a.ts"]}"#).unwrap();
        std::fs::write(dir.path().join("fallow.toml"), "entry = [\"a.ts\"]\n").unwrap();
        dir
    };
    let first = make("coexist-dir-a");
    let second = make("coexist-dir-b");

    let ((), captured) = capture_coexisting_config_warnings(|| {
        FallowConfig::find_and_load(first.path()).unwrap();
        FallowConfig::find_and_load(second.path()).unwrap();
    });

    assert_eq!(captured.len(), 2);
    assert!(captured.iter().all(|(chosen, shadowed)| {
        chosen == ".fallowrc.json" && shadowed == &vec!["fallow.toml".to_owned()]
    }));
}

#[test]
fn explicit_load_does_not_warn_about_coexisting_configs() {
    let dir = test_dir("coexist-explicit");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"entry": ["chosen.ts"]}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("fallow.toml"), "entry = [\"other.ts\"]\n").unwrap();

    let chosen = dir.path().join("fallow.toml");
    let (result, captured) = capture_coexisting_config_warnings(|| FallowConfig::load(&chosen));
    assert!(result.is_ok());
    assert!(captured.is_empty());
}

#[test]
fn find_and_load_stops_at_git_dir() {
    let dir = test_dir("find-git-stop");
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    let result = FallowConfig::find_and_load(&sub).unwrap();
    assert!(result.is_none());
}

#[test]
fn find_and_load_walks_past_package_json_in_monorepo() {
    let dir = test_dir("find-monorepo");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"entry": ["packages/app/src/index.ts"]}"#,
    )
    .unwrap();

    let sub = dir.path().join("packages").join("app");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("package.json"), r#"{"name": "@scope/app"}"#).unwrap();

    let (config, path) = FallowConfig::find_and_load(&sub).unwrap().unwrap();
    assert_eq!(config.entry, vec!["src/index.ts"]);
    assert_eq!(path, dir.path().join(".fallowrc.json"));
}

#[test]
fn find_and_load_sub_package_config_wins_over_root() {
    let dir = test_dir("find-monorepo-override");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"entry": ["src/root.ts"]}"#,
    )
    .unwrap();

    let sub = dir.path().join("packages").join("app");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("package.json"), r#"{"name": "@scope/app"}"#).unwrap();
    std::fs::write(sub.join(".fallowrc.json"), r#"{"entry": ["src/sub.ts"]}"#).unwrap();

    let (config, path) = FallowConfig::find_and_load(&sub).unwrap().unwrap();
    assert_eq!(config.entry, vec!["src/sub.ts"]);
    assert_eq!(path, sub.join(".fallowrc.json"));
}

#[test]
fn find_and_load_stops_at_git_file_submodule() {
    let dir = test_dir("find-git-file");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"entry": ["src/parent.ts"]}"#,
    )
    .unwrap();

    let submodule = dir.path().join("vendor").join("lib");
    std::fs::create_dir_all(&submodule).unwrap();
    std::fs::write(submodule.join(".git"), "gitdir: ../../.git/modules/lib\n").unwrap();

    let result = FallowConfig::find_and_load(&submodule).unwrap();
    assert!(
        result.is_none(),
        "submodule boundary should stop config walk",
    );
}

#[test]
fn find_and_load_returns_error_for_invalid_config() {
    let dir = test_dir("find-invalid");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r"{ this is not valid json }",
    )
    .unwrap();

    let result = FallowConfig::find_and_load(dir.path());
    assert!(result.is_err());
}

#[test]
fn load_toml_config_file() {
    let dir = test_dir("toml-config");
    let config_path = dir.path().join("fallow.toml");
    std::fs::write(
        &config_path,
        r#"
entry = ["src/index.ts"]
ignorePatterns = ["dist/**"]

[rules]
unused-file = "warn"

[duplication]
minTokens = 100
"#,
    )
    .unwrap();

    let config = FallowConfig::load(&config_path).unwrap();
    assert_eq!(config.entry, vec!["src/index.ts"]);
    assert_eq!(config.ignore_patterns, vec!["dist/**"]);
    assert_eq!(config.rules.unused_files, Severity::Warn);
    assert_eq!(config.duplication.min_tokens, 100);
}

#[test]
fn extends_absolute_path_rejected() {
    let dir = test_dir("extends-absolute");

    #[cfg(unix)]
    let abs_path = "/absolute/path/config.json";
    #[cfg(windows)]
    let abs_path = "C:\\absolute\\path\\config.json";

    let json = format!(r#"{{"extends": ["{}"]}}"#, abs_path.replace('\\', "\\\\"));
    std::fs::write(dir.path().join(".fallowrc.json"), json).unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("must be relative"),
        "Expected 'must be relative' error, got: {err_msg}"
    );
}

#[test]
fn extends_windows_drive_absolute_path_rejected_on_any_host() {
    let dir = test_dir("extends-windows-absolute");

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": ["C:\\absolute\\path\\config.json"]}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("must be relative"),
        "Expected 'must be relative' error, got: {err_msg}"
    );
}

#[cfg(windows)]
#[test]
fn extends_posix_rooted_absolute_path_rejected_on_windows() {
    let dir = test_dir("extends-posix-rooted-absolute");

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": ["/absolute/path/config.json"]}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("must be relative"),
        "Expected 'must be relative' error, got: {err_msg}"
    );
}

#[test]
fn include_entry_exports_propagates_through_resolve() {
    let config = FallowConfig {
        include_entry_exports: true,
        auto_imports: false,
        cache: CacheConfig::default(),
        ..Default::default()
    };
    let resolved = config.resolve(
        PathBuf::from("/tmp/test"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(resolved.include_entry_exports());
}

#[test]
fn fail_on_parse_error_reads_from_json_and_toml_and_reaches_the_resolved_config() {
    let json: FallowConfig = serde_json::from_str(r#"{"failOnParseError": true}"#).unwrap();
    assert!(json.fail_on_parse_error);
    let toml: FallowConfig = toml::from_str("failOnParseError = true").unwrap();
    assert!(toml.fail_on_parse_error);
    let unset: FallowConfig = serde_json::from_str("{}").unwrap();
    assert!(
        !unset.fail_on_parse_error,
        "the gate is never armed by default"
    );

    let resolved = json.resolve(
        PathBuf::from("/tmp/test"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    assert!(resolved.fail_on_parse_error());
}

#[test]
fn config_format_defaults_to_toml_for_unknown() {
    assert!(matches!(
        ConfigFormat::from_path(Path::new("config.yaml")),
        ConfigFormat::Toml
    ));
    assert!(matches!(
        ConfigFormat::from_path(Path::new("config")),
        ConfigFormat::Toml
    ));
}

#[test]
fn extends_non_string_non_array_fails_loud() {
    let dir = test_dir("extends-numeric");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": 42, "entry": ["src/index.ts"]}"#,
    )
    .unwrap();

    let err = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap_err();
    assert!(
        err.to_string()
            .contains("extends must be a string or an array of strings"),
        "unexpected error: {err}"
    );
}

#[test]
fn extends_multiple_bases_later_wins() {
    let dir = test_dir("extends-multi-base");

    std::fs::write(
        dir.path().join("base-a.json"),
        r#"{"rules": {"unused-file": "warn"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("base-b.json"),
        r#"{"rules": {"unused-file": "off"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": ["base-a.json", "base-b.json"]}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_files, Severity::Off);
}

#[test]
fn load_rejects_empty_security_request_receivers() {
    let dir = test_dir("empty-security-request-receivers");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"security": {"requestReceivers": ["req", "  "]}}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    let err = result.expect_err("empty receiver should be rejected");
    assert!(
        err.to_string().contains("security.requestReceivers"),
        "error should name security.requestReceivers: {err}"
    );
}

#[test]
fn resolve_normalizes_security_request_receivers() {
    let dir = test_dir("normalize-security-request-receivers");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"security": {"requestReceivers": [" HttpReq ", "httpreq", "R"]}}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json"))
        .unwrap()
        .resolve(
            dir.path().to_path_buf(),
            OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
    assert_eq!(
        config.security.request_receivers,
        vec!["httpreq".to_string(), "r".to_string()]
    );
}

#[test]
fn find_config_path_prefers_json_over_toml() {
    let dir = test_dir("find-path-priority");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"entry": ["json.ts"]}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("fallow.toml"), "entry = [\"toml.ts\"]\n").unwrap();

    let path = FallowConfig::find_config_path(dir.path());
    assert!(path.unwrap().ends_with(".fallowrc.json"));
}

#[test]
fn find_config_path_none_when_no_config() {
    let dir = test_dir("find-path-none");
    std::fs::create_dir(dir.path().join(".git")).unwrap();

    let path = FallowConfig::find_config_path(dir.path());
    assert!(path.is_none());
}

#[test]
fn find_config_path_walks_past_package_json_in_monorepo() {
    let dir = test_dir("find-path-monorepo");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"entry": ["src/index.ts"]}"#,
    )
    .unwrap();

    let sub = dir.path().join("packages").join("app");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("package.json"), r#"{"name": "@scope/app"}"#).unwrap();

    let path = FallowConfig::find_config_path(&sub).unwrap();
    assert_eq!(path, dir.path().join(".fallowrc.json"));
}

#[test]
fn extends_toml_base() {
    let dir = test_dir("extends-toml");

    std::fs::write(
        dir.path().join("base.json"),
        r#"{"rules": {"unused-file": "warn"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("fallow.toml"),
        "extends = [\"base.json\"]\nentry = [\"src/index.ts\"]\n",
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join("fallow.toml")).unwrap();
    assert_eq!(config.rules.unused_files, Severity::Warn);
    assert_eq!(config.entry, vec!["src/index.ts"]);
}

#[test]
fn remote_config_display_redacts_url_secrets_and_preserves_local_paths() {
    let cases = [
        (
            "https://user:password@example.com/config.json",
            "https://example.com/config.json",
        ),
        (
            "https://example.com/config.json?token=query-secret#fragment-secret",
            "https://example.com/config.json",
        ),
        (
            "https://user:password@[2001:db8::1]:8443/config.json?token=query-secret#fragment-secret",
            "https://[2001:db8::1]:8443/config.json",
        ),
        (
            "/workspace/configs/base.json?literal-query#literal-fragment",
            "/workspace/configs/base.json?literal-query#literal-fragment",
        ),
    ];

    for (case_index, (input, expected)) in cases.into_iter().enumerate() {
        assert!(
            remote_config_display(input) == expected,
            "remote config display case {case_index} must be sanitized"
        );
    }
}

#[test]
fn normalize_url_root_path() {
    assert_eq!(
        normalize_url_for_dedup("https://example.com/"),
        "https://example.com"
    );
    assert_eq!(
        normalize_url_for_dedup("https://example.com"),
        "https://example.com"
    );
}

#[test]
fn normalize_url_preserves_userinfo_case_and_normalizes_host() {
    assert_eq!(
        normalize_url_for_dedup(
            "HTTPS://CaseSensitiveUser:CaseSensitivePassword@Example.COM/Config.json"
        ),
        "https://CaseSensitiveUser:CaseSensitivePassword@example.com/Config.json"
    );
}

#[test]
fn normalize_url_query_selects_resource_but_fragment_does_not() {
    assert_ne!(
        normalize_url_for_dedup("https://example.com/config.json?tenant=one"),
        normalize_url_for_dedup("https://example.com/config.json?tenant=two")
    );
    assert_eq!(
        normalize_url_for_dedup("https://example.com/config.json?tenant=one#first"),
        normalize_url_for_dedup("https://example.com/config.json?tenant=one#second")
    );
}

#[test]
fn normalize_url_only_strips_the_scheme_default_port() {
    assert_eq!(
        normalize_url_for_dedup("http://example.com:80/config.json"),
        "http://example.com/config.json"
    );
    assert_eq!(
        normalize_url_for_dedup("http://example.com:443/config.json"),
        "http://example.com:443/config.json"
    );
    assert_eq!(
        normalize_url_for_dedup("https://example.com:80/config.json"),
        "https://example.com:80/config.json"
    );
}

#[test]
fn normalize_url_canonicalizes_numeric_ports_and_root_query_path() {
    assert_eq!(
        normalize_url_for_dedup("https://example.com:0443/?profile=one"),
        "https://example.com?profile=one"
    );
    assert_eq!(
        normalize_url_for_dedup("https://example.com:080/config.json"),
        "https://example.com:80/config.json"
    );
}

#[test]
fn normalize_url_canonicalizes_equivalent_ipv6_hosts() {
    assert_eq!(
        normalize_url_for_dedup("https://[2001:0DB8:0:0:0:0:0:1]/config.json"),
        "https://[2001:db8::1]/config.json"
    );
}

#[test]
fn extends_http_rejected() {
    let dir = test_dir("http-rejected");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "http://example.com/config.json"}"#,
    )
    .unwrap();

    let result = FallowConfig::load(&dir.path().join(".fallowrc.json"));
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("https://"),
        "Expected https hint in error, got: {err_msg}"
    );
    assert!(
        err_msg.contains("http://"),
        "Expected http:// mention in error, got: {err_msg}"
    );
}

#[test]
fn extract_extends_array() {
    let mut value = serde_json::json!({
        "extends": ["a.json", "b.json"],
        "entry": ["src/index.ts"]
    });
    let extends = extract_extends(&mut value, "test.json").unwrap();
    assert_eq!(extends, vec!["a.json", "b.json"]);
    assert!(value.get("extends").is_none());
    assert!(value.get("entry").is_some());
}

#[test]
fn collect_unknown_rule_keys_flags_top_level_typo() {
    let merged = serde_json::json!({
        "rules": {
            "unsued-file": "warn",
            "unused-export": "off"
        }
    });
    let findings = collect_unknown_rule_keys(&merged);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].context, "rules");
    assert_eq!(findings[0].key, "unsued-file");
    assert_eq!(findings[0].suggestion, Some("unused-file"));
}

#[test]
fn collect_unknown_rule_keys_flags_overrides_typo() {
    let merged = serde_json::json!({
        "overrides": [
            {
                "files": ["src/**/*.ts"],
                "rules": {
                    "unsued-file": "warn"
                }
            },
            {
                "files": ["tests/**/*.ts"],
                "rules": {
                    "circular-dependnecy": "off"
                }
            }
        ]
    });
    let findings = collect_unknown_rule_keys(&merged);
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].context, "overrides[0].rules");
    assert_eq!(findings[1].context, "overrides[1].rules");
    assert_eq!(findings[1].suggestion, Some("circular-dependency"));
}

#[test]
fn collect_unknown_rule_keys_empty_for_valid_config() {
    let merged = serde_json::json!({
        "rules": {
            "unused-file": "warn",
            "unused-type": "off",
            "circular-dependency": "off",
            "boundary-violation": "warn"
        },
        "overrides": [
            {
                "files": ["src/**"],
                "rules": {
                    "unused-export": "warn"
                }
            }
        ]
    });
    let findings = collect_unknown_rule_keys(&merged);
    assert!(
        findings.is_empty(),
        "valid rule codes must not be flagged: {findings:?}"
    );
}

#[test]
fn load_names_the_file_that_supplies_the_effective_override() {
    let dir = test_dir("override-rule");
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(&path, r#"{"extends":["./base.json","./project.json"]}"#).unwrap();
    for (name, glob) in [("base.json", "src/**"), ("project.json", "test/**")] {
        let config = serde_json::json!({
            "rules": {"unused-export": "off", "package-cycle": "warn"},
            "overrides": [
                {"files": ["src/**"], "rules": {"unused-export": "warn"}},
                {"files": [glob], "rules": {"new-check": "off"}}
            ]
        });
        std::fs::write(dir.path().join(name), config.to_string()).unwrap();
    }
    let message = FallowConfig::load(&path).unwrap_err().to_string();
    assert!(
        message.contains("unknown rule 'new-check' in overrides[1].rules"),
        "{message}"
    );
    assert!(message.contains("project.json"), "{message}");
    assert!(message.contains("minimumVersion"), "{message}");
}

#[test]
fn validate_resolved_boundaries_passes_on_valid_config() {
    let dir = test_dir("boundaries-valid");
    let config = FallowConfig {
        boundaries: crate::BoundaryConfig {
            coverage: crate::BoundaryCoverageConfig::default(),
            calls: crate::BoundaryCallsConfig::default(),
            preset: None,
            preset_public_files: false,
            zones: vec![
                crate::BoundaryZone {
                    name: "ui".to_string(),
                    patterns: vec!["src/components/**".to_string()],
                    auto_discover: vec![],
                    root: None,
                    public_files: vec![],
                },
                crate::BoundaryZone {
                    name: "db".to_string(),
                    patterns: vec!["src/db/**".to_string()],
                    auto_discover: vec![],
                    root: None,
                    public_files: vec![],
                },
            ],
            rules: vec![crate::BoundaryRule {
                from: "ui".to_string(),
                allow: vec!["db".to_string()],
                allow_type_only: vec![],
            }],
        },
        ..FallowConfig::default()
    };
    config
        .validate_resolved_boundaries(dir.path())
        .expect("valid config should pass");
}

#[test]
fn validate_resolved_boundaries_aggregates_unknown_zone_refs() {
    let dir = test_dir("boundaries-unknown-zones");
    let config = FallowConfig {
        boundaries: crate::BoundaryConfig {
            coverage: crate::BoundaryCoverageConfig::default(),
            calls: crate::BoundaryCallsConfig::default(),
            preset: None,
            preset_public_files: false,
            zones: vec![crate::BoundaryZone {
                name: "ui".to_string(),
                patterns: vec!["src/ui/**".to_string()],
                auto_discover: vec![],
                root: None,
                public_files: vec![],
            }],
            rules: vec![
                crate::BoundaryRule {
                    from: "typo-from".to_string(),
                    allow: vec!["typo-allow".to_string()],
                    allow_type_only: vec!["typo-type-only".to_string()],
                },
                crate::BoundaryRule {
                    from: "ui".to_string(),
                    allow: vec!["another-typo".to_string()],
                    allow_type_only: vec![],
                },
            ],
        },
        ..FallowConfig::default()
    };

    let errors = config
        .validate_resolved_boundaries(dir.path())
        .expect_err("invalid zone refs should fail");

    assert_eq!(errors.len(), 4, "got: {errors:?}");

    let rendered: Vec<String> = errors.iter().map(ToString::to_string).collect();
    assert!(
        rendered
            .iter()
            .any(|m| m.contains("typo-from") && m.contains("rules[0]") && m.contains("from"))
    );
    assert!(
        rendered
            .iter()
            .any(|m| m.contains("typo-allow") && m.contains("rules[0]") && m.contains("allow"))
    );
    assert!(rendered.iter().any(|m| m.contains("typo-type-only")
        && m.contains("rules[0]")
        && m.contains("allowTypeOnly")));
    assert!(
        rendered
            .iter()
            .any(|m| m.contains("another-typo") && m.contains("rules[1]") && m.contains("allow"))
    );
}

#[test]
fn validate_resolved_boundaries_aggregates_unknown_zones_and_root_prefixes() {
    let dir = test_dir("boundaries-mixed-errors");
    let config = FallowConfig {
        boundaries: crate::BoundaryConfig {
            coverage: crate::BoundaryCoverageConfig::default(),
            calls: crate::BoundaryCallsConfig::default(),
            preset: None,
            preset_public_files: false,
            zones: vec![crate::BoundaryZone {
                name: "ui".to_string(),
                patterns: vec!["packages/app/src/**".to_string()],
                auto_discover: vec![],
                root: Some("packages/app/".to_string()),
                public_files: vec![],
            }],
            rules: vec![crate::BoundaryRule {
                from: "ui".to_string(),
                allow: vec!["typo-zone".to_string()],
                allow_type_only: vec![],
            }],
        },
        ..FallowConfig::default()
    };
    let errors = config
        .validate_resolved_boundaries(dir.path())
        .expect_err("mixed errors should fail");
    assert_eq!(errors.len(), 2, "got: {errors:?}");
    let rendered: Vec<String> = errors.iter().map(ToString::to_string).collect();
    assert!(
        rendered
            .iter()
            .any(|m| m.contains("typo-zone") && m.contains("rules[0]"))
    );
    assert!(
        rendered
            .iter()
            .any(|m| m.contains("FALLOW-BOUNDARY-ROOT-REDUNDANT-PREFIX"))
    );
}

#[test]
fn validate_resolved_boundaries_passes_on_bulletproof_preset() {
    let dir = test_dir("boundaries-bulletproof");
    std::fs::create_dir_all(dir.path().join("src/features/auth")).unwrap();
    let config = FallowConfig {
        boundaries: crate::BoundaryConfig {
            coverage: crate::BoundaryCoverageConfig::default(),
            calls: crate::BoundaryCallsConfig::default(),
            preset: Some(crate::BoundaryPreset::Bulletproof),
            preset_public_files: false,
            zones: vec![],
            rules: vec![],
        },
        ..FallowConfig::default()
    };
    config
        .validate_resolved_boundaries(dir.path())
        .expect("Bulletproof with discoverable features should pass");
}

// ------------------------------------------------------------------
// parse_config_to_value: BOM stripping, TOML parse error, JSON parse error
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn parse_config_to_value_strips_utf8_bom() {
    let dir = test_dir("parse-bom");
    let path = dir.path().join("fallow.toml");
    let content_with_bom = "\u{FEFF}entry = [\"src/main.ts\"]\n";
    std::fs::write(&path, content_with_bom).unwrap();

    let value = parse_config_to_value(&path).unwrap();
    assert!(
        value.get("entry").is_some(),
        "BOM should be stripped before TOML parsing"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn parse_config_to_value_toml_parse_error() {
    let dir = test_dir("parse-toml-error");
    let path = dir.path().join("fallow.toml");
    std::fs::write(&path, "entry = [unquoted\n").unwrap();

    let result = parse_config_to_value(&path);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("Failed to parse config file"),
        "error should mention parse failure: {err}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn parse_config_to_value_missing_file_error() {
    let dir = test_dir("parse-missing");
    let path = dir.path().join("nonexistent.toml");

    let result = parse_config_to_value(&path);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("Failed to read config file"),
        "error should mention read failure: {err}"
    );
}

// ------------------------------------------------------------------
// validate_npm_package_name: dot-segment in the package name
// (path traversal but using a single dot)
// ------------------------------------------------------------------

// ------------------------------------------------------------------
// find_config_in_npm_package: main field points to nonexistent file,
// falls through to config-name scan
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn extends_npm_main_points_to_nonexistent_falls_through_to_config_name() {
    let dir = test_dir("npm-main-missing");
    let pkg_dir = dir.path().join("node_modules/my-config");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    // package.json with main pointing at a file that does not exist
    std::fs::write(
        pkg_dir.join("package.json"),
        r#"{"name": "my-config", "main": "./missing.json"}"#,
    )
    .unwrap();
    // But a recognized config name is present for the fallback scan
    std::fs::write(
        pkg_dir.join(".fallowrc.json"),
        r#"{"rules": {"unused-file": "warn"}}"#,
    )
    .unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:my-config"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_files, Severity::Warn);
}

// ------------------------------------------------------------------
// find_config_in_npm_package: exports present but exports-pointed file
// does not exist, falls through to main then config name
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn extends_npm_exports_nonexistent_falls_through_to_main() {
    let dir = test_dir("npm-exports-missing-file");
    let pkg_dir = dir.path().join("node_modules/cfg-pkg");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    // exports points to a file that does not exist; main is valid
    std::fs::write(
        pkg_dir.join("package.json"),
        r#"{"name": "cfg-pkg", "exports": "./missing-exports.json", "main": "./real.json"}"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("real.json"),
        r#"{"rules": {"unused-type": "off"}}"#,
    )
    .unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:cfg-pkg"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_types, Severity::Off);
}

// ------------------------------------------------------------------
// normalize_url_for_dedup: URL with no "://" scheme falls back to raw
// ------------------------------------------------------------------

#[test]
fn normalize_url_no_scheme_returns_raw() {
    // A string without "://" must come back unchanged
    assert_eq!(normalize_url_for_dedup("not-a-url"), "not-a-url");
    assert_eq!(normalize_url_for_dedup("/absolute/path"), "/absolute/path");
}

// ------------------------------------------------------------------
// url_timeout: env var override
// ------------------------------------------------------------------

// These exercise the pure `extends_timeout_from_env_value` parser rather than mutating the
// process-global env var, so they stay deterministic under parallel test
// execution (an env-mutating version raced and failed on Windows CI).
#[test]
fn url_timeout_uses_env_var_when_set() {
    assert_eq!(extends_timeout_from_env_value(Some("15")).as_secs(), 15);
}

#[test]
fn url_timeout_zero_falls_back_to_default() {
    assert_eq!(
        extends_timeout_from_env_value(Some("0")),
        Duration::from_secs(DEFAULT_URL_TIMEOUT_SECS),
        "zero should fall back to the hardcoded default"
    );
}

// ------------------------------------------------------------------
// resolve_url_extends: depth limit reached
// ------------------------------------------------------------------

#[test]
fn resolve_url_extends_depth_limit_error() {
    let mut visited = FxHashSet::default();
    let result = resolve_url_extends(
        "https://example.invalid/config.json",
        &mut visited,
        MAX_EXTENDS_DEPTH, // at the limit
    );
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("too deep"),
        "error should mention depth limit: {err}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn local_source_files_follow_the_local_extends_chain() {
    let dir = test_dir("local-sources");
    let root = dunce::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("shared")).unwrap();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"extends": ["./shared/base.json", "https://example.com/remote.json"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("shared/base.json"),
        r#"{"extends": "./leaf.json", "entry": []}"#,
    )
    .unwrap();
    std::fs::write(root.join("shared/leaf.json"), r#"{"entry": []}"#).unwrap();

    assert_eq!(
        FallowConfig::local_source_files(&root.join(".fallowrc.json")),
        vec![
            root.join(".fallowrc.json"),
            root.join("shared/base.json"),
            root.join("shared/leaf.json"),
        ],
        "the list holds the config and each local extends target, and no remote one"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn local_source_files_stop_at_a_missing_extends_target() {
    let dir = test_dir("local-sources-missing");
    let root = dunce::canonicalize(dir.path()).unwrap();
    std::fs::write(root.join("fallow.json"), r#"{"extends": "./gone.json"}"#).unwrap();

    assert_eq!(
        FallowConfig::local_source_files(&root.join("fallow.json")),
        vec![root.join("fallow.json")]
    );
    assert!(FallowConfig::local_source_files(&root.join("absent.json")).is_empty());
}

// ------------------------------------------------------------------
// resolve_extends_file: depth limit reached
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn resolve_extends_file_depth_limit_error() {
    let dir = test_dir("extends-file-depth");
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(&path, r#"{"entry": []}"#).unwrap();

    let mut visited = FxHashSet::default();
    let result = resolve_extends(&path, &mut visited, MAX_EXTENDS_DEPTH);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("too deep"),
        "error should mention depth limit: {err}"
    );
}

// ------------------------------------------------------------------
// collect_unknown_rule_keys: overrides entry without a rules key
// (the inner `if let Some(rules)` branch is not taken)
// ------------------------------------------------------------------

#[test]
fn collect_unknown_rule_keys_override_without_rules_key() {
    let merged = serde_json::json!({
        "overrides": [
            {
                "files": ["src/**/*.ts"]
                // no "rules" key here
            },
            {
                "files": ["tests/**"],
                "rules": {
                    "unsued-exports": "off"
                }
            }
        ]
    });
    let findings = collect_unknown_rule_keys(&merged);
    assert_eq!(
        findings.len(),
        1,
        "only the entry with rules should produce a finding"
    );
    assert_eq!(findings[0].context, "overrides[1].rules");
}

// ------------------------------------------------------------------
// FallowConfig::load: deserialization failure
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn load_fails_on_deserialization_error() {
    let dir = test_dir("deser-error");
    let path = dir.path().join(".fallowrc.json");
    // Valid JSON but contains a field value with the wrong type for the schema
    std::fs::write(&path, r#"{"entry": "not-an-array"}"#).unwrap();

    let result = FallowConfig::load(&path);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("invalid type") && err.contains(&path.display().to_string()),
        "error should lead with the reason and name the config file: {err}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn unknown_override_field_error_names_path_once_and_hints_at_jsonc() {
    let dir = test_dir("override-unknown-field");
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{"overrides": [{"files": ["src/**"], "reason": "legacy"}]}"#,
    )
    .unwrap();

    let err = FallowConfig::find_and_load(dir.path())
        .expect_err("unknown override field must be rejected");
    let path_str = path.display().to_string();
    assert!(
        err.contains("unknown field `reason`"),
        "error should lead with the serde reason: {err}"
    );
    assert_eq!(
        err.matches(&path_str).count(),
        1,
        "path must appear exactly once: {err}"
    );
    assert!(
        err.contains("// comment") && err.contains("JSONC"),
        "error should point annotations at JSONC comments: {err}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn type_error_names_config_key_for_json_and_toml() {
    let dir = test_dir("type-error-key-name");

    let json_path = dir.path().join(".fallowrc.json");
    std::fs::write(&json_path, r#"{ "ignoreDependencies": 17.5 }"#).unwrap();
    let err = FallowConfig::load(&json_path)
        .expect_err("wrong type must fail")
        .to_string();
    assert!(
        err.contains("ignoreDependencies"),
        "JSON type error should name key: {err}"
    );

    let toml_path = dir.path().join("fallow.toml");
    std::fs::write(&toml_path, "ignoreDependencies = 17.5\n").unwrap();
    let err = FallowConfig::load(&toml_path)
        .expect_err("wrong type must fail")
        .to_string();
    assert!(
        err.contains("ignoreDependencies"),
        "TOML type error should name key: {err}"
    );

    std::fs::write(&json_path, r#"{"rules": {"unused-export": "fatal"}}"#).unwrap();
    let err = FallowConfig::load(&json_path)
        .expect_err("invalid rule variant must fail")
        .to_string();
    assert!(
        err.contains("rules.unused-export"),
        "nested error should name dotted key path: {err}"
    );

    std::fs::write(&json_path, r#"{"flags": {"zz": 1}}"#).unwrap();
    let err = FallowConfig::load(&json_path)
        .expect_err("unknown nested field must fail")
        .to_string();
    assert!(
        err.contains("flags") && err.contains("unknown field `zz`"),
        "unknown nested field error should name enclosing key: {err}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn tuple_with_extra_elements_fails_with_key_path() {
    let dir = test_dir("tuple-extra-elements");
    let json_path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &json_path,
        r#"{"sharedStateAllowlist":[["window","a","EXTRA"]]}"#,
    )
    .unwrap();

    let err = FallowConfig::load(&json_path)
        .expect_err("tuple with trailing element must fail")
        .to_string();
    assert!(
        err.contains("sharedStateAllowlist[0]")
            && err.contains("invalid length 3, expected fewer elements in array"),
        "tuple error should report key path and invalid length: {err}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn error_detail_does_not_duplicate_key_prefix() {
    let dir = test_dir("no-duplicate-key-prefix");
    let json_path = dir.path().join(".fallowrc.json");

    std::fs::write(&json_path, r#"{"similarCode": {"threshold": 2.0}}"#).unwrap();
    let err = FallowConfig::load(&json_path)
        .expect_err("out-of-range similarCode.threshold must fail")
        .to_string();
    assert!(
        err.contains("similarCode.threshold must be"),
        "expected threshold error: {err}"
    );
    assert!(
        !err.contains("similarCode.threshold: similarCode.threshold"),
        "key prefix must not be duplicated: {err}"
    );

    std::fs::write(&json_path, r#"{"duplication": {"minTokens": 0}}"#).unwrap();
    let err = FallowConfig::load(&json_path)
        .expect_err("zero duplication.minTokens must fail")
        .to_string();
    assert!(
        err.contains("duplication.minTokens must be"),
        "expected minTokens error: {err}"
    );
    assert!(
        !err.contains("duplication.minTokens: duplication.minTokens"),
        "key prefix must not be duplicated: {err}"
    );

    assert_eq!(
        format_tracked_error(Some("foo"), "fooBar must be positive".to_owned()),
        "foo: fooBar must be positive"
    );
    assert_eq!(
        format_tracked_error(Some("foo"), "foo: invalid".to_owned()),
        "foo: invalid"
    );
    assert_eq!(
        format_tracked_error(Some("foo"), "foo must be positive".to_owned()),
        "foo must be positive"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn empty_or_comment_only_json_config_reports_empty_file_message() {
    let dir = test_dir("empty-json-config");
    let json_path = dir.path().join(".fallowrc.json");

    for content in ["", "   \n", "// only a comment\n", "/* block comment */"] {
        std::fs::write(&json_path, content).unwrap();
        let err = FallowConfig::load(&json_path)
            .expect_err("empty JSON config must fail")
            .to_string();
        assert!(
            err.contains("empty") && err.contains("{}"),
            "empty JSON config should mention empty file and `{{}}` (content={content:?}): {err}"
        );
        assert!(
            !err.contains("FallowConfig"),
            "empty JSON config error should not leak internal Rust struct name: {err}"
        );
    }
}

// ------------------------------------------------------------------
// FallowConfig::load: threshold override validation failure
// (covers lines 921-927)
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn load_rejects_threshold_override_with_empty_files() {
    let dir = test_dir("threshold-empty-files");
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{
                "health": {
                    "thresholdOverrides": [
                        {"files": [], "maxCyclomatic": 30}
                    ]
                }
            }"#,
    )
    .unwrap();

    let result = FallowConfig::load(&path);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("thresholdOverrides"),
        "error should mention thresholdOverrides: {err}"
    );
    assert!(
        err.contains("files"),
        "error should name the files field: {err}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn load_rejects_threshold_override_with_no_threshold_set() {
    let dir = test_dir("threshold-no-threshold");
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{
                "health": {
                    "thresholdOverrides": [
                        {"files": ["src/legacy.ts"]}
                    ]
                }
            }"#,
    )
    .unwrap();

    let result = FallowConfig::load(&path);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("maxCyclomatic") || err.contains("maxCognitive") || err.contains("maxCrap"),
        "error should name at least one threshold field: {err}"
    );
}

// ------------------------------------------------------------------
// validate_ignore_rule_globs: ignoreCatalogReferences consumer glob
// validation (covers lines 1026-1032)
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn load_rejects_invalid_ignore_catalog_references_consumer_glob() {
    let dir = test_dir("invalid-catalog-consumer-glob");
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{
                "ignoreCatalogReferences": [
                    {"package": "react", "consumer": "[invalid-glob"}
                ]
            }"#,
    )
    .unwrap();

    let result = FallowConfig::load(&path);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("ignoreCatalogReferences"),
        "error should mention the field: {err}"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn load_accepts_ignore_catalog_references_without_consumer() {
    let dir = test_dir("catalog-ref-no-consumer");
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{"ignoreCatalogReferences": [{"package": "react"}]}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&path).unwrap();
    assert_eq!(config.ignore_catalog_references.len(), 1);
    assert!(config.ignore_catalog_references[0].consumer.is_none());
}

#[test]
#[cfg_attr(miri, ignore)]
fn load_accepts_unused_component_props_ignore_pattern() {
    let dir = test_dir("unused-component-props-ignore-pattern");
    let path = dir.path().join(".fallowrc.json");
    std::fs::write(
        &path,
        r#"{"unusedComponentProps": {"ignorePattern": "^_"}}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&path).unwrap();
    assert_eq!(
        config.unused_component_props.ignore_pattern.as_deref(),
        Some("^_")
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn load_rejects_invalid_unused_component_props_ignore_pattern() {
    let dir = test_dir("unused-component-props-bad-regex");
    let path = dir.path().join(".fallowrc.json");
    // `[` opens an unterminated character class: invalid regex.
    std::fs::write(&path, r#"{"unusedComponentProps": {"ignorePattern": "["}}"#).unwrap();

    let result = FallowConfig::load(&path);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("unusedComponentProps.ignorePattern"),
        "error should mention the field: {err}"
    );
}

// ------------------------------------------------------------------
// validate_user_globs: framework plugin invalid glob triggers error path
// (covers lines 970-974)
// ------------------------------------------------------------------

#[test]
fn validate_user_globs_framework_plugin_invalid_entry_glob() {
    use crate::{ExternalPluginDef, external_plugin::EntryPointRole};
    let config = FallowConfig {
        framework: vec![ExternalPluginDef {
            name: "test-plugin".to_owned(),
            detection: None,
            enablers: vec![],
            entry_points: vec!["[invalid-glob".to_owned()],
            entry_point_role: Some(EntryPointRole::Support),
            manifest_entries: vec![],
            config_patterns: vec![],
            config_default_export_opt_out: vec![],
            always_used: vec![],
            tooling_dependencies: vec![],
            used_exports: vec![],
            used_class_members: vec![],
            ..Default::default()
        }],
        ..FallowConfig::default()
    };

    let result = config.validate_user_globs();
    assert!(
        result.is_err(),
        "invalid entry_points glob should fail validation"
    );
    let errors = result.unwrap_err();
    assert!(!errors.is_empty());
}

#[test]
fn validate_user_globs_rejects_invalid_mutation_include_and_ignore_globs() {
    let config: FallowConfig = serde_json::from_str(
        r#"{"mutation": {"include": ["/abs/**", "../escape/**"], "ignore": ["[invalid-glob"]}}"#,
    )
    .unwrap();
    let errors: Vec<String> = config
        .validate_user_globs()
        .unwrap_err()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert!(
        errors[0].contains("mutation.include") && errors[0].contains("absolute path"),
        "{errors:?}"
    );
    assert!(
        errors[1].contains("mutation.include") && errors[1].contains("'..'"),
        "{errors:?}"
    );
    assert!(
        errors[2].contains("mutation.ignore") && errors[2].contains("invalid glob"),
        "{errors:?}"
    );
}

#[test]
#[cfg_attr(miri, ignore = "thousands of regex builds are too slow under Miri")]
fn validate_user_globs_rejects_oversized_mutation_glob_set() {
    let tail = "[\u{65e5}-\u{672c}]*".repeat(50);
    let oversized: Vec<String> = (0..2_000)
        .map(|index| format!("src/p{index}/{tail}"))
        .collect();
    let mut config = FallowConfig::default();
    config.mutation.include = oversized;
    let errors = config
        .validate_user_globs()
        .expect_err("oversized mutation.include glob set must fail validation");
    assert_eq!(errors.len(), 1, "{errors:?}");
    let message = errors[0].to_string();
    assert!(
        message.contains("mutation.include") && message.contains("cannot be compiled together"),
        "{message}"
    );
}

#[test]
fn validate_user_globs_rejects_invalid_production_ignore_glob() {
    let config: FallowConfig =
        serde_json::from_str(r#"{"production": {"ignore": ["[invalid-glob"]}}"#).unwrap();
    let errors = config.validate_user_globs().unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("production.ignore")),
        "the error names the field: {errors:?}"
    );
}

#[test]
fn validate_user_globs_rejects_unmatchable_production_ignore_prefixes() {
    let config: FallowConfig = serde_json::from_str(
        r#"{"production": {"ignore": ["!scripts/keep/**", "./scripts/**", "scripts/**"]}}"#,
    )
    .unwrap();
    let errors: Vec<String> = config
        .validate_user_globs()
        .unwrap_err()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors[0].contains("production.ignore: '!scripts/keep/**'")
            && errors[0].contains("negated pattern"),
        "{errors:?}"
    );
    assert!(
        errors[1].contains("production.ignore: './scripts/**'")
            && errors[1].contains("'scripts/**'"),
        "{errors:?}"
    );
}

#[test]
fn validate_user_globs_rejects_invalid_ignore_dependencies_glob() {
    let config = FallowConfig {
        ignore_dependencies: vec![
            "lodash".to_owned(),
            "@acme/*".to_owned(),
            "@broken/[".to_owned(),
        ],
        ..FallowConfig::default()
    };

    let errors = config
        .validate_user_globs()
        .expect_err("an unclosed character class is not a valid glob");
    assert_eq!(errors.len(), 1);
    let message = errors[0].to_string();
    assert!(message.contains("ignoreDependencies"), "{message}");
    assert!(message.contains("@broken/["), "{message}");
}

// ------------------------------------------------------------------
// shadowed_config_names: no lower-precedence names after the last index
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn shadowed_config_names_empty_when_last_config_wins() {
    let dir = test_dir("shadow-last");
    std::fs::write(dir.path().join(".fallow.toml"), "").unwrap();
    // chosen_index = 3 (last), so skip+1 = 4, nothing to check
    assert!(shadowed_config_names(dir.path(), 3).is_empty());
}

// ------------------------------------------------------------------
// warn_on_coexisting_configs: path without filename (edge branch)
// shadowed is empty -> early return without recording
// ------------------------------------------------------------------

#[test]
fn warn_on_coexisting_configs_empty_shadowed_is_silent() {
    let ((), captured) = capture_coexisting_config_warnings(|| {
        warn_on_coexisting_configs(Path::new(".fallowrc.json"), &[]);
    });
    assert!(
        captured.is_empty(),
        "empty shadowed list must produce no warning"
    );
}

// ------------------------------------------------------------------
// extract_extends: malformed values fail loud instead of silently
// skipping the base config (the key is removed before deserialization,
// so deny_unknown_fields cannot catch these)
// ------------------------------------------------------------------

#[test]
fn extract_extends_rejects_number_value() {
    let mut value = serde_json::json!({"extends": 42});
    let err = extract_extends(&mut value, "test.json").unwrap_err();
    assert!(
        err.to_string()
            .contains("extends must be a string or an array of strings, got a number"),
        "unexpected error: {err}"
    );
}

#[test]
fn extract_extends_rejects_non_string_array_entry() {
    let mut value = serde_json::json!({"extends": ["a.json", 42]});
    let err = extract_extends(&mut value, "test.json").unwrap_err();
    assert!(
        err.to_string()
            .contains("extends entries must be strings, got a number"),
        "unexpected error: {err}"
    );
}

// ------------------------------------------------------------------
// merge_order stays bounded by the distinct sources of a lattice.
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn merge_order_lists_each_source_of_an_extends_lattice_once() {
    const LEVELS: usize = 4;
    const WIDTH: usize = 3;
    let dir = test_dir("merge-order-lattice");
    let name = |level: usize, index: usize| format!("l{level}-{index}.json");
    for level in 0..LEVELS {
        for index in 0..WIDTH {
            let extends: Vec<String> = if level == 0 {
                Vec::new()
            } else {
                (0..WIDTH)
                    .map(|below| format!("./{}", name(level - 1, below)))
                    .collect()
            };
            let body = serde_json::json!({ "extends": extends });
            std::fs::write(dir.path().join(name(level, index)), body.to_string()).unwrap();
        }
    }
    let root = dir.path().join(".fallowrc.json");
    let top: Vec<String> = (0..WIDTH)
        .map(|index| format!("./{}", name(LEVELS - 1, index)))
        .collect();
    std::fs::write(&root, serde_json::json!({ "extends": top }).to_string()).unwrap();

    let order = FallowConfig::merge_order(&root).expect("lattice resolves");

    let distinct: FxHashSet<&Option<PathBuf>> = order.iter().collect();
    assert_eq!(distinct.len(), order.len(), "each source appears once");
    assert_eq!(order.len(), LEVELS * WIDTH + 1);
    assert_eq!(
        order.last(),
        Some(&Some(dunce::canonicalize(&root).unwrap())),
        "the root config merges last"
    );
}

// ------------------------------------------------------------------
// find_and_load: returns an error when config parses but glob validation fails
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn find_and_load_returns_error_for_invalid_glob_in_config() {
    let dir = test_dir("find-invalid-glob");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"entry": ["[invalid-glob"]}"#,
    )
    .unwrap();

    let result = FallowConfig::find_and_load(dir.path());
    assert!(
        result.is_err(),
        "invalid glob should surface as an error from find_and_load"
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn find_and_load_rejects_bare_finding_ignore_negation() {
    let dir = test_dir("find-bare-finding-ignore-negation");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"ignoreFindings": ["!"]}"#,
    )
    .unwrap();

    let error = FallowConfig::find_and_load(dir.path()).unwrap_err();
    assert!(error.contains("ignoreFindings"), "error: {error}");
    assert!(error.contains("requires a pattern"), "error: {error}");
}

#[test]
#[cfg_attr(miri, ignore)]
fn find_and_load_rejects_finding_ignore_pattern_that_is_too_long() {
    let dir = test_dir("find-oversized-finding-ignore-set");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    let alternatives = (0..50_000)
        .map(|index| format!("name{index}"))
        .collect::<Vec<_>>()
        .join(",");
    let config = serde_json::json!({
        "ignoreFindings": [format!("**/{{{alternatives}}}.ts")]
    });
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();

    let error = FallowConfig::find_and_load(dir.path()).unwrap_err();
    assert!(error.contains("ignoreFindings"), "error: {error}");
    assert!(error.contains("longer than 512 bytes"), "error: {error}");
}

// ------------------------------------------------------------------
// resolve_package_exports: Object map with "." key that is not a
// string or object returns None (the `_ => None` arm)
// ------------------------------------------------------------------

#[test]
fn resolve_package_exports_dot_key_array_returns_none() {
    // "." value is an array, which is neither String nor Object
    let pkg = serde_json::json!({
        "exports": {".": ["array-value"]}
    });
    let result = resolve_package_exports(&pkg, Path::new("/tmp"));
    assert!(result.is_none(), "array dot-export should return None");
}

#[test]
fn resolve_package_exports_exports_is_array_returns_none() {
    // top-level "exports" is an array (not String or Object)
    let pkg = serde_json::json!({
        "exports": ["./index.js"]
    });
    let result = resolve_package_exports(&pkg, Path::new("/tmp"));
    assert!(result.is_none(), "array-form exports should return None");
}

#[test]
fn resolve_package_exports_object_no_dot_key_returns_none() {
    // Object exports without "." key
    let pkg = serde_json::json!({
        "exports": {"./sub": "./sub.js"}
    });
    let result = resolve_package_exports(&pkg, Path::new("/tmp"));
    assert!(result.is_none(), "no dot key should return None");
}

#[test]
fn resolve_package_exports_conditions_without_known_key_returns_none() {
    // "." is an Object but none of the known condition keys are present
    let pkg = serde_json::json!({
        "exports": {".": {"browser": "./browser.js"}}
    });
    let result = resolve_package_exports(&pkg, Path::new("/tmp"));
    assert!(result.is_none(), "unknown condition key should return None");
}

// ------------------------------------------------------------------
// npm package: exports condition "require" key
// ------------------------------------------------------------------

#[test]
#[cfg_attr(miri, ignore)]
fn extends_npm_exports_require_condition() {
    let dir = test_dir("npm-require-cond");
    let pkg_dir = dir.path().join("node_modules/require-config");
    std::fs::create_dir_all(&pkg_dir).unwrap();
    std::fs::write(
        pkg_dir.join("package.json"),
        r#"{"name": "require-config", "exports": {".": {"require": "./cjs.json"}}}"#,
    )
    .unwrap();
    std::fs::write(
        pkg_dir.join("cjs.json"),
        r#"{"rules": {"unused-class-member": "warn"}}"#,
    )
    .unwrap();

    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"extends": "npm:require-config"}"#,
    )
    .unwrap();

    let config = FallowConfig::load(&dir.path().join(".fallowrc.json")).unwrap();
    assert_eq!(config.rules.unused_class_members, Severity::Warn);
}

/// Each `[]` inside an inline table that still needs a key lowers the
/// recursion counter of the TOML parser by one, so the nested array after it
/// recurses past the parser's depth limit and overflows the stack.
#[test]
#[cfg_attr(miri, ignore)]
fn parse_config_to_value_rejects_toml_nesting_that_evades_the_parser_limit() {
    const REPEATS: usize = 200_000;
    let dir = test_dir("parse-toml-deep-nesting");
    let path = dir.path().join("fallow.toml");
    let content = format!(
        "a = {{{}}}\nb = {}{}\n",
        "[]".repeat(REPEATS),
        "[".repeat(REPEATS),
        "]".repeat(REPEATS)
    );
    std::fs::write(&path, content).unwrap();

    let err = parse_config_to_value(&path).unwrap_err().to_string();
    assert!(err.contains("Failed to parse config file"), "{err}");
}

#[test]
fn boundary_zone_parses_public_files_and_omits_them_when_empty() {
    let config: FallowConfig = serde_json::from_str(
        r#"{"boundaries": {"zones": [
            {"name": "billing", "patterns": ["src/billing/**"], "publicFiles": ["src/billing/index.ts"]},
            {"name": "orders", "patterns": ["src/orders/**"]}
        ]}}"#,
    )
    .expect("publicFiles must parse");

    let zones = &config.boundaries.zones;
    assert_eq!(zones[0].public_files, vec!["src/billing/index.ts"]);
    assert!(
        zones[1].public_files.is_empty(),
        "publicFiles defaults to empty"
    );
    let rendered = serde_json::to_string(&zones[1]).expect("zone serializes");
    assert!(
        !rendered.contains("publicFiles"),
        "an empty publicFiles is omitted, got {rendered}"
    );
}

#[test]
fn public_file_globs_use_the_zone_root() {
    let config: crate::BoundaryConfig = serde_json::from_str(
        r#"{"zones": [
            {"name": "billing", "root": "packages/app/", "patterns": ["src/billing/**"], "publicFiles": ["src/billing/index.ts"]}
        ]}"#,
    )
    .expect("config parses");
    let resolved = config.resolve();
    assert!(resolved.has_public_files("billing"));
    assert!(resolved.is_public_file("billing", "packages/app/src/billing/index.ts"));
    assert!(!resolved.is_public_file("billing", "src/billing/index.ts"));
    assert!(!resolved.is_public_file("unknown", "packages/app/src/billing/index.ts"));
}

#[test]
fn validate_resolved_boundaries_flags_a_public_file_glob_that_repeats_the_root() {
    let dir = test_dir("boundaries-public-api-root-prefix");
    let config: FallowConfig = serde_json::from_str(
        r#"{"boundaries": {"zones": [
            {"name": "billing", "root": "packages/app", "patterns": ["src/billing/**"],
             "publicFiles": ["packages/app/src/billing/index.ts"]}
        ]}}"#,
    )
    .expect("config parses");

    let errors = config
        .validate_resolved_boundaries(dir.path())
        .expect_err("a publicFiles glob that repeats the root must fail");
    let rendered: Vec<String> = errors.iter().map(ToString::to_string).collect();
    assert!(
        rendered.len() == 1 && rendered[0].contains("packages/app/src/billing/index.ts"),
        "got: {rendered:?}"
    );
}

#[test]
fn migration_input_error_quotes_real_relative_path_instead_of_placeholder() {
    let dir = test_dir("migration-input-extends-path");
    let root = dunce::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join(".config")).unwrap();
    std::fs::write(
        root.join(".config/base config.json"),
        r#"{"rules":{"unused-exports":"off"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"extends":"./.config/base config.json"}"#,
    )
    .unwrap();

    let err = FallowConfig::migration_input(&root, &root.join(".fallowrc.json"), |_, _, _| Ok(()))
        .unwrap_err()
        .to_string();
    assert!(!err.contains("<path>"), "got: {err}");
    assert!(
        err.contains("--config '.config/base config.json'"),
        "got: {err}"
    );
}
