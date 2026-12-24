use super::*;
use fallow_types::results::UnusedExport;

#[expect(
    clippy::too_many_arguments,
    reason = "test helper preserves compact fixture setup while production uses ExportFixInput"
)]
fn apply_export_fixes(
    root: &Path,
    exports_by_file: &FxHashMap<PathBuf, Vec<&UnusedExport>>,
    hashes: &CapturedHashes,
    unresolved_import_files: &FxHashSet<PathBuf>,
    plan: &mut FixPlan<'_>,
    output: OutputFormat,
    dry_run: bool,
    fixes: &mut Vec<serde_json::Value>,
) {
    super::apply_export_fixes(&mut ExportFixInput {
        root,
        exports_by_file,
        hashes,
        unresolved_import_files,
        caveats_by_file: &FxHashMap::default(),
        re_exports: &[],
        imports: &[],
        package_imports: &[],
        project_locals: &[],
        plan,
        output,
        dry_run,
        fixes,
    });
}

fn make_export(path: &Path, name: &str, line: u32) -> UnusedExport {
    UnusedExport {
        path: path.to_path_buf(),
        export_name: name.to_string(),
        is_type_only: false,
        line,
        col: 0,
        span_start: 0,
        is_re_export: false,
        deprecated: false,
        deprecated_reason: None,
    }
}

/// Build a captured-hashes map containing the real on-disk hash of
/// each path that the test wants to consider "freshly analyzed".
/// Skipping paths that do not exist on disk keeps the helper compatible
/// with tests that exercise the missing-file path.
fn capture_hashes(paths: &[&Path]) -> CapturedHashes {
    let mut hashes = CapturedHashes::default();
    for path in paths {
        if let Ok(content) = std::fs::read_to_string(path) {
            hashes.insert(
                path.to_path_buf(),
                xxhash_rust::xxh3::xxh3_64(content.as_bytes()),
            );
        }
    }
    hashes
}

/// Run export fix for a single export. Returns (had_error, fixes).
pub(super) fn fix_single(
    root: &Path,
    file: &Path,
    name: &str,
    line: u32,
    dry_run: bool,
) -> (bool, Vec<serde_json::Value>) {
    let format = if dry_run {
        OutputFormat::Json
    } else {
        OutputFormat::Human
    };
    let export = make_export(file, name, line);
    let mut map: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    map.insert(file.to_path_buf(), vec![&export]);
    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[file]);
    apply_export_fixes(
        root,
        &map,
        &hashes,
        &FxHashSet::default(),
        &mut plan,
        format,
        dry_run,
        &mut fixes,
    );
    let had_error = if dry_run {
        false
    } else {
        !plan.commit().failed.is_empty()
    };
    (had_error, fixes)
}

#[test]
fn conflicting_import_removal_reports_the_export_as_kept() {
    let root = Path::new("project");
    let source = root.join("source.ts");
    let importer = root.join("index.ts");
    let read = |path: &Path| {
        Ok(if path == importer {
            b"import { spare } from './source';\n".to_vec()
        } else {
            b"export const spare = 1;\n".to_vec()
        })
    };
    let mut plan = FixPlan::new(
        &read,
        crate::fix_plan::ConfigHost {
            seed: |_| unreachable!(),
            diff: |_, _, _| unreachable!(),
        },
    );
    let hashes = CapturedHashes::default();
    read_source_snapshot(root, &importer, &hashes, &mut plan).unwrap();
    let alias = SourceEdit {
        start: 9,
        end: 14,
        replacement: "spare as local".to_owned(),
    };
    assert_eq!(
        plan.sources_mut().queue(&importer, vec![alias]),
        QueueOutcome::Queued
    );

    let export = make_export(&source, "spare", 1);
    let mut fixes = Vec::new();
    super::apply_export_fixes(&mut ExportFixInput {
        root,
        exports_by_file: &std::iter::once((source.clone(), vec![&export])).collect(),
        hashes: &hashes,
        unresolved_import_files: &FxHashSet::default(),
        caveats_by_file: &FxHashMap::default(),
        re_exports: &[],
        imports: &[NamedImport {
            path: importer.clone(),
            source_path: source,
            imported_name: "spare".to_owned(),
            local_name: "spare".to_owned(),
            target: crate::module_graph::ImportTarget::Value,
        }],
        package_imports: &[],
        project_locals: &[],
        plan: &mut plan,
        output: OutputFormat::Json,
        dry_run: true,
        fixes: &mut fixes,
    });
    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0]["name"], "spare");
    assert_eq!(fixes[0]["skipped"], true);
    assert_eq!(fixes[0]["skip_reason"], "kept_import");
    let files = plan.finish().files;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, importer);
    assert_eq!(
        files[0].after,
        b"import { spare as local } from './source';\n"
    );
}

