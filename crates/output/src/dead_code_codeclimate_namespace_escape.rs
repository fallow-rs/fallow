//! CodeClimate findings for namespace escapes.

use super::*;

pub(super) fn push_namespace_escape_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    escapes: &[fallow_types::output_dead_code::NamespaceEscapeFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in escapes {
        let level = finding_codeclimate(entry, severity);
        let escape = &entry.escape;
        let path = cc_path(&escape.path, root);
        let module = cc_path(&escape.module, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/namespace-escape",
            &path,
            &escape.local_name,
            &module,
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/namespace-escape",
                description: &escape.message(&module),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(escape.line),
                fingerprint: &fp,
            },
        ));
    }
}
