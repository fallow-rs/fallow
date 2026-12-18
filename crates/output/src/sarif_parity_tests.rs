//! Differential tests for the SARIF and CodeClimate writers.
//!
//! The oracle builds the whole report as a `serde_json::Value` tree: one tree
//! per result, a second pass for unique fingerprints, then the document. The
//! writers must give the same bytes for generated findings.
//!
//! The case count and the seed come from `PROPTEST_CASES` and
//! `PROPTEST_RNG_SEED`. Without `PROPTEST_RNG_SEED` the seed is fixed.

use std::path::Path;

use fallow_config::RulesConfig;
use fallow_types::duplication::{CloneGroup, CloneInstance, DuplicationReport};
use fallow_types::output_dead_code::{EffectiveSeverity, UnusedExportFinding, UnusedFileFinding};
use fallow_types::results::{
    AbsentComponentProp, AbsentComponentPropFinding, AnalysisResults, ConstantParameter,
    ConstantParameterFinding, UnlistedDependency, UnusedExport, UnusedFile,
};
use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use serde_json::{Value, json};

use crate::duplication_output::{TestMetadata, build_duplication_codeclimate};
use crate::{
    CloneGroupSarifGrade, DuplicationSarifInput, HealthReport, SARIF_CATEGORY_DEAD_CODE,
    SARIF_CATEGORY_DUPLICATION, SARIF_CATEGORY_HEALTH, SarifDocument, SarifRuleInput,
    annotate_sarif_results, build_dead_code_codeclimate, build_sarif_rule,
    codeclimate_findings_to_value, dead_code_sarif_document, duplication_run_sarif_document,
    extend_sarif_runs_with_category, health_sarif_document, write_pretty_json,
};

const DEFAULT_SEED: u64 = 0x5a_71f0;
const FILES: &[&str] = &["src/a.ts", "src/[id]/b c.ts", "src/missing.ts"];
const NAMES: &[&str] = &["alpha", "beta", "\u{e9}\u{1f600}", "quote\"\\\n"];

/// The document assembly with a full tree per result and per report.
mod oracle {
    use rustc_hash::FxHashMap;
    use serde_json::{Value, json};

    use crate::{
        GHAS_SARIF_FINGERPRINT_KEY, SARIF_FINDING_ID_KEY, SARIF_FINGERPRINT_KEY, SarifDocument,
        SarifFindingInput, codeclimate_fingerprint_hash,
        sarif::{normalize_sarif_snippet, sarif_utf16_column},
    };

    fn result(input: &SarifFindingInput<'_>) -> Value {
        let mut physical_location = json!({ "artifactLocation": { "uri": input.uri } });
        if let Some((line, byte_col)) = input.region {
            let column = input
                .snippet
                .and_then(|text| sarif_utf16_column(line, text, byte_col.saturating_sub(1)));
            physical_location["region"] = json!({ "startLine": line });
            if let Some(column) =
                column.or_else(|| (!input.omit_unconfirmed_column).then_some(byte_col))
            {
                physical_location["region"]["startColumn"] = json!(column);
            }
        }
        let (line, col) = input.region.map_or_else(Default::default, |(line, col)| {
            (line.to_string(), col.to_string())
        });
        let snippet = input
            .snippet
            .map(normalize_sarif_snippet)
            .filter(|snippet| !snippet.is_empty());
        let fingerprint = input.fingerprint.clone().unwrap_or_else(|| {
            let place = snippet.as_deref().unwrap_or(&line);
            codeclimate_fingerprint_hash(&[input.rule_id, input.uri, place, &col])
        });
        let locations = if input.uri.is_empty() {
            Vec::new()
        } else {
            vec![json!({ "physicalLocation": physical_location })]
        };
        let mut result = json!({
            "ruleId": input.rule_id,
            "level": input.level,
            "message": { "text": input.message },
            "locations": locations,
            "partialFingerprints": {
                SARIF_FINGERPRINT_KEY: fingerprint,
                GHAS_SARIF_FINGERPRINT_KEY: fingerprint
            }
        });
        if let Some(finding_id) = input.finding_id {
            result["partialFingerprints"][SARIF_FINDING_ID_KEY] = json!(finding_id);
        }
        if let Some(properties) = &input.properties {
            result["properties"] = properties.clone();
        }
        if let Some(related) = &input.related_locations {
            result["relatedLocations"] = related
                .iter()
                .map(|entry| {
                    let mut region = json!({ "startLine": entry.start_line });
                    if let Some(column) = entry.start_column {
                        region["startColumn"] = json!(column);
                    }
                    json!({
                        "id": entry.id,
                        "message": { "text": entry.message },
                        "physicalLocation": {
                            "artifactLocation": { "uri": entry.uri },
                            "region": region,
                        },
                    })
                })
                .collect();
        }
        result
    }

