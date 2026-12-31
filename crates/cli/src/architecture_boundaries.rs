use std::path::{Path, PathBuf};

use toml::{Table, Value};

#[path = "architecture_boundaries_cache_versions.rs"]
mod cache_versions;
#[path = "architecture_boundaries_sarif.rs"]
mod sarif;
#[path = "architecture_boundaries_source_rules.rs"]
mod source_rules;

#[test]
fn contributor_project_map_lists_workspace_crates() {
    let contributing = std::fs::read_to_string(workspace_root().join("CONTRIBUTING.md"))
        .expect("read contributing guide");
    let project_structure = contributing
        .split_once("## Project structure")
        .and_then(|(_, rest)| rest.split_once("\n## ").map(|(section, _)| section))
        .expect("find project structure section");

    for manifest_path in workspace_crate_manifests() {
        let crate_path = manifest_path
            .strip_suffix("Cargo.toml")
            .expect("workspace manifest path ends in Cargo.toml");
        let documented_path = format!("`{crate_path}`");
        assert!(
            project_structure.contains(&documented_path),
            "CONTRIBUTING project map must include workspace crate {documented_path}"
        );
    }
}

#[test]
fn compatibility_docs_keep_the_tagged_envelope_guidance() {
    let compat_docs =
        std::fs::read_to_string(workspace_root().join("docs/backwards-compatibility.md"))
            .expect("read compatibility docs");
    for required in ["top-level `kind` discriminator", "Tagged root envelopes"] {
        assert!(
            compat_docs.contains(required),
            "compatibility docs must keep tagged-envelope guidance: {required}"
        );
    }
}

#[test]
fn core_publish_status_matches_engine_dependency() {
    let manifest = read_manifest("crates/core/Cargo.toml");
    let engine = read_manifest("crates/engine/Cargo.toml");
    let engine_depends_on_core = section_has_dep(&engine, "dependencies", "fallow-core");
    let core_publish_disabled = manifest
        .get("package")
        .and_then(Value::as_table)
        .and_then(|package| package.get("publish"))
        == Some(&Value::Boolean(false));
    assert!(
        !engine_depends_on_core || !core_publish_disabled,
        "fallow-core cannot be publish=false while fallow-engine has a normal dependency on it"
    );

    let release_workflow =
        std::fs::read_to_string(workspace_root().join(".github/workflows/release.yml"))
            .expect("read release workflow");
    assert!(
        !engine_depends_on_core || release_workflow.contains("fallow-core fallow-engine"),
        "release workflow must publish fallow-core before fallow-engine until engine no longer depends on it"
    );
}

#[test]
fn engine_legacy_wrapper_files_stay_removed() {
    for removed in [
        "crates/engine/src/cache.rs",
        "crates/engine/src/graph.rs",
        "crates/engine/src/resolve.rs",
    ] {
        assert!(
            !workspace_root().join(removed).exists(),
            "{removed} must not return as a compatibility wrapper"
        );
    }
}

/// Each CLI file that spawns git, and the git fact it owns. The engine owns ref
/// and root detection, so a CLI spawn is for work `repo_refs` does not model.
const CLI_GIT_SPAWN_OWNERS: &[(&str, &str)] = &[
    (
        "crates/cli/src/agent_install/mcp.rs",
        "whether an installed agent file is tracked, and whether the install root is a nested repository",
    ),
    (
        "crates/cli/src/base_worktree.rs",
        "base worktree lifecycle and the diff base",
    ),
    (
        "crates/coverage-runner/src/repo.rs",
        "the origin remote of a coverage upload",
    ),
    (
        "crates/coverage-runner/src/coverage/mod.rs",
        "the committer address of a coverage upload",
    ),
    (
        "crates/coverage-runner/src/coverage/upload_common.rs",
        "the origin remote and working-tree state of a coverage upload",
    ),
    (
        "crates/coverage-runner/src/coverage/upload_source_maps.rs",
        "the origin remote of a source-map upload",
    ),
    (
        "crates/cli/src/regression/baseline.rs",
        "whether a baseline path is ignored",
    ),
];

