//! The `FallowOutput` root branches and the `kind` property of each root
//! envelope definition.

use fallow_output::LEAN_PROFILE_KINDS;
use serde_json::{Map, Value};

/// The root kind of each `FallowOutput` variant, the definitions of its
/// envelope, and the description of its `oneOf` branch.
pub const FALLOW_OUTPUT_VARIANTS: &[(&str, &[&str], &str)] = &[
    (
        "fix",
        &["FixJsonOutput"],
        "`fallow fix --format json`. The preview or the result of an approved plan.",
    ),
    (
        "audit",
        &["AuditOutput"],
        "`fallow audit --format json`. Required `command: \"audit\"` singleton\nplus `verdict` and `summary`.",
    ),
    (
        "explain",
        &["ExplainOutput"],
        "`fallow explain <rule> --format json`. Required `id`, `name`,\n`rationale`, `example`, `example_files`, `example_base_files`, `how_to_fix`,\n`docs`.",
    ),
    (
        "inspect_target",
        &["InspectOutput"],
        "`fallow inspect --format json`. Required `target`, `identity`,\n`evidence`, and `warnings`.",
    ),
    (
        "trace",
        &[
            "ExportTrace",
            "ClassMemberTrace",
            "FileTrace",
            "DependencyTrace",
            "CloneTrace",
            "ImpactClosureTrace",
            "ImportPathTrace",
            "SymbolChainTrace",
            "SemanticSymbolTrace",
        ],
        "Export, member, file, dependency, clone, impact-closure, import-path, or\nsymbol-level trace, including exact TypeScript checker evidence when\nrequested.",
    ),
    (
        "trace-error",
        &["ErrorTrace"],
        "`fallow trace error [FILE|-] --format json`. Required `schema_version`\nsingleton plus `source`, `frames`, `counts`, and `reason`.",
    ),
    (
        "review-envelope",
        &["ReviewEnvelopeOutput"],
        "`fallow --format review-github` / `--format review-gitlab`. Required\n`body`, `comments`, `meta`.",
    ),
    (
        "review-reconcile",
        &["ReviewReconcileOutput"],
        "`fallow ci reconcile-review --format json`. Required `schema`\nsingleton plus `provider`, `comments`, and the various\n`*_fingerprints` arrays.",
    ),
    (
        "coverage-setup",
        &["CoverageSetupOutput"],
        "`fallow coverage setup --json`. Required `schema_version` singleton\nplus `framework_detected`, `members`, `commands`, `snippets`.",
    ),
    (
        "coverage-analyze",
        &["CoverageAnalyzeOutput"],
        "`fallow coverage analyze --format json`. Required current\n`schema_version: 1` plus `version`, `elapsed_ms`, `runtime_coverage`.",
    ),
    (
        "project-info",
        &["ProjectInfoOutput"],
        "`fallow project info --format json`. Includes the selected project sections.",
    ),
    (
        "list-boundaries",
        &["ListBoundariesOutput"],
        "`fallow project boundaries --format json`. Required `boundaries`\nsub-object.",
    ),
    (
        "list-workspaces",
        &["WorkspacesOutput"],
        "`fallow project workspaces --format json`. Required `workspace_count`,\n`workspaces`, and `workspace_diagnostics`.",
    ),
    (
        "health",
        &["HealthOutput"],
        "`fallow health --format json`.",
    ),
    (
        "duplication",
        &["DuplicationOutput"],
        "`fallow duplication --format json`.",
    ),
    (
        "dead-code-grouped",
        &["CheckGroupedOutput"],
        "`fallow dead-code --format json --group-by <mode>`. Full reports include `groups`. A summary omits them.",
    ),
    (
        "architecture-grouped",
        &["ArchitectureGroupedOutput"],
        "`fallow architecture --format json --group-by <mode>`. Each group lists its architecture findings.",
    ),
    (
        "impact",
        &[
            "ImpactReport",
            "SemanticSymbolImpact",
            "ImpactMutationOutput",
        ],
        "Project-wide change impact, exact TypeScript symbol impact, or an Impact mutation result.",
    ),
    (
        "impact-cross-repo",
        &["CrossRepoImpactReport"],
        "`fallow project impact --all --format json`. Required `project_count`,\n`tracked_count`, `unreadable_count`, `totals`, `projects`; each `projects[]`\nentry embeds a per-project `report`. Independently versioned via\n`CrossRepoImpactSchemaVersion`.",
    ),
    (
        "security",
        &["SecurityOutput", "SecuritySummaryOutput"],
        "`fallow security --format json`. Full mode requires `findings`,\n`unresolved_edge_files`, and `unresolved_callee_sites`; summary mode requires\n`summary` and omits per-finding arrays.",
    ),
    (
        "security-survivors",
        &["SecuritySurvivorsOutput"],
        "`fallow security survivors --format json`. Required `survivors` and\n`needs_human_review`, keyed by `finding_id`.",
    ),
    (
        "security-blind-spots",
        &["SecurityBlindSpotsOutput"],
        "`fallow security blind-spots --format json`. Required `summary` and\ngrouped unresolved-callee diagnostics.",
    ),
    (
        "dead-code",
        &["CheckOutput"],
        "`fallow dead-code --format json`.\nRequired `total_findings` plus `summary: CheckSummary`.",
    ),
    (
        "architecture",
        &["ArchitectureOutput"],
        "`fallow architecture --format json`. Reports import cycles, boundary violations and rule pack violations.",
    ),
    (
        "combined",
        &["CombinedOutput"],
        "Bare `fallow --format json` (combined dead code, architecture, duplication and health).\nRequired `schema_version`, `version`, and `elapsed_ms`, with optional\n`dead_code`, `architecture`, `duplication` and `health` subreports.",
    ),
    (
        "feature-flags",
        &["FeatureFlagsOutput"],
        "`fallow flags --format json`. A summary keeps `total_flags` and omits `feature_flags`.",
    ),
    (
        "audit-brief",
        &["ReviewBriefWireOutput"],
        "`fallow audit --brief --format json`. Full reports include\n`schema_version`, `version`, `command: \"audit-brief\"`, audit metadata,\n`triage`, and `graph_facts`, with optional analysis subreports. Independently\nversioned via `ReviewBriefSchemaVersion`; always emitted with exit 0.",
    ),
    (
        "decision-surface",
        &["DecisionSurfaceOutput"],
        "`fallow audit --decisions --format json`. Required `schema_version`\nand `decisions`, derived from deterministic review signals.",
    ),
    (
        "review-walkthrough-guide",
        &["WalkthroughGuide"],
        "`fallow audit --walkthrough-guide --format json`. The digest +\nschema the agent fetches: brief + decision surface, review direction, the\ngraph-snapshot pin, and the embedded agent schema. Graph-derived only\n(injection-resistant). Always exit 0.",
    ),
    (
        "review-walkthrough-validation",
        &["WalkthroughValidation"],
        "`fallow audit --walkthrough-file --format json`. Post-validation\nof an agent's judgment JSON against the live graph: `accepted` (anchored,\nframing fenced), `rejected` (unanchored), and a `stale` flag. The verifier\nis the graph, not a second model. Always exit 0.",
    ),
    (
        "suppression-inventory",
        &["SuppressionInventoryOutput"],
        "`fallow project suppressions --format json`. Required `schema_version: 1`\nsingleton plus `summary` and per-file `files` listings. Read-only\nsuppression inventory; always emitted with exit 0.",
    ),
    (
        "doctor",
        &["DoctorOutput"],
        "`fallow doctor --format json`. Deterministic, read-only project readiness checks.",
    ),
    (
        "type-aware-status",
        &["TypeAwareStatusOutput"],
        "`fallow setup type-aware status --format json`. Companion discovery and\nprotocol compatibility without exposing an absolute host path.",
    ),
    (
        "similar-code",
        &["SimilarCodeOutput"],
        "`fallow similar-code --format json`. Independently versioned, local-only\nunverified semantic candidates with reproducible generation provenance and\ntyped completion accounting.",
    ),
    (
        "similar-code-inspect",
        &["SimilarCodeInspectOutput"],
        "`fallow similar-code inspect --format json`. Bounded source-grounded\npacket for one immutable candidate. Read-only and independently versioned.",
    ),
    (
        "similar-code-review",
        &["SimilarCodeReviewOutput"],
        "`fallow similar-code review --format json`. Deterministically joins raw\ncandidates with a separate verdict document without mutating candidate truth.",
    ),
    (
        "similar-code-status",
        &["SimilarCodeStatusOutput"],
        "`fallow similar-code status --format json` and successful setup output.\nLocal-provider and pinned-model readiness.",
    ),
    (
        "similar-code-cache-clear",
        &["SimilarCodeCacheClearOutput"],
        "`fallow similar-code cache clear --format json`. Project-local vector-cache\nclear result.",
    ),
    (
        "mutation",
        &["MutationReport"],
        "`fallow mutation --format json`. Independently versioned mutation testing\nresults: one status per mutant, the score, and the completion status. No\nsource text: the `change` of a mutant uses a fixed token vocabulary.",
    ),
    (
        "mutation-plan",
        &["MutationPlanOutput"],
        "`fallow mutation --plan --format json`. The static mutation plan: ranked\nmutants, prune reasons and file digests. Runs no project code.",
    ),
    (
        "mutation-inspect",
        &["MutationInspectOutput"],
        "`fallow mutation inspect --format json`. One mutant of a saved report against\nthe current file, with a fresh or stale status. Runs no project code.",
    ),
    (
        "mutation-tasks",
        &["MutationTasksOutput"],
        "`fallow mutation tasks --format json`. The open tasks of a saved report as one\nbatch: each `survived` and `no_coverage` mutant with its source lines before\nand after the mutation. Runs no project code.",
    ),
    (
        "mutation-claims",
        &["MutationClaimsOutput"],
        "`fallow mutation claims --format json`. The verdict of each defect claim of a\nclaim document: the runs of its test on the current code, the control and the\nplacebo, and the check of its cited authority. Runs project code.",
    ),
    (
        "mutation-laws",
        &["MutationLawsOutput"],
        "`fallow mutation laws --format json`. The calibration of each law of a law\ndocument and the verdict of each of its cases, with the result of each authored\nmutant that the law must catch. Runs project code.",
    ),
    (
        "mutation-verify-tests",
        &["MutationVerifyTestsOutput"],
        "`fallow mutation verify-tests --format json`. The verdict of each test of the\ntest files that changed against a base ref: its runs on the head code and on\nthe base code with the head test file. Runs project code.",
    ),
];