#[test]
fn export_fixes_follow_path_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let names = ["h", "c", "f", "a", "g", "b", "e", "d"];
    let files: Vec<PathBuf> = names
        .iter()
        .map(|name| {
            let file = root.join(format!("{name}.ts"));
            std::fs::write(&file, "export const value = 1;\n").unwrap();
            file
        })
        .collect();
    let exports: Vec<UnusedExport> = files
        .iter()
        .map(|file| make_export(file, "value", 1))
        .collect();
    let mut map: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    for export in &exports {
        map.insert(export.path.clone(), vec![export]);
    }
    let file_refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    apply_export_fixes(
        root,
        &map,
        &capture_hashes(&file_refs),
        &FxHashSet::default(),
        &mut plan,
        OutputFormat::Json,
        true,
        &mut fixes,
    );

    let paths: Vec<&str> = fixes
        .iter()
        .map(|fix| fix["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        [
            "a.ts", "b.ts", "c.ts", "d.ts", "e.ts", "f.ts", "g.ts", "h.ts"
        ]
    );
}

#[test]
fn dry_run_export_fix_does_not_modify_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("src/utils.ts");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let original = "export function foo() {}\nexport function bar() {}\n";
    std::fs::write(&file, original).unwrap();

    let (_, fixes) = fix_single(root, &file, "foo", 1, true);

    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0]["type"], "remove_export");
    assert_eq!(fixes[0]["name"], "foo");
    assert!(fixes[0].get("applied").is_none());
}

#[test]
fn actual_export_fix_removes_export_keyword() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("utils.ts");
    std::fs::write(&file, "export function foo() {}\nexport const bar = 1;\n").unwrap();

    let (had_error, fixes) = fix_single(root, &file, "foo", 1, false);

    assert!(!had_error);
    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "function foo() {}\nexport const bar = 1;\n");
    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0]["applied"], true);
}

#[test]
fn export_fix_removes_default_from_function() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("component.ts");
    std::fs::write(&file, "export default function App() {}\n").unwrap();

    let (_, _) = fix_single(root, &file, "default", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "function App() {}\n");
}

#[test]
fn export_fix_removes_default_from_abstract_class() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("base.ts");
    std::fs::write(&file, "export default abstract class Base {}\n").unwrap();

    let (_, _) = fix_single(root, &file, "default", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "abstract class Base {}\n");
}

#[test]
fn export_fix_removes_default_from_async_function() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("handler.ts");
    std::fs::write(&file, "export default async function handler() {}\n").unwrap();

    let (_, _) = fix_single(root, &file, "default", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "async function handler() {}\n");
}

#[test]
fn export_fix_skips_default_expression_export() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("config.ts");
    let original = "export default { key: 'value' };\n";
    std::fs::write(&file, original).unwrap();

    let (_, fixes) = fix_single(root, &file, "default", 1, false);

    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    assert!(fixes.is_empty());
}

#[test]
fn export_fix_preserves_indentation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("mod.ts");
    std::fs::write(&file, "  export const x = 1;\n").unwrap();

    let (_, _) = fix_single(root, &file, "x", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "  const x = 1;\n");
}

#[test]
fn export_fix_preserves_crlf_line_endings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("win.ts");
    std::fs::write(
        &file,
        "export function foo() {}\r\nexport function bar() {}\r\n",
    )
    .unwrap();

    let (_, _) = fix_single(root, &file, "foo", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "function foo() {}\r\nexport function bar() {}\r\n");
}