/// Use `fallow_engine::repo_refs` for Git references and roots. Separate
/// implementations can select different bases for security and audit
/// (#2740, #2699). List other Git calls in `CLI_GIT_SPAWN_OWNERS` and
/// name the fact each one reads. The `git-refs-through-repo-refs` source rule
/// in the root `Cargo.toml` denies the ref probes in each file.
#[test]
fn each_cli_git_spawn_has_a_named_owner() {
    let base_worktree_path = "crates/cli/src/base_worktree.rs";
    let spawns_git =
        |src: &str| src.contains("Command::new(\"git\")") || src.contains("git_command_in(");
    for source_path in rust_sources_under(["crates/cli/src", "crates/coverage-runner/src"]) {
        if source_path == "crates/cli/src/architecture_boundaries.rs" {
            continue;
        }
        let source = read_source_without_line_comments(&source_path)
            .unwrap_or_else(|error| panic!("read {source_path}: {error}"));

        assert!(
            source_path == base_worktree_path || !source.contains("--show-toplevel"),
            "{source_path} resolves the repository top level; use fallow_engine::repo_refs::base_analysis_root, or {base_worktree_path} for worktree lifecycle work"
        );

        if is_cli_test_source(&source_path) {
            continue;
        }
        assert!(
            !spawns_git(&source)
                || CLI_GIT_SPAWN_OWNERS
                    .iter()
                    .any(|(owner, _)| *owner == source_path),
            "{source_path} spawns git; route ref and root detection through fallow_engine::repo_refs, or name the fact it owns in CLI_GIT_SPAWN_OWNERS"
        );
    }

    for (owner, fact) in CLI_GIT_SPAWN_OWNERS {
        assert!(!fact.is_empty(), "{owner} must state the git fact it owns");
        let source = read_source_without_line_comments(owner)
            .unwrap_or_else(|error| panic!("read {owner}: {error}"));
        assert!(
            spawns_git(&source),
            "{owner} no longer spawns git; remove its CLI_GIT_SPAWN_OWNERS entry"
        );
    }
}

/// Whether a CLI source file holds tests only. Test helpers may build
/// repository fixtures with git.
fn is_cli_test_source(source_path: &str) -> bool {
    source_path.ends_with("_tests.rs") || source_path.ends_with("/tests.rs")
}

#[test]
fn vscode_tree_labels_route_through_generated_rule_registry() {
    let source = std::fs::read_to_string(workspace_root().join("editors/vscode/src/labels.ts"))
        .expect("read vscode labels");
    assert!(
        source.contains("DIAGNOSTIC_CATEGORIES"),
        "VS Code tree labels must read labels from the generated RuleDescriptor surface"
    );
    assert!(
        !source.contains("\"Unused Files\"")
            && !source.contains("\"Unused Exports\"")
            && !source.contains("\"Code Duplication\""),
        "VS Code tree labels must not mirror rules as a hand-maintained string table"
    );
}

#[test]
fn lsp_changed_since_scopes_editor_project_analysis_before_duplication() {
    let source =
        read_source_without_line_comments("crates/lsp/src/analysis.rs").expect("read lsp analysis");
    assert!(
        source.contains("resolve_changed_since_scope("),
        "LSP must resolve changedSince before per-root analysis so shared project artifacts can receive the scope"
    );
    assert!(
        source.contains("analyze_project_with_changed_files"),
        "LSP editor analysis must pass changed files into the typed editor API before duplication runs"
    );
    assert!(
        source.contains("analysis.filter_by_changed_files"),
        "LSP must keep the post-merge changedSince filter for clone groups and inline complexity"
    );
    let refine = single_call_site(&source, "refine_type_aware_project(");
    let scope = single_call_site(&source, "apply_change_scope(");
    let merge = single_call_site(&source, "merge_project_output(");
    assert!(
        refine < scope && scope < merge,
        "LSP must scope findings added by type-aware refinement before merging projects"
    );
}