/// Name the `kind` discriminator in the definition of each root envelope, so
/// that a reader of one definition sees the field that the command prints.
/// The property stays optional: an envelope nested in another envelope, such
/// as the `check` block of bare `fallow`, prints no `kind`.
pub fn add_kind_properties(definitions: &mut Map<String, Value>) -> Result<(), String> {
    for (kind, names, _) in FALLOW_OUTPUT_VARIANTS {
        for name in *names {
            let properties = definitions
                .get_mut(*name)
                .and_then(|schema| schema.get_mut("properties"))
                .and_then(Value::as_object_mut)
                .ok_or_else(|| format!("derived schema has no properties for `{name}`"))?;
            properties.insert(
                "kind".to_string(),
                serde_json::json!({
                    "type": "string",
                    "const": kind,
                    "description": format!(
                        "Output discriminator. The root envelope always has the value `{kind}`. An envelope nested in another envelope has no `kind`."
                    ),
                }),
            );
        }
    }
    Ok(())
}

pub fn fallow_output_variant_schema(kind: &str, definitions: &[&str], description: &str) -> Value {
    let mut discriminator = serde_json::json!({
        "type": "object",
        "properties": { "kind": { "type": "string", "const": kind } },
        "required": ["kind"]
    });
    // A `--lean` document validates against `LeanOutput`, not the full envelope.
    if LEAN_PROFILE_KINDS.contains(&kind) {
        discriminator["not"] = serde_json::json!({ "required": ["profile"] });
    }
    serde_json::json!({
        "description": description,
        "allOf": [fallow_output_payload_schema(definitions), discriminator]
    })
}

