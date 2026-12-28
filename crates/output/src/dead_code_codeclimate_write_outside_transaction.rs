//! CodeClimate findings for writes that run outside their transaction.

use super::*;

pub(super) fn push_write_outside_transaction_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::WriteOutsideTransactionFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in findings {
        let write = &entry.write;
        let path = cc_path(&write.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/write-outside-transaction",
            &path,
            &write.line.to_string(),
            &write.callee,
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/write-outside-transaction",
                description: &write.message(),
                severity: finding_codeclimate(entry, severity),
                category: "Bug Risk",
                path: &path,
                begin_line: Some(write.line),
                fingerprint: &fp,
            },
        ));
    }
}
