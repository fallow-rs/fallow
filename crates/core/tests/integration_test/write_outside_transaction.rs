//! The `write-outside-transaction` rule on a project: locations, line
//! suppression, test files and the off switch.

use fallow_config::Severity;
use fallow_types::results::AnalysisResults;

use super::common::{create_config, fixture_path};

fn analyze(severity: Severity) -> AnalysisResults {
    let mut config = create_config(fixture_path("write-outside-transaction"));
    config.rules.writes_outside_transaction = severity;
    crate::run(&config).expect("analysis should succeed")
}

#[test]
fn reports_the_production_write_without_a_suppression() {
    let results = analyze(Severity::Warn);
    let [finding] = results.writes_outside_transaction.as_slice() else {
        panic!(
            "one finding expected: {:?}",
            results.writes_outside_transaction
        );
    };
    let write = &finding.write;
    assert!(write.path.ends_with("src/index.ts"));
    assert_eq!((write.line, write.col, write.transaction_line), (8, 10, 6));
    assert_eq!(write.replacement().as_deref(), Some("tx.payment.create"));
    assert!(results.stale_suppressions.is_empty());

    assert!(analyze(Severity::Off).writes_outside_transaction.is_empty());
}
