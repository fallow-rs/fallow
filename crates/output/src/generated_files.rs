//! Shared detail rows and per-file totals for human and Markdown reports.

use std::path::Path;

use fallow_io::read_guard::{read_prefix_inside_resolved, resolve_root};
use fallow_types::finding_meta::rule_for_result_key;
use fallow_types::generated_file::{has_report_header, is_generated_file};
use fallow_types::output_dead_code::ConfidenceReason;
use fallow_types::path_util::display_relative;
use fallow_types::results::{AnalysisResults, GeneratedFiles};
use rustc_hash::FxHashMap;

/// Detail rows and generated file summaries for one report or group.
/// Read totals and metadata from the original results.
pub struct ReportFindings<'a> {
    original: &'a AnalysisResults,
    details: Option<Box<AnalysisResults>>,
    /// Each row contains the relative path and counts per rule.
    pub generated: Vec<(String, String)>,
}

impl<'a> ReportFindings<'a> {
    /// Group generated files before a renderer applies its display limits.
    #[must_use]
    pub fn new(results: &'a AnalysisResults, root: &Path) -> Self {
        let headers = match &results.generated_files {
            GeneratedFiles::Targeted => {
                return Self {
                    original: results,
                    details: None,
                    generated: Vec::new(),
                };
            }
            GeneratedFiles::Headers(paths) => Some(paths),
            GeneratedFiles::Unknown => None,
        };
        let mut files = if headers.is_some() {
            FxHashMap::default()
        } else {
            generated_paths(results)
        };
        let canonical = std::cell::LazyCell::new(|| resolve_root(root).ok());
        let (counts, details) = results.file_summary(|path| {
            *files.entry(path).or_insert_with(|| {
                let relative = match path.strip_prefix(root) {
                    Ok(relative) => relative,
                    Err(_) if path.is_relative() => path,
                    Err(_) => return false,
                };
                is_generated_file(relative, "")
                    || match headers {
                        Some(paths) => paths.contains(path),
                        None => canonical
                            .as_deref()
                            .is_some_and(|base| marked_file(root, base, relative)),
                    }
            })
        });
        let generated = counts
            .into_iter()
            .map(|(path, counts)| {
                let parts = counts
                    .into_iter()
                    .map(|(key, count)| {
                        let rule =
                            rule_for_result_key(key).map_or(key, |rule| rule.descriptor().code);
                        format!("{count} {rule}")
                    })
                    .collect::<Vec<_>>();
                (display_relative(root, path), parts.join(", "))
            })
            .collect();
        Self {
            original: results,
            details,
            generated,
        }
    }

    /// The findings that retain individual rows.
    #[must_use]
    pub fn details(&self) -> &AnalysisResults {
        self.details.as_deref().unwrap_or(self.original)
    }
}

/// Saved reports can identify generated files even without a source tree.
fn generated_paths(results: &AnalysisResults) -> FxHashMap<&Path, bool> {
    let mut files = FxHashMap::default();
    for finding in &results.unused_files {
        if finding
            .confidence_reasons
            .contains(&ConfidenceReason::GeneratedFile)
        {
            files.insert(finding.file.path.as_path(), true);
        }
    }
    for finding in &results.unused_exports {
        if finding
            .confidence_reasons
            .contains(&ConfidenceReason::GeneratedFile)
        {
            files.insert(finding.export.path.as_path(), true);
        }
    }
    for finding in &results.unused_types {
        if finding
            .confidence_reasons
            .contains(&ConfidenceReason::GeneratedFile)
        {
            files.insert(finding.export.path.as_path(), true);
        }
    }
    files
}

/// Some findings, such as unused members, carry no header facts. Read
/// only the header of a regular file below the report root.
fn marked_file(root: &Path, canonical_root: &Path, relative: &Path) -> bool {
    read_prefix_inside_resolved(root, canonical_root, relative, 8192)
        .is_ok_and(|bytes| has_report_header(&String::from_utf8_lossy(&bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::output_dead_code::UnusedFileFinding;
    use fallow_types::results::UnusedFile;

    #[test]
    fn a_directory_outside_the_root_cannot_mark_a_file_as_generated() {
        let mut results = AnalysisResults::default();
        let outside = std::env::temp_dir().join("generated/project/src/plain.ts");
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: outside,
            }));
        let view = ReportFindings::new(&results, Path::new("other-project"));
        assert!(view.generated.is_empty());
    }

    #[test]
    fn a_large_file_is_marked_by_its_header() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let root = std::fs::canonicalize(dir.path()).expect("canonical root");
        let body = "x;".repeat(8192);
        std::fs::write(root.join("a.ts"), format!("// @generated\n{body}")).expect("marked file");
        std::fs::write(root.join("b.ts"), body).expect("plain file");
        assert!(marked_file(&root, &root, Path::new("a.ts")));
        assert!(!marked_file(&root, &root, Path::new("b.ts")));
    }
}