#[test]
fn export_fix_skips_path_outside_project_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    let outside_file = dir.path().join("outside.ts");
    let original = "export function evil() {}\n";
    std::fs::write(&outside_file, original).unwrap();

    let export = make_export(&outside_file, "evil", 1);
    let mut exports_by_file: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    exports_by_file.insert(outside_file.clone(), vec![&export]);

    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(&root).unwrap();
    let hashes = capture_hashes(&[&outside_file]);
    apply_export_fixes(
        &root,
        &exports_by_file,
        &hashes,
        &FxHashSet::default(),
        &mut plan,
        OutputFormat::Human,
        false,
        &mut fixes,
    );
    let _ = plan.commit();

    assert_eq!(std::fs::read_to_string(&outside_file).unwrap(), original);
    assert!(fixes.is_empty());
}

#[test]
fn export_fix_skips_line_not_starting_with_export() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("tricky.ts");
    let original = "const foo = 'export something';\n";
    std::fs::write(&file, original).unwrap();

    let (_, fixes) = fix_single(root, &file, "foo", 1, false);

    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    assert!(fixes.is_empty());
}

#[test]
fn export_fix_handles_multiple_exports_in_same_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("multi.ts");
    std::fs::write(
        &file,
        "export function a() {}\nexport const b = 1;\nexport class C {}\n",
    )
    .unwrap();

    let e1 = make_export(&file, "a", 1);
    let e2 = make_export(&file, "C", 3);
    let mut exports_by_file: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    exports_by_file.insert(file.clone(), vec![&e1, &e2]);

    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&file]);
    apply_export_fixes(
        root,
        &exports_by_file,
        &hashes,
        &FxHashSet::default(),
        &mut plan,
        OutputFormat::Human,
        false,
        &mut fixes,
    );
    let _ = plan.commit();

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        content,
        "function a() {}\nexport const b = 1;\nclass C {}\n"
    );
    assert_eq!(fixes.len(), 2);
}

#[test]
fn export_fix_skips_out_of_bounds_line() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("short.ts");
    std::fs::write(&file, "export function a() {}\n").unwrap();

    let (_, fixes) = fix_single(root, &file, "ghost", 999, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "export function a() {}\n");
    assert!(fixes.is_empty());
}

#[test]
fn export_fix_removes_export_from_const() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("constants.ts");
    std::fs::write(&file, "export const MAX = 100;\n").unwrap();

    let (_, _) = fix_single(root, &file, "MAX", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "const MAX = 100;\n");
}

#[test]
fn export_fix_removes_export_from_type_alias() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("types.ts");
    std::fs::write(&file, "export type Foo = string;\n").unwrap();

    let (_, _) = fix_single(root, &file, "Foo", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "type Foo = string;\n");
}

#[test]
fn export_fix_removes_multiline_exported_enum_when_unused_locally() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("enums.ts");
    std::fs::write(
        &file,
        "const before = 1;\nexport enum Status {\n  Active,\n  Inactive,\n}\nconst after = 2;\n",
    )
    .unwrap();

    let (_, fixes) = fix_single(root, &file, "Status", 2, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "const before = 1;\nconst after = 2;\n");
    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0]["type"], "remove_export");
    assert_eq!(fixes[0]["name"], "Status");
    assert_eq!(fixes[0]["applied"], true);
}

#[test]
fn export_fix_only_removes_export_from_enum_when_used_locally() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("enums.ts");
    std::fs::write(
        &file,
        "export enum Status {\n  Active,\n  Inactive,\n}\nconsole.log(Status.Active);\n",
    )
    .unwrap();

    let (_, _) = fix_single(root, &file, "Status", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        content,
        "enum Status {\n  Active,\n  Inactive,\n}\nconsole.log(Status.Active);\n"
    );
}

#[test]
fn export_fix_removes_const_enum_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("enums.ts");
    std::fs::write(&file, "export const enum Status { Active }\n").unwrap();

    let (_, _) = fix_single(root, &file, "Status", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "\n");
}

#[test]
fn export_fix_deletes_export_list_before_enum_without_shift() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("index.ts");
    std::fs::write(
        &file,
        "export { unused } from './unused';\nexport enum Status {\n  Active,\n}\nexport const kept = 1;\n",
    )
    .unwrap();

    let e1 = make_export(&file, "unused", 1);
    let e2 = make_export(&file, "Status", 2);
    let mut exports_by_file: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    exports_by_file.insert(file.clone(), vec![&e1, &e2]);

    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&file]);
    apply_export_fixes(
        root,
        &exports_by_file,
        &hashes,
        &FxHashSet::default(),
        &mut plan,
        OutputFormat::Human,
        false,
        &mut fixes,
    );
    let _ = plan.commit();

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "import './unused';\nexport const kept = 1;\n");
}