    fn separate_repeats(results: &mut [Value]) {
        let mut occurrences: FxHashMap<String, u32> = FxHashMap::default();
        for result in results {
            let fingerprint = result["partialFingerprints"][SARIF_FINGERPRINT_KEY]
                .as_str()
                .expect("fingerprint")
                .to_owned();
            let occurrence = occurrences.entry(fingerprint.clone()).or_insert(0);
            let index = *occurrence;
            *occurrence += 1;
            if index > 0 {
                let unique = codeclimate_fingerprint_hash(&[&fingerprint, &index.to_string()]);
                result["partialFingerprints"][SARIF_FINGERPRINT_KEY] = json!(unique);
                result["partialFingerprints"][GHAS_SARIF_FINGERPRINT_KEY] = json!(unique);
            }
        }
    }

    /// The tree of a document with one run.
    pub(super) fn document(document: &mut SarifDocument<'_>) -> Value {
        let mut results = Vec::new();
        document.for_each_result(&mut |input| results.push(result(&input)));
        separate_repeats(&mut results);
        let mut tree = document.envelope_mut().clone();
        tree["runs"][0]["results"] = Value::Array(results);
        tree
    }
}

/// One generated finding: its kind, file, position and name.
#[derive(Debug, Clone)]
struct Seed {
    kind: u8,
    file: &'static str,
    line: u32,
    col: u32,
    name: &'static str,
    stable_id: bool,
}

fn seeds() -> impl Strategy<Value = Vec<Seed>> {
    let seed = (
        0..7u8,
        prop::sample::select(FILES),
        1..5u32,
        0..12u32,
        prop::sample::select(NAMES),
        any::<bool>(),
    )
        .prop_map(|(kind, file, line, col, name, stable_id)| Seed {
            kind,
            file,
            line,
            col,
            name,
            stable_id,
        });
    prop::collection::vec(seed, 0..24)
}

fn write_sources(root: &Path) {
    for file in &FILES[..2] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
        // Two equal lines give repeated fingerprints. Line 3 has characters of
        // more than one byte. The last line has no line ending.
        std::fs::write(
            path,
            "  export const a = 1;\r\n  export const a = 1;\n/* \u{1f600}\u{e9} */ b;\n\tc",
        )
        .expect("write source");
    }
}

