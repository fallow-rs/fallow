//! Check the process exit code and the complete report envelope as well as the plan.

#[path = "parity_cases.rs"]
mod parity_cases;

#[test]
fn shared_v4_migration_cli_reports() {
    parity_cases::check(|root, preserve, expected, name| {
        let mut args = vec![
            "migrate",
            "v4",
            "--format",
            "json",
            "--quiet",
            "--root",
            root.to_str().unwrap(),
        ];
        if preserve {
            args.push("--preserve-v3-defaults");
        }
        let result = crate::common::run_fallow_raw(&args);
        assert_eq!(
            expected["exit"], result.code,
            "{name}: {} {}",
            result.stdout, result.stderr
        );
        let mut actual: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        // The bridge has no such note, so the shared cases leave it out.
        if result.code == 0 {
            let notes = actual["notes"].as_array_mut().unwrap();
            let all = notes.len();
            notes.retain(|note| !note.as_str().unwrap().contains("must use the v4 fields"));
            assert_eq!(all - notes.len(), 1, "{name}: {notes:?}");
        }
        let mut report = expected["output"].clone();
        if !super::EMITS_V4_ENVELOPE {
            let fields = report.as_object_mut().unwrap();
            for key in ["protocol_version", "schema_version", "type_aware"] {
                fields.remove(key);
            }
            if result.code == 0 {
                fields.remove("exit_code");
            }
        }
        assert_eq!(report, actual, "{name}");
    });
}
