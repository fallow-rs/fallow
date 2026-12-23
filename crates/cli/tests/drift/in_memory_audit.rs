//! Invariant I16: edit-only in-memory audit base replay agrees with worktree
//! audit.
//!
//! When every changed file is a modified JS/TS source file (no file adds,
//! deletes, renames or manifest edits), CLI `fallow audit` computes the base
//! snapshot in memory without checking out a git worktree
//! (`crates/cli/src/audit_in_memory_base.rs`). `fallow_engine::programmatic::run_audit` and the
//! typed MCP `audit` tool always check out the base commit in a worktree.
//! Driving both paths over rich edit-only mutations therefore acts as a
//! differential oracle between the in-memory delta replay and the full
//! worktree base pass.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use proptest::prelude::*;
use proptest::test_runner::{
    Config, FileFailurePersistence, RngSeed, TestCaseError, TestError, TestRunner,
};

use crate::invariants;
use crate::keys::{COMPLEXITY_KIND, DUPLICATION_KIND, audit_keys};
use crate::model::{ExportSpec, FileSpec, MarkedBlock, Materialized, SELECTED_WORKSPACE};
use crate::surfaces::{api_audit, cli_audit, cli_audit_with_isolated_env, mcp_audit, mcp_bin};
use crate::{MAX_SHRINK_ITERS, Project, REGRESSIONS, case_count, seed, with_typed_server};

const MAX_FILES: usize = 5;
const MAX_EXPORTS: usize = 3;
const MAX_IMPORTS: usize = 3;
const MAX_EDITS: usize = 4;

/// One edit-only mutation on an existing source file. None of these adds,
/// deletes or renames a file, and none touches `package.json`.
#[derive(Debug, Clone)]
enum EditOp {
    /// Append an unused export to a file.
    AppendExport(usize),
    /// Toggle whether `file` imports an export from `target`.
    ToggleImport(usize, usize, usize),
    /// Toggle whether the duplicated block carries an extra statement line.
    GrowDuplicate(usize),
    /// Toggle whether a function has enough branches to cross complexity limits.
    ToggleComplex(usize),
    /// Toggle whether the entry file imports `file`.
    ToggleEntryImport(usize),
}

#[derive(Debug, Clone)]
struct EditOnlyModel {
    workspaces: bool,
    files: Vec<FileSpec>,
    duplicate: Option<(usize, usize)>,
    complex: Option<MarkedBlock>,
    edits: Vec<EditOp>,
}

fn export_strategy() -> impl Strategy<Value = ExportSpec> {
    (any::<bool>(), prop::bool::weighted(0.2)).prop_map(|(is_type, suppressed)| ExportSpec {
        is_type,
        suppressed,
    })
}

fn file_strategy() -> impl Strategy<Value = FileSpec> {
    (
        any::<bool>(),
        prop::bool::weighted(0.65),
        prop::bool::weighted(0.1),
        prop::collection::vec(export_strategy(), 1..=MAX_EXPORTS),
        prop::collection::vec((0..MAX_FILES, 0..MAX_EXPORTS), 0..=MAX_IMPORTS),
    )
        .prop_map(
            |(second_package, entry_imported, suppress_file, exports, imports)| FileSpec {
                second_package,
                entry_imported,
                suppress_file,
                exports,
                imports,
            },
        )
}

fn edit_op_strategy() -> impl Strategy<Value = EditOp> {
    prop_oneof![
        (0..MAX_FILES).prop_map(EditOp::AppendExport),
        (0..MAX_FILES, 0..MAX_FILES, 0..MAX_EXPORTS)
            .prop_map(|(file, target, export)| EditOp::ToggleImport(file, target, export)),
        (0..MAX_FILES).prop_map(EditOp::GrowDuplicate),
        (0..MAX_FILES).prop_map(EditOp::ToggleComplex),
        (0..MAX_FILES).prop_map(EditOp::ToggleEntryImport),
    ]
}

