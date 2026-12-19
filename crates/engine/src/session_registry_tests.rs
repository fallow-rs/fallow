//! Workspace diagnostics that a session reads from the registry of its run.

use super::*;

const MALFORMED_PNPM_WORKSPACE_YAML: &str =
    "catalog:\n  react: ^18.2.0\n{this is\nnot: valid: yaml: at: all\n";
const VALID_PNPM_WORKSPACE_YAML: &str = "catalog:\n  react: ^18.2.0\n";

fn has_diagnostic_kind(diagnostics: &[WorkspaceDiagnostic], id: &str) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.kind.id() == id)
}

fn write_single_source_project(root: &Path, manifest: &str) {
    std::fs::create_dir(root.join("src")).expect("create source directory");
    std::fs::write(root.join("package.json"), manifest).expect("write package manifest");
    std::fs::write(root.join("src/index.ts"), "export const value = 1;\n").expect("write source");
}

/// Issue #2366: engine sessions (the MCP and LSP path) never re-stash the
/// registry, so a session created after an earlier analysis in the same
/// process must not keep that analysis's analysis-stage diagnostic once
/// the cause is fixed: the analyze pass refreshes the entry and the
/// session snapshot must not pin it.
#[test]
fn later_session_drops_stale_analysis_stage_diagnostic_after_cause_is_fixed() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    write_single_source_project(
        root,
        r#"{"name":"issue-2366-engine-session","private":true}"#,
    );
    std::fs::write(
        root.join("pnpm-workspace.yaml"),
        MALFORMED_PNPM_WORKSPACE_YAML,
    )
    .expect("write malformed workspace yaml");

    let broken = AnalysisSession::load(root, None).expect("session loads");
    broken
        .analyze_dead_code()
        .expect("analysis on the malformed yaml succeeds");
    assert!(
        has_diagnostic_kind(
            &broken.current_workspace_diagnostics(),
            "malformed-pnpm-workspace-yaml"
        ),
        "the first session surfaces the malformed yaml: {:?}",
        broken.current_workspace_diagnostics()
    );

    std::fs::write(root.join("pnpm-workspace.yaml"), VALID_PNPM_WORKSPACE_YAML)
        .expect("fix workspace yaml");

    let fixed = AnalysisSession::load(root, None).expect("session loads");
    fixed
        .analyze_dead_code()
        .expect("analysis on the fixed yaml succeeds");
    let current = fixed.current_workspace_diagnostics();
    assert!(
        !has_diagnostic_kind(&current, "malformed-pnpm-workspace-yaml"),
        "a later session must not keep the stale analysis-stage entry (#2366): {current:?}"
    );
}

/// Watch-mode rerun shape (issue #2366): the CLI reloads config, which
/// re-stashes the workspace-discovery set, and builds a fresh session from
/// the resolved config before re-analyzing. Once a text `bun.lock` exists
/// the rerun must drop the bun.lockb skip diagnostic. Regression pin: the
/// old stash wiped analysis-stage entries instead of preserving them, so
/// this passes before and after the fix.
#[test]
fn watch_style_rerun_drops_bun_lockb_skip_once_text_lockfile_exists() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    write_single_source_project(
        root,
        r#"{"name":"issue-2366-watch-rerun","private":true,"overrides":{"ws":"^8.21.0"}}"#,
    );
    std::fs::write(root.join("bun.lockb"), b"placeholder binary lockfile")
        .expect("write bun.lockb placeholder");
    let config = fallow_config::FallowConfig::default().resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    let reload_config = || {
        let (_, diagnostics) =
            fallow_config::discover_workspaces_with_diagnostics(root, &config.ignore_patterns)
                .expect("workspace discovery succeeds");
        fallow_config::stash_workspace_diagnostics(&config, diagnostics);
    };

    reload_config();
    let first = AnalysisSession::from_resolved_config(config.clone()).expect("first session loads");
    first
        .analyze_dead_code()
        .expect("analysis with bun.lockb only succeeds");
    assert!(
        has_diagnostic_kind(
            &first.current_workspace_diagnostics(),
            "bun-lockb-override-resolution-skipped"
        ),
        "the first run surfaces the bun.lockb skip: {:?}",
        first.current_workspace_diagnostics()
    );

    std::fs::write(
        root.join("bun.lock"),
        r#"{"lockfileVersion":1,"workspaces":{"":{"name":"issue-2366-watch-rerun"}},"packages":{"ws":["ws@8.21.3","",{},"sha512-20"]}}"#,
    )
    .expect("write text bun.lock");

    reload_config();
    let rerun = AnalysisSession::from_resolved_config(config.clone()).expect("rerun session loads");
    rerun
        .analyze_dead_code()
        .expect("analysis with the text bun.lock succeeds");
    let current = rerun.current_workspace_diagnostics();
    assert!(
        !has_diagnostic_kind(&current, "bun-lockb-override-resolution-skipped"),
        "the rerun drops the skip once a text bun.lock exists (#2366): {current:?}"
    );
}

