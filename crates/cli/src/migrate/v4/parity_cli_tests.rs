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
        let actual: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        assert_eq!(expected["output"], actual, "{name}");
    });
}
