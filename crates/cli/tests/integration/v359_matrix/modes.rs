//! Each row supplies the 3.59 mode, the expected v4 mode, and local inputs.
//! The shared classification table selects the options for every row.

use super::check_modes;

#[test]
fn analysis_options() {
    check_modes(&[
        ("audit", "audit", "--base main"),
        ("decision-surface", "audit --decisions", "--base main"),
        ("doctor", "doctor", ""),
        ("fix", "fix", "--dry-run"),
        ("flags", "flags", ""),
        ("health", "health", ""),
        ("list --workspaces", "project workspaces", ""),
        ("security blind-spots", "security blind-spots", ""),
        (
            "security survivors",
            "security survivors",
            "--candidates security.json --verdicts verdicts.json",
        ),
        (
            "trace --dependency @myorg/core",
            "trace --dependency @myorg/core",
            "",
        ),
        (
            "trace --path packages/core/src/index.ts packages/core/src/helpers.ts",
            "trace --path packages/core/src/index.ts packages/core/src/helpers.ts",
            "",
        ),
        (
            "trace",
            "trace",
            "packages/core/src/helpers.ts:internalUsed",
        ),
        ("trace-error", "trace error", "stack.txt"),
        #[cfg(feature = "viz")]
        ("viz", "viz", "--no-open --out .fallow/map.html"),
        ("watch", "watch", ""),
    ]);
}

#[cfg(feature = "coverage")]
#[test]
fn ci_options() {
    check_modes(&[
        (
            "ci plan-pr-comment",
            "ci plan-pr-comment",
            "--body stack.txt --marker-id sample",
        ),
        (
            "ci post-check-run",
            "ci post-check-run",
            "--provider github --decision decision.json --repo a/b --head-sha abc --dry-run",
        ),
        (
            "ci post-pr-comment",
            "ci post-pr-comment",
            "--provider github --body stack.txt --marker-id sample --pr 1 --repo a/b --dry-run",
        ),
        (
            "ci post-review",
            "ci post-review",
            "--provider github --pr 1 --repo a/b --envelope review.json --dry-run",
        ),
        (
            "ci reconcile-review",
            "ci reconcile-review",
            "--provider github --pr 1 --repo a/b --envelope review.json --dry-run",
        ),
    ]);
}

#[cfg(feature = "coverage")]
#[test]
fn cloud_options() {
    check_modes(&[
        (
            "cloud login",
            "cloud login",
            "--key-type live --key-name fixture --key-out .fallow/key --machine-name local",
        ),
        ("cloud logout", "cloud logout", ""),
    ]);
}

#[test]
fn config_options() {
    check_modes(&[
        (
            "baselines prune",
            "config baselines prune",
            "--check --dead-code-baseline baseline.json",
        ),
        (
            "audit-cache remove",
            "config cache clear",
            "--root . --dry-run",
        ),
        ("audit-cache prune", "config cache prune", "--dry-run"),
        ("config cache status", "config cache status", ""),
        ("plugin-check", "config plugins", ""),
        (
            "rule-pack init",
            "config rule-pack init",
            "--dir .fallow/packs --no-config",
        ),
        ("rule-pack list", "config rule-pack list", ""),
        ("rule-pack schema", "config rule-pack schema", ""),
        (
            "rule-pack test",
            "config rule-pack test",
            "team-policy.jsonc",
        ),
        ("config", "config show", ""),
        ("config --resolved", "config show --resolved", ""),
    ]);
}

#[cfg(feature = "coverage")]
#[test]
fn coverage_options() {
    check_modes(&[
        (
            "coverage analyze",
            "coverage analyze",
            "--cloud --repo acme/web",
        ),
        (
            "coverage deployment-changes",
            "coverage deployment-changes",
            "--repo acme/web --sha abc1234",
        ),
        (
            "coverage review-packet",
            "coverage review-packet",
            "--repo acme/web --file packages/core/src/index.ts",
        ),
        // Only setup's own --json prevents recipe writes when fallow-cov is on PATH.
        ("coverage setup", "coverage setup", "--json"),
        (
            "coverage upload-inventory",
            "coverage upload-inventory",
            "--project-id sample/app --dry-run --allow-dirty",
        ),
        (
            "coverage upload-source-maps",
            "coverage upload-source-maps",
            "--dry-run --dir dist --repo sample/app",
        ),
        (
            "coverage upload-static-findings",
            "coverage upload-static-findings",
            "--project-id sample/app --dry-run --allow-dirty",
        ),
    ]);
}

#[test]
fn tools_options() {
    check_modes(&[
        ("explain", "explain", "unused-export"),
        ("feedback", "feedback", "sample --dry-run"),
        ("guard", "guard", "packages/core/src/index.ts"),
        ("hooks gate-runtime", "hooks gate-runtime", "probe"),
        ("init", "init", "--decline"),
        ("migrate", "migrate", "--dry-run"),
        ("migrate v4", "migrate v4", "--dry-run"),
        (
            "report",
            "report",
            "--from saved.json --format pr-comment-github",
        ),
        ("setup-hooks", "setup-hooks", "--dry-run"),
    ]);
}

#[cfg(feature = "coverage")]
#[test]
fn license_options() {
    check_modes(&[
        (
            "license activate",
            "license activate",
            "--from-file license.txt",
        ),
        ("license deactivate", "license deactivate", ""),
        ("license refresh", "license refresh", ""),
        ("license status", "license status", ""),
    ]);
}

