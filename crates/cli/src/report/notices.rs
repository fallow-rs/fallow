//! The run notices on stderr: one `Note:` line for each notice of a run, in
//! the human output format and without `--quiet`. The machine formats carry
//! the notices in `workspace_diagnostics` and print no note.

use std::sync::Mutex;

use fallow_config::{OutputFormat, PlannedAnalysis, WorkspaceDiagnostic, WorkspaceDiagnosticKind};
use rustc_hash::FxHashSet;

/// Print a `Note:` line for each run notice of `diagnostics`. The config
/// loader already warns about a shadowed config file and an unknown security
/// category, so those kinds print no second line.
pub fn print_run_notices(diagnostics: &[WorkspaceDiagnostic], output: OutputFormat, quiet: bool) {
    if quiet || !matches!(output, OutputFormat::Human) {
        return;
    }
    for message in notes(diagnostics) {
        eprintln!("Note: {message}");
    }
}

/// The messages of `diagnostics` that print as a note, without the messages
/// that the process printed before. `fallow watch` resolves the run again on
/// each reload, and the notices of one config do not change between reloads.
fn notes(diagnostics: &[WorkspaceDiagnostic]) -> Vec<&str> {
    static PRINTED: Mutex<Option<FxHashSet<String>>> = Mutex::new(None);
    let mut guard = PRINTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let printed = guard.get_or_insert_with(FxHashSet::default);
    let fresh = diagnostics
        .iter()
        .filter(|diagnostic| note_kind(&diagnostic.kind))
        .map(|diagnostic| diagnostic.message.as_str())
        .filter(|message| printed.insert((*message).to_owned()))
        .collect();
    drop(guard);
    fresh
}

const fn note_kind(kind: &WorkspaceDiagnosticKind) -> bool {
    kind.is_run_notice()
        && !matches!(
            kind,
            WorkspaceDiagnosticKind::PluginFilesIgnored { .. }
                | WorkspaceDiagnosticKind::ConfigFileShadowed { .. }
                | WorkspaceDiagnosticKind::UnknownSecurityCategory { .. }
        )
}

/// Record that `flag` had no effect on `analysis` of `run`: the
/// notice goes into the workspace diagnostics of the run, which every
/// analysis of the run folds into its output, and prints as a note.
pub fn record_inert_flag(
    run: &fallow_engine::resolved_run::ResolvedRun,
    flag: &str,
    analysis: PlannedAnalysis,
    config_key: &str,
    output: OutputFormat,
    quiet: bool,
) {
    let root = run.root().value();
    let notice = WorkspaceDiagnostic::new(
        root,
        root.clone(),
        WorkspaceDiagnosticKind::InertFlag {
            flag: flag.to_owned(),
            analysis: analysis.wire_name().to_owned(),
            reason: "off-by-config".to_owned(),
            key: Some(config_key.to_owned()),
        },
    )
    .into_root_relative(root);
    print_run_notices(std::slice::from_ref(&notice), output, quiet);
    if let Some(config) = run.mode_config() {
        fallow_config::append_workspace_diagnostics(config, vec![notice]);
    }
}

/// The run notices of an audit, for the notes on stderr.
pub fn audit_run_notices(result: &crate::audit::AuditResult) -> Vec<WorkspaceDiagnostic> {
    fallow_output::audit_output::audit_run_notices(audit_section_diagnostics(result).ran())
}

/// The root `workspace_diagnostics` of the JSON report of an audit.
pub fn audit_root_diagnostics(result: &crate::audit::AuditResult) -> Vec<WorkspaceDiagnostic> {
    let (check, health, duplication) = (&result.check, &result.health, &result.duplication);
    let config = check
        .as_ref()
        .map(|check| &check.config)
        .or_else(|| health.as_ref().map(|health| &health.config))
        .or_else(|| duplication.as_ref().map(|duplication| &duplication.config));
    config.map_or_else(Vec::new, |config| {
        fallow_output::audit_output::audit_root_diagnostics(
            audit_section_diagnostics(result),
            &config.root,
        )
    })
}

fn audit_section_diagnostics(
    result: &crate::audit::AuditResult,
) -> fallow_output::audit_output::AuditSectionDiagnostics<'_> {
    fallow_output::audit_output::AuditSectionDiagnostics {
        dead_code: result
            .check
            .as_ref()
            .map(|check| check.workspace_diagnostics.as_slice()),
        duplication: result
            .duplication
            .as_ref()
            .map(|duplication| duplication.workspace_diagnostics.as_slice()),
        duplication_reuses_files: result.duplication.as_ref().is_some_and(|duplication| {
            duplication
                .flags
                .contains(crate::duplication::DuplicationResultFlags::REUSES_FILES)
        }),
        health: result
            .health
            .as_ref()
            .map(|health| health.workspace_diagnostics.as_slice()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn a_notice_prints_once_per_process() {
        let root = Path::new("/project");
        let notice = WorkspaceDiagnostic::new(
            root,
            root.to_path_buf(),
            WorkspaceDiagnosticKind::EnvValueIgnored {
                name: "FALLOW_PRODUCTION_ONCE_PER_PROCESS".to_owned(),
            },
        );
        let notices = std::slice::from_ref(&notice);
        assert_eq!(notes(notices), [notice.message.as_str()]);
        assert!(
            notes(notices).is_empty(),
            "a second resolve of the run, such as a watch reload, prints no repeat"
        );
    }
}
