use fallow_config::{FallowConfig, OutputFormat, WorkspaceDiagnosticKind};

use super::BinScripts;
use super::discover_files_config_candidates_and_diagnostics;

#[test]
fn project_root_inside_node_modules_discovers_own_sources_and_prunes_nested_node_modules() {
    let dir = tempfile::tempdir().unwrap();
    let project_root = dir.path().join("node_modules/my-package");
    std::fs::create_dir_all(project_root.join("src")).unwrap();
    std::fs::create_dir_all(project_root.join("node_modules/dep")).unwrap();
    std::fs::create_dir_all(project_root.join("dist")).unwrap();

    let own_file = project_root.join("src/index.ts");
    let nested_dep = project_root.join("node_modules/dep/index.ts");
    let dist_file = project_root.join("dist/index.js");
    std::fs::write(&own_file, "export const x = 1;\n").unwrap();
    std::fs::write(&nested_dep, "export const dep = 1;\n").unwrap();
    std::fs::write(&dist_file, "export const dist = 1;\n").unwrap();

    let config =
        FallowConfig::default().resolve(project_root, OutputFormat::Json, 1, true, true, None);
    let discovered =
        discover_files_config_candidates_and_diagnostics(&config, &[], &BinScripts::default());

    let paths: Vec<_> = discovered.files.iter().map(|f| f.path.as_path()).collect();
    assert_eq!(paths, vec![own_file.as_path()]);
    assert!(
        discovered.diagnostics.iter().any(|diag| matches!(
            &diag.kind,
            WorkspaceDiagnosticKind::ExcludedByDefaultIgnore { pattern, .. }
                if pattern == "**/dist/**"
        )),
        "dist must not be pruned before default-ignore exclusion accounting: {:?}",
        discovered.diagnostics
    );
}
