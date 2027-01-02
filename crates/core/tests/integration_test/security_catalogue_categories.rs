//! Integration tests for the data-driven security matcher catalogue categories
//! beyond `dangerous-html` (which is covered in `security_dangerous_html.rs`).
//!
//! Every shipped catalogue category that can fire at runtime is exercised here
//! with a positive case (a non-literal sink fires exactly one candidate of the
//! right category + CWE) and a negative case (a literal/safe argument fires
//! nothing), mirroring the `dangerous-html` fixture shape. The default-off
//! gate on `security_sink` does not depend on the category, so
//! `security_dangerous_html.rs` covers it once for all categories.
//!
//! Findings are CANDIDATES for downstream agent verification, NOT verified
//! vulnerabilities.

use fallow_core::results::{AnalysisResults, SecurityFinding, SecurityFindingKind};
use fallow_types::extract::SecurityUrlShape;

use super::common::{create_config_with_rules, fixture_path};

fn analyze_with_security_sink(fixture: &str) -> AnalysisResults {
    let root = fixture_path(fixture);
    let config = create_config_with_rules(root, |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    crate::run(&config).expect("analysis should succeed")
}

/// Find a tainted-sink candidate anchored on a path suffix and assert it carries
/// the expected category + CWE plus a suppress action.
fn assert_candidate(results: &AnalysisResults, suffix: &str, category: &str, cwe: u32) {
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with(suffix)
        })
        .unwrap_or_else(|| panic!("{suffix} should produce a {category} candidate"));
    assert!(
        matches!(finding.kind, SecurityFindingKind::TaintedSink),
        "{suffix} should be a tainted-sink candidate"
    );
    assert_eq!(
        finding.category.as_deref(),
        Some(category),
        "category for {suffix}"
    );
    assert_eq!(finding.cwe, Some(cwe), "cwe for {suffix}");
    assert!(
        !finding.actions.is_empty(),
        "candidate {suffix} must carry a suppress action"
    );
}

fn anchored_on(results: &AnalysisResults, suffix: &str) -> bool {
    results.security_findings.iter().any(|f| {
        f.path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with(suffix)
    })
}

fn category_count(results: &AnalysisResults, category: &str) -> usize {
    results
        .security_findings
        .iter()
        .filter(|finding| finding.category.as_deref() == Some(category))
        .count()
}

fn anchored_count(results: &AnalysisResults, suffix: &str) -> usize {
    results
        .security_findings
        .iter()
        .filter(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with(suffix)
        })
        .count()
}

fn finding_on<'a>(results: &'a AnalysisResults, suffix: &str) -> &'a SecurityFinding {
    results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with(suffix)
        })
        .unwrap_or_else(|| panic!("{suffix} should produce a security finding"))
}

fn assert_url_shape(results: &AnalysisResults, suffix: &str, shape: SecurityUrlShape) {
    let finding = finding_on(results, suffix);
    assert_eq!(
        finding.candidate.sink.url_shape,
        Some(shape),
        "url shape for {suffix}"
    );
}

// ── command-injection (CWE-78), provenance-gated to node:child_process ───────

#[test]
fn command_injection_non_literal_fires() {
    let results = analyze_with_security_sink("security-command-injection");
    assert_candidate(&results, "src/sink.ts", "command-injection", 78);
}

#[test]
fn command_injection_literal_does_not_fire() {
    let results = analyze_with_security_sink("security-command-injection");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a literal command must not be flagged"
    );
}

#[test]
fn command_injection_without_provenance_does_not_fire() {
    // A same-named local `exec` that does NOT come from node:child_process must
    // not fire: the matcher is binding-traced (false-negative preferred).
    let results = analyze_with_security_sink("security-command-injection");
    assert!(
        !anchored_on(&results, "src/no-provenance.ts"),
        "a same-named local exec without node:child_process provenance must not fire"
    );
}

// ── code-injection (CWE-94): eval (ungated) + vm (node:vm) ───────────────────

#[test]
fn code_injection_eval_non_literal_fires() {
    let results = analyze_with_security_sink("security-code-injection");
    assert_candidate(&results, "src/sink.ts", "code-injection", 94);
}

#[test]
fn code_injection_vm_non_literal_fires() {
    let results = analyze_with_security_sink("security-code-injection");
    assert_candidate(&results, "src/vm.ts", "code-injection", 94);
}

#[test]
fn code_injection_new_function_non_literal_fires() {
    let results = analyze_with_security_sink("security-code-injection");
    assert_candidate(&results, "src/new-function.ts", "code-injection", 95);
}

#[test]
fn code_injection_literal_does_not_fire() {
    let results = analyze_with_security_sink("security-code-injection");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a literal eval argument must not be flagged"
    );
}

// ── dynamic-regex (CWE-1333), source-backed pattern construction ────────────

#[test]
fn dynamic_regex_source_free_patterns_do_not_fire() {
    // A library builds regexes from its own options; without request input in
    // the pattern argument, `RegExp(x)` and `new RegExp(x)` are not candidates.
    let results = analyze_with_security_sink("security-dynamic-regex");
    assert!(!anchored_on(&results, "src/call.ts"), "RegExp(pattern)");
    assert!(
        !anchored_on(&results, "src/constructor.ts"),
        "new RegExp(pattern)"
    );
}

#[test]
fn dynamic_regex_literal_patterns_do_not_fire() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "literal regex patterns must not be flagged"
    );
}

#[test]
fn dynamic_regex_source_backed_candidate_is_marked() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    let finding = finding_on(&results, "src/source-backed.ts");

    assert_eq!(finding.category.as_deref(), Some("dynamic-regex"));
    assert!(
        finding.source_backed,
        "request-sourced regex pattern should carry the ranking signal"
    );
}

#[test]
fn dynamic_regex_one_hop_function_helper_source_backed_candidate_is_marked() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    let finding = finding_on(&results, "src/source-helper.ts");

    assert_eq!(finding.category.as_deref(), Some("dynamic-regex"));
    assert!(
        finding.source_backed,
        "one-hop function helper result should carry the ranking signal"
    );
}

#[test]
fn dynamic_regex_hoisted_function_helper_source_backed_candidate_is_marked() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    let finding = finding_on(&results, "src/source-helper-hoisted.ts");

    assert_eq!(finding.category.as_deref(), Some("dynamic-regex"));
    assert!(
        finding.source_backed,
        "hoisted function helper result should carry the ranking signal"
    );
}

#[test]
fn dynamic_regex_one_hop_arrow_helper_source_backed_candidate_is_marked() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    let finding = finding_on(&results, "src/source-helper-arrow.ts");

    assert_eq!(finding.category.as_deref(), Some("dynamic-regex"));
    assert!(
        finding.source_backed,
        "one-hop arrow helper result should carry the ranking signal"
    );
}

#[test]
fn dynamic_regex_one_hop_function_expression_source_backed_candidate_is_marked() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    let finding = finding_on(&results, "src/source-helper-function-expression.ts");

    assert_eq!(finding.category.as_deref(), Some("dynamic-regex"));
    assert!(
        finding.source_backed,
        "one-hop function expression helper result should carry the ranking signal"
    );
}

#[test]
fn dynamic_regex_template_binding_source_backed_candidate_is_marked() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    let finding = finding_on(&results, "src/source-template-binding.ts");

    assert_eq!(finding.category.as_deref(), Some("dynamic-regex"));
    assert!(
        finding.source_backed,
        "template literal binding should carry the ranking signal"
    );
}

#[test]
fn dynamic_regex_concat_binding_source_backed_candidate_is_marked() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    let finding = finding_on(&results, "src/source-concat-binding.ts");

    assert_eq!(finding.category.as_deref(), Some("dynamic-regex"));
    assert!(
        finding.source_backed,
        "concat binding should carry the ranking signal"
    );
}