#[test]
fn export_fix_deduplicates_same_line() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("dup.ts");
    std::fs::write(&file, "export function foo() {}\n").unwrap();

    let e1 = make_export(&file, "foo", 1);
    let e2 = make_export(&file, "foo", 1); // duplicate line
    let mut exports_by_file: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    exports_by_file.insert(file.clone(), vec![&e1, &e2]);

    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&file]);
    apply_export_fixes(
        root,
        &exports_by_file,
        &hashes,
        &FxHashSet::default(),
        &mut plan,
        OutputFormat::Human,
        false,
        &mut fixes,
    );
    let _ = plan.commit();

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "function foo() {}\n");
    assert_eq!(fixes.len(), 2);
}

#[test]
fn export_fix_line_zero_saturating_sub() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("zero.ts");
    std::fs::write(&file, "export function first() {}\n").unwrap();

    let (_, _) = fix_single(root, &file, "first", 0, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "function first() {}\n");
}

#[test]
fn export_fix_empty_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("empty.ts");
    std::fs::write(&file, "").unwrap();

    let (_, fixes) = fix_single(root, &file, "x", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "");
    assert!(fixes.is_empty());
}

#[test]
fn dry_run_with_human_output_reports_fixes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("mod.ts");
    let original = "export function foo() {}\n";
    std::fs::write(&file, original).unwrap();

    let export = make_export(&file, "foo", 1);
    let mut exports_by_file: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    exports_by_file.insert(file.clone(), vec![&export]);

    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&file]);
    apply_export_fixes(
        root,
        &exports_by_file,
        &hashes,
        &FxHashSet::default(),
        &mut plan,
        OutputFormat::Human,
        true,
        &mut fixes,
    );

    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0]["type"], "remove_export");
    assert!(fixes[0].get("applied").is_none());
}

#[test]
fn export_fix_nonexistent_file_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("missing.ts"); // Does not exist

    let (had_error, fixes) = fix_single(root, &file, "foo", 1, false);

    assert!(!had_error);
    assert!(fixes.is_empty());
}

#[test]
fn export_fix_returns_relative_path_in_json() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("src").join("utils.ts");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(&file, "export const x = 1;\n").unwrap();

    let (_, fixes) = fix_single(root, &file, "x", 1, false);

    let path_str = fixes[0]["path"].as_str().unwrap().replace('\\', "/");
    assert_eq!(path_str, "src/utils.ts");
}

/// Windows-only CI produced `src\util.ts` because `push_export_fix_json`
/// rendered the relative path with `.display()`, which emits the
/// platform separator (issue caught in the v3.24.0 release run). This
/// constructs the backslash directly instead of relying on the host
/// OS to produce one, so the assertion pins the invariant on every
/// platform, not only on Windows.
#[test]
fn push_export_fix_json_normalizes_backslash_separators() {
    let relative = Path::new("src\\util.ts");
    let absolute = Path::new("/project/src\\util.ts");
    let fix = ExportFix {
        line_idx: 1,
        export_name: "removable".to_owned(),
        edit: ExportEdit::Keyword { start: 0, line: 1 },
    };

    let mut fixes = Vec::new();
    push_export_fix_json(&mut fixes, relative, absolute, &fix, None);

    let path = fixes[0]["path"].as_str().unwrap();
    assert_eq!(
        path, "src/util.ts",
        "the reported path must use forward slashes on every platform: {path}"
    );
}

#[test]
fn export_fix_removes_specifier_from_export_list() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("index.ts");
    std::fs::write(&file, "export { Foo, Bar, Baz } from \"./mod\";\n").unwrap();

    let (_, _) = fix_single(root, &file, "Bar", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "export { Foo, Baz } from \"./mod\";\n");
}

