//! Stale `code-duplication` suppression markers (issue #5406).
//!
//! A marker is used when a clone instance would be reported at its place
//! without the markers:
//!
//! - a next-line marker: an instance covers the line below the marker;
//! - a range: an instance lies in the range or reaches into it;
//! - a file marker: the file holds an instance.
//!
//! Usage is counted before `ignoredClones`, `minOccurrences` and the
//! baseline, so a change of those settings does not make a marker stale.
//!
//! The main detection proves usage for each marker whose clone it finds.
//! A file marker or a range hides its clone from the main detection, so a
//! check pass then runs over the unmasked corpus, focused on the files that
//! hold a marker that is not proven yet.

use std::path::{Path, PathBuf};

use fallow_types::results::{StaleSuppression, SuppressionOrigin};
use fallow_types::suppress::SuppressionScope;
use rustc_hash::{FxHashMap, FxHashSet};

use super::detect::CloneDetector;
use super::normalize::NormalizationPlan;
use super::types::{CloneGroup, DuplicationConfig};
use super::{TokenizedFile, near, shingle_filter};
use crate::suppress::{Rule, Suppression};

/// The `code-duplication` markers of one file, each with its usage flag.
struct FileMarkers {
    markers: Vec<Suppression>,
    used: Vec<bool>,
    /// The `stale-suppression` comments of the file. Such a comment hides
    /// the stale finding of the marker below it (issue #5580).
    stale_hiders: Vec<Suppression>,
}

impl FileMarkers {
    /// The markers of a file, or `None` when it has no `code-duplication`
    /// marker.
    fn of(suppressions: &[Suppression]) -> Option<Self> {
        let markers = duplication_markers(suppressions);
        if markers.is_empty() {
            return None;
        }
        let stale_hiders = suppressions
            .iter()
            .filter(|s| s.finding_kind_target() == Some(Rule::StaleSuppression))
            .cloned()
            .collect();
        Some(Self {
            used: vec![false; markers.len()],
            markers,
            stale_hiders,
        })
    }
}

/// The stale-marker check of one detection run.
pub(super) struct StaleMarkerCheck {
    usage: MarkerUsage,
    /// The unmasked token data for the check pass, when a file marker or a
    /// range hides tokens from the main detection.
    check_corpus: Option<Vec<TokenizedFile>>,
}

impl StaleMarkerCheck {
    /// Collect the markers and copy the token data that a check pass needs.
    /// Call this before the range mask and before the files that a file
    /// marker hides leave `files`.
    pub(super) fn prepare(
        files: &[TokenizedFile],
        small_files: &[super::SmallFileMarkers],
        focus_files: Option<&FxHashSet<PathBuf>>,
        config: &DuplicationConfig,
    ) -> Self {
        let usage = if config.check_stale_markers {
            MarkerUsage::collect(files, small_files, focus_files)
        } else {
            MarkerUsage::default()
        };
        let check_corpus = (!usage.is_empty() && corpus_hides_tokens(files))
            .then(|| check_pass_corpus(files, &usage.unproven_files(), config));
        Self {
            usage,
            check_corpus,
        }
    }

    /// Record the usage that the main detection found, run the check pass
    /// when markers stay unproven, and return the stale markers.
    /// `normalization` is the plan that gave the hashes of the corpus.
    pub(super) fn finish(
        mut self,
        groups: &[CloneGroup],
        detector: &CloneDetector,
        config: &DuplicationConfig,
        normalization: NormalizationPlan,
    ) -> Vec<StaleSuppression> {
        self.usage.record(groups);
        if let Some(corpus) = self.check_corpus {
            let unproven = self.usage.unproven_files();
            if !unproven.is_empty() {
                run_check_pass(
                    &mut self.usage,
                    corpus,
                    &unproven,
                    detector,
                    config,
                    normalization,
                );
            }
        }
        self.usage.into_stale()
    }
}

/// The `code-duplication` markers of the corpus and their usage.
#[derive(Default)]
struct MarkerUsage {
    files: FxHashMap<PathBuf, FileMarkers>,
}

pub(super) const fn is_duplication_marker(suppression: &Suppression) -> bool {
    matches!(
        suppression.finding_kind_target(),
        Some(Rule::CodeDuplication)
    )
}

/// Whether a clone instance on the lines `start..=end` uses `marker`.
const fn instance_uses(marker: &Suppression, start: usize, end: usize) -> bool {
    match marker.scope {
        SuppressionScope::File => true,
        SuppressionScope::Line => {
            let line = marker.line as usize;
            start <= line && line <= end
        }
        SuppressionScope::Range { end_line } => {
            start < end_line as usize && end >= marker.line as usize
        }
    }
}

/// The `code-duplication` markers of a suppression list.
fn duplication_markers(suppressions: &[Suppression]) -> Vec<Suppression> {
    suppressions
        .iter()
        .filter(|suppression| is_duplication_marker(suppression))
        .cloned()
        .collect()
}

/// The suppressions that the stale-marker check of a file reads: its
/// `code-duplication` markers and its `stale-suppression` comments. Empty
/// when the file has no `code-duplication` marker.
pub(super) fn stale_check_markers(suppressions: &[Suppression]) -> Vec<Suppression> {
    if !suppressions.iter().any(is_duplication_marker) {
        return Vec::new();
    }
    suppressions
        .iter()
        .filter(|suppression| {
            is_duplication_marker(suppression)
                || suppression.finding_kind_target() == Some(Rule::StaleSuppression)
        })
        .cloned()
        .collect()
}