#[test]
fn dynamic_regex_object_binding_source_backed_candidate_is_marked() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    let finding = finding_on(&results, "src/source-object-binding.ts");

    assert_eq!(finding.category.as_deref(), Some("dynamic-regex"));
    assert!(
        finding.source_backed,
        "object literal binding should carry the ranking signal"
    );
}

#[test]
fn dynamic_regex_env_secret_alone_does_not_fire() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    assert!(
        !anchored_on(&results, "src/env-only.ts"),
        "an environment value is not attacker input"
    );
}

#[test]
fn dynamic_regex_request_input_next_to_env_secret_is_source_backed() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    let finding = finding_on(&results, "src/env-and-request.ts");

    assert!(finding.source_backed);
    assert_eq!(
        finding.candidate.source_kind.as_deref(),
        Some("http-request-input"),
        "the secret must not hide the request input in the same argument"
    );
}

#[test]
fn dynamic_regex_shadowed_helper_name_does_not_fire() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    assert!(
        !anchored_on(&results, "src/source-helper-shadowed.ts"),
        "a local parameter must shadow the same-named module helper"
    );
}

#[test]
fn dynamic_regex_second_hop_helper_does_not_fire() {
    let results = analyze_with_security_sink("security-dynamic-regex");
    assert!(
        !anchored_on(&results, "src/source-helper-multihop.ts"),
        "helper chains beyond one call are out of scope"
    );
}

// ── redos-regex (CWE-1333), source-backed risky literal regex applications ──

#[test]
fn redos_regex_literal_source_backed_fires() {
    let results = analyze_with_security_sink("security-redos-regex");
    assert_candidate(&results, "src/literal.ts", "redos-regex", 1333);
}

#[test]
fn redos_regex_const_regexp_source_backed_fires() {
    let results = analyze_with_security_sink("security-redos-regex");
    assert_candidate(&results, "src/constructor.ts", "redos-regex", 1333);
}

#[test]
fn redos_regex_string_method_source_backed_fires() {
    let results = analyze_with_security_sink("security-redos-regex");
    assert_candidate(&results, "src/string-method.ts", "redos-regex", 1333);
}

#[test]
fn redos_regex_safe_pattern_does_not_fire() {
    let results = analyze_with_security_sink("security-redos-regex");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "linear literal regex pattern must not be flagged"
    );
}

#[test]
fn redos_regex_source_free_input_does_not_fire() {
    let results = analyze_with_security_sink("security-redos-regex");
    assert!(
        !anchored_on(&results, "src/source-free.ts"),
        "risky regex applied to source-free input must not be flagged"
    );
}

// ── resource-amplification (CWE-400), source-backed size/count amplification ──

#[test]
fn resource_amplification_source_backed_sinks_fire() {
    let results = analyze_with_security_sink("security-resource-amplification-929");
    assert_candidate(&results, "src/alloc.ts", "resource-amplification", 400);
    assert_candidate(&results, "src/buffer.ts", "resource-amplification", 400);
    assert_candidate(&results, "src/string.ts", "resource-amplification", 400);
    assert_eq!(
        category_count(&results, "resource-amplification"),
        3,
        "fixture should cover array, buffer, and string amplification"
    );
}

#[test]
fn resource_amplification_clamped_and_source_free_inputs_do_not_fire() {
    let results = analyze_with_security_sink("security-resource-amplification-929");
    assert!(
        !anchored_on(&results, "src/clamped.ts"),
        "direct Math.min clamps must not be flagged"
    );
    assert!(
        !anchored_on(&results, "src/source-free.ts"),
        "source-free sizes must not be flagged"
    );
}

// ── sql-injection (CWE-89), ungated (broad tier) ─────────────────────────────

#[test]
fn sql_injection_concat_fires() {
    // A string-concatenation argument into db.query() is the unsafe shape.
    let results = analyze_with_security_sink("security-sql-injection");
    assert_candidate(&results, "src/sink.ts", "sql-injection", 89);
}

#[test]
fn sql_injection_raw_fires() {
    // Drizzle's sql.raw(<non-literal>) bypasses parameterization.
    let results = analyze_with_security_sink("security-sql-injection");
    assert_candidate(&results, "src/raw.ts", "sql-injection", 89);
}

#[test]
fn sql_injection_literal_does_not_fire() {
    let results = analyze_with_security_sink("security-sql-injection");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a literal SQL string must not be flagged"
    );
    assert!(
        !anchored_on(&results, "src/constant-safe.ts"),
        "a constant-only raw SQL fragment must not be flagged"
    );
}

#[test]
fn sql_injection_constant_fragment_does_not_fire() {
    let results = analyze_with_security_sink("security-sql-injection");
    assert!(
        !anchored_on(&results, "src/constant-fragment.ts"),
        "a raw fragment that a local const, a literal conditional or an equality guard fixes must not be flagged"
    );
}

#[test]
fn sql_injection_value_outside_the_equality_guard_still_fires() {
    let results = analyze_with_security_sink("security-sql-injection");
    assert_eq!(
        anchored_count(&results, "src/guard-escape.ts"),
        5,
        "a write in the guard, the else branch, an inequality guard, a closure and a loop head must each fire"
    );
}

#[test]
fn sql_injection_writes_outside_the_guard_still_fire() {
    let results = analyze_with_security_sink("security-sql-injection");
    assert_eq!(
        anchored_count(&results, "src/guard-escape-review.ts"),
        4,
        "a nested var, a wrapped write, a closure write and a write in the test must each fire"
    );
}

#[test]
fn sql_injection_parameterized_template_and_object_do_not_fire() {
    // A bare parameterized `sql`${x}`` tagged template binds safely (no bare-sql
    // matcher row), and the object-form `.execute({ sql, args })` is the
    // parameterized shape excluded by arg_kinds. Neither must fire.
    let results = analyze_with_security_sink("security-sql-injection");
    assert!(
        !anchored_on(&results, "src/parameterized.ts"),
        "a parameterized sql template / object-form execute must not be flagged"
    );
}

#[test]
fn sql_injection_quoted_identifier_template_does_not_fire() {
    let results = analyze_with_security_sink("security-sql-injection");
    assert!(
        !anchored_on(&results, "src/quoted-ident.ts"),
        "a quoted identifier in an identifier position must not be flagged"
    );
}

#[test]
fn sql_injection_quoted_identifier_mixed_flow_still_fires() {
    let results = analyze_with_security_sink("security-sql-injection");
    assert_candidate(&results, "src/quoted-ident-mixed.ts", "sql-injection", 89);
}

#[test]
fn sql_injection_quoted_value_position_still_fires() {
    let results = analyze_with_security_sink("security-sql-injection");
    assert_candidate(
        &results,
        "src/quoted-value-position.ts",
        "sql-injection",
        89,
    );
}

// ── ssrf (CWE-918), ungated (broad tier) ─────────────────────────────────────

#[test]
fn ssrf_non_literal_fires() {
    let results = analyze_with_security_sink("security-ssrf");
    assert_candidate(&results, "src/sink.ts", "ssrf", 918);
}

#[test]
fn ssrf_literal_does_not_fire() {
    let results = analyze_with_security_sink("security-ssrf");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a literal fetch URL must not be flagged"
    );
}

#[test]
fn ssrf_literal_allowlist_guard_does_not_fire() {
    let results = analyze_with_security_sink("security-ssrf");
    assert!(
        !anchored_on(&results, "src/allowlisted.ts"),
        "a URL checked against a literal-backed fail-closed allowlist must not be flagged"
    );
}

#[test]
fn ssrf_helper_predicate_still_fires() {
    let results = analyze_with_security_sink("security-ssrf");
    assert_candidate(&results, "src/helper-predicate.ts", "ssrf", 918);
}

