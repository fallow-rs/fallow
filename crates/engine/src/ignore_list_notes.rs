//! The `duplication.ignore` and `health.ignore` globs that match no file, as
//! `workspace_diagnostics[]` entries of the run that reads the setting
//! (issue #5202). The dead-code envelope reports the same entries through
//! [`crate::dead_code::config_pattern_diagnostics`].

use fallow_config::{ResolvedConfig, WorkspaceDiagnostic, WorkspaceDiagnosticKind};
use fallow_types::discover::DiscoveredFile;

/// One `duplication-ignore-unmatched` entry per `duplication.ignore` glob that
/// matches none of `files` and no other project file, in config order.
#[must_use]
pub fn duplication_ignore_diagnostics(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
) -> Vec<WorkspaceDiagnostic> {
    unmatched(config, &config.duplication.ignore, files, |pattern| {
        WorkspaceDiagnosticKind::DuplicationIgnoreUnmatched { pattern }
    })
}

/// One `health-ignore-unmatched` entry per `health.ignore` glob that matches
/// none of `files` and no other project file, in config order.
#[must_use]
pub(crate) fn health_ignore_diagnostics(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
) -> Vec<WorkspaceDiagnostic> {
    unmatched(config, &config.health.ignore, files, |pattern| {
        WorkspaceDiagnosticKind::HealthIgnoreUnmatched { pattern }
    })
}

/// A `--production` run analyzes fewer files, so a glob for test files
/// matches no file of that run. Such a run reports no entry, like the
/// dead-code envelope.
fn unmatched(
    config: &ResolvedConfig,
    patterns: &[String],
    files: &[DiscoveredFile],
    kind: impl Fn(String) -> WorkspaceDiagnosticKind,
) -> Vec<WorkspaceDiagnostic> {
    if config.production() || patterns.is_empty() {
        return Vec::new();
    }
    let hits = config
        .path_glob_effect(&[patterns], files.iter().map(|file| file.path.as_path()))
        .into_iter()
        .next()
        .unwrap_or_default();
    patterns
        .iter()
        .zip(hits)
        .filter(|(_, hit)| !hit)
        .map(|(pattern, _)| {
            WorkspaceDiagnostic::new(&config.root, config.root.clone(), kind(pattern.clone()))
                .into_root_relative(&config.root)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::programmatic::{AnalysisOptions, ComplexityOptions, run_health};
    use fallow_types::workspace::WorkspaceDiagnosticKind;

    #[test]
    fn programmatic_health_reports_only_unmatched_health_ignore_globs() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"health-ignore-api","type":"module","main":"src/index.ts"}"#,
        )
        .expect("write package");
        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::create_dir_all(root.join("docs")).expect("create docs");
        std::fs::write(root.join("src/index.ts"), "export const entry = 1;\n")
            .expect("write entry");
        std::fs::write(root.join("src/ignored.ts"), "export const ignored = 2;\n")
            .expect("write ignored");
        std::fs::write(root.join("docs/guide.md"), "# Guide\n").expect("write md");
        std::fs::write(
            root.join(".fallowrc.json"),
            serde_json::to_vec(&serde_json::json!({
                "health": {
                    "ignore": ["src/ignored.ts", "docs/*.md", "missing/*.ts"]
                }
            }))
            .expect("serialize config"),
        )
        .expect("write config");

        let run = run_health(&ComplexityOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_path_buf()),
                ..AnalysisOptions::default()
            },
            ..ComplexityOptions::default()
        })
        .expect("health succeeds");

        let unmatched: Vec<&str> = run
            .workspace_diagnostics
            .iter()
            .filter_map(|diag| match &diag.kind {
                WorkspaceDiagnosticKind::HealthIgnoreUnmatched { pattern } => {
                    Some(pattern.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(unmatched, vec!["missing/*.ts"]);
    }
}
