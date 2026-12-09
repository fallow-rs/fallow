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

    let empty_config = ("tsconfig.json", r#"{"compilerOptions":{}}"#);
    let typescript = |version: &'static str| {
        (
            "node_modules/typescript/package.json",
            match version {
                "5" => r#"{"name":"typescript","version":"5.4.2"}"#,
                _ => r#"{"name":"typescript","version":"7.0.2"}"#,
            },
        )
    };
    let loose = analyze_gdp_project(&[empty_config, typescript("5"), source], rule.clone());
    assert_eq!(
        findings(&loose),
        [
            pair("tsconfig.json", "compilerOptions.strictFunctionTypes off"),
            pair("tsconfig.json", "compilerOptions.strictNullChecks off"),
        ]
    );
    // TypeScript 6 and later turn `strict` on when a config leaves it unset.
    let modern = analyze_gdp_project(&[empty_config, typescript("7"), source], rule.clone());
    assert!(
        modern.policy_violations.is_empty(),
        "{:?}",
        modern.policy_violations
    );
    let unknown = analyze_gdp_project(&[empty_config, source], rule.clone());
    assert!(
        unknown.policy_violations.is_empty(),
        "{:?}",
        unknown.policy_violations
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

#[test]
fn tsconfig_soundness_follows_nested_solutions_to_the_owning_config() {
    let rule = serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"],"files":["src/**"]}]);
    let results = analyze_gdp_project(
        &[
            (
                "tsconfig.json",
                r#"{"files":[],"references":[{"path":"./configs/group"},{"path":"./tsconfig.tools.json"}]}"#,
            ),
            (
                "configs/group/tsconfig.json",
                r#"{"files":[],"references":[{"path":"../../tsconfig.app.json"}]}"#,
            ),
            (
                "tsconfig.app.json",
                r#"{"compilerOptions":{"strict":true,"strictNullChecks":false},"include":["src"]}"#,
            ),
            (
                "tsconfig.tools.json",
                r#"{"compilerOptions":{"strict":false},"files":["tools/build.ts"]}"#,
            ),
            ("src/index.ts", "export const value = 1;\n"),
            ("tools/build.ts", "export const build = 1;\n"),
        ],
        rule,
    );
    assert_eq!(
        findings(&results),
        [pair(
            "tsconfig.app.json",
            "compilerOptions.strictNullChecks off"
        )]
    );
}

#[test]
fn tsconfig_finding_uses_the_rule_message() {
    let results = analyze_gdp_project(
        &[
            ("tsconfig.json", r#"{"compilerOptions":{"strict":false}}"#),
            ("src/index.ts", "export const value = 1;\n"),
        ],
        serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"],"message":"custom"}]),
    );
    assert_eq!(results.policy_violations.len(), 2);
    assert!(
        results
            .policy_violations
            .iter()
            .all(|finding| finding.violation.message.as_deref() == Some("custom"))
    );
}

#[test]
fn prover_forwarding_follows_runtime_export_visibility() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/proofs/producer.ts",
                "import { defineProof } from '@gdp-ts/core';\n\
                 const P = defineProof('P');\n\
                 export default P;\n\
                 export const A = defineProof('A');\n",
            ),
            ("src/proofs/other.ts", "export const A = 1;\n"),
            ("src/proofs/api.ts", "export * as api from './producer';\n"),
            (
                "src/shadow.ts",
                "export const A = 123;\nexport * from './proofs/producer';\n",
            ),
            (
                "src/conflict.ts",
                "export * from './proofs/producer';\nexport * from './proofs/other';\n",
            ),
            ("src/namespace.ts", "export { api } from './proofs/api';\n"),
            (
                "src/index.ts",
                "export * from './shadow';\nexport * from './conflict';\nexport * from './namespace';\n",
            ),
        ],
        serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}]),
    );
    assert_eq!(
        findings(&results),
        // A namespace object holds the default export, so `api.default`
        // forwards the prover. `export *` never forwards `default`.
        [
            pair("src/index.ts", "re-exported prover api.A"),
            pair("src/index.ts", "re-exported prover api.default"),
            pair("src/namespace.ts", "re-exported prover api.A"),
            pair("src/namespace.ts", "re-exported prover api.default"),
            pair("src/proofs/producer.ts", "exported prover A"),
            pair("src/proofs/producer.ts", "exported prover default"),
        ]
    );
}

#[test]
fn prover_forwarding_follows_long_renaming_chains() {
    let mut files: Vec<(String, String)> =
        vec![(STRICT_TSCONFIG.0.to_owned(), STRICT_TSCONFIG.1.to_owned())];
    files.push((
        "src/proofs/p0.ts".to_owned(),
        "import { defineProof } from '@gdp-ts/core';\nexport const P0 = defineProof('P');\n"
            .to_owned(),
    ));
    for index in 1..=30 {
        files.push((
            format!("src/proofs/p{index}.ts"),
            format!(
                "export {{ P{} as P{index} }} from './p{}';\n",
                index - 1,
                index - 1
            ),
        ));
    }
    files.push((
        "src/index.ts".to_owned(),
        "export * from './proofs/p30';\n".to_owned(),
    ));
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, source)| (path.as_str(), source.as_str()))
        .collect();
    let results = analyze_gdp_project(
        &borrowed,
        serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}]),
    );
    assert_eq!(
        findings(&results),
        [
            pair("src/index.ts", "re-exported prover P30"),
            pair("src/proofs/p0.ts", "exported prover P0"),
        ]
    );
}

#[test]
fn prover_forwarding_bounds_namespace_cycles() {
    let results = analyze_gdp_project(
        &[
            STRICT_TSCONFIG,
            (
                "src/proofs/p.ts",
                "import { defineProof } from '@gdp-ts/core';\nexport const P = defineProof('P');\n",
            ),
            (
                "src/a.ts",
                "export { P } from './proofs/p';\nexport * as x from './b';\nexport * as y from './b';\nexport * as z from './b';\n",
            ),
            (
                "src/b.ts",
                "export * as x from './a';\nexport * as y from './a';\nexport * as z from './a';\n",
            ),
            ("src/index.ts", "export * from './a';\n"),
        ],
        serde_json::json!([{"id":"trusted-producers","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}]),
    );
    let paths: Vec<String> = results
        .policy_violations
        .iter()
        .filter_map(|finding| {
            finding
                .violation
                .matched
                .strip_prefix("re-exported prover ")
                .map(str::to_owned)
        })
        .collect();
    assert!(paths.contains(&"x.y.P".to_owned()), "{paths:?}");
    assert!(
        paths.iter().all(|path| path.split('.').count() <= 4),
        "{paths:?}"
    );
}
