//! Files that a tool selects by a mark in their source.
//!
//! The globs of a tool config can match more files than the tool uses. The
//! tool then keeps the files that call one of its functions, and the templates
//! that start with a directive. The plugin stage runs beside the parse, so it
//! cannot see the calls. A plugin records a [`MarkedFileRule`], and entry-point
//! discovery applies the rule to the parsed modules. So no plugin reads or
//! parses each file that a broad glob matches.

use std::path::{Path, PathBuf};

use fallow_config::PathMatcher;
use fallow_types::extract::ModuleInfo;
use globset::GlobBuilder;

use crate::discover::project_read::{is_probed_file, read_project_file};

/// The characters of a segment that is not the name of one directory. A
/// segment inside a brace group can have only the `,`.
const GLOB_CHARACTERS: &[char] = &['*', '?', '[', ']', '{', '}', ',', '\\'];

/// A glob and the directory that its matches are relative to.
#[derive(Debug, Clone)]
pub struct BasedGlob {
    dir: PathBuf,
    pattern: String,
    matcher: PathMatcher,
}

impl BasedGlob {
    /// The glob `pattern` of a config in `dir`, also when it starts with `/`.
    /// `\` is an escape on each platform, not a separator.
    ///
    /// `None` when the pattern matches no file: it does not compile, or it ends
    /// with `/` and so matches only directories. Also `None` when `..` follows a
    /// glob segment, because its matches depend on the directories on disk.
    pub(crate) fn new(dir: &Path, pattern: &str) -> Option<Self> {
        if pattern.ends_with('/') {
            return None;
        }
        let mut dir = dir;
        let mut segments: Vec<&str> = Vec::new();
        for segment in pattern.split('/') {
            match segment {
                "" | "." => {}
                ".." => match segments.pop() {
                    Some(parent) if parent.contains(GLOB_CHARACTERS) => return None,
                    Some(_) => {}
                    None => dir = dir.parent()?,
                },
                _ => segments.push(segment),
            }
        }
        let normalized_pattern = segments.join("/");
        let glob = GlobBuilder::new(&normalized_pattern)
            .literal_separator(true)
            .backslash_escape(true)
            .build();
        Some(Self {
            dir: dir.to_path_buf(),
            pattern: normalized_pattern,
            matcher: fallow_config::try_compile_matcher(&glob.ok()?).ok()?,
        })
    }

    #[must_use]
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    #[must_use]
    pub(crate) fn pattern(&self) -> &str {
        &self.pattern
    }

    fn matches(&self, path: &Path) -> bool {
        path.strip_prefix(&self.dir)
            .is_ok_and(|relative| self.matcher.is_match(relative))
    }
}

/// The call that marks a file for the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallMark {
    /// The end of the dotted callee path, such as `figma.connect`.
    pub(crate) callee: &'static str,
    /// The extensions of the files that the tool parses.
    pub(crate) extensions: &'static [&'static str],
}

/// The leading line comment that marks a template for the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateMark {
    /// The ends of the file names that can hold a template.
    pub(crate) suffixes: &'static [&'static str],
    /// The starts of the comments that mark a template, such as `url=`.
    pub(crate) directives: &'static [&'static str],
}

/// The files that one run of a tool uses.
#[derive(Debug, Clone)]
pub struct MarkedFileRule {
    pub(crate) include: Vec<BasedGlob>,
    pub(crate) exclude: Vec<BasedGlob>,
    pub(crate) call: CallMark,
    pub(crate) template: TemplateMark,
    /// The directory of a run without a config, and the config file name of
    /// the tool. A directory below it with its own config has its own run.
    pub(crate) unless_config_below: Option<(PathBuf, &'static str)>,
}

impl MarkedFileRule {
    /// Whether the tool uses `path` because of a call in `module`.
    #[must_use]
    pub(crate) fn selects_call(&self, path: &Path, module: &ModuleInfo) -> bool {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| self.call.extensions.contains(&extension))
            && module
                .callee_uses
                .iter()
                .any(|callee| !callee.is_new && callee.callee_path.ends_with(self.call.callee))
            && self.covers(path)
    }

    /// Whether the content of `path` decides if the tool uses it as a template.
    #[must_use]
    pub(crate) fn can_be_template(&self, path: &Path) -> bool {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                self.template
                    .suffixes
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
            })
            && self.covers(path)
    }

    /// Whether the tool uses `path` as a template.
    #[must_use]
    pub(crate) fn selects_template(&self, root: &Path, path: &Path) -> bool {
        self.can_be_template(path)
            && read_project_file(root, path).is_some_and(|source| self.has_directive(&source))
    }

    /// Whether the line comments at the start of `source` hold a directive.
    fn has_directive(&self, source: &str) -> bool {
        source
            .lines()
            .map(str::trim)
            .take_while(|line| line.is_empty() || line.starts_with("//"))
            .filter_map(|line| line.strip_prefix("//"))
            .any(|comment| {
                self.template
                    .directives
                    .iter()
                    .any(|directive| comment.trim_start().starts_with(directive))
            })
    }

    fn covers(&self, path: &Path) -> bool {
        self.include.iter().any(|glob| glob.matches(path))
            && !self.exclude.iter().any(|glob| glob.matches(path))
            && !self
                .unless_config_below
                .as_ref()
                .is_some_and(|(dir, config)| has_config_below(path, dir, config))
    }
}

/// Whether a directory between `dir` and `path` has the file `config`.
fn has_config_below(path: &Path, dir: &Path, config: &str) -> bool {
    path.ancestors()
        .skip(1)
        .take_while(|parent| *parent != dir && parent.starts_with(dir))
        .any(|parent| is_probed_file(&parent.join(config)))
}
