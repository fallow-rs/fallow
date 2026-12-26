//! Gitignore rules for the missing targets of unresolved imports.
//!
//! A relative import of a build output (`../dist/out.js`) or of generated code
//! (`./generated/client`) does not resolve before the build runs. The same
//! applies to a package subpath (`store/enums`) whose `exports` entry names
//! generated code. When the repository ignores the target path, the import is
//! not a defect of the source, so the unresolved-import check does not report
//! it.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use rustc_hash::FxHashMap;

use crate::plugins::config_parser::lexical_normalize;

/// The ignore files that apply to the directory that holds them. A later file
/// overrides an earlier one, so `.ignore` overrides `.gitignore`, as in source
/// discovery.
const DIR_IGNORE_FILES: [&str; 2] = [".gitignore", ".ignore"];

/// Matches the missing target of an unresolved import against the ignore
/// files of the git repository that holds the project root.
///
/// The machine global excludes file is not read, because a rule there would
/// change the findings from one machine to another. The repository root and
/// each matcher are found on the first query that needs them, so a project
/// without such unresolved imports reads no ignore file.
pub(super) struct GitignoredTargets<'a> {
    root: &'a Path,
    repo_root: OnceCell<Option<PathBuf>>,
    /// Cached per-directory ignore matcher. `None` means the directory does not
    /// exist on disk or has no `.gitignore`/`.ignore` rules.
    dir_matchers: FxHashMap<PathBuf, Option<Gitignore>>,
    exclude: OnceCell<Option<Gitignore>>,
}

impl<'a> GitignoredTargets<'a> {
    pub(super) fn new(root: &'a Path) -> Self {
        Self {
            root,
            repo_root: OnceCell::new(),
            dir_matchers: FxHashMap::default(),
            exclude: OnceCell::new(),
        }
    }

    /// Return `true` when `spec` is relative, its target path does not exist,
    /// and an ignore rule of the repository ignores the target path or one of
    /// its parent directories. Outside a git repository this is always
    /// `false`, the same as source discovery, which applies gitignore rules
    /// only inside a git repository.
    pub(super) fn ignores_missing_target(&mut self, importer: &Path, spec: &str) -> bool {
        if !spec.starts_with("./") && !spec.starts_with("../") {
            return false;
        }
        let Some(importer_dir) = importer.parent() else {
            return false;
        };
        self.ignores_missing_path(&lexical_normalize(&importer_dir.join(spec)))
    }

    /// Return `true` when `paths` is not empty and each path is a missing
    /// path that an ignore rule of the repository ignores. The resolver
    /// records these paths for a bare specifier whose package `exports` entry
    /// names only missing paths.
    pub(super) fn ignores_missing_paths(&mut self, paths: &[PathBuf]) -> bool {
        !paths.is_empty() && paths.iter().all(|path| self.ignores_missing_path(path))
    }

    /// Return `true` when the exact `target` path does not exist on disk and
    /// an ignore rule of the repository ignores `target` or one of its parent
    /// directories. Unlike [`Self::ignores_missing_paths`], this does not probe
    /// sibling extension candidates, so a partly built output directory (for
    /// example `dist/foo.d.ts` present while `dist/foo.js` is absent) still
    /// treats the missing `dist/foo.js` as gitignored.
    pub(super) fn is_gitignored_path(&mut self, target: &Path) -> bool {
        let Some(repo_root) = self.repo_root() else {
            return false;
        };
        if !target.starts_with(&repo_root) || target.exists() {
            return false;
        }
        self.matches_ignore_rule(target, &repo_root)
    }

    /// Return `true` when `target`, or a file that the resolver tries for
    /// it, is a missing path that an ignore rule of the repository ignores.
    ///
    /// An import usually leaves out the extension (`./keys.generated` for
    /// `keys.generated.ts`), names a directory index, or names the `.js`
    /// output of a `.ts` file. The ignore rule names the file on disk, so
    /// each of these file names is tested too. When one of them exists, a
    /// missing generated file does not explain the unresolved import.
    ///
    /// A rule such as `*.js` or `index.js` ignores a file name that fallow
    /// built for any import, so it would hide a typo. A tried file name counts
    /// only when the rule does not also ignore the same file name built from
    /// another import name.
    fn ignores_missing_path(&mut self, target: &Path) -> bool {
        let Some(repo_root) = self.repo_root() else {
            return false;
        };
        if !target.starts_with(&repo_root) {
            return false;
        }
        let candidates = module_file_candidates(target);
        // Check cached ignore matchers before statting candidate paths on disk.
        // Most unresolved imports are not gitignored, so this avoids probing
        // all candidate extensions when no rule matches.
        let ignored_by_rule = candidates.iter().any(|candidate| {
            self.matches_ignore_rule(&candidate.path, &repo_root)
                && candidate
                    .name_probe
                    .as_deref()
                    .is_none_or(|probe| !self.matches_ignore_rule(probe, &repo_root))
        });
        if !ignored_by_rule {
            return false;
        }
        !candidates.iter().any(|candidate| candidate.path.exists())
    }

    /// Return `true` when an ignore rule of the repository ignores `target`
    /// or one of its parent directories.
    fn matches_ignore_rule(&mut self, target: &Path, repo_root: &Path) -> bool {
        if target == repo_root || fallow_types::strip_path_prefix(target, repo_root).is_none() {
            return false;
        }

        // The deepest directory decides first, because a nested ignore file
        // overrides the rules of its parent directories.
        for dir in target.ancestors().skip(1) {
            if fallow_types::strip_path_prefix(dir, repo_root).is_none() {
                break;
            }
            let Some(matcher) = self.dir_matcher(dir, repo_root) else {
                continue;
            };
            match matcher.matched_path_or_any_parents(target, false) {
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
                Match::None => {}
            }
        }
        self.exclude_matcher(repo_root).is_some_and(|matcher| {
            matcher
                .matched_path_or_any_parents(target, false)
                .is_ignore()
        })
    }