fn edit_only_strategy() -> impl Strategy<Value = EditOnlyModel> {
    (
        prop::bool::weighted(0.25),
        prop::collection::vec(file_strategy(), 2..=MAX_FILES),
        prop::option::weighted(0.6, (0..MAX_FILES, 0..MAX_FILES)),
        prop::option::weighted(
            0.6,
            (0..MAX_FILES, prop::bool::weighted(0.2))
                .prop_map(|(file, suppressed)| MarkedBlock { file, suppressed }),
        ),
        prop::collection::vec(edit_op_strategy(), 1..=MAX_EDITS),
    )
        .prop_map(
            |(workspaces, files, duplicate, complex, edits)| EditOnlyModel {
                workspaces,
                files,
                duplicate,
                complex,
                edits,
            },
        )
}

fallow_types::flag_set! {
    /// Flags for [`EditFileDef`].
    struct EditFileDefFlags {
        ENTRY_IMPORTED,
        SUPPRESS_FILE,
        HAS_DUPLICATE,
        DUPLICATE_EXTRA_LINE,
    }
}

#[derive(Debug, Clone)]
struct EditFileDef {
    id: usize,
    package: usize,
    flags: EditFileDefFlags,
    exports: Vec<ExportSpec>,
    imports: Vec<(usize, usize)>,
    complex_branches: usize,
    appended_exports: usize,
}

#[derive(Debug, Clone)]
struct EditState {
    workspaces: bool,
    files: Vec<EditFileDef>,
}

fn toggle_import(head: &mut EditState, file_idx: usize, target: usize, raw_export: usize) {
    let exports = head.files[target].exports.len();
    if target == file_idx
        || exports == 0
        || head.files[target].package != head.files[file_idx].package
    {
        return;
    }
    let pair = (target, raw_export % exports);
    let imports = &mut head.files[file_idx].imports;
    if let Some(pos) = imports.iter().position(|item| *item == pair) {
        imports.remove(pos);
    } else {
        imports.push(pair);
        imports.sort_unstable();
        imports.dedup();
    }
}

impl EditOnlyModel {
    fn materialize(&self) -> Materialized {
        let base = self.base_state();
        let mut head = base.clone();
        for edit in &self.edits {
            self.apply_edit(&mut head, edit);
        }
        Materialized {
            base: render_edit_state(&base),
            head: render_edit_state(&head),
            renames: Vec::new(),
        }
    }

    fn apply_edit(&self, head: &mut EditState, edit: &EditOp) {
        let count = head.files.len();
        match *edit {
            EditOp::AppendExport(raw) => {
                head.files[raw % count].appended_exports += 1;
            }
            EditOp::ToggleImport(raw_file, raw_target, raw_export) => {
                toggle_import(head, raw_file % count, raw_target % count, raw_export);
            }
            EditOp::GrowDuplicate(raw) => {
                self.grow_duplicate(head, raw);
            }
            EditOp::ToggleComplex(raw) => {
                let file = &mut head.files[raw % count];
                file.complex_branches = if file.complex_branches >= 12 { 2 } else { 12 };
            }
            EditOp::ToggleEntryImport(raw) => {
                let file = &mut head.files[raw % count];
                file.flags = file.flags.with_value(
                    EditFileDefFlags::ENTRY_IMPORTED,
                    !file.flags.contains(EditFileDefFlags::ENTRY_IMPORTED),
                );
            }
        }
    }

    fn grow_duplicate(&self, head: &mut EditState, raw: usize) {
        let Some((first, second)) = self.duplicate else {
            return;
        };
        let count = head.files.len();
        let target = if raw.is_multiple_of(2) {
            first % count
        } else {
            second % count
        };
        let file = &mut head.files[target];
        if file.flags.contains(EditFileDefFlags::HAS_DUPLICATE) {
            file.flags = file.flags.with_value(
                EditFileDefFlags::DUPLICATE_EXTRA_LINE,
                !file.flags.contains(EditFileDefFlags::DUPLICATE_EXTRA_LINE),
            );
        }
    }