#[test]
fn ssrf_fixed_origin_dynamic_path_is_classified() {
    let results = analyze_with_security_sink("security-ssrf");
    assert_candidate(&results, "src/fixed-origin.ts", "ssrf", 918);
    assert_url_shape(
        &results,
        "src/fixed-origin.ts",
        SecurityUrlShape::FixedOriginDynamicPath,
    );
}

#[test]
fn ssrf_url_authority_boundaries_are_classified() {
    let results = analyze_with_security_sink("security-ssrf");
    let cases = [
        ("hostSuffix", SecurityUrlShape::DynamicOrigin),
        ("aliasHostSuffix", SecurityUrlShape::DynamicOrigin),
        ("concatHostSuffix", SecurityUrlShape::DynamicOrigin),
        ("unfinishedPort", SecurityUrlShape::DynamicOrigin),
        ("unfinishedUserinfo", SecurityUrlShape::DynamicOrigin),
        ("emptyAuthority", SecurityUrlShape::DynamicOrigin),
        ("rootSlash", SecurityUrlShape::DynamicOrigin),
        ("networkPath", SecurityUrlShape::DynamicOrigin),
        ("backslashAuthority", SecurityUrlShape::DynamicOrigin),
        ("tabAuthority", SecurityUrlShape::DynamicOrigin),
        ("crAuthority", SecurityUrlShape::DynamicOrigin),
        ("lfAuthority", SecurityUrlShape::DynamicOrigin),
        ("changedOrigin", SecurityUrlShape::DynamicOrigin),
        ("shadowedOrigin", SecurityUrlShape::DynamicOrigin),
        ("opaqueOrigin", SecurityUrlShape::DynamicOrigin),
        ("staticPath", SecurityUrlShape::FixedOriginDynamicPath),
        ("aliasPath", SecurityUrlShape::FixedOriginDynamicPath),
        ("concatPath", SecurityUrlShape::FixedOriginDynamicPath),
        ("nestedConcatPath", SecurityUrlShape::FixedOriginDynamicPath),
        (
            "literalTemplatePath",
            SecurityUrlShape::FixedOriginDynamicPath,
        ),
        (
            "nestedTemplatePath",
            SecurityUrlShape::FixedOriginDynamicPath,
        ),
        ("relativePath", SecurityUrlShape::FixedOriginDynamicPath),
        ("fixedQuery", SecurityUrlShape::FixedOriginDynamicPath),
        ("fixedFragment", SecurityUrlShape::FixedOriginDynamicPath),
        ("cookedPath", SecurityUrlShape::FixedOriginDynamicPath),
        ("pathBackslash", SecurityUrlShape::FixedOriginDynamicPath),
    ];
    assert_authority_boundary_shapes(&results, "ssrf", &cases);
    let constant_lines: Vec<u32> = results
        .security_findings
        .iter()
        .filter(|finding| finding.path.ends_with("src/authority-boundaries.ts"))
        .map(|finding| finding.line)
        .filter(|line| matches!(line, 32 | 34))
        .collect();
    assert!(
        constant_lines.is_empty(),
        "a concatenation of constants only (`ORIGIN + \"\"`, `\"/\" + \"\"`) must not be reported: {constant_lines:?}"
    );
    assert!(
        !anchored_on(&results, "src/static-values.ts"),
        "fully known const and template URLs must remain omitted"
    );
}

#[test]
fn open_redirect_url_authority_boundaries_are_classified() {
    let results = analyze_with_security_sink("security-open-redirect");
    let cases = [
        ("hostSuffix", SecurityUrlShape::DynamicOrigin),
        ("rootSlash", SecurityUrlShape::DynamicOrigin),
        ("fixedPath", SecurityUrlShape::FixedOriginDynamicPath),
        ("assignedHost", SecurityUrlShape::DynamicOrigin),
        ("assignedPath", SecurityUrlShape::FixedOriginDynamicPath),
    ];
    assert_authority_boundary_shapes(&results, "open-redirect", &cases);
}

/// A target that starts with `/` and one more literal character other than
/// `/` or `\` stays on the current origin, so it is not an open redirect
/// (issue #5398). `rootSlash` keeps its finding, because a dynamic first
/// segment can start with `/` and make the target protocol-relative.
#[test]
fn open_redirect_literal_same_origin_path_does_not_fire() {
    let results = analyze_with_security_sink("security-open-redirect");
    let lines: Vec<u32> = results
        .security_findings
        .iter()
        .filter(|finding| {
            finding.path.ends_with("src/authority-boundaries.ts")
                && finding.category.as_deref() == Some("open-redirect")
        })
        .map(|finding| finding.line)
        .collect();
    assert!(
        !lines.contains(&7),
        "relativePath `/path/${{input}}` must not be reported: {lines:?}"
    );
    assert!(
        lines.contains(&5),
        "rootSlash must stay reported: {lines:?}"
    );
}

fn assert_authority_boundary_shapes(
    results: &AnalysisResults,
    category: &str,
    cases: &[(&str, SecurityUrlShape)],
) {
    let mut findings: Vec<_> = results
        .security_findings
        .iter()
        .filter(|finding| {
            finding.path.ends_with("src/authority-boundaries.ts")
                && finding.category.as_deref() == Some(category)
        })
        .collect();
    findings.sort_by_key(|finding| (finding.line, finding.col));
    assert_eq!(
        findings.len(),
        cases.len(),
        "every {category} case must remain a candidate"
    );
    for (finding, (name, expected)) in findings.iter().zip(cases) {
        assert_eq!(finding.candidate.sink.url_shape, Some(*expected), "{name}");
        assert_eq!(
            finding.evidence.contains("Fixed-origin dynamic URL"),
            *expected == SecurityUrlShape::FixedOriginDynamicPath,
            "evidence for {name}"
        );
    }
}

#[test]
fn ssrf_dynamic_origin_is_classified() {
    let results = analyze_with_security_sink("security-ssrf");
    assert_candidate(&results, "src/dynamic-origin.ts", "ssrf", 918);
    assert_url_shape(
        &results,
        "src/dynamic-origin.ts",
        SecurityUrlShape::DynamicOrigin,
    );
}

#[test]
fn ssrf_opaque_helper_url_remains_dynamic_origin_candidate() {
    let results = analyze_with_security_sink("security-ssrf");
    let finding = finding_on(&results, "src/opaque-helper.ts");
    assert_eq!(finding.category.as_deref(), Some("ssrf"));
    assert_eq!(
        finding.candidate.sink.url_shape,
        Some(SecurityUrlShape::DynamicOrigin)
    );
}

// ── path-traversal (CWE-22), provenance-gated to node:path ───────────────────

#[test]
fn path_traversal_non_literal_fires() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert_candidate(&results, "src/sink.ts", "path-traversal", 22);
}

#[test]
fn path_traversal_literal_does_not_fire() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a fully-literal path.join must not be flagged"
    );
}

#[test]
fn path_traversal_relative_containment_guard_does_not_fire() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert!(
        !anchored_on(&results, "src/contained.ts"),
        "a path.relative containment guard must suppress the path candidate"
    );
}

#[test]
fn path_traversal_prefix_collision_check_still_fires() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert_candidate(&results, "src/prefix-collision.ts", "path-traversal", 22);
}

#[test]
fn path_traversal_post_guard_still_fires() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert_candidate(&results, "src/post-guard.ts", "route-send-file", 22);
}

#[test]
fn path_traversal_url_guard_still_fires() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert_candidate(&results, "src/url-guard.ts", "path-traversal", 22);
}

#[test]
fn path_traversal_trusted_module_relative_base_does_not_fire() {
    let results = analyze_with_security_sink("security-path-traversal");
    let module_root: Vec<_> = results
        .security_findings
        .iter()
        .filter(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/module-root.ts")
        })
        .map(|f| (f.line, f.category.clone()))
        .collect();
    assert!(
        module_root.is_empty(),
        "module-relative paths from trusted bases and literal segments must not be flagged: {module_root:?}"
    );
}

