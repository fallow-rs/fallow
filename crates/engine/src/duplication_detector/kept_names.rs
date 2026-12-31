//! The renamed copies that structural matching misses because one file declares
//! a name that the other file imports (issue #8146).
//!
//! Structural matching replaces a reference to a module-level declaration, so
//! two copies match when each calls its own helper. An import keeps its name.
//! So a call of `format` differs between the file that declares `format` and a
//! file that imports it, and each such call splits the clone.
//!
//! No single hash fits both cases. In that mode the run thus also compares the
//! same tokens with the name of each module-level reference kept. The report
//! gets the groups that no structural group covers.

use std::path::PathBuf;

use fallow_config::DuplicationConfig;
use rayon::prelude::*;
use rustc_hash::FxHashSet;

use super::normalize::{
    HashedToken, IdentifierBlinding, NormalizationPlan, normalize_and_hash_plan,
};
use super::stale_markers::{StaleMarkerCheck, is_duplication_marker};
use super::tokenize::TokenStream;
use super::{PreparedCorpus, SmallFileMarkers, TokenizedFile};
use crate::duplication::CorpusTotals;

/// The hash of one token with its module-level name kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct KeptName {
    /// The index of the token in the hashed tokens of its file.
    pub(super) token: u32,
    pub(super) hash: u64,
}

/// The plan of the comparison that keeps module-level names, or `None` when
/// `plan` already treats these names as it treats an import.
fn kept_names_plan(plan: NormalizationPlan) -> Option<NormalizationPlan> {
    (plan.identifiers == IdentifierBlinding::LocalsOnly).then_some(NormalizationPlan {
        identifiers: IdentifierBlinding::NestedLocalsOnly,
        ..plan
    })
}

/// The tokens that [`kept_names_plan`] hashes in another way than `plan`, which
/// gave `hashed`.
pub(super) fn kept_names(
    tokens: &TokenStream,
    hashed: &[HashedToken],
    plan: NormalizationPlan,
) -> Vec<KeptName> {
    let Some(kept_plan) = kept_names_plan(plan) else {
        return Vec::new();
    };
    if !tokens.has_module_level_references() {
        return Vec::new();
    }
    normalize_and_hash_plan(tokens, kept_plan)
        .iter()
        .zip(hashed)
        .zip(0_u32..)
        .filter(|((kept, hashed), _)| kept.hash != hashed.hash)
        .map(|((kept, _), token)| KeptName {
            token,
            hash: kept.hash,
        })
        .collect()
}

impl PreparedCorpus {
    /// The tokens of the comparison that keeps module-level names, for the
    /// corpus with `files`. `None` when that comparison cannot find a clone.
    pub(super) fn with_kept_names(
        files: &[TokenizedFile],
        small_files: &[SmallFileMarkers],
        (totals, test_totals): (CorpusTotals, Option<CorpusTotals>),
        focus_files: Option<&FxHashSet<PathBuf>>,
        config: &DuplicationConfig,
    ) -> Option<Box<Self>> {
        let normalization = kept_names_plan(NormalizationPlan::for_config(config))?;
        let config = kept_names_config(config);
        let mut file_data = files_with_kept_names(files, config.check_stale_markers);
        if file_data.is_empty() {
            return None;
        }
        let stale_check = StaleMarkerCheck::prepare(&file_data, small_files, focus_files, &config);
        file_data.retain(|file| !file.file_suppressed);
        Some(Box::new(Self {
            normalization,
            file_data,
            totals,
            test_totals,
            stale_check,
            already_focus_filtered: false,
            exact: None,
            kept_names: None,
        }))
    }
}

/// The config of the comparison. The structural one finds the near clones.
pub(super) fn kept_names_config(config: &DuplicationConfig) -> DuplicationConfig {
    DuplicationConfig {
        near: false,
        ..config.clone()
    }
}

