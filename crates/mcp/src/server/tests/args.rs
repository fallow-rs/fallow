use crate::params::*;
use crate::tools::{
    build_get_cloud_deployment_changes_args, build_get_cloud_review_packet_args,
    build_get_cloud_runtime_context_args,
};

fn cloud_runtime_context(repo: &str) -> CloudRuntimeContextParams {
    CloudRuntimeContextParams {
        repo: repo.to_string(),
        ..CloudRuntimeContextParams::default()
    }
}

#[test]
fn get_cloud_runtime_context_minimal_emits_the_cloud_pull() {
    let args = build_get_cloud_runtime_context_args(&cloud_runtime_context("acme/web"))
        .expect("a repo plus a key is enough");
    assert_eq!(args[0], "coverage");
    assert_eq!(args[1], "analyze");
    assert!(args.contains(&"--cloud".to_string()));
    assert!(args.windows(2).any(|pair| pair == ["--repo", "acme/web"]));
    assert!(!args.contains(&"--coverage-period".to_string()));
    assert!(!args.contains(&"--project-id".to_string()));
    assert!(!args.contains(&"--environment".to_string()));
    assert!(!args.contains(&"--commit-sha".to_string()));
    assert!(
        !args.contains(&"--runtime-coverage".to_string()),
        "the cloud pull must never select a local artifact too: {args:?}"
    );
}

#[test]
fn get_cloud_runtime_context_forwards_every_selector() {
    let params = CloudRuntimeContextParams {
        repo: "  acme/web  ".to_string(),
        project_id: Some("apps/dashboard".to_string()),
        period_days: Some(7),
        environment: Some("production".to_string()),
        commit_sha: Some("abc123".to_string()),
        root: Some("/my/project".to_string()),
        config: Some(".fallowrc.json".to_string()),
        allow_remote_extends: None,
        production: Some(true),
        min_invocations_hot: Some(500),
        top: Some(10),
        no_cache: Some(true),
        threads: Some(8),
        max_output_bytes: None,
    };
    let args = build_get_cloud_runtime_context_args(&params).expect("selectors are valid");
    assert!(
        args.windows(2).any(|pair| pair == ["--repo", "acme/web"]),
        "a padded repo must reach the cloud trimmed: {args:?}"
    );
    for pair in [
        ["--project-id", "apps/dashboard"],
        ["--coverage-period", "7"],
        ["--environment", "production"],
        ["--commit-sha", "abc123"],
        ["--min-invocations-hot", "500"],
        ["--top", "10"],
        ["--root", "/my/project"],
        ["--config", ".fallowrc.json"],
        ["--threads", "8"],
    ] {
        assert!(
            args.windows(2).any(|window| window == pair),
            "expected {pair:?} in {args:?}"
        );
    }
    assert!(args.contains(&"--production".to_string()));
    assert!(args.contains(&"--no-cache".to_string()));
}

/// A dot-only repo becomes a `.` or `..` URL path segment, so every cloud
/// tool refuses it before the CLI runs, with the CLI's rule.
#[test]
fn cloud_tools_reject_a_dot_only_repo() {
    for repo in [".", "..", " ... "] {
        let refusals = [
            build_get_cloud_runtime_context_args(&cloud_runtime_context(repo))
                .expect_err("runtime context must refuse"),
            build_get_cloud_review_packet_args(&CloudReviewPacketParams {
                repo: repo.to_string(),
                ..CloudReviewPacketParams::default()
            })
            .expect_err("review packet must refuse"),
            build_get_cloud_deployment_changes_args(&CloudDeploymentChangesParams {
                repo: repo.to_string(),
                ..CloudDeploymentChangesParams::default()
            })
            .expect_err("deployment changes must refuse"),
        ];
        for refusal in refusals {
            assert_eq!(
                parse_typed_validation_code(&refusal).as_deref(),
                Some("cloud_repo_invalid"),
                "{repo:?}: {refusal}"
            );
        }
    }
    build_get_cloud_runtime_context_args(&cloud_runtime_context("acme/.github"))
        .expect("dots inside a repository name stay valid");
}

#[test]
fn get_cloud_runtime_context_rejects_an_empty_repo_and_an_unservable_window() {
    let empty = build_get_cloud_runtime_context_args(&cloud_runtime_context("   "))
        .expect_err("an empty repo must refuse");
    assert_eq!(
        parse_typed_validation_code(&empty).as_deref(),
        Some("cloud_repo_missing")
    );

    let mut params = cloud_runtime_context("acme/web");
    params.period_days = Some(91);
    let too_wide = build_get_cloud_runtime_context_args(&params)
        .expect_err("a window the cloud does not serve must refuse");
    assert_eq!(
        parse_typed_validation_code(&too_wide).as_deref(),
        Some("cloud_period_out_of_range")
    );

    params.period_days = Some(0);
    let zero =
        build_get_cloud_runtime_context_args(&params).expect_err("a zero-day window must refuse");
    assert_eq!(
        parse_typed_validation_code(&zero).as_deref(),
        Some("cloud_period_out_of_range")
    );
}

/// The `code` field of a typed refusal body, for tests that care which
/// refusal fired rather than what its prose says.
fn parse_typed_validation_code(err: &str) -> Option<String> {
    let body: serde_json::Value = serde_json::from_str(err).ok()?;
    body["code"].as_str().map(str::to_string)
}

fn has_pair(args: &[String], flag: &str, value: &str) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == flag && pair[1] == value)
}