#[test]
fn path_traversal_function_scope_trusted_const_does_not_fire() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert!(
        !anchored_on(&results, "src/local-const-root.ts"),
        "a function-scope const that holds a trusted path must not be flagged"
    );
}

#[test]
fn path_traversal_inner_binding_hides_the_trusted_const() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert_candidate(&results, "src/local-const-shadow.ts", "path-traversal", 22);
}

#[test]
fn path_traversal_untrusted_url_against_module_base_still_fires() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert_candidate(
        &results,
        "src/module-root-url-input.ts",
        "path-traversal",
        22,
    );
    assert_candidate(
        &results,
        "src/module-root-file-url.ts",
        "path-traversal",
        22,
    );
}

#[test]
fn path_traversal_dynamic_later_segment_fires() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert_candidate(
        &results,
        "src/later-segment-resolve.ts",
        "path-traversal",
        22,
    );
    assert_candidate(&results, "src/later-segment-join.ts", "path-traversal", 22);
    assert_candidate(&results, "src/trusted-base-input.ts", "path-traversal", 22);
}

#[test]
fn path_traversal_join_without_request_input_does_not_fire() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert!(
        !anchored_on(&results, "src/build-output.ts"),
        "build code that only reads options and the environment must not be flagged"
    );
}

#[test]
fn path_traversal_join_in_a_helper_of_a_request_handler_fires() {
    // A handler passes `req.url` to a helper in another file. The helper does
    // not read request input itself, but its direct importer does.
    let results = analyze_with_security_sink("security-path-traversal");
    assert_candidate(&results, "src/imported-by-handler.ts", "path-traversal", 22);
}

#[test]
fn path_traversal_join_two_imports_from_a_request_handler_does_not_fire() {
    // Only a direct importer arms the gate. A dev server that imports a build
    // pipeline must not arm every path join in that pipeline.
    let results = analyze_with_security_sink("security-path-traversal");
    assert!(
        !anchored_on(&results, "src/pipeline-output.ts"),
        "build code two imports away from request input must not be flagged"
    );
}

#[test]
fn path_traversal_join_also_imported_by_build_code_does_not_fire() {
    // A module that build code also imports is not armed by the request
    // handler that imports it: a dev server imports its config this way.
    let results = analyze_with_security_sink("security-path-traversal");
    assert!(
        !anchored_on(&results, "src/shared-join.ts"),
        "a module with an importer that reads no request input must not be flagged"
    );
}

#[test]
fn path_traversal_join_reached_only_from_a_test_file_does_not_fire() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert!(
        !anchored_on(&results, "src/test-helper.ts"),
        "a request read in a test file must not make the helper reachable"
    );
}

#[test]
fn path_traversal_reports_one_candidate_per_call() {
    let results = analyze_with_security_sink("security-path-traversal");
    assert_eq!(
        anchored_count(&results, "src/multi-dynamic.ts"),
        1,
        "two dynamic segments in one path.join call must produce one candidate"
    );
}

// ── open-redirect (CWE-601), ungated (broad tier) ────────────────────────────

#[test]
fn open_redirect_non_literal_fires() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert_candidate(&results, "src/sink.ts", "open-redirect", 601);
}

#[test]
fn open_redirect_literal_does_not_fire() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a literal redirect target must not be flagged"
    );
}

#[test]
fn open_redirect_literal_allowlist_guard_does_not_fire() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert!(
        !anchored_on(&results, "src/allowlisted.ts"),
        "a redirect checked against a literal-backed fail-closed allowlist must not be flagged"
    );
}

#[test]
fn open_redirect_mutable_allowlist_still_fires() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert_candidate(&results, "src/mutable-allowlist.ts", "open-redirect", 601);
}

#[test]
fn open_redirect_mutated_const_allowlist_still_fires() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert_candidate(
        &results,
        "src/mutated-const-allowlist.ts",
        "open-redirect",
        601,
    );
}

#[test]
fn open_redirect_reassigned_guarded_target_still_fires() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert_candidate(&results, "src/reassigned-target.ts", "open-redirect", 601);
}

#[test]
fn open_redirect_post_guard_still_fires() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert_candidate(&results, "src/post-guard.ts", "open-redirect", 601);
}

#[test]
fn open_redirect_fixed_origin_dynamic_query_is_classified() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert_candidate(&results, "src/fixed-origin.ts", "open-redirect", 601);
    assert_url_shape(
        &results,
        "src/fixed-origin.ts",
        SecurityUrlShape::FixedOriginDynamicPath,
    );
}

#[test]
fn open_redirect_dynamic_origin_is_classified() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert_candidate(&results, "src/dynamic-origin.ts", "open-redirect", 601);
    assert_url_shape(
        &results,
        "src/dynamic-origin.ts",
        SecurityUrlShape::DynamicOrigin,
    );
}

#[test]
fn open_redirect_static_identifier_origin_is_omitted() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert!(
        !anchored_on(&results, "src/static-origin.ts"),
        "constant literal origins should not produce nonliteral URL candidates"
    );
}

// ── weak-crypto (CWE-327), provenance-gated to node:crypto ───────────────────

#[test]
fn weak_crypto_non_literal_fires() {
    let results = analyze_with_security_sink("security-weak-crypto");
    assert_candidate(&results, "src/sink.ts", "weak-crypto", 327);
}

#[test]
fn weak_crypto_strong_literal_does_not_fire() {
    let results = analyze_with_security_sink("security-weak-crypto");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a strong literal crypto algorithm must not be flagged"
    );
}

// ── unsafe-deserialization (CWE-502): js-yaml + node-serialize ───────────────

#[test]
fn unsafe_deserialization_yaml_non_literal_fires() {
    let results = analyze_with_security_sink("security-unsafe-deserialization");
    assert_candidate(&results, "src/sink.ts", "unsafe-deserialization", 502);
}

#[test]
fn unsafe_deserialization_node_serialize_non_literal_fires() {
    let results = analyze_with_security_sink("security-unsafe-deserialization");
    assert_candidate(&results, "src/serialize.ts", "unsafe-deserialization", 502);
}

#[test]
fn unsafe_deserialization_literal_does_not_fire() {
    let results = analyze_with_security_sink("security-unsafe-deserialization");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a literal yaml.load input must not be flagged"
    );
}

#[test]
fn unsafe_deserialization_js_yaml_v4_default_and_safe_schemas_do_not_fire() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"],"main":"packages/app/src/index.ts"}"#,
    )
    .expect("write root pkg");
    std::fs::create_dir_all(root.join("packages/app/src")).expect("create workspace dir");
    std::fs::write(
        root.join("packages/app/package.json"),
        r#"{"name":"app","version":"0.0.0","dependencies":{"js-yaml":"4.3.1"}}"#,
    )
    .expect("write workspace pkg");
    std::fs::write(
        root.join("packages/app/src/index.ts"),
        r#"import yaml, { load, loadAll, DEFAULT_SCHEMA, JSON_SCHEMA } from "js-yaml";

export function parseAll(input: string, opts: Record<string, unknown>): unknown[] {
  return [
    yaml.load(input),
    yaml.loadAll(input),
    yaml.loadAll(input, (doc) => doc),
    yaml.load(input, { json: true }),
    yaml.load(input, { schema: yaml.DEFAULT_SCHEMA }),
    load(input, { schema: DEFAULT_SCHEMA }),
    loadAll(input, undefined, { schema: JSON_SCHEMA }),
    yaml.load(input, opts),
  ];
}
"#,
    )
    .expect("write index.ts");

    let config = create_config_with_rules(root.to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        category_count(&results, "unsafe-deserialization"),
        0,
        "js-yaml 4 load/loadAll without explicit unsafe schema must not fire: {:?}",
        results.security_findings
    );
}