#[test]
fn core_backend_fallow_core_calls_are_explicitly_allowlisted() {
    let core_backend = read_source_without_line_comments("crates/engine/src/core_backend.rs")
        .expect("read engine core backend source");
    let allowed = [
        "fallow_core::ProgressReporter",
        "fallow_core::set_progress_factory",
        "fallow_core::AnalysisDiscovery",
        "fallow_core::DeadCodeBackendPrelude",
        "fallow_core::RawCustomPolicyFinding",
        "fallow_core::DeadCodeDetectorOptions",
        "fallow_core::OwnedDeadCodePreludeParts",
        "fallow_core::DeadCodeEntryPoints",
        "fallow_core::prepare_dead_code_backend_prelude",
        "fallow_core::discover_dead_code_entry_points",
        "fallow_core::try_load_dead_code_graph_cache",
        "fallow_core::resolve_dead_code_", // `_imports`, `_imports_capturing_delta`, `_delta_imports`, `_subset_imports`
        "fallow_core::can_reuse_production_resolutions",
        "fallow_core::build_dead_code_graph",
        "fallow_core::run_dead_code_detectors",
        "fallow_core::plugins::AggregatedPluginResult",
        "fallow_core::plugins::PluginRegistry",
        "fallow_core::plugins::manifest_entries",
        // Plugin path rules have one compiler, in fallow-core, for the mutation plan too.
        "fallow_core::plugins::TestIncludes",
        "fallow_core::plugins::UsedExportNames",
        // The built-in plugin roster has one source, in fallow-core: a copy drifted.
        "fallow_core::plugins::registry::builtin_config_", // `_lookup`, `_patterns`
        "fallow_core::plugins::registry::builtin_always_used_patterns",
        "fallow_core::plugins::registry::builtin_plugin_names",
        "fallow_core::plugins::registry::is_external_plugin_active",
        "fallow_core::plugins::registry::workspace_activation_dependencies",
        // Shared `@types/X` rule for dependency trace and unused devDependencies.
        "fallow_core::plugins::types_package_target",
        // The analysis fingerprint and TypeScript plugin share one shared-tsconfig matcher.
        "fallow_core::plugins::{has_shared_tsconfig_extends_packages, is_shared_config_candidate}",
        // The discovery walk has one implementation, in fallow-core, so its
        // config-candidate basenames stay derived from the plugin registry.
        "fallow_core::discover::DiscoveredSources",
        "fallow_core::discover::ProductionExcludedSources",
        "fallow_core::discover::filter_production_excluded_sources",
        "fallow_core::discover::HiddenDirScope",
        // The match mode crosses with the scope: a script scope as `AnyDepth`
        // would restore the match-by-name-anywhere behavior that #461 removed.
        "fallow_core::discover::HiddenDirMatch",
        "fallow_core::discover::BinScripts",
        "fallow_core::discover::discover_files_and_config_candidates",
        "fallow_core::discover::discover_files_config_candidates_and_diagnostics",
        // The duplication location tag reads the test patterns that the
        // fallow-core analyzers use, so both call the same files tests.
        "fallow_core::discover::test_file_patterns",
        // Entry-point discovery has one implementation, in fallow-core.
        "fallow_core::discover::discover_entry_points",
        "fallow_core::discover::discover_plugin_entry_points",
        // Discovery vocabulary lives with the walk that consumes it.
        "fallow_core::discover::ALLOWED_HIDDEN_DIRS",
        "fallow_core::discover::PRODUCTION_EXCLUDE_PATTERNS",
        "fallow_core::discover::SOURCE_EXTENSIONS",
        "fallow_core::discover::ListingScope",
        // Test importers and the test-only-export rule use the same test file matcher.
        "fallow_core::test_side::TestSideMatcher",
        // The built-in module list has one source, in fallow-core, so the
        // entry weight report and the dependency detectors agree on it.
        "fallow_core::analyze::is_builtin_module",
        // Dependency traces and migration use the same data as the checks.
        "fallow_core::analyze::peer_dependency_hosts",
        "fallow_core::analyze::pnpm_catalog_files",
        // The workflow path check reads the workflow files as the CI script
        // scan does, and removes imports by the compiler options that cycle
        // detection reads.
        "fallow_core::workflow_paths::read_workflow_files",
        "fallow_core::workflow_paths::runtime_imports",
        // The `graph.cycles` query and the circular-dependency rule read the
        // same compiler options.
        "fallow_core::analyze::runtime_cycles",
        // Audit uses the class member detector's matcher for removed exemptions.
        "fallow_core::analyze::removed_member_exemptions",
        // The production fix safety scan credits enum members by the rules of
        // the unused-member check.
        "fallow_core::analyze::{EnumMemberTarget, enum_member_readers}",
    ];

    for line in core_backend.lines() {
        assert!(
            !line.contains("fallow_core::") || allowed.iter().any(|allowed| line.contains(allowed)),
            "unexpected fallow-core adapter dependency in core_backend.rs: {line}"
        );
    }
}

