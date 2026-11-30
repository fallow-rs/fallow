//! Integration tests for the `client-server-leak` security candidate rule.
//!
//! Fixture `tests/fixtures/security-client-server-leak/` models a Next.js App
//! Router shape: `"use client"` boundary files, server modules reading
//! `process.env` and `import.meta.env`, public-prefix env reads, a multi-hop
//! barrel chain, a no-directive control, package self-reference exports, and a
//! dynamic-import blind-spot file.

use fallow_config::Severity;
use fallow_core::results::{AnalysisResults, SecurityFindingKind, TraceHopRole};

use super::common::{create_config, create_config_with_rules, fixture_path};

fn analyze_with_security() -> AnalysisResults {
    let root = fixture_path("security-client-server-leak");
    let config = create_config_with_rules(root, |rules| {
        rules.security_client_server_leak = Severity::Warn;
    });
    fallow_core::analyze(&config).expect("analysis should succeed")
}

/// Returns true when any finding is anchored on a file whose path ends with `suffix`.
fn anchored_on(results: &AnalysisResults, suffix: &str) -> bool {
    results.security_findings.iter().any(|f| {
        f.path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with(suffix)
    })
}

/// Count the server-only-import findings anchored on a file whose path ends with
/// `suffix`.
fn server_only_findings_on(results: &AnalysisResults, suffix: &str) -> usize {
    results
        .security_findings
        .iter()
        .filter(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with(suffix)
                && f.category.as_deref() == Some("server-only-import")
        })
        .count()
}

#[test]
fn single_hop_leak_is_reported_with_named_secret() {
    // Criterion 1: a "use client" file importing a process.env-reading module
    // reports a client-server-leak whose evidence names the secret.
    let results = analyze_with_security();
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/client.tsx")
        })
        .expect("client.tsx should be flagged");
    assert!(matches!(
        finding.kind,
        SecurityFindingKind::ClientServerLeak
    ));
    assert!(
        finding.evidence.contains("DATABASE_URL"),
        "evidence should name the secret var: {}",
        finding.evidence
    );
    // Trace ends at the secret source.
    let last = finding.trace.last().expect("trace must have hops");
    assert!(matches!(last.role, TraceHopRole::SecretSource));
    assert!(
        last.path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/server.ts")
    );
}

#[test]
fn no_use_client_directive_is_not_scanned() {
    // Criterion 2: plain.tsx imports the same server module but has no
    // "use client" directive, so it is never flagged.
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/plain.tsx"),
        "a file without \"use client\" must not be flagged"
    );
}

#[test]
fn public_prefix_env_read_is_not_a_secret() {
    // Criterion 3: public-prefix reads are public-by-convention and must not
    // mark a module as a secret source, so public clients are not flagged.
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/public-client.tsx"),
        "a client file reaching only a NEXT_PUBLIC_ read must not be flagged"
    );
    assert!(
        !anchored_on(&results, "src/vite-public-client.tsx"),
        "a client file reaching only a VITE_ read must not be flagged"
    );
}

#[test]
fn multi_hop_leak_through_barrel_lists_every_hop() {
    // Criterion 4: client2 -> barrel -> secret2 is detected and the trace lists
    // every hop in order.
    let results = analyze_with_security();
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/client2.tsx")
        })
        .expect("client2.tsx should be flagged");
    assert!(
        finding.evidence.contains("SESSION_SECRET"),
        "evidence should name the secret: {}",
        finding.evidence
    );
    let hops: Vec<String> = finding
        .trace
        .iter()
        .map(|h| h.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(
        hops.len() >= 3,
        "multi-hop trace should list every hop: {hops:?}"
    );
    assert!(hops[0].ends_with("src/client2.tsx"));
    assert!(hops.iter().any(|h| h.ends_with("src/barrel.ts")));
    assert!(hops.last().unwrap().ends_with("src/secret2.ts"));
    assert!(matches!(
        finding.trace[0].role,
        TraceHopRole::ClientBoundary
    ));
}

#[test]
fn dynamic_import_blind_spot_is_counted_in_band() {
    // Criterion 10: a client file with a dynamic import the BFS cannot follow
    // bumps the in-band unresolved-edge counter rather than being silently
    // treated as clean.
    let results = analyze_with_security();
    assert!(
        results.security_unresolved_edge_files >= 1,
        "dyn-client.tsx's dynamic import should count as an unresolved edge"
    );
}