#[test]
fn mutation_options() {
    check_modes(&[
        ("mutation", "mutation", "--plan --all"),
        ("mutation claims", "mutation claims", "--claims claims.json"),
        (
            "mutation export",
            "mutation export",
            "--report mutants.json",
        ),
        (
            "mutation inspect",
            "mutation inspect",
            "a95119edeb1e9ac4 --report mutants.json",
        ),
        ("mutation laws", "mutation laws", "--laws laws.json"),
        ("mutation tasks", "mutation tasks", "--report mutants.json"),
        (
            "mutation test-run",
            "mutation test-run",
            "--all -- node plan.cjs",
        ),
    ]);
}

#[test]
fn mutation_run_options() {
    // The human report omits per-worker timings from the live Node run.
    super::check_fixture(
        &super::Fixture::node_project(),
        &[
            ("mutation", "mutation", "--all --allow-dirty --format human"),
            (
                "mutation verify-tests",
                "mutation verify-tests",
                "--base HEAD",
            ),
        ],
    );
}

#[test]
fn project_options() {
    check_modes(&[
        ("list --boundaries", "project boundaries", ""),
        ("impact", "project impact", ""),
        ("impact default", "project impact default", "off"),
        ("impact disable", "project impact disable", ""),
        ("impact enable", "project impact enable", ""),
        ("impact reset", "project impact reset", ""),
        ("impact status", "project impact status", ""),
        ("impact statusline", "project impact statusline", ""),
        ("suppressions", "project suppressions", ""),
        ("workspaces", "project workspaces", ""),
    ]);
}

#[test]
fn schema_options() {
    check_modes(&[
        ("schema", "schema", ""),
        ("config-schema", "schema config", ""),
        ("plugin-schema", "schema plugin", ""),
        ("rule-pack-schema", "schema rule-pack", ""),
        ("schema rules", "schema rules", ""),
    ]);
}

#[test]
fn setup_options() {
    check_modes(&[
        ("agent install", "setup agent install", "--dry-run"),
        ("agent status", "setup agent status", ""),
        ("agent uninstall", "setup agent uninstall", "--dry-run"),
        ("ci-template gitlab", "setup ci-template gitlab", ""),
        (
            "hooks install",
            "setup hooks install",
            "--target git --dry-run",
        ),
        ("hooks status", "setup hooks status", ""),
        (
            "hooks uninstall",
            "setup hooks uninstall",
            "--target git --dry-run",
        ),
        ("recommend", "setup recommend", ""),
        (
            "type-aware cleanup",
            "setup type-aware cleanup",
            "--format human",
        ),
        (
            "type-aware setup",
            "setup type-aware setup",
            "--from missing.tar.gz --yes",
        ),
        ("type-aware status", "setup type-aware status", ""),
    ]);
}

#[test]
fn similar_code_options() {
    check_modes(&[
        ("similar-code", "similar-code", ""),
        ("similar-code cache clear", "similar-code cache clear", ""),
        (
            "similar-code inspect",
            "similar-code inspect",
            "abc --candidates missing",
        ),
        (
            "similar-code review",
            "similar-code review",
            "--candidates missing --verdicts missing",
        ),
        ("similar-code setup", "similar-code setup", "--local"),
        ("similar-code status", "similar-code status", ""),
    ]);
}

#[test]
fn telemetry_options() {
    check_modes(&[
        ("telemetry claim-prompt", "telemetry claim-prompt", ""),
        ("telemetry disable", "telemetry disable", ""),
        ("telemetry enable", "telemetry enable", ""),
        ("telemetry inspect", "telemetry inspect", ""),
        ("telemetry record", "telemetry record", "--duration-ms 2"),
        ("telemetry status", "telemetry status", ""),
    ]);
}

#[test]
fn trace_options() {
    check_modes(&[
        (
            "dead-code --trace packages/core/src/helpers.ts:internalUsed",
            "dead-code --trace packages/core/src/helpers.ts:internalUsed",
            "",
        ),
        (
            "dead-code --trace-file packages/core/src/helpers.ts",
            "dead-code --trace-file packages/core/src/helpers.ts",
            "",
        ),
        (
            "dead-code --trace-dependency @myorg/core",
            "dead-code --trace-dependency @myorg/core",
            "",
        ),
        (
            "dead-code --symbol-impact packages/core/src/helpers.ts:internalUsed",
            "dead-code --symbol-impact packages/core/src/helpers.ts:internalUsed",
            "",
        ),
        (
            "dupes --trace packages/core/src/clones.ts:3",
            "duplication --trace packages/core/src/clones.ts:3",
            "",
        ),
    ]);
}

#[test]
fn report_options() {
    check_modes(&[
        ("audit --brief", "audit --brief", "--base main"),
        ("audit --walkthrough", "audit --walkthrough", "--base main"),
        (
            "audit --walkthrough-guide",
            "audit --walkthrough-guide",
            "--base main",
        ),
        (
            "audit --walkthrough-file walkthrough.json",
            "audit --walkthrough-file walkthrough.json",
            "--base main",
        ),
        ("flags --retirement", "flags --retirement", ""),
    ]);
}

#[test]
fn mutation_replay_options() {
    let fixture = super::Fixture::node_project();
    fixture.prepare("mutation verify-tests", "");
    let plan = fixture.accepted(
        "mutation",
        "fallow mutation --plan --all --format json",
        None,
    );
    let report = crate::common::parse_json(&plan);
    let id = report["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["change"]["from"] == "/")
        .unwrap()["mutant_id"]
        .as_str()
        .unwrap();
    super::fixture::write(fixture.project.path(), "plan.json", plan.stdout);
    let args = format!("{id} --report plan.json --replay --args [4,2] --format human");
    super::check_fixture(&fixture, &[("mutation inspect", "mutation inspect", &args)]);
}
