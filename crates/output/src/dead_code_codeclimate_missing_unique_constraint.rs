//! CodeClimate findings for missing unique constraints.

use super::*;

pub(super) fn push_missing_unique_constraint_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    creates: &[fallow_types::output_dead_code::MissingUniqueConstraintFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in creates {
        let level = finding_codeclimate(entry, severity);
        let create = &entry.create;
        let path = cc_path(&create.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/missing-unique-constraint",
            &path,
            &create.model,
            &create.fields.join(","),
            &create.null_fields.join(","),
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/missing-unique-constraint",
                description: &create.message(),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(create.line),
                fingerprint: &fp,
            },
        ));
    }
}