    fn base_state(&self) -> EditState {
        let count = self.files.len();
        let package_of =
            |index: usize| usize::from(self.workspaces && self.files[index].second_package);
        let mut files: Vec<EditFileDef> = self
            .files
            .iter()
            .enumerate()
            .map(|(id, spec)| EditFileDef {
                id,
                package: package_of(id),
                flags: EditFileDefFlags::empty()
                    .with_value(EditFileDefFlags::ENTRY_IMPORTED, spec.entry_imported)
                    .with_value(EditFileDefFlags::SUPPRESS_FILE, spec.suppress_file),
                exports: spec.exports.clone(),
                imports: Vec::new(),
                complex_branches: 0,
                appended_exports: 0,
            })
            .collect();
        for (id, spec) in self.files.iter().enumerate() {
            let mut imports: Vec<(usize, usize)> = spec
                .imports
                .iter()
                .filter_map(|&(raw_file, raw_export)| {
                    let target = raw_file % count;
                    let exports = self.files[target].exports.len();
                    (target != id && exports > 0 && package_of(target) == package_of(id))
                        .then_some((target, raw_export % exports.max(1)))
                })
                .collect();
            imports.sort_unstable();
            imports.dedup();
            files[id].imports = imports;
        }
        if let Some((first, second)) = self.duplicate {
            let (first, second) = (first % count, second % count);
            if first != second {
                files[first].flags = files[first].flags.with(EditFileDefFlags::HAS_DUPLICATE);
                files[second].flags = files[second].flags.with(EditFileDefFlags::HAS_DUPLICATE);
            }
        }
        if let Some(block) = &self.complex {
            files[block.file % count].complex_branches = 12;
        }
        EditState {
            workspaces: self.workspaces,
            files,
        }
    }
}

fn package_dir(workspaces: bool, package: usize) -> &'static str {
    match (workspaces, package) {
        (false, _) => "",
        (true, 0) => "packages/a/",
        (true, _) => "packages/b/",
    }
}

fn export_name(file: usize, export: usize, spec: &ExportSpec) -> String {
    if spec.is_type {
        format!("T{file}x{export}")
    } else {
        format!("e{file}x{export}")
    }
}

fn render_edit_state(state: &EditState) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let packages = if state.workspaces { 2 } else { 1 };
    if state.workspaces {
        out.insert(
            "package.json".to_string(),
            "{\n  \"name\": \"drift-edit-root\",\n  \"private\": true,\n  \"workspaces\": [\"packages/*\"]\n}\n"
                .to_string(),
        );
    }
    for package in 0..packages {
        let dir = package_dir(state.workspaces, package);
        let name = match (state.workspaces, package) {
            (false, _) => "drift-edit-fixture",
            (true, 0) => SELECTED_WORKSPACE,
            (true, _) => "pkg-b",
        };
        out.insert(
            format!("{dir}package.json"),
            format!(
                "{{\n  \"name\": \"{name}\",\n  \"private\": true,\n  \"type\": \"module\",\n  \"main\": \"src/index.ts\"\n}}\n"
            ),
        );
        let mut entry = String::from("// entry\n");
        for file in state.files.iter().filter(|file| {
            file.flags.contains(EditFileDefFlags::ENTRY_IMPORTED) && file.package == package
        }) {
            let _ = writeln!(entry, "import \"./f{}\";", file.id);
        }
        entry.push_str("export {};\n");
        out.insert(format!("{dir}src/index.ts"), entry);
    }
    for file in &state.files {
        let path = format!(
            "{}src/f{}.ts",
            package_dir(state.workspaces, file.package),
            file.id
        );
        out.insert(path, render_edit_file(state, file));
    }
    out
}

