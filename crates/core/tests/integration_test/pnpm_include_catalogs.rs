use std::fs;
use std::path::Path;

use super::common::{analyze_with_diagnostics, create_config};

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (relative, content) in files {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent directory")).expect("create parent");
        fs::write(path, content).expect("write fixture file");
    }
}

#[test]
fn pnpm_include_delegates_default_and_named_catalogs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_files(
        root,
        &[
            (
                "package.json",
                r#"{"name":"root","private":true,"packageManager":"pnpm@12.30.1"}"#,
            ),
            (
                "pnpm-workspace.yaml",
                concat!(
                    "packages:\n",
                    "  - 'packages/*'\n",
                    "include:\n",
                    "  ./.config/pnpm/catalog.yaml:\n",
                    "    - catalog\n",
                    "    - catalogs\n",
                ),
            ),
            (
                ".config/pnpm/catalog.yaml",
                concat!(
                    "catalog:\n",
                    "  entries:\n",
                    "    react: ^19.0.0\n",
                    "    unused-default: ^1.0.0\n",
                    "catalogs:\n",
                    "  ui:\n",
                    "    lucide-react: ^0.400.0\n",
                    "    unused-ui: ^2.0.0\n",
                ),
            ),
            (
                "packages/app/package.json",
                r#"{"name":"@repo/app","dependencies":{"react":"catalog:","lucide-react":"catalog:ui"}}"#,
            ),
            (
                "packages/app/src/index.ts",
                "import 'react';\nimport 'lucide-react';\n",
            ),
        ],
    );

    let (results, _diagnostics) = analyze_with_diagnostics(create_config(root.to_path_buf()));

    assert!(
        results.unresolved_catalog_references.is_empty(),
        "delegated catalogs must resolve references: {:?}",
        results.unresolved_catalog_references
    );

    let mut unused: Vec<(String, String, String, u32)> = results
        .unused_catalog_entries
        .iter()
        .map(|finding| {
            (
                finding.entry.catalog_name.clone(),
                finding.entry.entry_name.clone(),
                finding.entry.path.to_string_lossy().replace('\\', "/"),
                finding.entry.line,
            )
        })
        .collect();
    unused.sort();
    assert_eq!(
        unused,
        vec![
            (
                "default".to_owned(),
                "unused-default".to_owned(),
                ".config/pnpm/catalog.yaml".to_owned(),
                4,
            ),
            (
                "ui".to_owned(),
                "unused-ui".to_owned(),
                ".config/pnpm/catalog.yaml".to_owned(),
                8,
            ),
        ]
    );
}

#[test]
fn pnpm_include_respects_selector_semantics() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", r#"{"name":"root","private":true}"#),
            (
                "pnpm-workspace.yaml",
                concat!(
                    "packages:\n",
                    "  - 'packages/*'\n",
                    "include:\n",
                    "  ./.config/pnpm/catalog.yaml:\n",
                    "    - catalog.mode\n",
                    "    - catalogs.ui\n",
                ),
            ),
            (
                ".config/pnpm/catalog.yaml",
                concat!(
                    "catalog:\n",
                    "  mode: strict\n",
                    "  entries:\n",
                    "    react: ^19.0.0\n",
                    "catalogs:\n",
                    "  ui:\n",
                    "    lucide-react: ^0.400.0\n",
                    "  other:\n",
                    "    zod: ^3.0.0\n",
                ),
            ),
            (
                "packages/app/package.json",
                r#"{"name":"@repo/app","dependencies":{"react":"catalog:","lucide-react":"catalog:ui","zod":"catalog:other"}}"#,
            ),
            (
                "packages/app/src/index.ts",
                "import 'react';\nimport 'lucide-react';\nimport 'zod';\n",
            ),
        ],
    );

    let (results, _diagnostics) = analyze_with_diagnostics(create_config(root.to_path_buf()));

    let mut unresolved: Vec<(&str, &str)> = results
        .unresolved_catalog_references
        .iter()
        .map(|finding| {
            (
                finding.reference.catalog_name.as_str(),
                finding.reference.entry_name.as_str(),
            )
        })
        .collect();
    unresolved.sort_unstable();
    assert_eq!(
        unresolved,
        vec![("default", "react"), ("other", "zod")],
        "only catalogs.ui was selected; catalog.mode must not expose catalog.entries"
    );
}