#[test]
fn export_fix_removes_all_specifiers_deletes_line() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("index.ts");
    std::fs::write(
        &file,
        "export { Foo, Bar } from \"./mod\";\nexport const x = 1;\n",
    )
    .unwrap();

    let e1 = make_export(&file, "Foo", 1);
    let e2 = make_export(&file, "Bar", 1);
    let mut exports_by_file: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    exports_by_file.insert(file.clone(), vec![&e1, &e2]);

    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&file]);
    apply_export_fixes(
        root,
        &exports_by_file,
        &hashes,
        &FxHashSet::default(),
        &mut plan,
        OutputFormat::Human,
        false,
        &mut fixes,
    );
    let _ = plan.commit();

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "import \"./mod\";\nexport const x = 1;\n");
}

#[test]
fn export_fix_handles_export_list_without_from() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("barrel.ts");
    std::fs::write(
        &file,
        "const A = 1;\nconst B = 2;\nconst C = 3;\nexport { A, B, C };\n",
    )
    .unwrap();

    let (_, _) = fix_single(root, &file, "B", 4, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        content,
        "const A = 1;\nconst B = 2;\nconst C = 3;\nexport { A, C };\n"
    );
}

#[test]
fn export_fix_handles_export_type_list() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("types.ts");
    std::fs::write(&file, "export type { Foo, Bar } from \"./types\";\n").unwrap();

    let (_, _) = fix_single(root, &file, "Foo", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "export type { Bar } from \"./types\";\n");
}

/// The analysis reports an aliased specifier by its exported name, so
/// the fixer matches that name and not the local name before `as`.
#[test]
fn export_fix_handles_aliased_specifiers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("index.ts");
    let original = "export { Foo as MyFoo, Bar } from \"./mod\";\n";
    std::fs::write(&file, original).unwrap();

    let (_, fixes) = fix_single(root, &file, "Foo", 1, false);
    assert!(
        fixes.is_empty(),
        "the local name is not an export: {fixes:?}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);

    let (_, _) = fix_single(root, &file, "MyFoo", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(content, "export { Bar } from \"./mod\";\n");
}

#[test]
fn export_fix_single_specifier_list_deletes_line() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("index.ts");
    std::fs::write(
        &file,
        "export { Foo } from \"./foo\";\nexport { Bar } from \"./bar\";\n",
    )
    .unwrap();

    let (_, _) = fix_single(root, &file, "Foo", 1, false);

    let content = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        content,
        "import \"./foo\";\nexport { Bar } from \"./bar\";\n"
    );
}

#[test]
fn is_off_graph_consumer_path_matches_every_listed_dir() {
    for dir in OFF_GRAPH_CONSUMER_DIRS {
        let p = PathBuf::from(format!("src/{dir}/file.ts"));
        assert!(is_off_graph_consumer_path(&p), "{dir} should match");
    }
    assert!(is_off_graph_consumer_path(Path::new(
        "packages/app/e2e/utils/helper.ts"
    )));
    assert!(is_off_graph_consumer_path(Path::new(
        "src/components/__mocks__/api.ts"
    )));
}

#[test]
fn is_off_graph_consumer_path_rejects_normal_and_excluded_dirs() {
    for p in [
        "src/utils.ts",
        "src/components/App.tsx",
        "test/foo.ts",
        "tests/foo.ts",
        "__tests__/foo.ts",
        "src/stories/Button.stories.ts",
        "src/mocks/handlers.ts",
        "src/fixtured/data.ts",
        "src/golden-path/route.ts",
    ] {
        assert!(!is_off_graph_consumer_path(Path::new(p)), "{p} matched");
    }
}

#[test]
fn low_confidence_reason_prefers_off_graph_over_unresolved() {
    let abs = PathBuf::from("/proj/e2e/foo.ts");
    let mut unresolved = FxHashSet::default();
    unresolved.insert(abs.clone());
    assert_eq!(
        low_confidence_skip_reason(Path::new("e2e/foo.ts"), &abs, &unresolved, &[]),
        Some(SkipReason::LowConfidenceOffGraph)
    );
}

#[test]
fn low_confidence_reason_unresolved_when_not_off_graph() {
    let abs = PathBuf::from("/proj/src/foo.ts");
    let mut unresolved = FxHashSet::default();
    unresolved.insert(abs.clone());
    assert_eq!(
        low_confidence_skip_reason(Path::new("src/foo.ts"), &abs, &unresolved, &[]),
        Some(SkipReason::LowConfidenceUnresolvedImports)
    );
}

