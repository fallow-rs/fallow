//! Security report fixtures for engine and renderer tests.
use super::*;
use fallow_types::results::SecurityReachability;
use fallow_types::results::{
    SecurityCandidate, SecurityCandidateBoundary, SecurityCandidateSink, SecurityFinding,
    SecurityFindingKind, TraceHop, TraceHopRole,
};

/// Build a finding anchored under `root` with a three-hop client -> secret trace.
pub fn sample_finding(root: &Path) -> SecurityFinding {
    SecurityFinding {
        kind: SecurityFindingKind::ClientServerLeak,
        path: root.join("src/app.tsx"),
        line: 12,
        col: 3,
        evidence: "reaches process.env.SECRET_KEY".to_owned(),
        source_backed: false,
        source_read: None,
        severity: SecuritySeverity::High,
        trace: vec![
            TraceHop::new(
                root.join("src/app.tsx"),
                12,
                3,
                TraceHopRole::ClientBoundary,
            ),
            TraceHop::new(
                root.join("src/lib/util.ts"),
                4,
                0,
                TraceHopRole::Intermediate,
            ),
            TraceHop::new(
                root.join("src/lib/secret.ts"),
                8,
                2,
                TraceHopRole::SecretSource,
            ),
        ],
        actions: vec![],
        category: Some("client-server-leak".to_owned()),
        cwe: None,
        dead_code: None,
        reachability: None,
        finding_id: String::new(),
        stable_finding_id: None,
        stable_group_id: None,
        stable_id_input: None,
        candidate: SecurityCandidate {
            source_kind: None,
            sink: SecurityCandidateSink {
                path: root.join("src/app.tsx"),
                line: 12,
                col: 3,
                ..SecurityCandidateSink::default()
            },
            boundary: SecurityCandidateBoundary {
                client_server: true,
                cross_module: false,
                architecture_zone: None,
            },
            network: None,
        },
        taint_flow: None,
        runtime: None,
        attack_surface: None,
    }
}

/// Build a candidate for a verifier join.
pub fn survivor_candidate_json(
    finding_id: &str,
    path: &str,
    line: u32,
    kind: SecurityFindingKind,
    category: Option<&str>,
) -> serde_json::Value {
    let root = Path::new("/proj/root");
    let mut finding = relativize_finding(sample_finding(root), root);
    finding_id.clone_into(&mut finding.finding_id);
    finding.path = PathBuf::from(path);
    finding.line = line;
    finding.kind = kind;
    finding.category = category.map(str::to_owned);
    finding.candidate.sink.path = PathBuf::from(path);
    finding.candidate.sink.line = line;
    finding.candidate.sink.category = category.map(str::to_owned);
    serde_json::json!(finding)
}

/// Build a tainted finding with optional runtime evidence.
pub fn tainted_with_runtime(root: &Path, state: Option<SecurityRuntimeState>) -> SecurityFinding {
    let mut finding = sample_finding(root);
    finding.kind = SecurityFindingKind::TaintedSink;
    finding.category = Some("dangerous-html".to_owned());
    finding.cwe = Some(79);
    finding.runtime = state.map(|state| SecurityRuntimeContext {
        state,
        function: "render".to_owned(),
        line: 10,
        invocations: Some(123),
        stable_id: Some("fallow:fn:test".to_owned()),
        evidence: Some("production runtime evidence".to_owned()),
    });
    finding
}

/// Add a path from an untrusted source to the finding.
pub fn add_untrusted_source_reachability(finding: &mut SecurityFinding, root: &Path) {
    finding.reachability = Some(SecurityReachability {
        reachable_from_entry: true,
        reachable_from_untrusted_source: true,
        // Cross-module reachability is module-level (issue #1093).
        taint_confidence: Some(TaintConfidence::ModuleLevel),
        untrusted_source_hop_count: Some(1),
        untrusted_source_trace: vec![
            TraceHop::new(
                root.join("src/routes/api.ts"),
                3,
                0,
                TraceHopRole::ModuleSource,
            ),
            TraceHop::new(root.join("src/lib/sink.ts"), 9, 2, TraceHopRole::Sink),
        ],
        blast_radius: 2,
        crosses_boundary: false,
    });
}

/// Project a fixture finding onto paths relative to its project root.
pub fn relative_finding(finding: SecurityFinding, root: &Path) -> SecurityFinding {
    super::relativize_finding(finding, root)
}