#[test]
fn direct_secret_read_in_client_file_is_reported() {
    // A "use client" file that itself reads a non-public secret (no import hop)
    // is the most direct leak and is flagged with a single-hop trace.
    let results = analyze_with_security();
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/direct-client.tsx")
        })
        .expect("direct-client.tsx should be flagged");
    assert!(finding.evidence.contains("STRIPE_SECRET_KEY"));
    assert_eq!(finding.trace.len(), 1);
    assert!(matches!(finding.trace[0].role, TraceHopRole::SecretSource));
}

#[test]
fn direct_import_meta_env_secret_read_in_client_file_is_reported() {
    let results = analyze_with_security();
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/vite-direct-client.tsx")
        })
        .expect("vite-direct-client.tsx should be flagged");
    assert!(
        finding
            .evidence
            .contains("import.meta.env.DIRECT_SECRET_KEY")
    );
    assert_eq!(finding.trace.len(), 1);
    assert!(matches!(finding.trace[0].role, TraceHopRole::SecretSource));
}

#[test]
fn transitive_import_meta_env_secret_read_is_reported() {
    let results = analyze_with_security();
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/vite-client.tsx")
        })
        .expect("vite-client.tsx should be flagged");
    assert!(finding.evidence.contains("import.meta.env.SECRET_KEY"));
    let last = finding.trace.last().expect("trace must have hops");
    assert!(matches!(last.role, TraceHopRole::SecretSource));
    assert!(
        last.path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/vite-config.ts")
    );
}

#[test]
fn package_self_reference_import_condition_does_not_visit_server_entry() {
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/conditional-client.tsx"),
        "client import through the package import condition must not report the node entry"
    );
    for finding in &results.security_findings {
        assert!(
            finding.trace.iter().all(|hop| {
                !hop.path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .ends_with("src/export-server.ts")
            }),
            "server-only export entry must not appear in client trace: {:?}",
            finding.trace
        );
    }
}

#[test]
fn file_level_suppression_opts_out() {
    // suppressed-client.tsx leaks but carries a file-level
    // `// fallow-ignore-file security-client-server-leak`, so it is not flagged.
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/suppressed-client.tsx"),
        "a file-level-suppressed client file must not be flagged"
    );
}

#[test]
fn every_finding_carries_a_suppress_action() {
    // Machine-contract: each finding has an actions array with a file-level
    // suppress hint (auto_fixable: false).
    let results = analyze_with_security();
    assert!(!results.security_findings.is_empty());
    for f in &results.security_findings {
        assert!(
            !f.actions.is_empty(),
            "finding must carry actions: {:?}",
            f.path
        );
    }
}

#[test]
fn exactly_twelve_findings_reported() {
    // Genuine secret leaks (category `client-server-leak`): client.tsx (single-hop),
    // client2.tsx (multi-hop), direct-client.tsx (direct read), vite-client.tsx
    // (transitive import.meta.env), vite-direct-client.tsx (direct
    // import.meta.env), and iface-value-client.tsx (value import next to an
    // interface import). Plus SIX server-only-import findings: server-only-client.tsx
    // -> headers-util (next/headers cookies, transitive); direct-fs-client.tsx
    // (direct node:fs); fs-action-client.tsx -> fs-action-mod ("use server"
    // module that imports node:fs);
    // server-only-pkg-client.tsx -> server-only-pkg-mod (server-only package);
    // child-process-client.tsx -> child-process-mod (node:child_process);
    // multi-server-only-client.tsx (direct next/headers and node:child_process).
    // public-client / vite-public-client / plain / dyn-client /
    // conditional-client / suppressed-client / shared-util-client (plain util,
    // no sink) / ssr-false-client (server reached only via next/dynamic ssr:false)
    // / save-button (Server Action import, the sanctioned boundary) /
    // users-client and users-server-only-client (all-action modules stop the
    // cone) / iface-client (value-syntax import of type exports only) /
    // type-only-fs-client (type-only imports of node:fs) must NOT produce
    // findings.
    let results = analyze_with_security();
    assert_eq!(
        results.security_findings.len(),
        12,
        "expected exactly twelve findings (6 secret-leak + 6 server-only-import), got: {:?}",
        results
            .security_findings
            .iter()
            .map(|f| {
                format!(
                    "{} [{}]",
                    f.path.to_string_lossy(),
                    f.category.as_deref().unwrap_or("none")
                )
            })
            .collect::<Vec<_>>()
    );
}