#[cfg(unix)]
#[test]
fn pnpm_include_rejects_traversal_absolute_and_symlink_escapes() {
    let outside = tempfile::tempdir().expect("outside tempdir");
    let outside_yaml = outside.path().join("secret.yaml");
    fs::write(&outside_yaml, "catalog:\n  escaped-pkg: ^1.0.0\n").expect("write outside yaml");

    let dir = tempfile::tempdir().expect("project tempdir");
    let root = dir.path();
    let link_path = root.join(".config/pnpm/link.yaml");
    fs::create_dir_all(link_path.parent().expect("parent")).expect("create .config/pnpm");
    std::os::unix::fs::symlink(&outside_yaml, &link_path).expect("create symlink");

    let absolute_yaml = outside_yaml.display();
    let workspace_yaml = format!(
        concat!(
            "packages:\n",
            "  - 'packages/*'\n",
            "include:\n",
            "  ../secret.yaml: [catalog]\n",
            "  {absolute_yaml}: [catalog]\n",
            "  ./.config/pnpm/link.yaml: [catalog]\n",
        ),
        absolute_yaml = absolute_yaml
    );
    write_files(
        root,
        &[
            ("package.json", r#"{"name":"root","private":true}"#),
            ("pnpm-workspace.yaml", &workspace_yaml),
            (
                "packages/app/package.json",
                r#"{"name":"@repo/app","dependencies":{"escaped-pkg":"catalog:"}}"#,
            ),
            ("packages/app/src/index.ts", "import 'escaped-pkg';\n"),
        ],
    );

    let (results, _diagnostics) = analyze_with_diagnostics(create_config(root.to_path_buf()));
    assert_eq!(
        results.unresolved_catalog_references.len(),
        1,
        "outside-root includes must be refused: {:?}",
        results.unresolved_catalog_references
    );
    assert_eq!(
        results.unresolved_catalog_references[0]
            .reference
            .entry_name,
        "escaped-pkg"
    );
}

#[test]
fn pnpm_include_ignores_nested_includes_and_respects_delegated_suppressions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", r#"{"name":"root","private":true}"#),
            (
                "pnpm-workspace.yaml",
                concat!(
                    "packages:\n",
                    "  - 'packages/*'\n",
                    "include:\n",
                    "  ./.config/pnpm/catalog.yaml: [catalog]\n",
                ),
            ),
            (
                ".config/pnpm/catalog.yaml",
                concat!(
                    "include:\n",
                    "  ./nested.yaml: [catalog]\n",
                    "catalog:\n",
                    "  # fallow-ignore-next-line unused-catalog-entry\n",
                    "  suppressed-pkg: ^1.0.0\n",
                ),
            ),
            (
                ".config/pnpm/nested.yaml",
                "catalog:\n  nested-only: ^1.0.0\n",
            ),
            (
                "packages/app/package.json",
                r#"{"name":"@repo/app","dependencies":{"nested-only":"catalog:"}}"#,
            ),
            ("packages/app/src/index.ts", "import 'nested-only';\n"),
        ],
    );

    let (results, _diagnostics) = analyze_with_diagnostics(create_config(root.to_path_buf()));
    assert!(
        results.unused_catalog_entries.is_empty(),
        "suppression inside delegated catalog file must suppress entry: {:?}",
        results.unused_catalog_entries
    );
    assert_eq!(
        results.unresolved_catalog_references.len(),
        1,
        "nested include inside included file must not be followed"
    );
    assert_eq!(
        results.unresolved_catalog_references[0]
            .reference
            .entry_name,
        "nested-only"
    );
}

#[test]
fn pnpm_include_catalogs_and_catalogs_default_cover_default_catalog() {
    for selector in ["[catalogs]", "[catalogs.default]"] {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let workspace_yaml =
            format!("packages:\n  - 'packages/*'\ninclude:\n  ./deps.yaml: {selector}\n");
        write_files(
            root,
            &[
                ("package.json", r#"{"name":"root","private":true}"#),
                ("pnpm-workspace.yaml", &workspace_yaml),
                ("deps.yaml", "catalog:\n  react: ^19.0.0\n"),
                (
                    "packages/app/package.json",
                    r#"{"name":"@repo/app","dependencies":{"react":"catalog:"}}"#,
                ),
                ("packages/app/src/index.ts", "import 'react';\n"),
            ],
        );

        let (results, _diagnostics) = analyze_with_diagnostics(create_config(root.to_path_buf()));
        assert!(
            results.unresolved_catalog_references.is_empty(),
            "selector {selector} must resolve default catalog: {:?}",
            results.unresolved_catalog_references
        );
    }
}

#[test]
fn pnpm_include_scalar_star_resolves_default_and_named_catalogs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", r#"{"name":"root","private":true}"#),
            (
                "pnpm-workspace.yaml",
                "packages:\n  - 'packages/*'\ninclude:\n  ./deps.yaml: '*'\n",
            ),
            (
                "deps.yaml",
                "catalog:\n  react: ^19.0.0\ncatalogs:\n  ui:\n    lucide-react: ^0.400.0\n",
            ),
            (
                "packages/app/package.json",
                r#"{"name":"@repo/app","dependencies":{"react":"catalog:","lucide-react":"catalog:ui"}}"#,
            ),
            (
                "packages/app/src/index.ts",
                "import 'react';\nimport 'lucide-react';\n",
            ),
        ],
    );

    let (results, _diagnostics) = analyze_with_diagnostics(create_config(root.to_path_buf()));
    assert!(
        results.unresolved_catalog_references.is_empty(),
        "scalar '*' must resolve both default and named catalogs: {:?}",
        results.unresolved_catalog_references
    );
}

