//! The options of the base pass of `fallow security --gate newly-reachable`.

use crate::security::SecurityFlags;
use std::path::Path;

use super::SecurityOptions;

/// Build the quiet, non-gating `SecurityOptions` used to re-analyze the base
/// worktree for the `--gate newly-reachable` snapshot.
pub(super) fn base_snapshot_security_options<'a>(
    opts: &SecurityOptions<'a>,
    base_root: &'a Path,
    run: &'a fallow_engine::resolved_run::ResolvedRun,
) -> SecurityOptions<'a> {
    SecurityOptions {
        root: base_root,
        run,
        output: opts.output,
        json_style: opts.json_style,
        flags: fallow_types::flag_set!(SecurityFlags {
            NO_CACHE: opts.flags.contains(SecurityFlags::NO_CACHE),
            QUIET: true,
            ALLOW_REMOTE_EXTENDS: opts.flags.contains(SecurityFlags::ALLOW_REMOTE_EXTENDS),
            CANDIDATES: opts.flags.contains(SecurityFlags::CANDIDATES),
        }),
        threads: opts.threads,
        sarif_file: None,
        changed_since: None,
        workspace: opts.workspace,
        changed_workspaces: None,
        file: &[],
        // Deliberately unscoped: the base pass runs in another worktree whose
        // path spelling differs, so a head-root scope would empty the base
        // snapshot. The head pass is already scope-narrowed; a full base
        // snapshot joins correctly against it.
        scope: None,
        gate: None,
        runtime_coverage: None,
        min_invocations_hot: opts.min_invocations_hot,
    }
}