#[test]
fn unsafe_deserialization_js_yaml_v4_custom_schema_still_fires() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"yaml-v4-custom","private":true,"main":"src/index.ts","dependencies":{"js-yaml":"^4.1.0"}}"#,
    )
    .expect("write pkg");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("src/index.ts"),
        r#"import * as yaml from "js-yaml";
import * as jsyaml from "js-yaml";
import { Type, Schema } from "js-yaml";

const customType = new Type("!custom", { kind: "scalar" });
const customSchema = yaml.DEFAULT_SCHEMA.extend([customType]);

export function parseUnsafe(input: string, cb: (doc: unknown) => void): unknown[] {
  return [
    yaml.load(input, { schema: customSchema }),
    yaml.load(input, { schema: yaml.DEFAULT_SCHEMA.extend([new Schema([customType])]) }),
    jsyaml.load(input, { schema: customSchema }),
    yaml.loadAll(input, { schema: customSchema }),
    jsyaml.loadAll(input, cb, { schema: customSchema }),
  ];
}
"#,
    )
    .expect("write index.ts");

    let config = create_config_with_rules(root.to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        category_count(&results, "unsafe-deserialization"),
        5,
        "all 5 js-yaml v4 custom-schema calls must fire: {:?}",
        results.security_findings
    );
}

#[test]
fn unsafe_deserialization_js_yaml_v3_and_safe_schema_behavior() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"yaml-v3","private":true,"main":"src/index.ts","dependencies":{"js-yaml":"^3.14.1"}}"#,
    )
    .expect("write pkg");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("src/index.ts"),
        r#"import yaml from "js-yaml";

export function parseV3(input: string): unknown[] {
  return [
    yaml.load(input),
    yaml.load(input, { schema: yaml.DEFAULT_SCHEMA }),
    yaml.load(input, { schema: yaml.SAFE_SCHEMA }),
  ];
}
"#,
    )
    .expect("write index.ts");

    let config = create_config_with_rules(root.to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");
    let lines: Vec<u32> = results
        .security_findings
        .iter()
        .filter(|f| f.category.as_deref() == Some("unsafe-deserialization"))
        .map(|f| f.line)
        .collect();
    assert_eq!(
        lines,
        vec![5, 6],
        "v3 default and explicit DEFAULT_SCHEMA fire, while SAFE_SCHEMA does not: {lines:?}"
    );
}

#[test]
fn unsafe_deserialization_js_yaml_pnpm_catalog_v4_does_not_fire() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path();
    std::fs::write(
        root.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\ncatalog:\n  js-yaml: ^4.3.2\n",
    )
    .expect("write pnpm-workspace.yaml");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"root","private":true,"main":"packages/app/src/index.ts"}"#,
    )
    .expect("write root pkg");
    std::fs::create_dir_all(root.join("packages/app/src")).expect("create workspace src");
    std::fs::write(
        root.join("packages/app/package.json"),
        r#"{"name":"app","version":"0.0.0","dependencies":{"js-yaml":"catalog:"}}"#,
    )
    .expect("write app pkg");
    std::fs::write(
        root.join("packages/app/src/index.ts"),
        r#"import yaml from "js-yaml";

export function parseCatalog(input: string): unknown {
  return yaml.load(input);
}
"#,
    )
    .expect("write index.ts");

    let config = create_config_with_rules(root.to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        category_count(&results, "unsafe-deserialization"),
        0,
        "pnpm catalog js-yaml ^4.3.2 load() must not fire: {:?}",
        results.security_findings
    );
}

#[test]
fn unsafe_deserialization_js_yaml_resolved_node_modules_v4_does_not_fire() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"yaml-node-modules","private":true,"main":"src/index.ts","dependencies":{"js-yaml":"*"}}"#,
    )
    .expect("write pkg");
    std::fs::create_dir_all(root.join("node_modules/js-yaml")).expect("create node_modules");
    std::fs::write(
        root.join("node_modules/js-yaml/package.json"),
        r#"{"name":"js-yaml","version":"4.3.2"}"#,
    )
    .expect("write installed pkg");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("src/index.ts"),
        r#"import yaml from "js-yaml";

export function parseResolved(input: string): unknown {
  return yaml.load(input);
}
"#,
    )
    .expect("write index.ts");

    let config = create_config_with_rules(root.to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        category_count(&results, "unsafe-deserialization"),
        0,
        "resolved node_modules js-yaml 4.3.2 load() must not fire: {:?}",
        results.security_findings
    );
}

#[test]
fn unsafe_deserialization_js_yaml_v3_workspace_under_v4_root_still_fires() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"],"main":"packages/legacy/src/index.ts","dependencies":{"js-yaml":"^4.3.2"}}"#,
    )
    .expect("write root pkg");
    std::fs::create_dir_all(root.join("node_modules/js-yaml")).expect("create root node_modules");
    std::fs::write(
        root.join("node_modules/js-yaml/package.json"),
        r#"{"name":"js-yaml","version":"4.3.2"}"#,
    )
    .expect("write root installed js-yaml");
    std::fs::create_dir_all(root.join("packages/legacy/src")).expect("create legacy dir");
    std::fs::write(
        root.join("packages/legacy/package.json"),
        r#"{"name":"legacy","version":"0.0.0","dependencies":{"js-yaml":"^3.14.1"}}"#,
    )
    .expect("write legacy pkg");
    std::fs::write(
        root.join("packages/legacy/src/index.ts"),
        r#"import yaml from "js-yaml";

export function parseLegacy(input: string): unknown {
  return yaml.load(input);
}
"#,
    )
    .expect("write legacy index.ts");

    let config = create_config_with_rules(root.to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");
    assert_eq!(
        category_count(&results, "unsafe-deserialization"),
        1,
        "workspace declaring js-yaml ^3.14.1 under a v4 root must still fire: {:?}",
        results.security_findings
    );
}

// ── prototype-pollution (CWE-1321), ungated (broad tier) ─────────────────────

#[test]
fn prototype_pollution_non_literal_merge_fires() {
    // A recursive merge of a non-literal (variable) source is the pollution shape
    // (sink.ts line 7).
    let results = analyze_with_security_sink("security-prototype-pollution");
    assert_candidate(&results, "src/sink.ts", "prototype-pollution", 1321);
}

#[test]
fn prototype_pollution_static_proto_assign_fires() {
    // A direct static `obj.__proto__ = <non-literal>` member-assign (sink.ts line 14)
    // flattens to the `*.__proto__` matcher. Asserted by line so it cannot be
    // satisfied by the merge candidate alone.
    let results = analyze_with_security_sink("security-prototype-pollution");
    assert!(
        results.security_findings.iter().any(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/sink.ts")
                && f.category.as_deref() == Some("prototype-pollution")
                && f.line == 14
        }),
        "a static `obj.__proto__ = x` assign must produce a prototype-pollution candidate at line 14"
    );
}

#[test]
fn prototype_pollution_safe_forms_do_not_fire() {
    // An inline object-literal merge source (the `object` arg shape) is
    // excluded, so src/safe.ts stays silent.
    let results = analyze_with_security_sink("security-prototype-pollution");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "an inline-object merge may not be flagged"
    );
}

#[test]
fn prototype_pollution_cast_proto_assign_fires() {
    // `(obj as {...}).__proto__ = x` flattens through the TypeScript cast to
    // `obj.__proto__`, so it matches the `*.__proto__` row.
    let results = analyze_with_security_sink("security-prototype-pollution");
    assert!(
        results.security_findings.iter().any(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/cast.ts")
                && f.category.as_deref() == Some("prototype-pollution")
                && f.line == 4
        }),
        "a cast-form `__proto__` assign must produce a prototype-pollution candidate at line 4"
    );
}

// ── zip-slip / tar path traversal (CWE-22), ungated (broad tier) ─────────────

