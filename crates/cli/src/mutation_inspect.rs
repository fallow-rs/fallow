//! Saved report readers for the CLI and its CI renderers.

#[cfg(not(feature = "mutation"))]
pub use fallow_engine::programmatic::mutation_report::*;
#[cfg(feature = "mutation")]
pub use fallow_mutation_runner::mutation_inspect::*;

#[cfg(all(test, feature = "mutation"))]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests {
    use super::*;
    use crate::mutation_authored_saved::AuthoredDocument;
    use fallow_mutation::{MutationOptions, SourceKind, instrument};
    use fallow_output::{MutantStatus, MutationInspectStatus, MutationStaleReason};
    use std::path::Path;

    const SOURCE: &str = "export function add(a: number, b: number) {\n  return a + b;\n}\n";

    #[test]
    #[cfg(unix)]
    fn a_saved_report_link_out_of_the_root_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("report.json");
        std::fs::write(&target, r#"{"kind": "mutation"}"#).unwrap();
        let link = dir.path().join("report.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let error = read_saved_report(dir.path(), &link).err().unwrap();

        assert!(error.message.contains("outside"), "{}", error.message);
    }

    #[test]
    #[cfg(unix)]
    fn a_source_link_out_of_the_root_has_no_current_digest() {
        let mutant = arithmetic_mutant(SOURCE);
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("math.ts");
        std::fs::write(&target, SOURCE).unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("src/math.ts")).unwrap();
        let report = parse_saved_report(&report_json(
            mutant.id.as_str(),
            mutant.span,
            &sha256_hex(SOURCE.as_bytes()),
        ))
        .unwrap();

        let packet = inspect(
            &report,
            mutant.id.as_str(),
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();

        assert_eq!(packet.current_sha256, None);
        assert_eq!(packet.status, MutationInspectStatus::Stale);
        assert!(packet.code.is_none());
    }

    fn arithmetic_mutant(source: &str) -> fallow_mutation::Mutant {
        let instrumented = instrument(
            source,
            "src/math.ts",
            SourceKind::Ts,
            &MutationOptions::default(),
        )
        .unwrap();
        instrumented
            .mutants
            .into_iter()
            .find(|mutant| mutant.original == "+" && mutant.replacement == "-")
            .unwrap()
    }

    fn report_json(id: &str, span: (u32, u32), sha: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "kind": "mutation",
            "id_epoch": fallow_output::MUTATION_ID_EPOCH,
            "schema_version": "1",
            "mutants": [{
                "mutant_id": id, "file": "src/math.ts", "line": 2, "column": 10,
                "span": [span.0, span.1], "operator": "arithmetic-operator",
                "function": "add", "function_line": 1, "rank": 1, "status": "survived",
                "covering_tests": ["test/math.test.ts::b", "test/math.test.ts::a"],
                "static_mutant": true,
                "test_reach": { "reach": "direct", "export_name": "add",
                                "tests": ["test/math.test.ts"] }
            }],
            "files": [{ "path": "src/math.ts", "source_sha256": sha,
                        "static_test_files": ["test/math.test.ts"] }]
        }))
        .unwrap()
    }

    fn project(source: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/math.ts"), source).unwrap();
        dir
    }

    #[test]
    fn a_fresh_file_gives_the_original_and_the_mutated_line() {
        let mutant = arithmetic_mutant(SOURCE);
        let dir = project(SOURCE);
        let path = dir.path().join("report.json");
        std::fs::write(
            &path,
            report_json(
                mutant.id.as_str(),
                mutant.span,
                &sha256_hex(SOURCE.as_bytes()),
            ),
        )
        .unwrap();
        let options = fallow_mutation_runner::MutationReportOptions {
            analysis: fallow_engine::programmatic::AnalysisOptions {
                root: Some(dir.path().to_path_buf()),
                ..Default::default()
            },
            report: Some(path),
            ..Default::default()
        };
        let packet =
            fallow_mutation_runner::inspect_mutation(&options, mutant.id.as_str()).unwrap();
        let batch = fallow_mutation_runner::list_mutation_tasks(
            &options,
            fallow_mutation_runner::WitnessValues::Omit,
        )
        .unwrap();
        assert_eq!(batch.tasks[0].mutant_id, packet.location.mutant_id);
        assert_eq!(batch.id_epoch, packet.id_epoch);
        assert!(packet.replay.is_none());

        assert_eq!(packet.status, MutationInspectStatus::Fresh);
        assert_eq!(packet.stale_reason, None);
        let code = packet.code.unwrap();
        assert_eq!(code.original, "+");
        assert_eq!(code.replacement, "-");
        assert_eq!(code.original_lines, "  return a + b;");
        assert_eq!(code.mutated_lines, "  return a - b;");
        assert_eq!(packet.report_status, Some(MutantStatus::Survived));
        assert_eq!(
            packet.test_reach.as_ref().map(|reach| reach.tests.clone()),
            Some(vec!["test/math.test.ts".to_owned()]),
            "inspect keeps the test reach of the report"
        );
        assert_eq!(
            packet.covering_tests,
            vec![
                "test/math.test.ts::a".to_owned(),
                "test/math.test.ts::b".to_owned()
            ]
        );
        assert_eq!(
            packet.static_test_files,
            vec!["test/math.test.ts".to_owned()]
        );
    }

    #[test]
    fn saved_inspect_preserves_all_killers_and_defaults_legacy_evidence() {
        let mutant = arithmetic_mutant(SOURCE);
        let dir = project(SOURCE);
        let bytes = report_json(
            mutant.id.as_str(),
            mutant.span,
            &sha256_hex(SOURCE.as_bytes()),
        );
        let legacy = parse_saved_report(&bytes).unwrap();
        let old = inspect(
            &legacy,
            mutant.id.as_str(),
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(old.status, MutationInspectStatus::Fresh);
        assert_eq!(old.killing_tests, Vec::<String>::new());
        assert!(!old.kill_matrix_complete);

        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["schema_version"] = serde_json::json!("2");
        value["mutants"][0]["status"] = serde_json::json!("killed");
        value["mutants"][0]["killed_by"] = serde_json::json!("test/math.test.ts::b");
        value["mutants"][0]["killing_tests"] =
            serde_json::json!(["test/math.test.ts::b", "test/math.test.ts::a"]);
        value["mutants"][0]["kill_matrix_complete"] = serde_json::json!(true);
        let report = parse_saved_report(&serde_json::to_vec(&value).unwrap()).unwrap();
        let mut packet = inspect(
            &report,
            mutant.id.as_str(),
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(
            packet.killing_tests,
            ["test/math.test.ts::a", "test/math.test.ts::b"]
        );
        assert!(packet.kill_matrix_complete);
        assert_eq!(packet.killed_by.as_deref(), Some("test/math.test.ts::b"));
        let text = crate::mutation_human::render_inspect(&packet);
        assert!(text.contains("Killing tests (complete matrix)"), "{text}");
        assert!(
            text.contains("  test/math.test.ts::a\n  test/math.test.ts::b"),
            "{text}"
        );
        packet.kill_matrix_complete = false;
        let partial = crate::mutation_human::render_inspect(&packet);
        assert!(
            partial.contains("Observed killing tests (incomplete matrix)"),
            "{partial}"
        );
        packet.kill_matrix_complete = true;
        packet.killing_tests.clear();
        packet.killed_by = None;
        packet.report_status = Some(MutantStatus::Survived);
        let survived = crate::mutation_human::render_inspect(&packet);
        assert!(
            survived.contains("No test killed this mutant."),
            "{survived}"
        );
    }

    #[test]
    fn a_changed_or_missing_file_is_stale_and_shows_no_code() {
        let mutant = arithmetic_mutant(SOURCE);
        let report = parse_saved_report(&report_json(
            mutant.id.as_str(),
            mutant.span,
            &sha256_hex(SOURCE.as_bytes()),
        ))
        .unwrap();

        let changed = project("export function add(a: number, b: number) {\n  return a * b;\n}\n");
        let packet = inspect(
            &report,
            mutant.id.as_str(),
            changed.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(packet.status, MutationInspectStatus::Stale);
        assert_eq!(
            packet.stale_reason,
            Some(MutationStaleReason::SourceChanged)
        );
        assert!(packet.code.is_none());
        assert_ne!(packet.current_sha256, packet.report_sha256);

        let empty = tempfile::tempdir().unwrap();
        let packet = inspect(
            &report,
            mutant.id.as_str(),
            empty.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(packet.stale_reason, Some(MutationStaleReason::FileMissing));
        assert_eq!(packet.current_sha256, None);
    }

    #[test]
    fn an_unknown_mutant_id_with_the_same_digest_is_not_reproduced() {
        let mutant = arithmetic_mutant(SOURCE);
        let dir = project(SOURCE);
        let report = parse_saved_report(&report_json(
            "0000000000000000",
            mutant.span,
            &sha256_hex(SOURCE.as_bytes()),
        ))
        .unwrap();
        let packet = inspect(
            &report,
            "0000000000000000",
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(
            packet.stale_reason,
            Some(MutationStaleReason::MutantNotReproduced)
        );
    }

    #[test]
    fn a_mutant_in_a_vue_script_block_is_reproduced() {
        let source = "<template><p>{{ total }}</p></template>\n<script setup lang=\"ts\">\nconst total = 1 + 2\n</script>\n";
        let mutant = fallow_engine::mutation::instrument_source(
            source,
            "src/Total.vue",
            &MutationOptions::default(),
        )
        .unwrap()
        .unwrap()
        .mutants
        .into_iter()
        .find(|mutant| mutant.original == "+")
        .unwrap();
        let reproduced = reproduce(
            source,
            "src/Total.vue",
            mutant.id.as_str(),
            mutant.span,
            "arithmetic-operator",
        )
        .unwrap();
        assert_eq!(reproduced.replacement, "-");
        assert_eq!(mutant.line, 3);
    }

    #[test]
    fn an_opt_in_mutant_is_reproduced() {
        let source = "export function save(x: number) {\n  write(x);\n}\n";
        let options = MutationOptions {
            operators: vec![fallow_mutation::Operator::BlockStatement],
            ..MutationOptions::default()
        };
        let mutant = fallow_engine::mutation::instrument_source(source, "src/save.ts", &options)
            .unwrap()
            .unwrap()
            .mutants
            .into_iter()
            .next()
            .unwrap();
        let reproduced = reproduce(
            source,
            "src/save.ts",
            mutant.id.as_str(),
            mutant.span,
            "block-statement",
        )
        .unwrap();
        assert_eq!(reproduced.replacement, "");
        assert_eq!(reproduced.original, "\n  write(x);\n");
    }

    #[test]
    fn inspect_rejects_other_documents_unknown_ids_and_escaping_paths() {
        let error = parse_saved_report(br#"{"kind":"health","mutants":[]}"#).unwrap_err();
        assert!(
            error.message.contains("invalid document kind"),
            "{}",
            error.message
        );
        assert!(!error.message.contains("health"), "{}", error.message);

        let report = parse_saved_report(&report_json("m1", (0, 1), "ab")).unwrap();
        let error = inspect(&report, "m2", Path::new("/"), &AuthoredDocument::new()).unwrap_err();
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_UNKNOWN_MUTANT")
        );

        let escaping = parse_saved_report(
            br#"{"mutants":[{"mutant_id":"m1","file":"../etc/passwd","line":1,"column":1,"span":[0,1],"operator":"x"}]}"#,
        )
        .unwrap();
        let error =
            inspect(&escaping, "m1", Path::new("/tmp"), &AuthoredDocument::new()).unwrap_err();
        assert!(
            error.message.contains("not inside the project root"),
            "{}",
            error.message
        );
    }

    #[test]
    fn an_authored_mutant_inspects_by_entry_id_or_mutant_id() {
        let spec = fallow_mutation_runner::AuthoredMutantSpec {
            id: "sub".to_owned(),
            source: "src/math.ts".to_owned(),
            find: "a + b".to_owned(),
            replace: "a - b".to_owned(),
            intent: "add subtracts".to_owned(),
            author: "reviewer".to_owned(),
            source_sha256: None,
        };
        let start = u32::try_from(SOURCE.find("a + b").unwrap()).unwrap();
        let report = parse_saved_report(
            &serde_json::to_vec(&serde_json::json!({
                "kind": "mutation",
                "id_epoch": fallow_output::MUTATION_ID_EPOCH,
                "mutants": [],
                "authored": { "mutants": [{
                    "id": "sub", "author": "reviewer", "intent": "add subtracts",
                    "file": "src/math.ts",
                    "patch_sha256": fallow_mutation_runner::authored_patch_sha256(&spec),
                    "source_sha256": sha256_hex(SOURCE.as_bytes()),
                    "status": "survived",
                    "result": {
                        "mutant_id": "00000000000000ab", "line": 2, "column": 9,
                        "span": [start, start + 5], "function": "add",
                        "covering_tests": ["test/math.test.ts::adds"],
                    },
                }] },
            }))
            .unwrap(),
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/math.ts"), SOURCE).unwrap();
        let document: AuthoredDocument = std::iter::once(("sub".to_owned(), spec)).collect();

        let packet = inspect(&report, "sub", dir.path(), &document).unwrap();
        assert_eq!(packet.status, MutationInspectStatus::Fresh);
        assert_eq!(packet.location.mutant_id, "00000000000000ab");
        assert_eq!(packet.location.operator, "authored");
        assert_eq!(packet.report_status, Some(MutantStatus::Survived));
        assert_eq!(
            packet.code.as_ref().unwrap().mutated_lines,
            "  return a - b;"
        );
        assert_eq!(packet.authored.as_ref().unwrap().intent, "add subtracts");

        let stale = inspect(
            &report,
            "00000000000000ab",
            dir.path(),
            &AuthoredDocument::new(),
        )
        .unwrap();
        assert_eq!(stale.stale_reason, Some(MutationStaleReason::PatchMissing));
        assert_eq!(stale.location.span, (start, start + 5));
        assert!(stale.code.is_none());
        assert_eq!(packet.authored.as_ref().unwrap().mode, None);
    }

    #[test]
    fn an_overlay_authored_mutant_inspects_with_mode_overlay() {
        let source = "export const LIMIT = 3;\n";
        let spec = fallow_mutation_runner::AuthoredMutantSpec {
            id: "limit-raised".to_owned(),
            source: "src/retry.ts".to_owned(),
            find: "export const LIMIT = 3;".to_owned(),
            replace: "export const LIMIT = 4;".to_owned(),
            intent: "the retry admits a fourth attempt".to_owned(),
            author: "reviewer".to_owned(),
            source_sha256: None,
        };
        let report = parse_saved_report(
            &serde_json::to_vec(&serde_json::json!({
                "kind": "mutation",
                "id_epoch": fallow_output::MUTATION_ID_EPOCH,
                "mutants": [],
                "authored": { "mutants": [{
                    "id": "limit-raised",
                    "author": "reviewer",
                    "intent": "the retry admits a fourth attempt",
                    "file": "src/retry.ts",
                    "patch_sha256": fallow_mutation_runner::authored_patch_sha256(&spec),
                    "source_sha256": sha256_hex(source.as_bytes()),
                    "status": "survived",
                    "result": {
                        "mutant_id": "9c1f0a2b7d3e4f56",
                        "line": 1,
                        "column": 0,
                        "span": [0, 23],
                        "mode": "overlay",
                        "covering_tests": ["test/retry.test.ts::retries"],
                    },
                }] },
            }))
            .unwrap(),
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/retry.ts"), source).unwrap();
        let document: AuthoredDocument =
            std::iter::once(("limit-raised".to_owned(), spec)).collect();

        for query in ["limit-raised", "9c1f0a2b7d3e4f56"] {
            let packet = inspect(&report, query, dir.path(), &document).unwrap();
            assert_eq!(packet.status, MutationInspectStatus::Fresh);
            assert_eq!(
                packet.authored.as_ref().unwrap().mode,
                Some(fallow_output::AuthoredMutantMode::Overlay)
            );
            assert_eq!(
                packet.code.as_ref().unwrap().mutated_lines,
                "export const LIMIT = 4;"
            );
            let human = crate::mutation_human::render_inspect(&packet);
            assert!(
                human.contains(
                    "Authored `limit-raised` by reviewer (whole file): the retry admits a fourth attempt"
                ),
                "{human}"
            );
        }
    }
}