    fn repo_root(&self) -> Option<PathBuf> {
        self.repo_root
            .get_or_init(|| {
                self.root
                    .ancestors()
                    .find(|dir| dir.join(".git").exists())
                    .map(Path::to_path_buf)
            })
            .clone()
    }

    fn dir_matcher(&mut self, dir: &Path, repo_root: &Path) -> Option<&Gitignore> {
        if !self.dir_matchers.contains_key(dir) {
            let matcher = if dir.is_dir() {
                build_matcher(
                    dir,
                    repo_root,
                    DIR_IGNORE_FILES.iter().map(|name| dir.join(name)),
                )
            } else {
                None
            };
            self.dir_matchers.insert(dir.to_path_buf(), matcher);
        }
        self.dir_matchers.get(dir).and_then(Option::as_ref)
    }

    fn exclude_matcher(&self, repo_root: &Path) -> Option<&Gitignore> {
        self.exclude
            .get_or_init(|| {
                build_matcher(
                    repo_root,
                    repo_root,
                    std::iter::once(repo_root.join(".git").join("info").join("exclude")),
                )
            })
            .as_ref()
    }
}

/// The module extensions that the resolver appends to a specifier.
const MODULE_EXTENSIONS: [&str; 9] = ["ts", "tsx", "d.ts", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// The source extensions that a TypeScript import of an output extension
/// names, for example `./api.js` for `api.ts`.
const OUTPUT_TO_SOURCE_EXTENSIONS: [(&str, &[&str]); 4] = [
    ("js", &["ts", "tsx", "d.ts"]),
    ("jsx", &["tsx"]),
    ("mjs", &["mts", "d.mts"]),
    ("cjs", &["cts", "d.cts"]),
];

/// A file name that no import uses. It takes the place of the import name in
/// the name probe of a candidate.
const NAME_PROBE: &str = "fallow-name-probe";

/// A file that the resolver tries for the missing target of an import.
struct Candidate {
    path: PathBuf,
    /// The same file name built from [`NAME_PROBE`] in place of the import
    /// name. `None` for the target itself, which fallow does not build.
    name_probe: Option<PathBuf>,
}

/// `target` itself, then the files that the resolver tries for it: each
/// module extension appended, each directory index, and the source files of
/// an output extension.
fn module_file_candidates(target: &Path) -> Vec<Candidate> {
    let mut candidates = vec![Candidate {
        path: target.to_path_buf(),
        name_probe: None,
    }];
    let Some(name) = target.file_name().and_then(|name| name.to_str()) else {
        return candidates;
    };
    let probe_target = target.with_file_name(NAME_PROBE);
    for extension in MODULE_EXTENSIONS {
        candidates.push(Candidate {
            path: target.with_file_name(format!("{name}.{extension}")),
            name_probe: Some(probe_target.with_file_name(format!("{NAME_PROBE}.{extension}"))),
        });
    }
    for extension in MODULE_EXTENSIONS {
        let index = format!("index.{extension}");
        candidates.push(Candidate {
            path: target.join(&index),
            name_probe: Some(probe_target.join(&index)),
        });
    }
    if let Some((stem, extension)) = name.rsplit_once('.')
        && let Some((_, sources)) = OUTPUT_TO_SOURCE_EXTENSIONS
            .iter()
            .find(|(output, _)| *output == extension)
    {
        for source in *sources {
            candidates.push(Candidate {
                path: target.with_file_name(format!("{stem}.{source}")),
                name_probe: Some(probe_target.with_file_name(format!("{NAME_PROBE}.{source}"))),
            });
        }
    }
    candidates
}

/// Build one matcher rooted at `dir` from the ignore files that exist. A line
/// that does not parse is skipped, so the other lines of the file still apply.
/// A file that is not a regular file, a link out of `repo_root`, or a file
/// that is too large is not read.
fn build_matcher(
    dir: &Path,
    repo_root: &Path,
    files: impl Iterator<Item = PathBuf>,
) -> Option<Gitignore> {
    let mut builder = GitignoreBuilder::new(dir);
    let mut added = false;
    for file in files.filter(|file| fallow_config::readable_ignore_file(file, repo_root)) {
        let _partial_error = builder.add(file);
        added = true;
    }
    if !added {
        return None;
    }
    let matcher = builder.build().ok()?;
    (!matcher.is_empty()).then_some(matcher)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn rules_of_a_gitignore_that_links_out_of_the_repository_do_not_apply() {
        let outside = tempfile::tempdir().expect("outside directory");
        std::fs::write(outside.path().join("rules"), "generated/\n").expect("rules");
        let directory = tempfile::tempdir().expect("repository");
        let root = directory.path();
        std::fs::create_dir_all(root.join(".git")).expect("git directory");
        std::fs::create_dir_all(root.join("src")).expect("src directory");
        std::fs::write(root.join("src/index.ts"), "").expect("importer");
        std::os::unix::fs::symlink(outside.path().join("rules"), root.join("src/.gitignore"))
            .expect("link out of the repository");
        let importer = root.join("src/index.ts");

        assert!(
            !GitignoredTargets::new(root).ignores_missing_target(&importer, "./generated/client")
        );

        std::fs::remove_file(root.join("src/.gitignore")).expect("remove link");
        std::fs::write(root.join("src/.gitignore"), "generated/\n").expect("regular rules");
        assert!(
            GitignoredTargets::new(root).ignores_missing_target(&importer, "./generated/client")
        );
    }
}