#[test]
fn zip_slip_non_literal_dest_fires() {
    let results = analyze_with_security_sink("security-zip-slip");
    assert_candidate(&results, "src/sink.ts", "zip-slip", 22);
}

#[test]
fn zip_slip_literal_dest_does_not_fire() {
    let results = analyze_with_security_sink("security-zip-slip");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a fully-literal extraction destination must not be flagged"
    );
}

// ── nosql-injection (CWE-943), ungated (broad tier) ──────────────────────────

#[test]
fn nosql_injection_passthrough_object_fires() {
    // A whole user-controlled filter passed through to a Mongo-specific verb
    // (`findOne`, the `other` shape) fires.
    let results = analyze_with_security_sink("security-nosql-injection");
    assert_candidate(&results, "src/sink.ts", "nosql-injection", 943);
}

#[test]
fn nosql_injection_safe_forms_do_not_fire() {
    // Two negatives in src/safe.ts must both stay silent: an inline object-literal
    // filter (the `object` shape, excluded) and `Array.prototype.find(callback)`
    // (the `*.find` pattern is deliberately dropped so array iteration is never
    // mistaken for a Mongo query).
    let results = analyze_with_security_sink("security-nosql-injection");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "neither an inline-object filter nor Array.prototype.find may be flagged"
    );
}

// ── ssti (CWE-1336), ungated (broad tier) ────────────────────────────────────

#[test]
fn ssti_non_literal_template_fires() {
    let results = analyze_with_security_sink("security-ssti");
    assert_candidate(&results, "src/sink.ts", "ssti", 1336);
}

#[test]
fn ssti_literal_template_does_not_fire() {
    let results = analyze_with_security_sink("security-ssti");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a fully-literal template source must not be flagged"
    );
}

// ── xxe (CWE-611), ungated (broad tier) ──────────────────────────────────────

#[test]
fn xxe_non_literal_document_fires() {
    let results = analyze_with_security_sink("security-xxe");
    assert_candidate(&results, "src/sink.ts", "xxe", 611);
}

#[test]
fn xxe_literal_document_does_not_fire() {
    let results = analyze_with_security_sink("security-xxe");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a fully-literal XML document must not be flagged"
    );
}

// ── issue #882 catalogue-only sinks ─────────────────────────────────────────

#[test]
fn issue_882_catalogue_sinks_fire() {
    let results = analyze_with_security_sink("security-catalogue-sinks-882");
    assert_candidate(
        &results,
        "src/dynamic-module-load.ts",
        "dynamic-module-load",
        95,
    );
    assert_candidate(&results, "src/fs-path.ts", "path-traversal", 22);
    assert_candidate(&results, "src/header-injection.ts", "header-injection", 113);
    assert_candidate(&results, "src/raw-sql-escape.ts", "sql-injection", 89);
    assert_candidate(&results, "src/dom-navigation.ts", "open-redirect", 601);
    assert_candidate(&results, "src/mass-assignment.ts", "mass-assignment", 915);
    assert_candidate(&results, "src/ssrf-clients.ts", "ssrf", 918);
    let source = std::fs::read_to_string(
        fixture_path("security-catalogue-sinks-882").join("src/header-injection.ts"),
    )
    .expect("header fixture should be readable");
    for (index, line) in source.lines().enumerate() {
        if !line.trim_start().starts_with("res.") {
            continue;
        }
        let expected = usize::from(line.contains("// candidate"));
        let candidates = results
            .security_findings
            .iter()
            .filter(|finding| {
                finding
                    .path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .ends_with("src/header-injection.ts")
                    && finding.line == u32::try_from(index + 1).expect("fixture line fits u32")
                    && finding.category.as_deref() == Some("header-injection")
            })
            .count();
        assert_eq!(
            candidates, expected,
            "each request-sourced header call must retain exactly one candidate, \
             and a source-free call none: {line}"
        );
    }
}

/// A raw SQL method on a query-builder call chain (`db("t").whereRaw(x)`),
/// on a call result (`getPrisma().$queryRawUnsafe(x)`) or on a `this` field
/// (`this.prisma.$queryRawUnsafe(x)`) gives a candidate. A concatenated
/// query on the same chain (`db("t").execute("select " + x)`) gives a
/// candidate too. A literal argument and a method that is not a sink give none.
#[test]
fn issue_4225_raw_sql_on_call_chain_receiver_fires() {
    const FILE: &str = "src/raw-sql-call-chain.ts";
    let results = analyze_with_security_sink("security-catalogue-sinks-882");
    let source = std::fs::read_to_string(fixture_path("security-catalogue-sinks-882").join(FILE))
        .expect("raw SQL fixture should be readable");
    for (index, line) in source.lines().enumerate() {
        let expected = if line.ends_with("// candidate") {
            1
        } else if line.ends_with("// none") {
            0
        } else {
            continue;
        };
        let candidates = results
            .security_findings
            .iter()
            .filter(|finding| {
                finding
                    .path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .ends_with(FILE)
                    && finding.line == u32::try_from(index + 1).expect("fixture line fits u32")
            })
            .count();
        assert_eq!(candidates, expected, "unexpected candidate count: {line}");
    }
    assert_eq!(anchored_count(&results, FILE), 7);
}

#[test]
fn issue_882_literals_and_source_free_mass_assignment_do_not_fire() {
    let results = analyze_with_security_sink("security-catalogue-sinks-882");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "literal sinks and source-free mass assignment must not be flagged"
    );
}

// ── secret-pii-log (CWE-532), source-backed logging only ────────────────────

#[test]
fn secret_pii_log_source_backed_logs_fire() {
    let results = analyze_with_security_sink("security-secret-pii-log");
    assert_candidate(&results, "src/sink.ts", "secret-pii-log", 532);
    assert_eq!(
        category_count(&results, "secret-pii-log"),
        4,
        "request body locals, destructured body fields, env locals, and direct env expressions should all fire"
    );
    assert!(
        results
            .security_findings
            .iter()
            .filter(|finding| finding.category.as_deref() == Some("secret-pii-log"))
            .all(|finding| finding.source_backed),
        "logging candidates must be source-backed"
    );
}

#[test]
fn secret_pii_log_literals_and_source_free_logs_do_not_fire() {
    let results = analyze_with_security_sink("security-secret-pii-log");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "literal logs and source-free logger calls must not be flagged"
    );
}

// ── issue #897 catalogue-only sinks (batch 2) ───────────────────────────────

#[test]
fn issue_897_catalogue_sinks_fire() {
    let results = analyze_with_security_sink("security-catalogue-sinks-897");
    assert_candidate(
        &results,
        "src/insecure-randomness.ts",
        "insecure-randomness",
        338,
    );
    assert_candidate(
        &results,
        "src/deprecated-cipher.ts",
        "deprecated-cipher",
        327,
    );
    assert_candidate(
        &results,
        "src/template-escape.ts",
        "template-escape-bypass",
        79,
    );
    assert_candidate(&results, "src/xpath-injection.ts", "xpath-injection", 643);
    assert_candidate(
        &results,
        "src/unsafe-buffer.ts",
        "unsafe-buffer-alloc",
        1188,
    );
    assert_candidate(&results, "src/webview.tsx", "webview-injection", 94);
    assert_candidate(&results, "src/raw-sql-sequelize.ts", "sql-injection", 89);
}

#[test]
fn issue_897_literals_do_not_fire() {
    let results = analyze_with_security_sink("security-catalogue-sinks-897");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "literal sink arguments must not be flagged"
    );
}

#[test]
fn issue_897_deferred_and_excluded_patterns_do_not_fire() {
    let results = analyze_with_security_sink("security-catalogue-sinks-897");
    assert!(
        !anchored_on(&results, "src/deferred-not-covered.ts"),
        "deferred client-storage / info-exposure and the excluded libxml-find pattern must not fire"
    );
}