fn dead_code_results(root: &Path, seeds: &[Seed]) -> AnalysisResults {
    let mut results = AnalysisResults {
        cascade_hidden: seeds.len() / 8,
        ..AnalysisResults::default()
    };
    for seed in seeds {
        let path = root.join(seed.file);
        let site = json!({ "path": path, "line": seed.line, "col": seed.col });
        let finding_id = seed
            .stable_id
            .then(|| format!("dc1:rule:{}", seed.line * 100 + seed.col));
        match seed.kind {
            0 => {
                let mut finding = UnusedFileFinding::with_actions(UnusedFile { path });
                finding.finding_id = finding_id;
                results.unused_files.push(finding);
            }
            1 | 2 => {
                let mut finding = UnusedExportFinding::with_actions(UnusedExport {
                    path,
                    export_name: seed.name.to_owned(),
                    is_type_only: false,
                    line: seed.line,
                    col: seed.col,
                    span_start: 0,
                    is_re_export: seed.kind == 2,
                    deprecated: false,
                    deprecated_reason: None,
                });
                finding.finding_id = finding_id;
                finding.effective_severity = seed.stable_id.then_some(EffectiveSeverity::Error);
                results.unused_exports.push(finding);
            }
            3 => {
                let dependency: UnlistedDependency = serde_json::from_value(json!({
                    "package_name": seed.name,
                    "imported_from": [site, site],
                }))
                .expect("unlisted dependency");
                results.unlisted_dependencies.push(
                    fallow_types::output_dead_code::UnlistedDependencyFinding::with_actions(
                        dependency,
                    ),
                );
            }
            4 => {
                let prop: AbsentComponentProp = serde_json::from_value(json!({
                    "path": path,
                    "component_name": "Card",
                    "framework": "react",
                    "prop_name": seed.name,
                    "line": seed.line,
                    "col": seed.col,
                    "has_default": seed.stable_id,
                    "inspected_call_sites": [site],
                    "explanation": "No caller sets it.",
                }))
                .expect("absent prop");
                let mut finding = AbsentComponentPropFinding::with_actions(prop);
                finding.finding_id = finding_id;
                results.absent_component_props.push(finding);
            }
            _ => {
                let sites = if seed.kind == 5 {
                    vec![site]
                } else {
                    Vec::new()
                };
                let parameter: ConstantParameter = serde_json::from_value(json!({
                    "path": path,
                    "function_name": "load",
                    "parameter_name": seed.name,
                    "parameter_index": 0,
                    "line": seed.line,
                    "col": seed.col,
                    "reason": "never-passed",
                    "optional": true,
                    "has_default": false,
                    "condition_reads": 1,
                    "call_site_count": 1,
                    "inspected_call_sites": sites,
                    "explanation": "No call passes it.",
                }))
                .expect("constant parameter");
                let mut finding = ConstantParameterFinding::with_actions(parameter);
                finding.finding_id = finding_id;
                results.constant_parameters.push(finding);
            }
        }
    }
    results
}

fn duplication_report(
    root: &Path,
    seeds: &[Seed],
) -> (DuplicationReport, Vec<CloneGroupSarifGrade>) {
    let mut report = DuplicationReport::default();
    let mut grades = Vec::new();
    for group in seeds.chunks(3) {
        let instances = group
            .iter()
            .map(|seed| CloneInstance {
                file: root.join(seed.file),
                start_line: seed.line as usize,
                end_line: seed.line as usize + 2,
                start_col: seed.col as usize,
                end_col: 1,
                fragment: String::new(),
                is_symlink: false,
                added: None,
            })
            .collect::<Vec<_>>();
        grades.push(CloneGroupSarifGrade {
            introduced: Some(group[0].stable_id),
            added: group
                .iter()
                .map(|seed| (seed.kind > 3).then_some(seed.stable_id))
                .collect(),
            levels: group
                .iter()
                .map(|seed| if seed.stable_id { "error" } else { "note" })
                .collect(),
        });
        report.clone_groups.push(CloneGroup {
            instances,
            token_count: 10,
            line_count: 3,
            similarity: None,
            effective_severity: group[0].stable_id.then_some(EffectiveSeverity::Error),
            ..CloneGroup::default()
        });
    }
    (report, grades)
}

fn health_report(seeds: &[Seed]) -> HealthReport {
    let directories: Vec<Value> = seeds
        .iter()
        .map(|seed| {
            json!({
                "path": "src",
                "anchor_file": seed.file,
                "shown_count": seed.line,
                "shown_files": 1,
                "hidden_count": seed.col,
                "items": [],
                "more_items": 0,
                "actions": [],
            })
        })
        .collect();
    HealthReport {
        shallow_directories: Some(
            serde_json::from_value(json!({
                "min_interface": 1,
                "total": seeds.len(),
                "directories": directories,
            }))
            .expect("shallow directories"),
        ),
        ..HealthReport::default()
    }
}

