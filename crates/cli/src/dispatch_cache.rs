//! Inspect, prune and clear reusable audit snapshots.

use std::io::IsTerminal as _;
use std::process::ExitCode;

use fallow_output::{AuditCacheRemoveOutput, CacheStatusOutput};

use crate::cli_args::CacheCli;
use crate::error::emit_input_error;
use crate::report::sink::outln;
use crate::{DispatchContext, audit_cache_prune, base_worktree, report};

pub(super) fn run(dispatch: &DispatchContext<'_>, subcommand: &CacheCli) -> ExitCode {
    match subcommand {
        CacheCli::Status => status(dispatch),
        CacheCli::Clear { dry_run, yes } => {
            if !*dry_run && !*yes && !std::io::stdin().is_terminal() {
                return emit_input_error(
                    "config cache clear requires --yes (or --force) in non-interactive environments. Use --dry-run to preview removal first, then pass --yes to confirm.",
                    dispatch.output,
                );
            }
            match base_worktree::remove_reusable_audit_caches(dispatch.root, *dry_run) {
                Ok(report) => {
                    let code = if report.skipped == 0 {
                        crate::exit_codes::EXIT_OK
                    } else {
                        crate::exit_codes::EXIT_INVALID_INPUT
                    };
                    let action = if *dry_run { "would remove" } else { "removed" };
                    if matches!(dispatch.output, fallow_config::OutputFormat::Json) {
                        let value = AuditCacheRemoveOutput {
                            command: "cache clear",
                            root: dispatch.root.to_path_buf(),
                            dry_run: report.dry_run,
                            found: report.found,
                            would_remove: report.found.saturating_sub(report.skipped),
                            removed: report.removed,
                            skipped: report.skipped,
                            complete: report.skipped == 0,
                        };
                        return report::emit_kind_json(
                            &value,
                            "audit-cache-remove",
                            dispatch.json_style,
                            code,
                        );
                    } else if !dispatch.quiet {
                        outln!(
                            "audit cache: {action} {}, skipped {} for {}",
                            if *dry_run {
                                report.found.saturating_sub(report.skipped)
                            } else {
                                report.removed
                            },
                            report.skipped,
                            dispatch.root.display(),
                        );
                    }
                    ExitCode::from(code)
                }
                Err(error) => emit_input_error(
                    &format!(
                        "failed to remove audit caches for {}: {error}",
                        dispatch.root.display()
                    ),
                    dispatch.output,
                ),
            }
        }
        CacheCli::Prune { dry_run, limits } => {
            audit_cache_prune::run_audit_cache_prune(&audit_cache_prune::AuditCachePruneOptions {
                root: dispatch.root,
                config_path: dispatch.cli.config.as_ref(),
                allow_remote_extends: dispatch.cli.allow_remote_extends,
                dry_run: *dry_run,
                limits: (*limits).into(),
                output: dispatch.output,
                json_style: dispatch.json_style,
                quiet: dispatch.quiet,
            })
        }
    }
}

fn status(dispatch: &DispatchContext<'_>) -> ExitCode {
    let report = match base_worktree::remove_reusable_audit_caches(dispatch.root, true) {
        Ok(report) => report,
        Err(error) => {
            return emit_input_error(
                &format!("failed to inspect audit caches: {error}"),
                dispatch.output,
            );
        }
    };
    if matches!(dispatch.output, fallow_config::OutputFormat::Json) {
        let value = CacheStatusOutput {
            command: "cache status",
            root: dispatch.root.to_path_buf(),
            found: report.found,
        };
        return report::emit_kind_json(
            &value,
            "cache-status",
            dispatch.json_style,
            crate::exit_codes::EXIT_OK,
        );
    }
    if !dispatch.quiet {
        outln!(
            "Reusable audit caches for {}: {}",
            dispatch.root.display(),
            report.found
        );
    }
    ExitCode::SUCCESS
}