#[test]
fn secret_leak_carries_its_own_category() {
    // Every security finding names a category, so a consumer can group
    // candidates on `category` alone. The secret leak uses its rule name.
    let results = analyze_with_security();
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/client.tsx")
        })
        .expect("client.tsx should be flagged");
    assert_eq!(finding.category.as_deref(), Some("client-server-leak"));
    assert_eq!(
        finding.candidate.sink.category.as_deref(),
        Some("client-server-leak")
    );
    assert!(
        results
            .security_findings
            .iter()
            .all(|f| f.category.is_some()),
        "every finding names a category"
    );
}

#[test]
fn server_only_import_is_a_distinct_category() {
    // Capability A: a "use client" file transitively importing a util that imports
    // `cookies` from `next/headers` reports ONE finding with the server-only-import
    // category, distinct from the secret-leak findings (category `client-server-leak`).
    let results = analyze_with_security();
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/server-only-client.tsx")
        })
        .expect("server-only-client.tsx should be flagged");
    assert!(matches!(
        finding.kind,
        SecurityFindingKind::ClientServerLeak
    ));
    assert_eq!(
        finding.category.as_deref(),
        Some("server-only-import"),
        "server-only sink must carry the distinct category"
    );
    // The candidate sink slot mirrors the top-level category.
    assert_eq!(
        finding.candidate.sink.category.as_deref(),
        Some("server-only-import")
    );
    // Trace ends at the server-only module with the Sink role.
    let last = finding.trace.last().expect("trace must have hops");
    assert!(matches!(last.role, TraceHopRole::Sink));
    assert!(
        last.path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/headers-util.ts"),
        "sink hop should be the next/headers module: {:?}",
        last.path
    );
    assert_eq!(
        finding.candidate.sink.callee.as_deref(),
        Some("next/headers")
    );
    assert!(
        finding.evidence.contains("(it imports next/headers;"),
        "{}",
        finding.evidence
    );
    assert!(matches!(
        finding.trace[0].role,
        TraceHopRole::ClientBoundary
    ));
    assert!(
        finding.evidence.contains("SERVER-ONLY"),
        "evidence should explain the server-only sink: {}",
        finding.evidence
    );
}

#[test]
fn plain_shared_util_is_not_flagged() {
    // Capability A FP guard (load-bearing): a "use client" file importing a plain
    // shared util that reaches no server-only sink and no secret produces NO
    // finding.
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/shared-util-client.tsx"),
        "a client importing a plain util with no server-only sink must not be flagged"
    );
}

#[test]
fn ssr_false_dynamic_import_to_server_is_not_flagged() {
    // Capability A ssr:false guard: a "use client" file reaching a server-only
    // module (node:fs) ONLY through next/dynamic(() => import('./server-mod'),
    // { ssr: false }) produces NO finding. fallow's arrow-wrapped dynamic-import
    // detection DOES resolve next/dynamic to a static graph edge (it credits the
    // default export), so the ssr:false edge IS in the cone and is explicitly
    // excluded by the BFS via the captured ssr:false import span.
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/ssr-false-client.tsx"),
        "a server module reached only via next/dynamic ssr:false must not be flagged"
    );
    // The server-only module itself is not a client boundary, so it is never an
    // anchor either.
    assert!(
        !anchored_on(&results, "src/server-mod.ts"),
        "the server-only module is not a client boundary and must not be an anchor"
    );
}

#[test]
fn direct_server_only_import_in_client_file_is_reported_once() {
    // Fix 1: a "use client" file that DIRECTLY imports node:fs (a server-only
    // package) with no intermediate module produces exactly ONE
    // server-only-import finding with a single self-hop trace. This is the
    // direct-case coverage gap the BFS `current != client_id` guard left open.
    // direct-fs-client ALSO transitively reaches a server-only module
    // (headers-util -> next/headers), so this asserts the dedupe gate: a file
    // that is BOTH a direct AND a transitive sink is flagged exactly once (the
    // direct finding wins and the transitive emit is suppressed).
    let results = analyze_with_security();
    assert_eq!(
        server_only_findings_on(&results, "src/direct-fs-client.tsx"),
        1,
        "direct node:fs client must produce exactly one server-only-import finding"
    );
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/direct-fs-client.tsx")
        })
        .expect("direct-fs-client.tsx should be flagged");
    assert!(matches!(
        finding.kind,
        SecurityFindingKind::ClientServerLeak
    ));
    assert_eq!(finding.category.as_deref(), Some("server-only-import"));
    assert_eq!(
        finding.candidate.sink.category.as_deref(),
        Some("server-only-import")
    );
    // Single self-hop trace: the client file is both the boundary and the sink.
    assert_eq!(finding.trace.len(), 1);
    assert!(matches!(finding.trace[0].role, TraceHopRole::Sink));
    assert!(
        finding.trace[0]
            .path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/direct-fs-client.tsx")
    );
    // The trace hop is the importing file, so the specifier names the module.
    assert_eq!(finding.candidate.sink.callee.as_deref(), Some("node:fs"));
    assert!(
        finding
            .evidence
            .contains("directly imports SERVER-ONLY code: node:fs."),
        "{}",
        finding.evidence
    );
}