/// Issue #2736: the plugin stage writes its diagnostics where the root and
/// workspace plugin results are merged. The write replaces the set of the
/// stage, so a write before the merge publishes a partial set. The
/// `one-plugin-diagnostics-writer` source rule in the root `Cargo.toml` keeps
/// the write in `crates/core/src/lib.rs`. `fallow project info` runs plugins on
/// its own path and records nothing.
#[test]
fn each_plugin_run_exit_gates_and_then_writes_the_diagnostics() {
    let core =
        read_source_without_line_comments("crates/core/src/lib.rs").expect("read core library");
    // run_plugins has two exits: the early return for a project with no
    // workspaces, and the tail after the workspace merge. Both exits gate the
    // auto-import surfaces and then write. This guard matches on the calls, not
    // on their indentation, which differs between the two exits.
    const GATE: &str = "gate_auto_import_entry_patterns(&mut result, config, workspaces);";
    const WRITE: &str = "record_plugin_config_diagnostics(&result, config);";
    let body = core
        .split_once("fn run_plugins(")
        .expect("run_plugins in the core library")
        .1
        .split_once("\nfn ")
        .expect("an item after run_plugins")
        .0;
    let gates = body.matches(GATE).count();
    let exits = body.matches("Ok(result)").count();
    let pairs = body
        .split(GATE)
        .skip(1)
        .filter(|tail| tail.trim_start().starts_with(WRITE))
        .count();
    assert!(gates > 0, "run_plugins must gate the auto-import surfaces");
    assert_eq!(
        gates, exits,
        "every run_plugins exit must gate the auto-import surfaces, the no-workspace early return \
         included. An exit without the gate drops the Nuxt surfaces from the set"
    );
    assert_eq!(
        pairs, gates,
        "the plugin-stage write must follow each gate call directly, in the no-workspace early \
         return and in the tail after the workspace merge. A gated surface that nothing writes \
         reaches no envelope"
    );
}

/// The script-scope denylist exists in two independently live copies with no
/// shared const: `crates/core/src/discover/mod.rs` for the core discovery
/// route and `crates/engine/src/discover.rs` for the engine session route.
/// A dir added to one and not the other leaves the other boundary
/// auto-scoping it, and no other test in the workspace notices.
#[test]
fn script_scope_denylist_copies_stay_in_sync() {
    fn denylist(path: &str) -> String {
        let source = read_source_without_line_comments(path).expect("read crate source");
        let start = source
            .find("const SCRIPT_SCOPE_DENYLIST: &[&str] = &[")
            .unwrap_or_else(|| panic!("{path} declares SCRIPT_SCOPE_DENYLIST"));
        let rest = &source[start..];
        let end = rest.find("];").expect("denylist is terminated") + 2;
        rest[..end].to_owned()
    }
    assert_eq!(
        denylist("crates/core/src/discover/mod.rs"),
        denylist("crates/engine/src/discover.rs"),
        "the two SCRIPT_SCOPE_DENYLIST copies must stay byte-identical"
    );
}

/// Issue #461: the two `extract_hidden_dir_paths` copies decide which
/// directories a `package.json` script may scope into discovery. They are
/// written differently (core accumulates the prefix inside the loop, the engine
/// skips the terminal component by index), so a byte comparison would fail on
/// formatting rather than on behavior. Pin the guards instead: a copy that
/// drops one silently widens discovery on the boundary it serves, and the
/// `RootDir` guard in particular only matters on Windows, where no local run
/// would catch its absence.
#[test]
fn hidden_dir_path_extraction_copies_keep_the_same_guards() {
    fn body(path: &str) -> String {
        let source = read_source_without_line_comments(path).expect("read crate source");
        let start = source
            .find("fn extract_hidden_dir_paths(path: &str) -> Vec<String> {")
            .unwrap_or_else(|| panic!("{path} declares extract_hidden_dir_paths"));
        let rest = &source[start..];
        let end = rest.find("\n}\n").expect("function is terminated") + 3;
        rest[..end].to_owned()
    }

    for path in [
        "crates/core/src/discover/mod.rs",
        "crates/engine/src/discover.rs",
    ] {
        let body = body(path);
        assert!(
            body.contains("is_absolute()"),
            "{path}: extract_hidden_dir_paths must reject absolute paths"
        );
        assert!(
            body.contains("ParentDir"),
            "{path}: extract_hidden_dir_paths must reject `..` traversal"
        );
        assert!(
            body.contains("RootDir"),
            "{path}: extract_hidden_dir_paths must reject a rooted path with no \
             prefix, which reports is_absolute() == false on Windows"
        );
    }
}

/// Issues #2366, #2392 and #2396: the combined root fold merges the lists that
/// each stage owns. The marker also occurs in other functions of the file, so
/// this test reads the body of the fold. The
/// `diagnostics-fold-owned-by-the-session` source rule in the root `Cargo.toml`
/// covers the other fold sites.
#[test]
fn combined_diagnostics_fold_merges_stage_owned_lists() {
    let path = "crates/cli/src/combined/output.rs";
    let source = read_source_without_line_comments(path).expect("read fold site");
    let fold = top_level_fn_body(&source, "fn combined_workspace_diagnostics(")
        .unwrap_or_else(|| panic!("{path} must define `combined_workspace_diagnostics`"));
    for required in [
        "result.workspace_diagnostics.as_slice()",
        "merge_workspace_diagnostic_slices(",
    ] {
        assert!(
            fold.contains(required),
            "the combined root fold in {path} must compose stage-owned lists with {required}"
        );
    }
}

