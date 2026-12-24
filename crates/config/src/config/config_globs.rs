//! Paths of a file that the config names, such as a rule pack. The file
//! writes them relative to the directory of the config, and a run with a
//! narrower `--root` has paths relative to its analysis root.

use std::path::{Path, PathBuf};

use super::ResolvedConfig;
use super::glob_validation::{PathMatcher, compile_path_glob, try_compile_matcher};

impl ResolvedConfig {
    /// The path from [`Self::config_base`] to the analysis root. Empty when
    /// both are the same directory.
    #[must_use]
    pub fn path_below_config_base(&self) -> PathBuf {
        path_below(&self.root, self.config_base())
    }
}

/// The path from `base` to `root`, or an empty path when `root` is not below
/// `base`. The config base is canonical and the root can go through a link.
#[must_use]
pub fn path_below(root: &Path, base: &Path) -> PathBuf {
    if let Ok(below) = root.strip_prefix(base) {
        return below.to_path_buf();
    }
    dunce::canonicalize(root)
        .ok()
        .and_then(|root| root.strip_prefix(base).ok().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// Globs with the directory of the config as their base. They match paths
/// relative to the analysis root.
#[derive(Debug, Clone, Default)]
pub struct ConfigGlobs {
    below_base: PathBuf,
    matchers: Vec<PathMatcher>,
}

impl ConfigGlobs {
    /// Compile `patterns` for a run at `below_base` (see
    /// [`ResolvedConfig::path_below_config_base`]). The load of the file
    /// validates the patterns, so a pattern that does not compile is dropped.
    #[must_use]
    pub fn compile(below_base: &Path, patterns: &[String]) -> Self {
        Self {
            below_base: below_base.to_path_buf(),
            matchers: patterns
                .iter()
                .filter_map(|pattern| compile_path_glob(pattern).ok())
                .filter_map(|glob| try_compile_matcher(&glob).ok())
                .collect(),
        }
    }

    /// Whether the list has no glob.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.matchers.is_empty()
    }

    /// Whether a glob matches `relative`, a path relative to the analysis
    /// root.
    #[must_use]
    pub fn is_match(&self, relative: impl AsRef<Path>) -> bool {
        let relative = relative.as_ref();
        if self.matchers.is_empty() {
            return false;
        }
        if self.below_base.as_os_str().is_empty() {
            return self.matchers.iter().any(|glob| glob.is_match(relative));
        }
        let path = self.below_base.join(relative);
        self.matchers.iter().any(|glob| glob.is_match(&path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn globs(below_base: &str, pattern: &str) -> ConfigGlobs {
        ConfigGlobs::compile(Path::new(below_base), &[pattern.to_owned()])
    }

    /// A caller reads an empty list as "every file", so a list for another
    /// package must match nothing and must not become empty.
    #[test]
    fn globs_of_a_config_above_the_root_keep_the_config_directory_as_their_base() {
        let web = globs("packages/web", "packages/web/src/**");
        assert!(web.is_match("src/a.ts"));
        assert!(!web.is_match("packages/web/src/a.ts"));

        let api = globs("packages/web", "packages/api/src/**");
        assert!(!api.is_match("src/a.ts"));
        assert!(!api.is_empty());

        assert!(!globs("packages/web", "src/**").is_match("src/a.ts"));
        assert!(globs("", "src/**").is_match("src/a.ts"));
    }
}