#[test]
fn low_confidence_reason_none_for_clean_file() {
    let abs = PathBuf::from("/proj/src/foo.ts");
    assert_eq!(
        low_confidence_skip_reason(Path::new("src/foo.ts"), &abs, &FxHashSet::default(), &[]),
        None
    );
}

/// The analysis already recorded that this verdict rests on an import
/// graph it knows is incomplete. Removing the export on that evidence is
/// how `fallow fix` breaks a build with a mutation fallow itself flagged,
/// so the removal is withheld the same way an off-graph export is: the
/// exit code does not move and `fallow dead-code` keeps reporting it.
#[test]
fn a_reachability_caveat_withholds_the_export_removal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let file = root.join("src/lib.ts");
    let original = "export const needed = (): void => {};\n";
    std::fs::write(&file, original).unwrap();

    let export = make_export(&file, "needed", 1);
    let mut map: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    map.insert(file.clone(), vec![&export]);
    let mut caveats_by_file: FxHashMap<PathBuf, Vec<ReachabilityCaveat>> = FxHashMap::default();
    caveats_by_file.insert(
        file.clone(),
        vec![ReachabilityCaveat::IncompleteImportGraph],
    );
    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&file]);

    super::apply_export_fixes(&mut ExportFixInput {
        root,
        exports_by_file: &map,
        hashes: &hashes,
        unresolved_import_files: &FxHashSet::default(),
        caveats_by_file: &caveats_by_file,
        re_exports: &[],
        imports: &[],
        package_imports: &[],
        project_locals: &[],
        plan: &mut plan,
        output: OutputFormat::Human,
        dry_run: false,
        fixes: &mut fixes,
    });

    assert!(
        fixes.is_empty(),
        "no removal is planned for a caveated export"
    );
    assert_eq!(plan.skipped().len(), 1);
    assert_eq!(
        plan.skipped()[0].reason,
        SkipReason::LowConfidenceIncompleteAnalysis
    );
    assert_eq!(
        plan.skipped()[0].caveats,
        vec![ReachabilityCaveat::IncompleteImportGraph],
        "the skip carries the marker so a caller can gate on it"
    );
    assert!(
        plan.skipped()[0].reason.is_intentional(),
        "a withheld low-confidence removal must not move the exit code"
    );
    let _ = plan.commit();

    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

/// The withholding has to hold on the preview path too: an agent runs
/// `fix --dry-run` first and must not be told the removal is planned.
#[test]
fn a_reachability_caveat_withholds_the_export_removal_in_dry_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let file = root.join("src/lib.ts");
    let original = "export const needed = (): void => {};\n";
    std::fs::write(&file, original).unwrap();

    let export = make_export(&file, "needed", 1);
    let mut map: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    map.insert(file.clone(), vec![&export]);
    let mut caveats_by_file: FxHashMap<PathBuf, Vec<ReachabilityCaveat>> = FxHashMap::default();
    caveats_by_file.insert(
        file.clone(),
        vec![ReachabilityCaveat::IncompleteFileAnalysis],
    );
    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&file]);

    super::apply_export_fixes(&mut ExportFixInput {
        root,
        exports_by_file: &map,
        hashes: &hashes,
        unresolved_import_files: &FxHashSet::default(),
        caveats_by_file: &caveats_by_file,
        re_exports: &[],
        imports: &[],
        package_imports: &[],
        project_locals: &[],
        plan: &mut plan,
        output: OutputFormat::Json,
        dry_run: true,
        fixes: &mut fixes,
    });

    assert!(fixes.is_empty());
    assert_eq!(
        plan.skipped()[0].reason,
        SkipReason::LowConfidenceIncompleteAnalysis
    );
}