/// The source rules in the root `Cargo.toml` do not follow links, so a linked
/// Rust file or folder would escape each rule that names a folder.
#[test]
fn rust_sources_under_crates_are_not_links() {
    let mut links = Vec::new();
    collect_source_links(&workspace_root().join("crates"), &mut links);
    assert!(
        links.is_empty(),
        "cargo-fallow does not read linked sources. Move the code into the crate: {links:?}"
    );
}

fn collect_source_links(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read a folder under crates") {
        let entry = entry.expect("read a folder entry");
        let path = entry.path();
        let is_source = path.extension().is_some_and(|extension| extension == "rs");
        if entry.file_type().expect("read a file type").is_symlink() {
            if is_source || path.is_dir() {
                out.push(path);
            }
        } else if path.is_dir() && !path.ends_with("node_modules") {
            collect_source_links(&path, out);
        }
    }
}

/// Text of a top-level function, from its signature to its closing brace.
fn top_level_fn_body<'a>(source: &'a str, signature: &str) -> Option<&'a str> {
    let start = source.find(signature)?;
    let rest = &source[start..];
    let end = rest.find("\n}\n")?;
    Some(&rest[..end])
}

/// Return the byte offset of the one call of `needle` in `source`. A
/// definition (`fn needle`) is not a call. The guard fails when there is no
/// call or more than one, because an order check over the first match can
/// then check the wrong site. Update the guard when a second call is added.
fn single_call_site(source: &str, needle: &str) -> usize {
    let calls: Vec<usize> = source
        .match_indices(needle)
        .map(|(index, _)| index)
        .filter(|&index| !source[..index].ends_with("fn "))
        .collect();
    match calls.as_slice() {
        [index] => *index,
        [] => panic!("expected one call of `{needle}`, found none"),
        _ => panic!(
            "expected one call of `{needle}`, found {} at byte offsets {calls:?}; \
             update this guard to name the call site whose order it checks",
            calls.len()
        ),
    }
}

pub fn read_source_without_line_comments(path: &str) -> std::io::Result<String> {
    let source = std::fs::read_to_string(workspace_root().join(path))?;
    Ok(source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n"))
}

fn workspace_crate_manifests() -> Vec<String> {
    let crates_dir = workspace_root().join("crates");
    let mut manifests = Vec::new();
    for entry in std::fs::read_dir(&crates_dir).expect("read crates directory") {
        let entry = entry.expect("read crates directory entry");
        let path = entry.path();
        if !path.is_dir() || !path.join("Cargo.toml").is_file() {
            continue;
        }
        let name = entry.file_name();
        manifests.push(format!("crates/{}/Cargo.toml", name.to_string_lossy()));
    }
    manifests.sort();
    manifests
}

pub fn rust_sources_under<const N: usize>(roots: [&str; N]) -> Vec<String> {
    let mut sources = Vec::new();
    for root in roots {
        collect_rust_sources(&workspace_root().join(root), root, &mut sources);
    }
    sources.sort();
    sources
}

fn collect_rust_sources(dir: &Path, relative_dir: &str, out: &mut Vec<String>) {
    for entry in
        std::fs::read_dir(dir).unwrap_or_else(|error| panic!("read {relative_dir}: {error}"))
    {
        let entry = entry.unwrap_or_else(|error| panic!("read entry in {relative_dir}: {error}"));
        let path = entry.path();
        let file_name = entry.file_name();
        let file_name = file_name.to_string_lossy();
        let relative_path = format!("{relative_dir}/{file_name}");
        if path.is_dir() {
            collect_rust_sources(&path, &relative_path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(relative_path);
        }
    }
}

fn section_has_dep(manifest: &Value, section: &str, dep: &str) -> bool {
    manifest
        .get(section)
        .and_then(Value::as_table)
        .is_some_and(|deps| deps.contains_key(dep))
}

fn read_manifest(path: &str) -> Value {
    let text = std::fs::read_to_string(workspace_root().join(path)).expect("read Cargo.toml");
    Value::Table(text.parse::<Table>().expect("parse Cargo.toml"))
}

fn workspace_root() -> PathBuf {
    std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    )
    .parent()
    .and_then(Path::parent)
    .expect("workspace root")
    .to_path_buf()
}
