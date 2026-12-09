//! Exported provers and `tsconfig.json` soundness of proof producer rules.

use crate::policy_violations::{analyze_gdp_project, matched_by_file};

/// Each finding as `(project-relative path, matched)`, sorted.
fn findings(results: &fallow_types::results::AnalysisResults) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = results
        .policy_violations
        .iter()
        .map(|finding| {
            let path = finding.violation.path.to_string_lossy().replace('\\', "/");
            let file = path.rsplit_once("/src/").map_or_else(
                || path.rsplit('/').next().unwrap_or_default().to_owned(),
                |(_, rest)| format!("src/{rest}"),
            );
            (file, finding.violation.matched.clone())
        })
        .collect();
    found.sort();
    found
}

const STRICT_TSCONFIG: (&str, &str) = ("tsconfig.json", r#"{"compilerOptions":{"strict":true}}"#);

fn pair(file: &str, matched: &str) -> (String, String) {
    (file.to_owned(), matched.to_owned())
}

#[test]
fn gdp_producer_reports_exported_provers_and_barrel_leaks() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/proofs/forged.ts",
                "import { defineProof } from '@gdp-ts/core';\n\
                 export const Forged = defineProof('Forged');\n\
                 const Private = defineProof('Private');\n\
                 export { Private as Renamed };\n\
                 const Hidden = defineProof('Hidden');\n\
                 export const checkHidden = (ok: boolean) => (ok ? Hidden.prove() : null);\n",
            ),
            (
                "src/proofs/index.ts",
                "export { Forged } from './forged';\n",
            ),
            (
                "src/barrel.ts",
                "export { Forged as Leaked } from './proofs';\n\
                 export * from './proofs/forged';\n\
                 export { checkHidden } from './proofs/forged';\n",
            ),
            (
                "src/index.ts",
                "import { checkHidden } from './barrel';\ncheckHidden(true);\n",
            ),
        ],
        serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}]),
    );
    assert_eq!(
        findings(&results),
        [
            pair("src/barrel.ts", "re-exported prover Forged"),
            pair("src/barrel.ts", "re-exported prover Leaked"),
            pair("src/barrel.ts", "re-exported prover Renamed"),
            pair("src/proofs/forged.ts", "exported prover Forged"),
            pair("src/proofs/forged.ts", "exported prover Renamed"),
        ]
    );
}

#[test]
fn proof_producer_reports_exported_provers_only_when_enabled() {
    let files = [
        STRICT_TSCONFIG,
        (
            "src/brands/user.ts",
            "import { Brand } from 'effect';\nexport const UserId = Brand.nominal('UserId');\n",
        ),
        ("src/index.ts", "export { UserId } from './brands/user';\n"),
    ];
    let rule = |no_exported_provers: Option<bool>| {
        let mut rule = serde_json::json!({
            "id":"brands",
            "kind":"proof-producer",
            "factories":[{"package":"effect","export":"Brand.nominal"}],
            "allowedFiles":["src/brands/**"]
        });
        if let Some(value) = no_exported_provers {
            rule["noExportedProvers"] = value.into();
        }
        serde_json::json!([rule])
    };
    assert!(matched_by_file(&analyze_gdp_project(&files, rule(None))).is_empty());
    assert_eq!(
        matched_by_file(&analyze_gdp_project(&files, rule(Some(true)))),
        [
            pair("src/brands/user.ts", "exported prover UserId"),
            pair("src/index.ts", "re-exported prover UserId"),
        ]
    );
}

#[test]
fn gdp_producer_keeps_exported_provers_quiet_when_disabled_or_suppressed() {
    let files = [
        STRICT_TSCONFIG,
        (
            "src/proofs/forged.ts",
            "import { defineProof } from '@gdp-ts/core';\n\
             // fallow-ignore-next-line policy-violation proof-policy/trusted-producers\n\
             export const Forged = defineProof('Forged');\n",
        ),
        (
            "src/index.ts",
            "import { defineProof } from '@gdp-ts/core';\nexport const Loose = defineProof('Loose');\n",
        ),
    ];
    let results = analyze_gdp_project(
        &files,
        serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}]),
    );
    assert_eq!(
        findings(&results),
        [
            pair("src/index.ts", "@gdp-ts/core.defineProof(\"Loose\")"),
            pair("src/index.ts", "exported prover Loose"),
        ]
    );
    let results = analyze_gdp_project(
        &files,
        serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"],"noExportedProvers":false}]),
    );
    assert_eq!(
        findings(&results),
        [pair("src/index.ts", "@gdp-ts/core.defineProof(\"Loose\")")]
    );
}

#[test]
fn proof_rule_reports_tsconfig_options_that_break_proof_soundness() {
    let rule = serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}]);
    let source = ("src/index.ts", "export const value = 1;\n");

    let weak = analyze_gdp_project(
        &[
            (
                "tsconfig.json",
                "{\n  \"compilerOptions\": {\n    \"strict\": true,\n    \"strictFunctionTypes\": false\n  }\n}\n",
            ),
            source,
        ],
        rule.clone(),
    );
    assert_eq!(
        findings(&weak),
        [pair(
            "tsconfig.json",
            "compilerOptions.strictFunctionTypes off"
        )]
    );
    assert_eq!(weak.policy_violations[0].violation.line, 4);

    let loose = analyze_gdp_project(
        &[("tsconfig.json", r#"{"compilerOptions":{}}"#), source],
        rule.clone(),
    );
    assert_eq!(
        findings(&loose),
        [
            pair("tsconfig.json", "compilerOptions.strictFunctionTypes off"),
            pair("tsconfig.json", "compilerOptions.strictNullChecks off"),
        ]
    );

    let solution = analyze_gdp_project(
        &[
            (
                "tsconfig.json",
                r#"{"files":[],"references":[{"path":"./tsconfig.app.json"}]}"#,
            ),
            (
                "tsconfig.app.json",
                r#"{"extends":"./tsconfig.base.json","compilerOptions":{"strictNullChecks":false}}"#,
            ),
            (
                "tsconfig.base.json",
                r#"{"compilerOptions":{"strict":true}}"#,
            ),
            source,
        ],
        rule.clone(),
    );
    assert_eq!(
        findings(&solution),
        [pair(
            "tsconfig.app.json",
            "compilerOptions.strictNullChecks off"
        )]
    );

    let strict = analyze_gdp_project(&[STRICT_TSCONFIG, source], rule.clone());
    assert!(
        strict.policy_violations.is_empty(),
        "{:?}",
        strict.policy_violations
    );

    let no_config = analyze_gdp_project(&[source], rule);
    assert!(no_config.policy_violations.is_empty());
}

#[test]
fn tsconfig_soundness_follows_rule_scope() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            ("src/index.ts", "export const value = 1;\n"),
            (
                "legacy/tsconfig.json",
                r#"{"compilerOptions":{"strict":false}}"#,
            ),
            ("legacy/old.ts", "export const old = 1;\n"),
        ],
        serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"],"exclude":["legacy/**"]}]),
    );
    assert!(
        results.policy_violations.is_empty(),
        "{:?}",
        results.policy_violations
    );
}