/// A clean finding still auto-fixes: the caveat gate must not become a
/// blanket refusal on every export in a project that has one broken file.
#[test]
fn an_uncaveated_export_is_still_removed_in_an_incomplete_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let clean = root.join("src/clean.ts");
    std::fs::write(&clean, "export const gone = (): void => {};\n").unwrap();
    let caveated = root.join("src/caveated.ts");

    let export = make_export(&clean, "gone", 1);
    let mut map: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    map.insert(clean.clone(), vec![&export]);
    let mut caveats_by_file: FxHashMap<PathBuf, Vec<ReachabilityCaveat>> = FxHashMap::default();
    caveats_by_file.insert(caveated, vec![ReachabilityCaveat::IncompleteImportGraph]);
    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&clean]);

    super::apply_export_fixes(&mut ExportFixInput {
        root,
        exports_by_file: &map,
        hashes: &hashes,
        unresolved_import_files: &FxHashSet::default(),
        caveats_by_file: &caveats_by_file,
        re_exports: &[],
        imports: &[],
        package_imports: &[],
        project_locals: &[],
        plan: &mut plan,
        output: OutputFormat::Human,
        dry_run: false,
        fixes: &mut fixes,
    });

    assert!(plan.skipped().is_empty());
    let _ = plan.commit();
    assert_eq!(
        std::fs::read_to_string(&clean).unwrap(),
        "const gone = (): void => {};\n"
    );
}

#[test]
fn off_graph_file_export_removal_is_withheld() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("e2e")).unwrap();
    let file = root.join("e2e/utils.ts");
    let original = "export function helper() {}\n";
    std::fs::write(&file, original).unwrap();

    let export = make_export(&file, "helper", 1);
    let mut map: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    map.insert(file.clone(), vec![&export]);
    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&file]);
    apply_export_fixes(
        root,
        &map,
        &hashes,
        &FxHashSet::default(),
        &mut plan,
        OutputFormat::Human,
        false,
        &mut fixes,
    );

    assert!(fixes.is_empty());
    assert_eq!(plan.skipped().len(), 1);
    assert_eq!(plan.skipped()[0].reason, SkipReason::LowConfidenceOffGraph);
    let _ = plan.commit();

    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

#[test]
fn unresolved_import_file_export_removal_is_withheld() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let file = root.join("src/foo.ts");
    let original = "export function bar() {}\n";
    std::fs::write(&file, original).unwrap();

    let export = make_export(&file, "bar", 1);
    let mut map: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    map.insert(file.clone(), vec![&export]);
    let mut unresolved = FxHashSet::default();
    unresolved.insert(file.clone());
    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&file]);
    apply_export_fixes(
        root,
        &map,
        &hashes,
        &unresolved,
        &mut plan,
        OutputFormat::Human,
        false,
        &mut fixes,
    );

    assert!(fixes.is_empty());
    assert_eq!(plan.skipped().len(), 1);
    assert_eq!(
        plan.skipped()[0].reason,
        SkipReason::LowConfidenceUnresolvedImports
    );
    let _ = plan.commit();

    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
}

#[test]
fn normal_file_still_fixed_alongside_off_graph_skip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("e2e")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let e2e_file = root.join("e2e/utils.ts");
    let src_file = root.join("src/utils.ts");
    std::fs::write(&e2e_file, "export function helper() {}\n").unwrap();
    std::fs::write(&src_file, "export function realDead() {}\n").unwrap();

    let e1 = make_export(&e2e_file, "helper", 1);
    let e2 = make_export(&src_file, "realDead", 1);
    let mut map: FxHashMap<PathBuf, Vec<&UnusedExport>> = FxHashMap::default();
    map.insert(e2e_file.clone(), vec![&e1]);
    map.insert(src_file.clone(), vec![&e2]);
    let mut fixes = Vec::new();
    let mut plan = FixPlan::for_root(root).unwrap();
    let hashes = capture_hashes(&[&e2e_file, &src_file]);
    apply_export_fixes(
        root,
        &map,
        &hashes,
        &FxHashSet::default(),
        &mut plan,
        OutputFormat::Human,
        false,
        &mut fixes,
    );

    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0]["name"], "realDead");
    assert_eq!(plan.skipped().len(), 1);
    assert_eq!(plan.skipped()[0].reason, SkipReason::LowConfidenceOffGraph);
    let _ = plan.commit();

    assert_eq!(
        std::fs::read_to_string(&e2e_file).unwrap(),
        "export function helper() {}\n"
    );
    assert_eq!(
        std::fs::read_to_string(&src_file).unwrap(),
        "function realDead() {}\n"
    );
}