fn render_edit_file(state: &EditState, file: &EditFileDef) -> String {
    let mut out = if file.flags.contains(EditFileDefFlags::SUPPRESS_FILE) {
        "// fallow-ignore-file unused-file\n".to_string()
    } else {
        "// drift edit fixture\n".to_string()
    };
    let mut values = Vec::new();
    for &(target, export) in &file.imports {
        let target_file = &state.files[target];
        let spec = &target_file.exports[export];
        let name = export_name(target, export, spec);
        if spec.is_type {
            let _ = writeln!(out, "import type {{ {name} }} from \"./f{target}\";");
            let _ = writeln!(out, "const use{name}: {name} | null = null;");
            values.push(format!("use{name}"));
        } else {
            let _ = writeln!(out, "import {{ {name} }} from \"./f{target}\";");
            values.push(name);
        }
    }
    if !values.is_empty() {
        let _ = writeln!(out, "console.log({});", values.join(", "));
    }
    for (index, spec) in file.exports.iter().enumerate() {
        let name = export_name(file.id, index, spec);
        if spec.suppressed {
            let directive = if spec.is_type {
                "fallow-ignore-next-line unused-type"
            } else {
                "fallow-ignore-next-line unused-export"
            };
            let _ = writeln!(out, "// {directive}");
        }
        if spec.is_type {
            let _ = writeln!(out, "export type {name} = {{ value{index}: number }};");
        } else {
            let _ = writeln!(out, "export const {name} = {};", file.id * 10 + index);
        }
    }
    if file.flags.contains(EditFileDefFlags::HAS_DUPLICATE) {
        out.push_str(
            "function compute(values: number[]): number {\n\
             \x20 let total = 0;\n\
             \x20 for (const value of values) {\n\
             \x20   if (value > 10) {\n\
             \x20     total += value * 2;\n\
             \x20   } else if (value > 5) {\n\
             \x20     total += value + 3;\n\
             \x20   } else {\n\
             \x20     total -= value;\n\
             \x20   }\n\
             \x20 }\n",
        );
        if file.flags.contains(EditFileDefFlags::DUPLICATE_EXTRA_LINE) {
            out.push_str("  total += 1;\n");
        }
        out.push_str(
            "  const result = total / values.length;\n\
             \x20 return Math.round(result * 100) / 100;\n\
             }\n\
             console.log(compute);\n",
        );
    }
    if file.complex_branches > 0 {
        let _ = writeln!(
            out,
            "function branchy{}(a: number, b: number, c: number): number {{\n  let r = 0;",
            file.id
        );
        for step in 0..file.complex_branches {
            let _ = writeln!(
                out,
                "  if (a > {step} && b < {step}) {{ if (c === {step}) {{ r += {step}; }} else {{ r -= {step}; }} }}"
            );
        }
        out.push_str("  return r;\n}\n");
        let _ = writeln!(out, "console.log(branchy{});", file.id);
    }
    for appended in 0..file.appended_exports {
        let _ = writeln!(
            out,
            "export const edited{}x{appended} = {appended};",
            file.id
        );
    }
    out
}

/// Count reusable audit base worktree entries created under an isolated
/// temporary directory. An edit-only CLI audit that uses the in-memory base
/// replay creates zero entries; a worktree fallback creates at least one.
fn count_audit_snapshots_under(temp_dir: &Path) -> usize {
    const PREFIX: &str = "fallow-audit-base-cache-";

    #[cfg(unix)]
    let dirs = [
        temp_dir.to_path_buf(),
        temp_dir.join(fallow_io::audit_snapshot::snapshot_dir_name()),
    ];
    #[cfg(not(unix))]
    let dirs = [temp_dir.to_path_buf()];

    let mut count = 0;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(PREFIX))
            {
                count += 1;
            }
        }
    }
    count
}