#[test]
fn pnpm_include_dotted_catalog_name_and_non_selector_catalog_entries() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", r#"{"name":"root","private":true}"#),
            (
                "pnpm-workspace.yaml",
                concat!(
                    "packages:\n",
                    "  - 'packages/*'\n",
                    "include:\n",
                    "  ./deps.yaml:\n",
                    "    - catalog.entries\n",
                    "    - catalogs.ui.react\n",
                ),
            ),
            (
                "deps.yaml",
                concat!(
                    "catalog:\n",
                    "  entries:\n",
                    "    default-pkg: ^1.0.0\n",
                    "catalogs:\n",
                    "  ui:\n",
                    "    react: ^19.0.0\n",
                    "  ui.react:\n",
                    "    lucide-react: ^0.400.0\n",
                ),
            ),
            (
                "packages/app/package.json",
                r#"{"name":"@repo/app","dependencies":{"default-pkg":"catalog:","react":"catalog:ui","lucide-react":"catalog:ui.react"}}"#,
            ),
            (
                "packages/app/src/index.ts",
                "import 'default-pkg';\nimport 'react';\nimport 'lucide-react';\n",
            ),
        ],
    );

    let (results, _diagnostics) = analyze_with_diagnostics(create_config(root.to_path_buf()));
    let mut unresolved: Vec<(&str, &str)> = results
        .unresolved_catalog_references
        .iter()
        .map(|finding| {
            (
                finding.reference.catalog_name.as_str(),
                finding.reference.entry_name.as_str(),
            )
        })
        .collect();
    unresolved.sort_unstable();
    assert_eq!(
        unresolved,
        vec![("default", "default-pkg"), ("ui", "react")],
        "catalog.entries is not a selector and catalogs.ui.react selects only named catalog ui.react"
    );
}

#[test]
fn pnpm_include_overlapping_catalog_owners_report_malformed_diagnostic() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", r#"{"name":"root","private":true}"#),
            (
                "pnpm-workspace.yaml",
                concat!(
                    "packages:\n",
                    "  - 'packages/*'\n",
                    "catalog:\n",
                    "  react: ^18.0.0\n",
                    "include:\n",
                    "  ./deps.yaml: [catalogs]\n",
                ),
            ),
            ("deps.yaml", "catalog:\n  react: ^19.0.0\n"),
            (
                "packages/app/package.json",
                r#"{"name":"@repo/app","dependencies":{"react":"catalog:"}}"#,
            ),
            ("packages/app/src/index.ts", "import 'react';\n"),
        ],
    );

    let (results, diagnostics) = analyze_with_diagnostics(create_config(root.to_path_buf()));
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            fallow_config::WorkspaceDiagnosticKind::MalformedPnpmWorkspaceYaml { error }
                if error.contains("overlapping catalog owner")
        )),
        "overlapping catalog owners must report a malformed-pnpm-workspace-yaml diagnostic: {diagnostics:?}"
    );
    assert!(
        results.unresolved_catalog_references.is_empty(),
        "malformed workspace must degrade without bogus unresolved references"
    );
}

#[cfg(unix)]
#[test]
fn pnpm_include_symlinked_shared_workspace_marks_findings_delegated() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", r#"{"name":"root","private":true}"#),
            (
                "pnpm-workspace.yaml",
                "packages:\n  - 'packages/*'\ninclude:\n  ./shared.yaml: [catalogs]\n",
            ),
            (
                "packages/app/package.json",
                r#"{"name":"@repo/app","dependencies":{"root-only":"catalog:"}}"#,
            ),
            ("packages/app/src/index.ts", "import 'root-only';\n"),
            ("docs/package.json", r#"{"name":"docs","private":true}"#),
            (
                "docs/pnpm-workspace.yaml",
                "packages:\n  - 'site'\ncatalog:\n  root-only: ^1.0.0\n",
            ),
            ("docs/site/package.json", r#"{"name":"@docs/site"}"#),
            ("docs/site/src/index.ts", "export const x = 1;\n"),
        ],
    );
    std::os::unix::fs::symlink(
        root.join("docs/pnpm-workspace.yaml"),
        root.join("shared.yaml"),
    )
    .expect("symlink shared.yaml");

    let (results, _diagnostics) = analyze_with_diagnostics(create_config(root.to_path_buf()));
    let docs_finding = results
        .unused_catalog_entries
        .iter()
        .find(|finding| finding.entry.path == Path::new("docs/pnpm-workspace.yaml"))
        .expect("nested docs project reports unused entry");
    assert!(
        docs_finding.entry.delegated,
        "shared symlink target must be marked delegated"
    );
    let fallow_types::output::FindingAction::Fix(fix) = &docs_finding.actions[0] else {
        panic!("expected primary fix action");
    };
    assert!(
        !fix.auto_fixable,
        "shared symlinked catalog entry must not be auto_fixable"
    );
}