/// The files that can hold a clone only when module-level names are kept, with
/// the hashes of that comparison.
///
/// Such a clone has a name that is module-level in one instance and not in
/// another. So each of its instances holds a name that the corpus uses in both
/// ways, and a file without such a name is left out. With `check_markers`, a file
/// with a `code-duplication` marker stays, because each comparison must check the
/// same markers.
fn files_with_kept_names(files: &[TokenizedFile], check_markers: bool) -> Vec<TokenizedFile> {
    let kept: FxHashSet<u64> = files
        .iter()
        .flat_map(|file| file.kept_names.iter().map(|name| name.hash))
        .collect();
    if kept.is_empty() {
        return Vec::new();
    }
    let shared = files
        .par_iter()
        .fold(FxHashSet::default, |mut shared: FxHashSet<u64>, file| {
            shared.extend(
                file.hashed_tokens
                    .iter()
                    .map(|token| token.hash)
                    .filter(|hash| kept.contains(hash)),
            );
            shared
        })
        .reduce(FxHashSet::default, |mut left, mut right| {
            if left.len() < right.len() {
                std::mem::swap(&mut left, &mut right);
            }
            left.extend(right);
            left
        });
    if shared.is_empty() {
        return Vec::new();
    }
    files
        .par_iter()
        .filter(|file| {
            (check_markers && file.suppressions.iter().any(is_duplication_marker))
                || file
                    .kept_names
                    .iter()
                    .any(|name| shared.contains(&name.hash))
                || file
                    .hashed_tokens
                    .iter()
                    .any(|token| shared.contains(&token.hash))
        })
        .map(|file| {
            let mut file = file.clone();
            for name in std::mem::take(&mut file.kept_names) {
                if let Some(token) = file.hashed_tokens.get_mut(name.token as usize) {
                    token.hash = name.hash;
                }
            }
            file
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fallow_config::{DetectionMode, DuplicationConfig};
    use fallow_types::discover::{DiscoveredFile, FileId};
    use rustc_hash::FxHashSet;

    use super::super::detect_duplication;

    const DECLARATION: &str = "export const format = (value: string) => value.trim();\n";
    const IMPORT: &str = "import { format } from './0';\n";

    fn invoice(items: &str, item: &str, helper: &str) -> String {
        format!(
            "export function invoice({items}: any[]) {{
  const lines = [];
  let total = 0;
  for (const {item} of {items}) {{
    const price = {item}.price * {item}.quantity;
    const label = {helper}({item}.name);
    if ({item}.discount > 0 && {item}.member) total -= {item}.discount;
    lines.push({helper}(label) + price);
    total += price;
  }}
  lines.push('total: ' + total);
  return lines;
}}
"
        )
    }

    fn write_files(root: &Path, sources: &[&str]) -> Vec<DiscoveredFile> {
        sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                let path = root.join(format!("{index}.ts"));
                std::fs::write(&path, source).expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path,
                    size_bytes: source.len() as u64,
                }
            })
            .collect()
    }

    /// The first line, the last line and the file of each instance.
    fn structural_groups(
        root: &Path,
        files: &[DiscoveredFile],
        focus: Option<&FxHashSet<std::path::PathBuf>>,
        cache_root: Option<&Path>,
    ) -> Vec<Vec<(String, usize, usize)>> {
        let config = DuplicationConfig {
            mode: DetectionMode::Structural,
            min_corpus_size_for_token_cache: 0,
            min_corpus_size_for_shingle_filter: 0,
            ..DuplicationConfig::default()
        };
        detect_duplication(root, files, &config, focus, cache_root)
            .report
            .clone_groups
            .iter()
            .map(|group| {
                group
                    .instances
                    .iter()
                    .map(|instance| {
                        let name = instance.file.file_name().expect("file name");
                        (
                            name.to_string_lossy().into_owned(),
                            instance.start_line,
                            instance.end_line,
                        )
                    })
                    .collect()
            })
            .collect()
    }

    /// The run takes the tokens from the parse, from the token cache, and from
    /// the reader of a changed-files run.
    #[test]
    fn a_renamed_copy_that_imports_a_helper_of_the_original_is_a_clone() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        let original = format!("{DECLARATION}{}", invoice("items", "item", "format"));
        let copy = format!("{IMPORT}{}", invoice("rows", "row", "format"));
        let files = write_files(root, &[&original, &copy]);
        let expected = vec![vec![("0.ts".to_owned(), 2, 14), ("1.ts".to_owned(), 2, 14)]];

        assert_eq!(structural_groups(root, &files, None, None), expected);
        let cache = root.join(".fallow");
        for run in ["cold", "warm"] {
            assert_eq!(
                structural_groups(root, &files, None, Some(&cache)),
                expected,
                "{run} cache"
            );
        }
        for file in &files {
            let focus = std::iter::once(file.path.clone()).collect();
            assert_eq!(
                structural_groups(root, &files, Some(&focus), None),
                expected,
                "focus on {}",
                file.path.display()
            );
        }
    }

    #[test]
    fn a_copy_that_imports_another_helper_is_not_a_clone() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let original = format!("{DECLARATION}{}", invoice("items", "item", "format"));
        // The name `format` is in both files, so the comparison runs.
        let other = format!(
            "import {{ format, parse }} from './0';\nformat('');\n{}",
            invoice("rows", "row", "parse")
        );
        let files = write_files(dir.path(), &[&original, &other]);

        assert!(structural_groups(dir.path(), &files, None, None).is_empty());
    }

    /// The fixed names must not replace the structural groups.
    #[test]
    fn copies_that_each_declare_their_own_helper_stay_one_clone() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let source = |helper: &str, item: &str| {
            format!(
                "const {helper} = (value: string) => value.trim();\n{}",
                invoice("rows", item, helper)
            )
        };
        let importer = format!("{IMPORT}{}", invoice("list", "entry", "format"));
        let files = write_files(
            dir.path(),
            &[
                &source("format", "item"),
                &source("clean", "row"),
                &importer,
            ],
        );

        assert_eq!(
            structural_groups(dir.path(), &files, None, None),
            [
                vec![("0.ts".to_owned(), 1, 14), ("1.ts".to_owned(), 1, 14)],
                vec![("0.ts".to_owned(), 2, 14), ("2.ts".to_owned(), 2, 14)],
            ]
        );
    }

    /// A file marker hides the only copy that keeps the name `format`. The
    /// cache defers the other file, so the check pass hashes it again.
    #[test]
    fn a_marker_that_hides_such_a_copy_is_not_stale() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        let original = format!("{DECLARATION}{}", invoice("items", "item", "format"));
        let copy = |helper: &str| {
            format!(
                "// fallow-ignore-file code-duplication\n{IMPORT}import {{ parse }} from 'parser';\n{}",
                invoice("rows", "row", helper)
            )
        };
        let files = write_files(root, &[&original, &copy("format"), &copy("parse")]);
        let config = DuplicationConfig {
            mode: DetectionMode::Structural,
            min_corpus_size_for_token_cache: 0,
            ..DuplicationConfig::default()
        };
        let cache = root.join(".fallow");
        for run in ["cold", "warm"] {
            let report = detect_duplication(root, &files, &config, None, Some(&cache)).report;
            let stale: Vec<_> = report
                .stale_suppressions
                .iter()
                .map(|stale| stale.path.file_name().expect("file name"))
                .collect();
            assert_eq!(stale, ["2.ts"], "{run} cache");
        }
    }
}