/// I16: on edit-only JS/TS diffs (eligible for the CLI's in-memory base
/// replay), CLI `audit`, MCP Typed `audit` and `fallow_engine::programmatic::run_audit` agree
/// on every introduced finding, every inherited finding and the verdict.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i16_in_memory_audit_base_matches_worktree_audit() {
    mcp_bin();
    let cases = case_count();
    let seed = seed();
    let config = Config {
        cases,
        max_shrink_iters: MAX_SHRINK_ITERS,
        max_global_rejects: cases.saturating_mul(8).max(1024),
        rng_seed: RngSeed::Fixed(seed),
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(
            REGRESSIONS.as_str(),
        ))),
        ..Config::default()
    };
    let mut runner = TestRunner::new(config);
    let outcome = runner.run(&edit_only_strategy(), |model| {
        let materialized = model.materialize();
        if materialized.base == materialized.head {
            return Err(TestCaseError::reject("edit sequence cancelled out"));
        }
        let project = Project::from_files(materialized);
        let cli_tmp = project.scratch.join("cli-in-memory-tmp");
        let cli_cache = project.scratch.join("cli-in-memory-cache");
        std::fs::create_dir_all(&cli_tmp).expect("create isolated CLI temp dir");
        std::fs::create_dir_all(&cli_cache).expect("create isolated CLI cache dir");
        let cli_envelope = cli_audit_with_isolated_env(&project.root, &cli_tmp, &cli_cache);
        let snapshots = count_audit_snapshots_under(&cli_tmp);
        if snapshots != 0 {
            return project
                .explain(Err(format!(
                    "edit-only CLI audit fell back to a base worktree ({snapshots} snapshot \
                     entries created under {})",
                    cli_tmp.display()
                )))
                .map_err(TestCaseError::fail);
        }
        let results = vec![
            (
                "CLI (in-memory base)".to_string(),
                audit_keys(&cli_envelope),
            ),
            (
                "MCP Typed (worktree)".to_string(),
                audit_keys(&with_typed_server(|server| {
                    mcp_audit(server, &project.root)
                })),
            ),
            (
                "fallow_engine (worktree)".to_string(),
                audit_keys(&api_audit(&project.root)),
            ),
        ];
        project
            .explain(invariants::i5_audit_surfaces_agree(&results))
            .map_err(TestCaseError::fail)
    });
    match outcome {
        Ok(()) => {}
        Err(TestError::Fail(reason, model)) => panic!(
            "I16 failed (FALLOW_DRIFT_SEED={seed}, FALLOW_DRIFT_CASES={cases}).\n\
             Shrunk case:\n{reason}\n\nModel: {model:#?}"
        ),
        Err(TestError::Abort(reason)) => {
            panic!("I16 aborted (FALLOW_DRIFT_SEED={seed}): {reason}")
        }
    }
}

/// Positive control of I16: a fixed edit-only diff that changes imports,
/// appends an unused export, edits a clone copy and raises function
/// complexity yields both introduced and inherited findings across dead code,
/// duplication and complexity, proves the CLI ran the in-memory base replay
/// (and that an ineligible diff triggers the worktree snapshot detector),
/// and verifies all three surfaces agree.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i16_control_edit_only_audit_covers_all_three_domains() {
    mcp_bin();
    let export = ExportSpec {
        is_type: false,
        suppressed: false,
    };
    let model = EditOnlyModel {
        workspaces: false,
        files: vec![
            FileSpec {
                second_package: false,
                entry_imported: true,
                suppress_file: false,
                exports: vec![export.clone(), export.clone()],
                imports: vec![(1, 0)],
            },
            FileSpec {
                second_package: false,
                entry_imported: true,
                suppress_file: false,
                exports: vec![export],
                imports: Vec::new(),
            },
        ],
        duplicate: Some((0, 1)),
        complex: None,
        edits: vec![
            EditOp::ToggleImport(0, 1, 0),
            EditOp::AppendExport(0),
            EditOp::GrowDuplicate(0),
            EditOp::GrowDuplicate(1),
            EditOp::ToggleComplex(1),
        ],
    };
    let materialized = model.materialize();
    let project = Project::from_files(materialized.clone());
    let cli_tmp = project.scratch.join("cli-in-memory-tmp");
    let cli_cache = project.scratch.join("cli-in-memory-cache");
    std::fs::create_dir_all(&cli_tmp).expect("create isolated CLI temp dir");
    std::fs::create_dir_all(&cli_cache).expect("create isolated CLI cache dir");
    let cli = audit_keys(&cli_audit_with_isolated_env(
        &project.root,
        &cli_tmp,
        &cli_cache,
    ));
    assert_eq!(
        count_audit_snapshots_under(&cli_tmp),
        0,
        "edit-only control must run CLI in-memory base replay without creating a worktree"
    );

    let all_findings: Vec<_> = cli.introduced.iter().chain(cli.inherited.iter()).collect();
    assert!(
        !cli.introduced.is_empty() && !cli.inherited.is_empty(),
        "I16 control must hold both introduced and inherited findings: {cli:#?}"
    );
    assert!(
        all_findings
            .iter()
            .any(|key| key.kind != DUPLICATION_KIND && key.kind != COMPLEXITY_KIND),
        "I16 control must include a dead-code finding: {cli:#?}"
    );
    assert!(
        all_findings.iter().any(|key| key.kind == DUPLICATION_KIND),
        "I16 control must include a duplication finding: {cli:#?}"
    );
    assert!(
        all_findings.iter().any(|key| key.kind == COMPLEXITY_KIND),
        "I16 control must include a complexity finding: {cli:#?}"
    );

    let results = vec![
        ("CLI (in-memory base)".to_string(), cli),
        (
            "CLI --no-cache (in-memory pruned)".to_string(),
            audit_keys(&cli_audit(&project.root)),
        ),
        (
            "MCP Typed (worktree)".to_string(),
            audit_keys(&with_typed_server(|server| {
                mcp_audit(server, &project.root)
            })),
        ),
        (
            "fallow_engine (worktree)".to_string(),
            audit_keys(&api_audit(&project.root)),
        ),
    ];
    project
        .explain(invariants::i5_audit_surfaces_agree(&results))
        .unwrap_or_else(|err| panic!("{err}"));

    assert_worktree_fallback_creates_snapshot(materialized);
}

