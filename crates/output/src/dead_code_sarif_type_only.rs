//! SARIF fields of a type-only dependency finding.

use std::path::Path;

use fallow_types::results::TypeOnlyDependency;

use super::{SarifFields, relative_uri};

pub(super) fn sarif_type_only_dep_fields(
    dep: &TypeOnlyDependency,
    root: &Path,
    level: &'static str,
    col: u32,
) -> SarifFields {
    let workspace_context = if dep.declared_and_imported_in.is_empty() {
        String::new()
    } else {
        let workspaces = dep
            .declared_and_imported_in
            .iter()
            .map(|path| relative_uri(path, root))
            .collect::<Vec<_>>()
            .join(", ");
        format!("; declared and imported in other workspaces: {workspaces}")
    };
    let scope = if dep.declared_and_imported_in.is_empty() {
        ""
    } else {
        " through this package.json"
    };
    SarifFields {
        rule_id: "fallow/type-only-dependency",
        level,
        message: format!(
            "Package '{}' is only imported via type-only imports{scope} (consider moving to devDependencies){workspace_context}",
            dep.package_name
        ),
        uri: relative_uri(&dep.path, root),
        region: if dep.line > 0 {
            Some((dep.line, col))
        } else {
            None
        },
        source_path: (dep.line > 0).then(|| dep.path.clone()),
        properties: None,
    }
}
