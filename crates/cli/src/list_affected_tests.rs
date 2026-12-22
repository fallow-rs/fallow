//! `fallow project info --affected-tests --base <REF>`: the test files that reach a
//! changed file through imports.
//!
//! Stdout carries test paths only, one per line, so a shell can pass them to
//! a test runner. The counts, the full-run reasons and the notes go to
//! stderr.

use std::process::ExitCode;

use fallow_engine::affected_tests::{AffectedTests, AffectedTestsRequest};
use fallow_output::{FullRunReason, display_text};

use super::{AffectedTestsArgs, ListOptions};

/// Read the changed files of `--base` and build the selection.
pub(super) fn collect(
    opts: &ListOptions<'_>,
    session: &fallow_engine::programmatic::AnalysisSession,
    args: &AffectedTestsArgs<'_>,
) -> Result<AffectedTests, ExitCode> {
    let base = args.base;
    let workspace = selected_workspace(opts, session, args)?;
    let changed = if args.committed_only {
        fallow_engine::changed_files::committed_changed_files_since(opts.root, base)
    } else {
        crate::check::try_get_changed_files(opts.root, base)
    }
    .map_err(|err| {
        let cause = err
            .describe()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        crate::error::emit_input_error(
            &format!(
                "could not determine changed files for base ref '{base}': {cause}. Verify the ref exists in this git repository"
            ),
            opts.output,
        )
    })?;
    // The name-only diff lists a renamed file under its new path. A test that
    // still imports the old path breaks, so the old path counts as changed
    // too: it no longer exists, which requires a full run.
    let renamed = if args.committed_only {
        fallow_engine::changed_files::try_get_committed_renamed_files(opts.root, base)
    } else {
        fallow_engine::changed_files::try_get_renamed_files(opts.root, base)
    }
    .unwrap_or_default();
    let mut changed: Vec<std::path::PathBuf> = changed.into_iter().collect();
    changed.extend(renamed.into_iter().map(|rename| rename.from));
    changed.sort();
    changed.dedup();
    fallow_engine::affected_tests::affected_tests_for_session(
        session,
        &AffectedTestsRequest {
            changed: &changed,
            base,
            workspace,
        },
    )
    .map_err(|err| crate::error::emit_input_error(&format!("Analysis error: {err}"), opts.output))
}

/// The one package that `--workspace` selects. The test paths on stdout are
/// relative to the root of that package, so the flag must select exactly one
/// package.
fn selected_workspace<'s>(
    opts: &ListOptions<'_>,
    session: &'s fallow_engine::programmatic::AnalysisSession,
    args: &AffectedTestsArgs<'_>,
) -> Result<Option<&'s fallow_config::WorkspaceInfo>, ExitCode> {
    let Some(patterns) = args.workspace else {
        return Ok(None);
    };
    let scope = crate::check::resolve_workspace_scope_in(
        opts.root,
        patterns,
        session.workspaces(),
        opts.output,
    )?;
    match scope.roots() {
        [root] => Ok(session
            .workspaces()
            .iter()
            .find(|workspace| &workspace.root == root)),
        roots => Err(crate::error::emit_input_error(
            &format!(
                "list --affected-tests needs --workspace to select one package; the filter selects {}",
                roots.len()
            ),
            opts.output,
        )),
    }
}

/// Print the selection: test paths on stdout, everything else on stderr.
/// When the diff requires a full run, stdout gets every test file, so a
/// shell that passes stdout to a runner still runs the full suite.
pub(super) fn print_human(affected: &AffectedTests) {
    let listing = &affected.listing;
    if listing.full_run_required {
        eprintln!(
            "Full test run required: the diff since {} touches files that can affect any test:",
            listing.base
        );
        for row in &listing.full_run_reasons {
            eprintln!(
                "  - {} ({})",
                display_text(&row.path),
                reason_label(row.reason)
            );
        }
        eprintln!(
            "Listing all {} test {}",
            affected.full_run_tests.len(),
            plural(affected.full_run_tests.len(), "file", "files")
        );
        for path in &affected.full_run_tests {
            crate::report::sink::stdoutln!("{}", display_text(runner_path(affected, path)));
        }
    } else {
        eprintln!(
            "{} test {} the files changed since {}",
            listing.test_count,
            plural(listing.test_count, "file reaches", "files reach"),
            listing.base
        );
        for test in &listing.tests {
            crate::report::sink::stdoutln!("{}", display_text(runner_path(affected, &test.path)));
        }
    }
    let untested = listing.untested_changes.len();
    if untested > 0 {
        eprintln!(
            "{untested} changed {} reached by no test; run with --format json to see them",
            plural(untested, "file is", "files are")
        );
    }
    if listing.e2e_spec_count > 0 {
        eprintln!(
            "{} end-to-end {} not listed: imports do not show what they test",
            listing.e2e_spec_count,
            plural(listing.e2e_spec_count, "spec is", "specs are")
        );
    }
    eprintln!(
        "This list is advisory: keep the full suite in CI. Run with --format json for the import chain of each test."
    );
}

/// The path that a test runner reads: relative to the `--workspace`
/// package when there is one, else relative to the project root.
fn runner_path<'a>(affected: &AffectedTests, path: &'a str) -> &'a str {
    affected
        .listing
        .workspace
        .as_ref()
        .map(|workspace| workspace.path.as_str())
        .filter(|prefix| !prefix.is_empty())
        .and_then(|prefix| path.strip_prefix(prefix)?.strip_prefix('/'))
        .unwrap_or(path)
}

const fn reason_label(reason: FullRunReason) -> &'static str {
    match reason {
        FullRunReason::Lockfile => "lockfile",
        FullRunReason::PackageManifest => "package manifest",
        FullRunReason::RunnerConfig => "runner config",
        FullRunReason::SetupFile => "test setup file",
        FullRunReason::TestAlias => "test alias file",
        FullRunReason::EnvFile => "env file",
        FullRunReason::DeletedSource => "deleted source file",
        FullRunReason::UnresolvedImport => "unresolved import",
    }
}

const fn plural<'a>(count: usize, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}