#[test]
fn issue_875_literal_aware_sinks_fire() {
    let results = analyze_with_security_sink("security-literal-sinks-875");
    assert_candidate(
        &results,
        "src/post-message.ts",
        "postmessage-wildcard-origin",
        346,
    );
    assert_candidate(&results, "src/cors.ts", "permissive-cors", 942);
    assert_candidate(&results, "src/cors-satisfies.ts", "permissive-cors", 942);
    assert_candidate(&results, "src/cookie.ts", "insecure-cookie", 614);
    assert_candidate(&results, "src/weak-crypto.ts", "weak-crypto", 327);
    assert_candidate(&results, "src/weak-crypto-as-const.ts", "weak-crypto", 327);
    assert_candidate(&results, "src/weak-crypto-named.ts", "weak-crypto", 327);
    assert_candidate(&results, "src/string-code.ts", "code-injection", 95);
    assert_candidate(
        &results,
        "src/function-constructor.ts",
        "code-injection",
        95,
    );
    assert_candidate(&results, "src/jwt.ts", "jwt-alg-none", 347);
    assert_candidate(
        &results,
        "src/jwt-verify.ts",
        "jwt-verify-missing-algorithms",
        347,
    );
    assert_eq!(
        anchored_count(&results, "src/jwt-verify.ts"),
        3,
        "jwt verify fixture should cover missing options, missing algorithms, and static-wrapped missing algorithms"
    );
    assert_candidate(&results, "src/math-random.ts", "insecure-randomness", 338);
    assert_candidate(&results, "src/metadata-url.ts", "ssrf", 918);
}

#[test]
fn issue_875_literal_safe_and_unprovenanced_forms_do_not_fire() {
    let results = analyze_with_security_sink("security-literal-sinks-875");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "safe literal forms and UI randomness must not be flagged"
    );
    assert!(
        !anchored_on(&results, "src/no-provenance.ts"),
        "same-named local cors and jwt helpers must not satisfy provenance-gated rows"
    );
}

#[test]
fn issue_901_literal_tier_rows_fire() {
    let results = analyze_with_security_sink("security-literal-sinks-901");
    assert_candidate(&results, "src/weak-ecb.ts", "weak-crypto", 327);
    assert_eq!(
        anchored_count(&results, "src/weak-ecb.ts"),
        2,
        "weak ECB fixture should cover namespace and named crypto imports"
    );
    assert_candidate(&results, "src/cleartext.ts", "cleartext-transport", 319);
    assert_eq!(
        anchored_count(&results, "src/cleartext.ts"),
        3,
        "cleartext fixture should cover fetch, axios, and WebSocket literal URLs"
    );
    assert_candidate(
        &results,
        "src/electron.ts",
        "electron-unsafe-webpreferences",
        1188,
    );
    assert_eq!(
        anchored_count(&results, "src/electron.ts"),
        3,
        "Electron fixture should cover nodeIntegration, webSecurity, and contextIsolation"
    );
    assert_candidate(
        &results,
        "src/fs-chmod.ts",
        "world-writable-permission",
        732,
    );
    assert_eq!(
        category_count(&results, "world-writable-permission"),
        2,
        "chmod fixture should cover namespace and named fs imports"
    );
    assert_candidate(&results, "src/fs-temp-file.ts", "insecure-temp-file", 377);
    assert_eq!(
        category_count(&results, "insecure-temp-file"),
        2,
        "temp-file fixture should cover namespace and named fs writes"
    );
    assert_candidate(&results, "src/mysql.ts", "mysql-multiple-statements", 89);
    assert_eq!(
        anchored_count(&results, "src/mysql.ts"),
        4,
        "mysql fixture should cover mysql, mysql2, and mysql2 subpath provenances"
    );
}

#[test]
fn issue_901_safe_literals_do_not_fire() {
    let results = analyze_with_security_sink("security-literal-sinks-901");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "encrypted transports, authenticated cipher modes, safe options, and safe chmod modes must not be flagged"
    );
    assert!(
        !anchored_on(&results, "src/no-provenance.ts"),
        "same-named local helpers without package or fs provenance must not fire"
    );
}

#[test]
fn issue_895_tls_validation_disabled_forms_fire() {
    let results = analyze_with_security_sink("security-tls-validation-disabled-895");
    assert_candidate(
        &results,
        "src/https-request.ts",
        "tls-validation-disabled",
        295,
    );
    assert_candidate(
        &results,
        "src/https-agent.ts",
        "tls-validation-disabled",
        295,
    );
    assert_candidate(
        &results,
        "src/tls-connect.ts",
        "tls-validation-disabled",
        295,
    );
    assert_candidate(
        &results,
        "src/named-imports.ts",
        "tls-validation-disabled",
        295,
    );
    assert_eq!(
        anchored_count(&results, "src/named-imports.ts"),
        4,
        "named-import fixture should cover named request, named get, namespace get, and named connect"
    );
    assert_candidate(&results, "src/env.ts", "tls-validation-disabled", 295);
}

#[test]
fn issue_895_safe_and_unprovenanced_forms_do_not_fire() {
    let results = analyze_with_security_sink("security-tls-validation-disabled-895");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "TLS validation kept enabled must not be flagged"
    );
    assert!(
        !anchored_on(&results, "src/no-provenance.ts"),
        "same-named local TLS helpers without Node provenance must not fire"
    );
}

// ── llm-call-injection (CWE-1427), taint-gated (E11) ─────────────────────────
// Untrusted request input flowing into an LLM-call prompt is a prompt-injection
// candidate. Every row is `requires_source = true`, so a constant prompt and the
// deliberately-excluded `*.invoke` callee stay quiet.

#[test]
fn llm_call_injection_tainted_prompts_fire() {
    let results = analyze_with_security_sink("security-llm-sink");
    // OpenAI / Anthropic embed the tainted local in a nested
    // `messages: [{ content: x }]` array-of-objects (the canonical chat shape);
    // Google / Vercel pass a bare tainted identifier as the prompt.
    assert_candidate(&results, "src/openai.ts", "llm-call-injection", 1427);
    assert_candidate(&results, "src/anthropic.ts", "llm-call-injection", 1427);
    assert_candidate(&results, "src/google-genai.ts", "llm-call-injection", 1427);
    assert_candidate(&results, "src/vercel-ai.ts", "llm-call-injection", 1427);
    assert_eq!(
        category_count(&results, "llm-call-injection"),
        4,
        "fixture should cover OpenAI, Anthropic, Google GenAI, and Vercel AI SDK taint paths"
    );
}

#[test]
fn llm_call_injection_constant_prompt_does_not_fire() {
    // A hardcoded constant prompt with no untrusted source flowing in must NOT
    // fire (the taint gate keeps it quiet).
    let results = analyze_with_security_sink("security-llm-sink");
    assert!(
        !anchored_on(&results, "src/safe.ts"),
        "a constant-prompt LLM call must not be flagged"
    );
}

#[test]
fn llm_call_injection_langchain_invoke_does_not_fire() {
    // `*.invoke` is deliberately EXCLUDED (too generic a member name), so even
    // with untrusted input flowing in it must not fire.
    let results = analyze_with_security_sink("security-llm-sink");
    assert!(
        !anchored_on(&results, "src/langchain.ts"),
        "the excluded LangChain .invoke callee must not be flagged"
    );
}

// ── catalogue gaps: callee variants of existing categories ───────────────────