#[test]
fn get_cloud_review_packet_forwards_files_functions_and_selectors() {
    let params = CloudReviewPacketParams {
        repo: " acme/web ".to_string(),
        files: Some(vec!["src/a.ts".to_string(), " ".to_string()]),
        functions: Some(vec![
            CloudFunctionTarget {
                file: "src/b.ts".to_string(),
                name: "handler".to_string(),
                line: Some(12),
            },
            CloudFunctionTarget {
                file: "src/c.ts".to_string(),
                name: "render".to_string(),
                line: None,
            },
        ]),
        period_days: Some(7),
        project_id: Some("web".to_string()),
        commit_sha: Some("abc1234".to_string()),
        base: Some("origin/main".to_string()),
        root: Some("/repo".to_string()),
        ..CloudReviewPacketParams::default()
    };
    let args = build_get_cloud_review_packet_args(&params).expect("valid params");
    assert_eq!(args[0], "coverage");
    assert_eq!(args[1], "review-packet");
    assert!(has_pair(&args, "--repo", "acme/web"));
    assert!(has_pair(&args, "--file", "src/a.ts"));
    assert_eq!(args.iter().filter(|arg| *arg == "--file").count(), 1);
    assert!(has_pair(&args, "--function", "src/b.ts:handler:12"));
    assert!(has_pair(&args, "--function", "src/c.ts:render"));
    assert!(has_pair(&args, "--coverage-period", "7"));
    assert!(has_pair(&args, "--project-id", "web"));
    assert!(has_pair(&args, "--commit-sha", "abc1234"));
    assert!(has_pair(&args, "--base", "origin/main"));
    assert!(has_pair(&args, "--root", "/repo"));
}

#[test]
fn get_cloud_review_packet_refuses_without_repo_or_valid_scope() {
    let params = CloudReviewPacketParams {
        repo: "acme/web".to_string(),
        ..CloudReviewPacketParams::default()
    };
    build_get_cloud_review_packet_args(&params).expect("the builder does not read the key");

    let err = build_get_cloud_review_packet_args(&CloudReviewPacketParams::default())
        .expect_err("no repo");
    let body: serde_json::Value = serde_json::from_str(&err).expect("refusal is JSON");
    assert_eq!(body["code"], "cloud_repo_missing");

    let wide = CloudReviewPacketParams {
        repo: "acme/web".to_string(),
        period_days: Some(91),
        ..CloudReviewPacketParams::default()
    };
    let err = build_get_cloud_review_packet_args(&wide).expect_err("period");
    let body: serde_json::Value = serde_json::from_str(&err).expect("refusal is JSON");
    assert_eq!(body["code"], "cloud_period_out_of_range");

    let too_many = CloudReviewPacketParams {
        repo: "acme/web".to_string(),
        files: Some(vec!["src/a.ts".to_string(); 1001]),
        ..CloudReviewPacketParams::default()
    };
    let err = build_get_cloud_review_packet_args(&too_many).expect_err("scope");
    let body: serde_json::Value = serde_json::from_str(&err).expect("refusal is JSON");
    assert_eq!(body["code"], "cloud_scope_too_large");
}

#[test]
fn get_cloud_deployment_changes_forwards_sha_base_and_paging() {
    let params = CloudDeploymentChangesParams {
        repo: "acme/web".to_string(),
        sha: Some("abc1234".to_string()),
        base: Some("def5678".to_string()),
        change: Some("stopped".to_string()),
        limit: Some(50),
        cursor: Some("NTA".to_string()),
        ..CloudDeploymentChangesParams::default()
    };
    let args = build_get_cloud_deployment_changes_args(&params).expect("valid params");
    assert_eq!(args[1], "deployment-changes");
    assert!(has_pair(&args, "--repo", "acme/web"));
    assert!(has_pair(&args, "--sha", "abc1234"));
    assert!(has_pair(&args, "--base", "def5678"));
    assert!(has_pair(&args, "--change", "stopped"));
    assert!(has_pair(&args, "--limit", "50"));
    assert!(has_pair(&args, "--cursor", "NTA"));

    let minimal = CloudDeploymentChangesParams {
        repo: "acme/web".to_string(),
        ..CloudDeploymentChangesParams::default()
    };
    let args = build_get_cloud_deployment_changes_args(&minimal).expect("valid params");
    assert!(!args.contains(&"--sha".to_string()));
    assert!(!args.contains(&"--base".to_string()));
}

#[test]
fn get_cloud_deployment_changes_refuses_bad_filters() {
    let bad_change = CloudDeploymentChangesParams {
        repo: "acme/web".to_string(),
        change: Some("vanished".to_string()),
        ..CloudDeploymentChangesParams::default()
    };
    let err = build_get_cloud_deployment_changes_args(&bad_change).expect_err("change");
    let body: serde_json::Value = serde_json::from_str(&err).expect("refusal is JSON");
    assert_eq!(body["code"], "cloud_change_kind_invalid");

    let bad_limit = CloudDeploymentChangesParams {
        repo: "acme/web".to_string(),
        limit: Some(0),
        ..CloudDeploymentChangesParams::default()
    };
    let err = build_get_cloud_deployment_changes_args(&bad_limit).expect_err("limit");
    let body: serde_json::Value = serde_json::from_str(&err).expect("refusal is JSON");
    assert_eq!(body["code"], "cloud_limit_out_of_range");
}