/// The required detail field distinguishes a full report from its summary.
/// Combined and audit reports with no sections also satisfy the full schema.
pub const SUMMARY_VARIANTS: &[(&str, &str)] = &[
    ("CombinedOutput", ""),
    ("CheckOutput", "findings"),
    ("ArchitectureOutput", "findings"),
    ("CheckGroupedOutput", "groups"),
    ("ArchitectureGroupedOutput", "groups"),
    ("DuplicationOutput", "findings"),
    ("HealthOutput", "findings"),
    ("FeatureFlagsOutput", "feature_flags"),
    ("AuditOutput", ""),
    ("ReviewBriefWireOutput", "triage"),
];

fn fallow_output_payload_schema(definitions: &[&str]) -> Value {
    if let [name] = definitions
        && SUMMARY_VARIANTS.iter().any(|(full, _)| full == name)
    {
        return serde_json::json!({"oneOf": [
            {"$ref": format!("#/definitions/{name}")},
            {"$ref": format!("#/definitions/{name}Summary")}
        ]});
    }
    if definitions.len() == 1 {
        serde_json::json!({ "$ref": format!("#/definitions/{}", definitions[0]) })
    } else {
        serde_json::json!({
            "oneOf": definitions
                .iter()
                .map(|definition| serde_json::json!({ "$ref": format!("#/definitions/{definition}") }))
                .collect::<Vec<_>>()
        })
    }
}

pub fn fallow_output_kind_list() -> String {
    FALLOW_OUTPUT_VARIANTS
        .iter()
        .map(|(kind, _, _)| format!("`{kind}`"))
        .collect::<Vec<_>>()
        .join(", ")
}
