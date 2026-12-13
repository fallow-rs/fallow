use fallow_types::envelope::TypeAwareMeta;
use fallow_types::semantic::SemanticCompleteness;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HumanStatus {
    Ok,
    Warning,
    Failure,
    Inactive,
}

impl HumanStatus {
    const fn prefix(self) -> &'static str {
        match self {
            Self::Ok => "[OK]",
            Self::Warning => "[W]",
            Self::Failure => "[X]",
            Self::Inactive => "[-]",
        }
    }
}

pub fn line(status: HumanStatus, message: impl std::fmt::Display) -> String {
    format!("{} {message}", status.prefix())
}

pub fn type_aware_meta_status(meta: &TypeAwareMeta) -> HumanStatus {
    // A pass that executed no query cannot be graded a success. `executed` is
    // the field the degraded path sets to mark exactly that, and the counted
    // dimensions below are all zero in that case, which would otherwise read
    // as a clean run.
    if !meta.executed {
        return HumanStatus::Inactive;
    }
    let identity_status = meta.identity.as_ref().map(|identity| identity.completeness);
    if identity_status == Some(SemanticCompleteness::Unavailable)
        || meta
            .queries
            .iter()
            .any(|query| query.status == SemanticCompleteness::Unavailable)
    {
        return HumanStatus::Inactive;
    }
    if identity_status == Some(SemanticCompleteness::Partial)
        || meta
            .queries
            .iter()
            .any(|query| query.status == SemanticCompleteness::Partial)
        || meta.abstained_count > 0
    {
        return HumanStatus::Warning;
    }
    HumanStatus::Ok
}

pub const fn semantic_status(status: SemanticCompleteness) -> HumanStatus {
    match status {
        SemanticCompleteness::Complete => HumanStatus::Ok,
        SemanticCompleteness::Partial => HumanStatus::Warning,
        SemanticCompleteness::Unavailable => HumanStatus::Inactive,
    }
}

/// Format sampled blocking diagnostics for each blocked project in human output.
///
/// Project configs, file paths, and messages pass through `display_text` so
/// terminal control sequences or line separators cannot break output lines.
pub fn format_type_aware_blocking_diagnostics(meta: &TypeAwareMeta) -> Vec<String> {
    let mut lines = Vec::new();
    for project in &meta.projects {
        if project.blocking_diagnostic_count == 0 && project.blocking_diagnostics.is_empty() {
            continue;
        }
        let count = project
            .blocking_diagnostic_count
            .max(project.blocking_diagnostics.len());
        let noun = if count == 1 {
            "blocking diagnostic"
        } else {
            "blocking diagnostics"
        };
        let config = fallow_output::display_text(&project.config);
        if project.blocking_diagnostics.is_empty() {
            lines.push(format!("  {config} ({count} {noun})"));
            continue;
        }
        lines.push(format!("  {config} ({count} {noun}):"));
        for diagnostic in &project.blocking_diagnostics {
            let kind = diagnostic.kind.as_str();
            let message = fallow_output::display_text(&diagnostic.message);
            let location = match (&diagnostic.file, diagnostic.line) {
                (Some(file), Some(line)) => {
                    format!(" {}:{}", fallow_output::display_text(file), line)
                }
                (Some(file), None) => format!(" {}", fallow_output::display_text(file)),
                (None, _) => String::new(),
            };
            lines.push(format!(
                "    [{kind}]{location} TS{}: {message}",
                diagnostic.code
            ));
        }
        if count > project.blocking_diagnostics.len() {
            let remaining = count - project.blocking_diagnostics.len();
            lines.push(format!("    ... and {remaining} more"));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::envelope::{
        TypeAwareBlockingDiagnostic, TypeAwareBlockingDiagnosticKind, TypeAwareProjectMeta,
        TypeAwareProjectSource, TypeAwareProjectStatus,
    };
    use fallow_types::semantic::SemanticGapReason;

    #[test]
    fn status_prefixes_are_stable_and_scannable() {
        assert_eq!(line(HumanStatus::Ok, "ready"), "[OK] ready");
        assert_eq!(line(HumanStatus::Warning, "partial"), "[W] partial");
        assert_eq!(line(HumanStatus::Failure, "failed"), "[X] failed");
        assert_eq!(
            line(HumanStatus::Inactive, "unavailable"),
            "[-] unavailable"
        );
    }

    #[test]
    fn a_pass_that_never_executed_is_not_graded_ok() {
        let degraded = TypeAwareMeta {
            executed: false,
            warning_count: 1,
            warnings: vec!["type-aware refinement unavailable".to_owned()],
            ..TypeAwareMeta::default()
        };
        assert_eq!(type_aware_meta_status(&degraded), HumanStatus::Inactive);

        let executed = TypeAwareMeta {
            executed: true,
            ..TypeAwareMeta::default()
        };
        assert_eq!(type_aware_meta_status(&executed), HumanStatus::Ok);
    }

    #[test]
    fn blocking_diagnostics_format_sanitizes_control_chars_and_handles_overflow() {
        let meta = TypeAwareMeta {
            executed: true,
            projects: vec![
                TypeAwareProjectMeta {
                    config: "tsconfig.json".to_owned(),
                    source: TypeAwareProjectSource::Auto,
                    status: TypeAwareProjectStatus::Unavailable,
                    reason_code: Some(SemanticGapReason::BlockingDiagnostics),
                    blocking_diagnostic_count: 7,
                    blocking_diagnostics: vec![
                        TypeAwareBlockingDiagnostic {
                            kind: TypeAwareBlockingDiagnosticKind::Bind,
                            file: Some("src/options.d.ts".to_owned()),
                            line: Some(2),
                            code: 2300,
                            message: "Duplicate identifier 'Options'.".to_owned(),
                        },
                        TypeAwareBlockingDiagnostic {
                            kind: TypeAwareBlockingDiagnosticKind::Program,
                            file: None,
                            line: None,
                            code: 6053,
                            message: "Bad\x1b[31m\nmsg\u{2028}here".to_owned(),
                        },
                    ],
                    ..TypeAwareProjectMeta::default()
                },
                TypeAwareProjectMeta {
                    config: "packages/legacy/tsconfig.json".to_owned(),
                    source: TypeAwareProjectSource::Explicit,
                    status: TypeAwareProjectStatus::Unavailable,
                    reason_code: Some(SemanticGapReason::BlockingDiagnostics),
                    blocking_diagnostic_count: 1,
                    blocking_diagnostics: Vec::new(),
                    ..TypeAwareProjectMeta::default()
                },
            ],
            ..TypeAwareMeta::default()
        };

        let lines = format_type_aware_blocking_diagnostics(&meta);
        assert_eq!(lines[0], "  tsconfig.json (7 blocking diagnostics):");
        assert_eq!(
            lines[1],
            "    [bind] src/options.d.ts:2 TS2300: Duplicate identifier 'Options'."
        );
        assert!(lines[2].starts_with("    [program] TS6053: "));
        assert!(!lines[2].contains('\x1b'));
        assert!(!lines[2].contains('\n'));
        assert!(!lines[2].contains('\u{2028}'));
        assert_eq!(lines[3], "    ... and 5 more");
        assert_eq!(
            lines[4],
            "  packages/legacy/tsconfig.json (1 blocking diagnostic)"
        );
        assert_eq!(lines.len(), 5);
    }
}