#[test]
fn server_action_import_is_not_a_server_only_sink() {
    // Issue #2074: a "use client" file importing a "use server" Server Action
    // module (with no server-only imports) is the framework's sanctioned
    // mutation pattern, NOT a leak. No finding of any category may anchor on
    // the client, and the action module must not appear as a sink anywhere.
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/save-button.tsx"),
        "a client importing a Server Action must not be flagged"
    );
    assert!(
        !results.security_findings.iter().any(|f| {
            f.trace.iter().any(|h| {
                h.path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .ends_with("src/actions/save.ts")
            })
        }),
        "the Server Action module must not appear in any trace"
    );
}

/// Returns true when any finding trace passes through a file whose path ends
/// with `suffix`.
fn traced_through(results: &AnalysisResults, suffix: &str) -> bool {
    results.security_findings.iter().any(|f| {
        f.trace.iter().any(|h| {
            h.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with(suffix)
        })
    })
}

#[test]
fn all_action_module_stops_the_client_cone() {
    // Issue #2941: a "use client" file calls a Server Action whose module
    // imports code that reads a non-public env secret. The bundler replaces
    // the action import with a reference, so the secret read is not a leak.
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/users-client.tsx"),
        "a client that calls all-action Server Actions must not be flagged"
    );
    assert!(
        !traced_through(&results, "src/actions/users.ts"),
        "an all-action module must not appear in any trace"
    );
}

#[test]
fn all_action_module_with_server_only_import_stops_the_client_cone() {
    // Issue #2941: the same shape with `import "server-only"` in the action
    // module. Neither the env-secret nor the server-only-import finding may
    // fire.
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/users-server-only-client.tsx"),
        "a client that calls actions from a server-only guarded module must not be flagged"
    );
    assert!(
        !traced_through(&results, "src/actions/users-server-only.ts"),
        "an all-action module must not appear in any trace"
    );
}

#[test]
fn value_syntax_import_of_type_exports_is_not_a_leak_edge() {
    // Issue #2941: `import { UserShape } from "./iface-mod"` names only an
    // interface and a type alias. The import is erased at build time.
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/iface-client.tsx"),
        "an import of type exports only must not be flagged"
    );
}

#[test]
fn value_import_next_to_type_import_is_still_a_leak_edge() {
    // Issue #2941 control: an import that also names a runtime value stays a
    // leak edge.
    let results = analyze_with_security();
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/iface-value-client.tsx")
        })
        .expect("iface-value-client.tsx should be flagged");
    assert!(
        finding.evidence.contains("USERS_API_KEY"),
        "evidence should name the secret var: {}",
        finding.evidence
    );
}

#[test]
fn use_server_module_importing_node_fs_is_still_a_sink() {
    // Issue #2074 and #2941 control: a "use server" module that ALSO imports
    // node:fs and has a non-action value export is not a Server Action
    // boundary, so its server-only import stays a sink.
    let results = analyze_with_security();
    assert_eq!(
        server_only_findings_on(&results, "src/fs-action-client.tsx"),
        1,
        "a client reaching a \"use server\" module that imports node:fs must report one \
         server-only-import finding"
    );
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/fs-action-client.tsx")
        })
        .expect("fs-action-client.tsx should be flagged");
    let last = finding.trace.last().expect("trace must have hops");
    assert!(matches!(last.role, TraceHopRole::Sink));
    assert!(
        last.path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/fs-action-mod.ts")
    );
    assert!(
        !finding.evidence.contains("use server"),
        "the evidence must not name \"use server\" as a server-only marker: {}",
        finding.evidence
    );
    assert!(
        finding.evidence.contains("non-action export"),
        "the evidence must carry the export-shape triage question for Server Action \
         sinks: {}",
        finding.evidence
    );
}