const CATALOGUE_GAP_SINKS: [(&str, &str, u32); 36] = [
    ("src/esm-default-exec.ts", "command-injection", 78),
    ("src/esm-namespace-exec.ts", "command-injection", 78),
    ("src/esm-default-vm.ts", "code-injection", 94),
    ("src/fs-promises-member.ts", "path-traversal", 22),
    ("src/cjs-fs-rename-destination.ts", "path-traversal", 22),
    ("src/cjs-fs-promises-temp.ts", "insecure-temp-file", 377),
    (
        "src/cjs-fs-promises-chmod.ts",
        "world-writable-permission",
        732,
    ),
    ("src/cjs-destructured-exec.ts", "command-injection", 78),
    ("src/cjs-module-exec.ts", "command-injection", 78),
    ("src/cjs-destructured-fs.ts", "path-traversal", 22),
    ("src/fs-aliased-import.ts", "path-traversal", 22),
    (
        "src/cjs-destructured-chmod.ts",
        "world-writable-permission",
        732,
    ),
    ("src/exec-file.ts", "command-injection", 78),
    ("src/spawn-request.ts", "command-injection", 78),
    ("src/spawn-shell.ts", "command-injection", 78),
    ("src/spawn-shell-duplicate.js", "command-injection", 78),
    ("src/spawn-options-variable.ts", "command-injection", 78),
    ("src/spawn-shell-args.ts", "command-injection", 78),
    ("src/exec-file-shell-args.ts", "command-injection", 78),
    ("src/exec-file-sync-shell-args.ts", "command-injection", 78),
    ("src/spawn-shell-cmd-args.ts", "command-injection", 78),
    ("src/shelljs.ts", "command-injection", 78),
    ("src/ssti-handlebars.ts", "ssti", 1336),
    ("src/ssti-lodash.ts", "ssti", 1336),
    ("src/ssti-pug-render.ts", "ssti", 1336),
    ("src/ssrf-axios-put.ts", "ssrf", 918),
    ("src/ssrf-axios-call.ts", "ssrf", 918),
    ("src/ssrf-got-get.ts", "ssrf", 918),
    ("src/ssrf-https-get.ts", "ssrf", 918),
    ("src/yaml-load-all.ts", "unsafe-deserialization", 502),
    ("src/xxe-libxmljs.ts", "xxe", 611),
    ("src/jquery-parse-html.ts", "jquery-html", 79),
    ("src/send-download.ts", "route-send-file", 22),
    ("src/fs-named-import.ts", "path-traversal", 22),
    ("src/fs-promises-named.ts", "path-traversal", 22),
    ("src/fs-write-sync.ts", "path-traversal", 22),
];

#[test]
fn catalogue_gap_sinks_fire_once() {
    let results = analyze_with_security_sink("security-sink-catalogue-gaps");
    for (suffix, category, cwe) in CATALOGUE_GAP_SINKS {
        assert_candidate(&results, suffix, category, cwe);
        assert_eq!(
            anchored_count(&results, suffix),
            1,
            "{suffix} should produce exactly one candidate"
        );
    }
}

#[test]
fn one_call_gives_one_candidate_per_category() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let root = tmp.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"moves","main":"index.ts","dependencies":{"express":"4.0.0"}}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join("index.ts"),
        r#"import fs from "node:fs";
import express from "express";

const app = express();
app.post("/suppressed", (req, res) => {
  // fallow-ignore-next-line path-traversal
  fs.rename(req.query.from, req.query.to, () => res.end());
});
app.post("/both", (req, res) => {
  fs.rename(req.query.from, req.query.to, () => res.end());
});
app.post("/second", (req, res) => {
  const temp = String(Date.now());
  fs.rename(temp, req.query.to, () => res.end());
});
app.post("/two-calls", (req, res) => {
  fs.rename(req.query.a, "/srv/a", () => {}); fs.rename(req.query.b, "/srv/b", () => {});
});
"#,
    )
    .expect("write index.ts");
    let config = create_config_with_rules(root.to_path_buf(), |rules| {
        super::common::enable_security_group(rules, "security-sinks");
    });
    let results = crate::run(&config).expect("analysis should succeed");
    let mut moves: Vec<_> = results
        .security_findings
        .iter()
        .filter(|finding| finding.category.as_deref() == Some("path-traversal"))
        .map(|finding| {
            let names_destination = finding.evidence.contains("confirm the destination");
            (
                finding.line,
                finding.col,
                finding.source_backed,
                names_destination,
            )
        })
        .collect();
    moves.sort_unstable();
    assert_eq!(
        moves,
        [
            (10, 2, true, false),
            (14, 2, true, true),
            (17, 2, true, false),
            (17, 46, true, false),
        ]
    );
    // The suppressed call has the same text and takes one ordinal, not one for
    // each argument.
    let after_suppressed = results
        .security_findings
        .iter()
        .find(|finding| finding.line == 10)
        .and_then(|finding| finding.stable_finding_id.as_deref());
    assert!(
        after_suppressed.is_some_and(|id| id.ends_with("~1")),
        "got: {after_suppressed:?}"
    );
}

#[test]
fn catalogue_gap_lookalikes_do_not_fire() {
    let results = analyze_with_security_sink("security-sink-catalogue-gaps");
    for (suffix, reason) in [
        (
            "src/fs-local-helper.ts",
            "a local readFile helper is not the node:fs binding",
        ),
        (
            "src/axios-config-object.ts",
            "an axios() config object is not a URL argument",
        ),
        (
            "src/http-client-local.ts",
            "http.get without the node:http import is not a Node request",
        ),
        (
            "src/shell-local.ts",
            "shell.exec without the shelljs import is not a shell call",
        ),
        (
            "src/fs-literal.ts",
            "a literal file path is not a candidate",
        ),
        (
            "src/axios-config-variable.ts",
            "an axios() config variable is not a URL argument",
        ),
        (
            "src/download-client.ts",
            "a storage client download is not a route file send",
        ),
        (
            "src/exec-file-tooling.ts",
            "execFile of a computed binary without untrusted input is not a candidate",
        ),
        (
            "src/spawn-tooling-bin.ts",
            "spawn of a repository binary without a shell is not a candidate",
        ),
        (
            "src/spawn-tooling-env.ts",
            "spawnSync of a configured CLI path without a shell is not a candidate",
        ),
        (
            "src/spawn-shell-false.ts",
            "spawn with shell: false of a computed binary is not a candidate",
        ),
        (
            "src/spawn-args-no-shell.ts",
            "an untrusted argument without a shell is not a candidate",
        ),
        (
            "src/exec-file-shell-options-only.ts",
            "an options object in the argument position does not reach the shell",
        ),
        (
            "src/exec-local-shadow.ts",
            "a parameter that hides the exec import is not a shell call",
        ),
        (
            "src/exec-namespace-shadow.ts",
            "a parameter that hides the namespace import is not a shell call",
        ),
        (
            "src/fs-build-path.ts",
            "a computed path without untrusted input is not a candidate",
        ),
    ] {
        assert!(!anchored_on(&results, suffix), "{suffix}: {reason}");
    }
}

#[test]
fn open_redirect_same_origin_path_guard_does_not_fire() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert!(
        !anchored_on(&results, "src/same-origin-guard.ts"),
        "a path that a same-origin guard checked must not be flagged"
    );
}

#[test]
fn open_redirect_origin_only_guard_still_fires() {
    let results = analyze_with_security_sink("security-open-redirect");
    assert_candidate(
        &results,
        "src/same-origin-guard-origin-only.ts",
        "open-redirect",
        601,
    );
}

// ── secret-pii-log: identifier and metadata logs (issues #5400, #6310) ──────────────────────

#[test]
fn secret_pii_log_skips_identifier_only_values() {
    let results = analyze_with_security_sink("security-secret-pii-log-identifiers-5400");
    let mut lines: Vec<u32> = results
        .security_findings
        .iter()
        .filter(|finding| finding.category.as_deref() == Some("secret-pii-log"))
        .map(|finding| finding.line)
        .collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        vec![66, 70, 74, 78, 83, 88, 92, 96, 100, 129, 134, 138, 142],
        "only the logs of a non-identifier field or of the whole input fire"
    );
}