/// Issue #2366: `current_workspace_diagnostics` reads the registry live so
/// the parse-stage and analyze-stage entries that land after the session
/// was created still reach the envelope, but it must not import another
/// walk's skips along with them.
///
/// Combined mode runs the dead-code and duplication walks on the same root
/// under `rayon::join` whenever a per-analysis `production` split stops
/// them from sharing a file list, and each walk replaces the registry's
/// source-discovery set. A session that read that set back would answer
/// "whichever walk wrote last", which decides where the other walk's skip
/// lands in the combined root's union and made the array come out in a
/// different ORDER between runs of the same command.
#[test]
fn session_keeps_its_own_walk_skips_and_ignores_another_walks_registry_write() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    write_single_source_project(
        root,
        r#"{"name":"issue-2366-parallel-walks","private":true}"#,
    );
    std::fs::write(root.join("src/huge.ts"), "// filler\n".repeat(400))
        .expect("write oversized source");
    let mut config = fallow_config::FallowConfig::default().resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    config.max_file_size_bytes = Some(1024);

    let session = AnalysisSession::from_resolved_config(config).expect("session loads");

    // The state a concurrent walk leaves behind: its own skip in this
    // root's registry entry. It writes that through the registry's
    // replace-in-one-operation call, which an architecture guard reserves
    // for the walk itself, so the append is the stand-in here.
    fallow_config::append_workspace_diagnostics(
        session.config(),
        vec![WorkspaceDiagnostic::new(
            root,
            root.join("src/other-walk-only.ts"),
            fallow_types::workspace::WorkspaceDiagnosticKind::SkippedLargeFile { size_bytes: 4096 },
        )],
    );

    let current = session.current_workspace_diagnostics();
    let skipped: Vec<&Path> = current
        .iter()
        .filter(|diagnostic| diagnostic.kind.id() == "skipped-large-file")
        .map(|diagnostic| diagnostic.path.as_path())
        .collect();
    assert_eq!(
        skipped.len(),
        1,
        "the session reports its own walk's skips only: {skipped:?}"
    );
    assert!(
        skipped[0].ends_with("src/huge.ts"),
        "the surviving skip is this walk's own: {skipped:?}"
    );
}