fn rule(id: &str, short_description: &str, level: &str) -> Value {
    build_sarif_rule(SarifRuleInput {
        id,
        short_description,
        level,
        full_description: None,
        help_uri: Some("https://example.com"),
    })
}

fn written<T: serde::Serialize + ?Sized>(value: &T) -> String {
    let mut bytes = Vec::new();
    write_pretty_json(&mut bytes, value).expect("write report");
    String::from_utf8(bytes).expect("UTF-8 report")
}

fn pretty(tree: &Value) -> String {
    serde_json::to_string_pretty(tree).expect("serialize tree")
}

fn config() -> ProptestConfig {
    let mut config = ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::with_cases(64)
    };
    if matches!(config.rng_seed, RngSeed::Random) {
        config.rng_seed = RngSeed::Fixed(DEFAULT_SEED);
    }
    config
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn sarif_writer_matches_the_tree(seeds in seeds()) {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        write_sources(root);
        let rules = RulesConfig::default();
        let results = dead_code_results(root, &seeds);
        let (clones, grades) = duplication_report(root, &seeds);
        let health = health_report(&seeds);
        let dead_code = || dead_code_sarif_document(&results, root, &rules, &rule);
        let duplication = || duplication_run_sarif_document(DuplicationSarifInput {
            report: &clones,
            root,
            rule_builder: &rule,
            audit: Some(&grades),
        });

        let mut tree = oracle::document(&mut dead_code());
        prop_assert_eq!(written(&dead_code()), pretty(&tree));
        prop_assert_eq!(dead_code().to_value(), tree.clone());

        let mut combined = SarifDocument::without_runs();
        let mut runs = Vec::new();
        combined.append_runs(dead_code(), SARIF_CATEGORY_DEAD_CODE);
        extend_sarif_runs_with_category(&mut runs, &tree, SARIF_CATEGORY_DEAD_CODE);
        if let Some(mut document) = duplication() {
            let tree = oracle::document(&mut document);
            extend_sarif_runs_with_category(&mut runs, &tree, SARIF_CATEGORY_DUPLICATION);
            combined.append_runs(document, SARIF_CATEGORY_DUPLICATION);
        }
        let mut document = health_sarif_document(&health, root, &rule);
        let health_tree = oracle::document(&mut document);
        extend_sarif_runs_with_category(&mut runs, &health_tree, SARIF_CATEGORY_HEALTH);
        combined.append_runs(document, SARIF_CATEGORY_HEALTH);
        let combined_tree = json!({
            "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
            "version": "2.1.0",
            "runs": runs,
        });
        prop_assert_eq!(written(&combined), pretty(&combined_tree));

        let owner = |uri: &str| format!("team:{uri}");
        annotate_sarif_results(&mut tree, "owner", owner);
        prop_assert_eq!(
            written(&dead_code().with_result_property("owner", owner)),
            pretty(&tree)
        );
    }

    #[test]
    fn codeclimate_writer_matches_the_tree(seeds in seeds()) {
        let root = Path::new("/project");
        let results = dead_code_results(root, &seeds);
        let (clones, _) = duplication_report(root, &seeds);
        let mut findings = build_dead_code_codeclimate(&results, root, &RulesConfig::default());
        findings.extend(build_duplication_codeclimate::<TestMetadata>(&clones, root));
        for (finding, seed) in findings.iter_mut().zip(&seeds) {
            finding.owner = seed.stable_id.then(|| seed.name.to_owned());
        }

        prop_assert_eq!(
            written(&findings),
            pretty(&codeclimate_findings_to_value(&findings))
        );
    }
}