/// A `figma.connect()` call makes its file an entry point, and the in-memory
/// base replay reuses the entry points of the head. So a diff that adds or
/// removes the call must give the findings of the worktree base.
#[test]
fn a_changed_tool_call_gives_the_findings_of_the_worktree_base() {
    let with_call = "import figma from \"@figma/code-connect\";\nfigma.connect(\"a\", \"b\");\n";
    let without_call = "import figma from \"@figma/code-connect\";\nconsole.log(figma);\n";
    let files = |connect: &str| -> BTreeMap<String, String> {
        [
            (
                "package.json",
                r#"{ "name": "connect", "main": "src/index.ts",
                    "devDependencies": { "@figma/code-connect": "1" } }"#,
            ),
            (
                "figma.config.json",
                r#"{ "codeConnect": { "parser": "react", "include": ["src/**/*.tsx"] } }"#,
            ),
            ("src/index.ts", "export {};\n"),
            ("src/Button.figma.tsx", connect),
        ]
        .map(|(path, source)| (path.to_string(), source.to_string()))
        .into()
    };
    for (base, head, introduced) in [(with_call, without_call, 1), (without_call, with_call, 0)] {
        let project = Project::from_files(Materialized {
            base: files(base),
            head: files(head),
            renames: Vec::new(),
        });
        let cli = audit_keys(&cli_audit(&project.root));
        assert_eq!(cli.introduced.len(), introduced, "{cli:#?}");
        let results = vec![
            ("CLI".to_string(), cli),
            (
                "fallow_engine (worktree)".to_string(),
                audit_keys(&api_audit(&project.root)),
            ),
        ];
        project
            .explain(invariants::i5_audit_surfaces_agree(&results))
            .unwrap_or_else(|err| panic!("{err}"));
    }
}

/// Control for the snapshot detector itself: adding a new file makes the diff
/// ineligible for in-memory replay and must create a worktree snapshot.
fn assert_worktree_fallback_creates_snapshot(mut fallback_files: Materialized) {
    fallback_files.head.insert(
        "src/added_for_fallback.ts".to_string(),
        "export const addedOnly = 1;\n".to_string(),
    );
    let fallback_project = Project::from_files(fallback_files);
    let fallback_tmp = fallback_project.scratch.join("cli-fallback-tmp");
    let fallback_cache = fallback_project.scratch.join("cli-fallback-cache");
    std::fs::create_dir_all(&fallback_tmp).expect("create isolated fallback temp dir");
    std::fs::create_dir_all(&fallback_cache).expect("create isolated fallback cache dir");
    let _ = cli_audit_with_isolated_env(&fallback_project.root, &fallback_tmp, &fallback_cache);
    assert!(
        count_audit_snapshots_under(&fallback_tmp) > 0,
        "snapshot detector must observe worktree creation when CLI falls back"
    );
}