#[test]
fn server_only_package_import_is_a_server_only_sink() {
    // Fix 5: a "use client" file whose cone reaches a module importing the
    // `server-only` poison package reports a server-only-import finding.
    let results = analyze_with_security();
    assert_eq!(
        server_only_findings_on(&results, "src/server-only-pkg-client.tsx"),
        1,
        "a client reaching a `server-only` importer must report one server-only-import finding"
    );
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/server-only-pkg-client.tsx")
        })
        .expect("server-only-pkg-client.tsx should be flagged");
    let last = finding.trace.last().expect("trace must have hops");
    assert!(matches!(last.role, TraceHopRole::Sink));
    assert!(
        last.path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/server-only-pkg-mod.ts")
    );
    assert_eq!(
        finding.candidate.sink.callee.as_deref(),
        Some("server-only")
    );
}

#[test]
fn child_process_import_is_a_server_only_sink() {
    // Fix 5: a "use client" file whose cone reaches a module importing
    // node:child_process reports a server-only-import finding.
    let results = analyze_with_security();
    assert_eq!(
        server_only_findings_on(&results, "src/child-process-client.tsx"),
        1,
        "a client reaching a node:child_process importer must report one server-only-import finding"
    );
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/child-process-client.tsx")
        })
        .expect("child-process-client.tsx should be flagged");
    let last = finding.trace.last().expect("trace must have hops");
    assert!(matches!(last.role, TraceHopRole::Sink));
    assert!(
        last.path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("src/child-process-mod.ts")
    );
    assert_eq!(
        finding.candidate.sink.callee.as_deref(),
        Some("node:child_process")
    );
}

#[test]
fn server_only_import_is_off_by_default() {
    // Capability A default-off half: with the rule at its default `off`, the
    // server-only sink produces no finding either.
    let root = fixture_path("security-client-server-leak");
    let config = create_config(root);
    assert_eq!(config.rules.security_client_server_leak, Severity::Off);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    assert!(
        !results
            .security_findings
            .iter()
            .any(|f| f.category.as_deref() == Some("server-only-import")),
        "default-off rule must not populate server-only-import findings"
    );
}

#[test]
fn default_off_emits_no_security_findings() {
    // Criterion 5 (core half): with the rule at its default `off`, bare
    // `fallow_core::analyze` (the engine behind bare `fallow` and `audit`)
    // produces zero security findings. The field is also `#[serde(skip)]`, so
    // it never reaches JSON output regardless.
    let root = fixture_path("security-client-server-leak");
    let config = create_config(root);
    assert_eq!(config.rules.security_client_server_leak, Severity::Off);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");
    assert!(
        results.security_findings.is_empty(),
        "default-off rule must not populate security_findings"
    );
    assert_eq!(results.security_unresolved_edge_files, 0);
}

#[test]
fn type_only_import_of_a_server_only_module_is_not_a_sink() {
    // TypeScript removes `import type` and `import { type X }` at build time,
    // so no server-only code reaches the client bundle (issue #5588).
    let results = analyze_with_security();
    assert!(
        !anchored_on(&results, "src/type-only-fs-client.tsx"),
        "a type-only import of node:fs must not be a server-only sink"
    );
}

#[test]
fn callee_is_the_first_value_import_of_a_server_only_module() {
    // The file imports a type from node:fs, then next/headers, then
    // node:child_process. The type-only import is skipped, and the first value
    // import names the module and anchors the trace hop.
    let results = analyze_with_security();
    assert_eq!(
        server_only_findings_on(&results, "src/multi-server-only-client.tsx"),
        1
    );
    let finding = results
        .security_findings
        .iter()
        .find(|f| {
            f.path
                .to_string_lossy()
                .replace('\\', "/")
                .ends_with("src/multi-server-only-client.tsx")
        })
        .expect("multi-server-only-client.tsx should be flagged");
    assert_eq!(
        finding.candidate.sink.callee.as_deref(),
        Some("next/headers")
    );
    assert_eq!(finding.trace.len(), 1);
    assert_eq!((finding.trace[0].line, finding.trace[0].col), (5, 9));
    assert!(
        finding.evidence.contains("SERVER-ONLY code: next/headers."),
        "{}",
        finding.evidence
    );
}