/// Issue #2366: a config reload that happens AFTER the analyze pass, with
/// no further pass to re-record, must not wipe the analysis-stage entry
/// from the registry of the run. The sessions of one run share the registry,
/// so a later stage of that run still reads the entry. Pins the
/// analysis-stage preserve in `stash_workspace_diagnostics`; without it this
/// session reports nothing.
#[test]
fn config_reload_after_the_analyze_pass_keeps_the_bun_lockb_skip_readable() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    write_single_source_project(
        root,
        r#"{"name":"issue-2366-reload-preserve","private":true,"overrides":{"ws":"^8.21.0"}}"#,
    );
    std::fs::write(root.join("bun.lockb"), b"placeholder binary lockfile")
        .expect("write bun.lockb placeholder");
    let config = fallow_config::FallowConfig::default().resolve(
        root.to_path_buf(),
        fallow_config::OutputFormat::Json,
        1,
        true,
        true,
        None,
    );
    let reload_config = || {
        let (_, diagnostics) =
            fallow_config::discover_workspaces_with_diagnostics(root, &config.ignore_patterns)
                .expect("workspace discovery succeeds");
        fallow_config::stash_workspace_diagnostics(&config, diagnostics);
    };

    reload_config();
    let analyzing = AnalysisSession::from_resolved_config(config.clone()).expect("session loads");
    analyzing
        .analyze_dead_code()
        .expect("analysis with bun.lockb only succeeds");

    // A later analysis of the run stashes the discovery set again and never
    // runs a second dead-code pass.
    reload_config();

    let later = AnalysisSession::from_resolved_config(config.clone()).expect("session loads");
    let current = later.current_workspace_diagnostics();
    assert!(
        has_diagnostic_kind(&current, "bun-lockb-override-resolution-skipped"),
        "the reload must preserve the analysis-stage entry the pass recorded (#2366): \
         {current:?}"
    );
}

/// Issue #6254: `fallow watch` opens a new session for each rerun. The plugin
/// run of the rerun replaces the plugin-stage entries in the registry, so a
/// session must not keep a plugin-stage entry of an earlier run once the user
/// fixed its cause.
#[test]
fn later_session_drops_stale_plugin_stage_diagnostic_after_plugin_rerun() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    write_single_source_project(root, r#"{"name":"issue-6254-plugin-rerun","private":true}"#);
    let stale = WorkspaceDiagnostic::new(
        root,
        root.join("module-federation.config.ts"),
        fallow_config::WorkspaceDiagnosticKind::PluginConfigUnreadable {
            plugin: "module-federation".to_owned(),
            key: "exposes".to_owned(),
            reason: "not-object-literal".to_owned(),
        },
    );
    let config = crate::project_config::default_project_config(root).config;
    // The registry holds the entry of an earlier plugin run.
    fallow_config::append_workspace_diagnostics(&config, vec![stale]);

    let session = AnalysisSession::from_resolved_config(config).expect("session loads");
    session
        .analyze_dead_code()
        .expect("analysis without a plugin config succeeds");
    let current = session.current_workspace_diagnostics();
    assert!(
        !has_diagnostic_kind(&current, "plugin-config-unreadable"),
        "the plugin rerun replaced the entry, so the session must not keep it: {current:?}"
    );
}

/// A combined run with a production mode for one analysis walks the project two
/// times, and the registry keeps the skips of the walk that ended last (issue
/// #7022). `huge.test.ts` is outside the production walk.
#[test]
fn a_finding_gets_the_caveats_of_the_walk_of_its_own_analysis() {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    write_single_source_project(
        root,
        r#"{"name":"issue-7022","private":true,"main":"src/index.ts"}"#,
    );
    std::fs::write(root.join("src/orphan.ts"), "export const orphan = 1;\n").expect("orphan");
    std::fs::write(root.join("src/huge.test.ts"), "// large\n".repeat(64)).expect("large test");

    for production in [false, true] {
        let mut own = crate::project_config::default_project_config(root).config;
        own.max_file_size_bytes = Some(128);
        own.runtime = own
            .runtime
            .with_value(fallow_config::ResolvedConfigFlags::PRODUCTION, production);
        let mut other = own.clone();
        other.runtime = other
            .runtime
            .with_value(fallow_config::ResolvedConfigFlags::PRODUCTION, !production);

        let session = AnalysisSession::from_resolved_config(own).expect("session loads");
        AnalysisSession::from_resolved_config(other).expect("the second walk ends last");
        let results = session.analyze_dead_code().expect("analysis").results;

        let orphan = results
            .unused_files
            .iter()
            .find(|finding| finding.file.path.ends_with("orphan.ts"))
            .expect("orphan.ts is unused");
        let incomplete = orphan
            .reachability_caveats
            .contains(&fallow_types::output_dead_code::ReachabilityCaveat::IncompleteImportGraph);
        assert_eq!(incomplete, !production, "production {production}");
    }
}
