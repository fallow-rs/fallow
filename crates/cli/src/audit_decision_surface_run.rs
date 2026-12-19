//! The standalone `fallow audit --decisions` command.

use crate::audit::AuditFlags;
use std::process::ExitCode;

use fallow_engine::resolved_run::ResolvedRun;

use super::{AuditOptions, AuditTypeAwareOptions, execute_audit_for_host, type_aware_require_exit};

/// Run the standalone `fallow audit --decisions` command: the separable, cheap
/// apex. Executes the SAME changed-code analysis the review brief runs (it is
/// the brief path, NOT the full project pipeline), then emits ONLY the decision
/// surface envelope. The surface is advisory, so the command exits 0. The one
/// exception is the `--type-aware-require` gate, which fails as it does for
/// `fallow audit --brief`.
pub fn run_decision_surface(
    opts: &AuditOptions<'_>,
    head: &ResolvedRun,
    type_aware: AuditTypeAwareOptions<'_>,
) -> ExitCode {
    // Force brief mode: the decision surface is only computed on the brief path.
    let brief_opts = AuditOptions {
        flags: opts.flags.with(AuditFlags::BRIEF),
        scope: opts.scope.clone(),
        ..*opts
    };
    match execute_audit_for_host(&brief_opts, type_aware, opts.root, head) {
        Ok(result) => {
            super::notes::record_incomplete_comparison(&brief_opts, &result);
            let report_exit = crate::audit_brief::print_decision_surface_result(
                &result,
                opts.flags.contains(AuditFlags::QUIET),
                opts.json_style,
            );
            if result.shallow_clone_without_base {
                super::notes::note_empty_audit_scope(&result);
                return crate::exit_codes::exit_invalid_input();
            }
            if report_exit != ExitCode::SUCCESS {
                return report_exit;
            }
            type_aware_require_exit(&result)
        }
        Err(code) => code,
    }
}