impl MarkerUsage {
    /// Collect the markers of `files` and of `small_files`, the files too
    /// small to hold a clone. With `focus_files`, only the markers of the
    /// focus files count.
    fn collect(
        files: &[TokenizedFile],
        small_files: &[super::SmallFileMarkers],
        focus_files: Option<&FxHashSet<PathBuf>>,
    ) -> Self {
        // The detector compares focus paths in this form too.
        let focus: Option<FxHashSet<PathBuf>> = focus_files.map(|focus| {
            focus
                .iter()
                .map(|path| dunce::simplified(path).to_path_buf())
                .collect()
        });
        let in_focus = |path: &Path| {
            focus
                .as_ref()
                .is_none_or(|focus| focus.contains(dunce::simplified(path)))
        };
        let mut usage = Self::default();
        let tokenized = files
            .iter()
            .filter(|file| in_focus(&file.path))
            .map(|file| (file.path.clone(), file.suppressions.as_slice()));
        let small = small_files
            .iter()
            .filter(|file| in_focus(&file.path))
            .map(|file| (file.path.clone(), file.suppressions.as_slice()));
        for (path, suppressions) in tokenized.chain(small) {
            if let Some(file) = FileMarkers::of(suppressions) {
                usage.files.insert(path, file);
            }
        }
        usage
    }

    fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Mark each marker that an instance of `groups` uses.
    fn record(&mut self, groups: &[CloneGroup]) {
        for instance in groups.iter().flat_map(|group| &group.instances) {
            let Some(file) = self.files.get_mut(&instance.file) else {
                continue;
            };
            for (marker, used) in file.markers.iter().zip(file.used.iter_mut()) {
                if !*used && instance_uses(marker, instance.start_line, instance.end_line) {
                    *used = true;
                }
            }
        }
    }

    /// The files that hold a marker that no instance used yet.
    fn unproven_files(&self) -> FxHashSet<PathBuf> {
        self.files
            .iter()
            .filter(|(_, file)| file.used.iter().any(|used| !used))
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// The stale suppressions, sorted by path and line.
    fn into_stale(self) -> Vec<StaleSuppression> {
        let mut stale: Vec<StaleSuppression> = self
            .files
            .into_iter()
            .flat_map(|(path, file)| {
                let hiders = file.stale_hiders;
                file.markers
                    .into_iter()
                    .zip(file.used)
                    .filter(move |(marker, used)| {
                        !used
                            && !hiders
                                .iter()
                                .any(|hider| hider.hides_stale_finding_on(marker.comment_line))
                    })
                    .map(move |(marker, _)| stale_entry(&path, &marker))
            })
            .collect();
        stale.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        stale
    }
}

fn stale_entry(path: &Path, marker: &Suppression) -> StaleSuppression {
    StaleSuppression {
        finding_id: None,
        path: path.to_path_buf(),
        line: marker.comment_line,
        col: 0,
        origin: SuppressionOrigin::Comment {
            finding_kind: marker.target_token(),
            reason: marker.reason.clone(),
            is_file_level: marker.scope == SuppressionScope::File,
            is_range: marker.range_end_line().is_some(),
            kind_known: true,
        },
        missing_reason: false,
        next_line_kinds: Vec::new(),
        next_line_blank: false,
        evidence: None,
        actions: StaleSuppression::actions_for(false),
        effective_severity: None,
    }
}

/// Whether a file marker or a range of the corpus hides tokens from the main
/// detection. Without one, the main detection sees every clone, and its
/// usage is final.
fn corpus_hides_tokens(files: &[TokenizedFile]) -> bool {
    files.iter().any(|file| {
        file.file_suppressed
            || file
                .suppressions
                .iter()
                .any(|suppression| suppression.range_end_line().is_some())
    })
}

/// The unmasked files that a check pass for `marker_files` can need: the
/// marker files and, for a large corpus, only the other files that share a
/// shingle with them.
fn check_pass_corpus(
    files: &[TokenizedFile],
    marker_files: &FxHashSet<PathBuf>,
    config: &DuplicationConfig,
) -> Vec<TokenizedFile> {
    // Near detection recomputes semantic hashes that can match even when exact
    // token hashes share no shingle, so keep the full unmasked corpus.
    if config.near || files.len() < config.min_corpus_size_for_shingle_filter {
        return files.to_vec();
    }
    // No shingle in the marker files means no marker file can hold a clone.
    let Some(mask) =
        shingle_filter::focus_candidate_mask(files, marker_files, config.min_tokens.max(1))
    else {
        return Vec::new();
    };
    files
        .iter()
        .zip(mask)
        .filter(|(_, keep)| *keep)
        .map(|(file, _)| file.clone())
        .collect()
}

/// Detect the clones that touch `focus` in the unmasked `corpus` and record
/// the markers that they use.
fn run_check_pass(
    usage: &mut MarkerUsage,
    mut corpus: Vec<TokenizedFile>,
    focus: &FxHashSet<PathBuf>,
    detector: &CloneDetector,
    config: &DuplicationConfig,
    normalization: NormalizationPlan,
) {
    super::shared_parse::hydrate_deferred_files(
        &mut corpus,
        super::tokenize::TypeStripping::for_config(config),
        config.ignore_imports,
        normalization,
    );
    if config.near {
        let near_groups = near::detect_near_clones(&near::NearDetectionInput {
            files: &corpus,
            min_tokens: config.min_tokens,
            min_lines: config.min_lines,
            skip_local: config.skip_local,
            focus_files: Some(focus),
        });
        let groups: Vec<CloneGroup> = near_groups
            .clone_groups
            .into_iter()
            .map(near::NearCloneGroup::into_clone_group)
            .collect();
        usage.record(&groups);
    }
    let report = detector.detect_tokenized(corpus, Some(focus), None);
    usage.record(&report.clone_groups);
}
