//! Workspace packages that a package-manager command selects by name or by
//! directory, such as `yarn workspace web`, `npm -w web`, or
//! `pnpm --filter './packages/*'`.
//!
//! A command in a selected package resolves its file arguments against the
//! directory of that package. The selection resolves to those directories,
//! relative to the package that contains the command.

#[expect(
    clippy::disallowed_types,
    reason = "package.json scripts are deserialized as std HashMap"
)]
use std::collections::HashMap;

/// One workspace package: its name, its directory relative to the project
/// root, and its `scripts` map.
#[derive(Debug)]
pub struct WorkspacePackage {
    name: String,
    dir: String,
    /// `true` for the root package of the project (the workspace root).
    root: bool,
    #[expect(
        clippy::disallowed_types,
        reason = "package.json scripts are deserialized as std HashMap"
    )]
    scripts: HashMap<String, String>,
}

impl WorkspacePackage {
    /// The directory of the package, relative to the project root.
    pub fn dir(&self) -> &str {
        &self.dir
    }

    /// The `scripts` map of the package.
    #[expect(
        clippy::disallowed_types,
        reason = "package.json scripts are deserialized as std HashMap"
    )]
    pub const fn scripts(&self) -> &HashMap<String, String> {
        &self.scripts
    }
}

/// The workspace packages of a project, so that a command that selects a
/// package (`yarn workspace web node scripts/a.ts`) resolves its file
/// arguments in the directory of that package.
#[derive(Debug, Default)]
pub struct WorkspacePackages {
    packages: Vec<WorkspacePackage>,
    /// The shell helper files that the commands of the project run, read
    /// once for the whole analysis.
    shell_helpers: super::shell_helpers::ShellHelperFiles,
}

impl WorkspacePackages {
    /// Set the project root: the boundary and cache of shell helper files.
    #[must_use]
    pub fn with_project_root(mut self, project_root: &std::path::Path) -> Self {
        self.shell_helpers = super::shell_helpers::ShellHelperFiles::new(project_root);
        self
    }

    /// The shell helper files of the project.
    pub(super) const fn shell_helpers(&self) -> &super::shell_helpers::ShellHelperFiles {
        &self.shell_helpers
    }

    /// Add a workspace package. `dir` is relative to the project root.
    #[expect(
        clippy::disallowed_types,
        reason = "package.json scripts are deserialized as std HashMap"
    )]
    pub fn add(&mut self, name: &str, dir: &str, scripts: Option<&HashMap<String, String>>) {
        self.push(name, dir, scripts, false);
    }

    /// Add the root package of the project. `name` is empty for a root
    /// package without a name. The package managers select the root package
    /// by name, by directory, with `yarn workspaces foreach -A`, with
    /// `pnpm -w`, and with `--include-workspace-root` (pnpm and npm), but
    /// not with the other selections of every package.
    #[expect(
        clippy::disallowed_types,
        reason = "package.json scripts are deserialized as std HashMap"
    )]
    pub fn add_root(&mut self, name: &str, scripts: Option<&HashMap<String, String>>) {
        self.push(name, "", scripts, true);
    }

    #[expect(
        clippy::disallowed_types,
        reason = "package.json scripts are deserialized as std HashMap"
    )]
    fn push(
        &mut self,
        name: &str,
        dir: &str,
        scripts: Option<&HashMap<String, String>>,
        root: bool,
    ) {
        self.packages.push(WorkspacePackage {
            name: name.to_string(),
            dir: normalize_dir(dir).unwrap_or_default(),
            root,
            scripts: scripts.cloned().unwrap_or_default(),
        });
    }

    /// Every package, the root package included.
    pub fn iter(&self) -> impl Iterator<Item = &WorkspacePackage> {
        self.packages.iter()
    }

    /// The package in `dir`, relative to the project root. An empty `dir`
    /// is the root package.
    pub fn find_dir(&self, dir: &str) -> Option<&WorkspacePackage> {
        self.packages.iter().find(|package| package.dir == dir)
    }

    /// The packages that `selectors` select, for a command in `base_dir` of the
    /// package in `package_dir` (both relative to the project root). A path of
    /// a selector is relative to `base_dir`. Without an including
    /// selector other than [`PackageSelector::all`], every workspace package
    /// is included, as with `pnpm -r` or `pnpm --filter '!web'`. The root
    /// package is then included only with
    /// [`PackageSelector::include_root`]. A package that an excluding
    /// selector matches is left out. A selector that this module does not
    /// support selects nothing.
    pub fn select(
        &self,
        selectors: &[PackageSelector],
        base_dir: &str,
        package_dir: &str,
    ) -> Vec<&WorkspacePackage> {
        let mut including: Vec<CompiledSelector<'_>> = Vec::new();
        let mut excluding: Vec<CompiledSelector<'_>> = Vec::new();
        let mut include_root = false;
        for selector in selectors {
            if selector.exclude {
                excluding.push(selector.kind.compile(base_dir, package_dir));
            } else if matches!(selector.kind, SelectorKind::IncludeRoot) {
                include_root = true;
            } else if !matches!(selector.kind, SelectorKind::All) {
                including.push(selector.kind.compile(base_dir, package_dir));
            }
        }
        self.packages
            .iter()
            .filter(|package| {
                let included = if including.is_empty() {
                    !package.root || include_root
                } else {
                    including.iter().any(|selector| selector.matches(package))
                };
                included && !excluding.iter().any(|selector| selector.matches(package))
            })
            .collect()
    }
}

/// One package selection of a package-manager command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSelector {
    kind: SelectorKind,
    /// `true` for a pnpm filter that excludes packages (`--filter '!web'`).
    exclude: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SelectorKind {
    /// Every workspace package (`pnpm -r`, `yarn workspaces foreach -A`).
    /// Another including selector narrows the selection.
    All,
    /// The root package is one of every package
    /// (`yarn workspaces foreach -A`, `pnpm -r --include-workspace-root`,
    /// `pnpm --filter '!web' --include-workspace-root`).
    /// Another including selector narrows the selection.
    IncludeRoot,
    /// The root package (`pnpm -w`). npm adds it to a workspace selection
    /// with `--include-workspace-root`.
    Root,
    /// An exact package name (`yarn workspace <name>`).
    ExactName(String),
    /// A package name, or a glob of package names.
    Name(String),
    /// A glob of package names in which `*` does not match a slash
    /// (`lerna --scope`).
    ScopedName(String),
    /// A glob of package names or of package directories relative to the
    /// project root, where `.` is the root package
    /// (`yarn workspaces foreach --include`).
    NameOrProjectDir(String),
    /// An exact directory relative to the package that contains the command.
    ExactDir(String),
    /// A directory glob, relative to the package that contains the command.
    Dir(String),
    /// A package name, or a directory that contains the packages, relative
    /// to the package that contains the command (npm `--workspace`).
    NameOrDirPrefix(String),
    /// Every workspace package in or below the package that contains the
    /// command (npm `--workspaces`).
    BelowPackage,
    /// A selection that this module does not resolve, such as the pnpm
    /// dependency forms (`web...`) and the changed-since form
    /// (`[origin/main]`).
    Unsupported,
}

enum CompiledGlob<'a> {
    Exact(&'a str),
    ExactOwned(String),
    Matcher(fallow_config::PathMatcher),
    Invalid,
}

impl CompiledGlob<'_> {
    fn is_match(&self, value: &str) -> bool {
        match self {
            Self::Exact(lit) => value == *lit,
            Self::ExactOwned(lit) => value == lit.as_str(),
            Self::Matcher(matcher) => matcher.is_match(value),
            Self::Invalid => false,
        }
    }
}

fn has_glob_meta(pattern: &str) -> bool {
    pattern
        .bytes()
        .any(|b| matches!(b, b'*' | b'?' | b'[' | b']' | b'{' | b'}' | b'\\'))
}

fn compile_glob(pattern: &str, literal_separator: bool) -> CompiledGlob<'_> {
    if !has_glob_meta(pattern) {
        return CompiledGlob::Exact(pattern);
    }
    globset::GlobBuilder::new(pattern)
        .literal_separator(literal_separator)
        .build()
        .ok()
        .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
        .map_or(CompiledGlob::Invalid, CompiledGlob::Matcher)
}

fn compile_glob_owned(pattern: String, literal_separator: bool) -> CompiledGlob<'static> {
    if !has_glob_meta(&pattern) {
        return CompiledGlob::ExactOwned(pattern);
    }
    globset::GlobBuilder::new(&pattern)
        .literal_separator(literal_separator)
        .build()
        .ok()
        .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
        .map_or(CompiledGlob::Invalid, CompiledGlob::Matcher)
}

enum CompiledSelector<'a> {
    All,
    Root,
    ExactName(&'a str),
    Name(CompiledGlob<'a>),
    NameOrProjectDir {
        name: CompiledGlob<'a>,
        dir: CompiledGlob<'a>,
    },
    ExactDir(Option<String>),
    Dir(Option<CompiledGlob<'static>>),
    NameOrDirPrefix {
        value: &'a str,
        dir: Option<String>,
    },
    Unsupported,
}

impl CompiledSelector<'_> {
    fn matches(&self, package: &WorkspacePackage) -> bool {
        match self {
            Self::ExactName(name) => !package.name.is_empty() && package.name == *name,
            Self::Name(glob) => !package.name.is_empty() && glob.is_match(&package.name),
            Self::NameOrProjectDir { name, dir } => {
                let pkg_dir = if package.dir.is_empty() {
                    "."
                } else {
                    &package.dir
                };
                (!package.name.is_empty() && name.is_match(&package.name)) || dir.is_match(pkg_dir)
            }
            Self::ExactDir(dir) => dir.as_deref().is_some_and(|dir| package.dir == dir),
            Self::Dir(glob) => glob
                .as_ref()
                .is_some_and(|glob| glob.is_match(&package.dir)),
            // An npm workspace selection matches only workspace packages.
            // npm adds the root package only with `--include-workspace-root`,
            // which selects it through `PackageSelector::root`.
            Self::NameOrDirPrefix { .. } if package.root => false,
            Self::NameOrDirPrefix { value, dir } => {
                package.name == *value
                    || dir.as_deref().is_some_and(|dir| {
                        package.dir == dir
                            || dir.is_empty()
                            || package
                                .dir
                                .strip_prefix(dir)
                                .is_some_and(|rest| rest.starts_with('/'))
                    })
            }
            Self::All => true,
            Self::Root => package.root,
            Self::Unsupported => false,
        }
    }
}

impl SelectorKind {
    fn compile(&self, base_dir: &str, package_dir: &str) -> CompiledSelector<'_> {
        match self {
            Self::ExactName(name) => CompiledSelector::ExactName(name),
            Self::Name(pattern) => CompiledSelector::Name(compile_glob(pattern, false)),
            Self::ScopedName(pattern) => CompiledSelector::Name(compile_glob(pattern, true)),
            Self::NameOrProjectDir(pattern) => CompiledSelector::NameOrProjectDir {
                name: compile_glob(pattern, false),
                dir: compile_glob(pattern, true),
            },
            Self::ExactDir(dir) => CompiledSelector::ExactDir(join_dir(base_dir, dir)),
            Self::Dir(pattern) => CompiledSelector::Dir(
                join_dir(base_dir, pattern).map(|joined| compile_glob_owned(joined, true)),
            ),
            Self::NameOrDirPrefix(value) => CompiledSelector::NameOrDirPrefix {
                value,
                dir: join_dir(base_dir, value),
            },
            Self::BelowPackage => CompiledSelector::NameOrDirPrefix {
                value: ".",
                dir: Some(package_dir.to_string()),
            },
            Self::All | Self::IncludeRoot => CompiledSelector::All,
            Self::Root => CompiledSelector::Root,
            Self::Unsupported => CompiledSelector::Unsupported,
        }
    }
}

impl PackageSelector {
    /// Every workspace package without the root package: `pnpm -r`, and
    /// `yarn workspaces run` (yarn classic).
    pub const fn all() -> Self {
        Self {
            kind: SelectorKind::All,
            exclude: false,
        }
    }

    /// Add the root package to a selection of every package:
    /// `yarn workspaces foreach -A` (the root is a workspace in yarn berry)
    /// and `pnpm --include-workspace-root` with `-r` or with a filter that
    /// only excludes packages.
    pub const fn include_root() -> Self {
        Self {
            kind: SelectorKind::IncludeRoot,
            exclude: false,
        }
    }

    /// The root package: `pnpm -w` (`--workspace-root`), and the root that
    /// npm `--include-workspace-root` adds to a workspace selection.
    pub const fn root() -> Self {
        Self {
            kind: SelectorKind::Root,
            exclude: false,
        }
    }

    /// The package in a directory, relative to the package that contains
    /// the command (`pnpm -C packages/web run gen`).
    pub fn directory(dir: &str) -> Self {
        Self {
            kind: SelectorKind::ExactDir(strip_quotes(dir).to_string()),
            exclude: false,
        }
    }

    /// A `yarn workspaces foreach --include <glob>` selection, or with
    /// `exclude`, an `--exclude <glob>` selection: a glob of package names
    /// or of package directories relative to the project root.
    pub fn yarn_foreach_glob(glob: &str, exclude: bool) -> Self {
        Self {
            kind: SelectorKind::NameOrProjectDir(strip_quotes(glob).to_string()),
            exclude,
        }
    }

    /// A `yarn workspace <name>` selection: an exact package name.
    pub fn yarn_workspace(name: &str) -> Self {
        Self {
            kind: SelectorKind::ExactName(strip_quotes(name).to_string()),
            exclude: false,
        }
    }

    /// A `lerna --scope <glob>` selection, or with `exclude`, an
    /// `--ignore <glob>` selection: a glob of package names, where `*` stops at
    /// the slash of a scope. A leading `!` in a scope excludes the packages.
    pub fn lerna_glob(glob: &str, exclude: bool) -> Self {
        let glob = strip_quotes(glob);
        let (negated, glob) = glob
            .strip_prefix('!')
            .map_or((false, glob), |rest| (true, rest));
        Self {
            kind: SelectorKind::ScopedName(glob.to_string()),
            exclude: exclude || negated,
        }
    }

    /// An npm `--workspace <value>` selection: a package name, or the
    /// directory of a package or of several packages, relative to the
    /// package that contains the command.
    pub fn npm_workspace(value: &str) -> Self {
        Self {
            kind: SelectorKind::NameOrDirPrefix(strip_quotes(value).to_string()),
            exclude: false,
        }
    }

    /// An npm `--workspaces` selection: every workspace from the root, else
    /// the calling package. npm sets the package that contains the working
    /// directory as the default `--workspace`.
    pub const fn npm_workspaces() -> Self {
        Self {
            kind: SelectorKind::BelowPackage,
            exclude: false,
        }
    }

    /// A pnpm `--filter <value>` selection: a package name or name glob, or
    /// a directory glob in the `./dir` or `{dir}` form. A leading `!`
    /// excludes the packages.
    pub fn pnpm_filter(value: &str) -> Self {
        let value = strip_quotes(value);
        let (exclude, value) = value
            .strip_prefix('!')
            .map_or((false, value), |rest| (true, rest));
        let kind = if value.is_empty()
            || value.contains("...")
            || value.contains('^')
            || value.contains('[')
        {
            SelectorKind::Unsupported
        } else if let Some(dir) = value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
            SelectorKind::Dir(dir.to_string())
        } else if value.starts_with("./") || value.starts_with("../") || value == "." {
            SelectorKind::Dir(value.to_string())
        } else {
            SelectorKind::Name(value.to_string())
        };
        Self { kind, exclude }
    }
}

fn strip_quotes(value: &str) -> &str {
    for quote in ['\'', '"'] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

#[cfg(test)]
fn glob_matches(pattern: &str, value: &str, literal_separator: bool) -> bool {
    compile_glob(pattern, literal_separator).is_match(value)
}

/// Join `path` to `base` and normalize `.` and `..` segments. Return `None`
/// for a path above the project root.
pub fn join_dir(base: &str, path: &str) -> Option<String> {
    if base.is_empty() {
        normalize_dir(path)
    } else {
        normalize_dir(&format!("{base}/{path}"))
    }
}

/// Normalize `.` and `..` segments and drop empty ones. Return `None` for a
/// path above the root.
fn normalize_dir(path: &str) -> Option<String> {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            other => segments.push(other),
        }
    }
    Some(segments.join("/"))
}

/// The path of `to` relative to `from`. Both are relative to the project
/// root (`packages/api` and `packages/web` give `../web`).
pub fn relative_dir(from: &str, to: &str) -> String {
    let from: Vec<&str> = from.split('/').filter(|s| !s.is_empty()).collect();
    let to: Vec<&str> = to.split('/').filter(|s| !s.is_empty()).collect();
    let common = from
        .iter()
        .zip(&to)
        .take_while(|(left, right)| left == right)
        .count();
    let mut parts: Vec<&str> = vec![".."; from.len() - common];
    parts.extend_from_slice(&to[common..]);
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `--filter` glob whose regex nests too deep selects nothing.
    #[test]
    fn a_filter_glob_that_does_not_compile_matches_nothing() {
        let nested = format!("{}b{}", "a{".repeat(130), "}".repeat(130));
        assert!(!glob_matches(&nested, "ab", true));
        assert!(!glob_matches(&nested, "ab", false));
    }

    fn packages() -> WorkspacePackages {
        let mut packages = WorkspacePackages::default();
        packages.add("web", "packages/web", None);
        packages.add("@acme/api", "./packages/api/", None);
        packages.add("docs", "apps/docs", None);
        packages
    }

    fn dirs(selectors: &[PackageSelector], package_dir: &str) -> Vec<String> {
        packages()
            .select(selectors, package_dir, package_dir)
            .iter()
            .map(|package| package.dir().to_string())
            .collect()
    }

    #[test]
    fn pnpm_filters_select_by_name_glob_and_directory() {
        let filter = PackageSelector::pnpm_filter;
        assert_eq!(dirs(&[filter("web")], ""), ["packages/web"]);
        assert_eq!(dirs(&[filter("'@acme/*'")], ""), ["packages/api"]);
        assert_eq!(
            dirs(&[filter("./packages/*")], ""),
            ["packages/web", "packages/api"]
        );
        assert_eq!(dirs(&[filter("{apps/docs}")], ""), ["apps/docs"]);
        assert_eq!(dirs(&[filter("../web")], "packages/api"), ["packages/web"]);
        assert_eq!(
            dirs(&[filter("./packages/*"), filter("!web")], ""),
            ["packages/api"]
        );
        assert_eq!(
            dirs(&[filter("!web")], ""),
            ["packages/api", "apps/docs"],
            "an excluding filter alone selects every other package"
        );
        for unsupported in ["web...", "...web", "web^...", "[origin/main]"] {
            assert!(dirs(&[filter(unsupported)], "").is_empty(), "{unsupported}");
        }
    }

    #[test]
    fn every_package_is_narrowed_by_other_selectors() {
        let all = PackageSelector::all;
        assert_eq!(
            dirs(&[all()], ""),
            ["packages/web", "packages/api", "apps/docs"]
        );
        assert_eq!(
            dirs(&[all(), PackageSelector::pnpm_filter("web")], ""),
            ["packages/web"]
        );
        assert_eq!(
            dirs(
                &[all(), PackageSelector::yarn_foreach_glob("*o*", true)],
                ""
            ),
            ["packages/web", "packages/api"]
        );
        assert!(dirs(&[all(), PackageSelector::pnpm_filter("web...")], "").is_empty());
    }

    #[test]
    fn a_directory_selects_the_package_in_it() {
        let directory = PackageSelector::directory;
        assert_eq!(dirs(&[directory("packages/web")], ""), ["packages/web"]);
        assert_eq!(
            dirs(&[directory("../../apps/docs")], "packages/api"),
            ["apps/docs"]
        );
        assert!(dirs(&[directory("packages")], "").is_empty());
        assert!(dirs(&[directory("packages/*")], "").is_empty());
    }

    #[test]
    fn npm_workspaces_select_by_name_or_directory() {
        let workspace = PackageSelector::npm_workspace;
        assert_eq!(dirs(&[workspace("web")], ""), ["packages/web"]);
        assert_eq!(dirs(&[workspace("packages/web")], ""), ["packages/web"]);
        assert_eq!(
            dirs(&[workspace("packages")], ""),
            ["packages/web", "packages/api"]
        );
        assert!(dirs(&[workspace("pack")], "").is_empty());
        assert!(
            dirs(&[workspace("packages/web")], "packages/api").is_empty(),
            "npm resolves a workspace path against the calling package"
        );
        assert_eq!(
            dirs(&[workspace("../web")], "packages/api"),
            ["packages/web"],
            "npm resolves a workspace path against the calling package"
        );
        assert_eq!(
            dirs(&[PackageSelector::npm_workspaces()], "packages/api"),
            ["packages/api"],
            "`--workspaces` in a workspace package selects that package"
        );
    }

    #[test]
    fn yarn_workspace_selects_an_exact_name() {
        assert_eq!(
            dirs(&[PackageSelector::yarn_workspace("@acme/api")], ""),
            ["packages/api"]
        );
        assert!(dirs(&[PackageSelector::yarn_workspace("*")], "").is_empty());
    }

    fn dirs_with_root(selectors: &[PackageSelector], package_dir: &str) -> Vec<String> {
        let mut packages = packages();
        packages.add_root("monorepo", None);
        packages
            .select(selectors, package_dir, package_dir)
            .iter()
            .map(|package| package.dir().to_string())
            .collect()
    }

    #[test]
    fn the_root_package_is_selected_where_the_package_manager_selects_it() {
        let all = PackageSelector::all;
        let workspaces = ["packages/web", "packages/api", "apps/docs"];
        assert_eq!(
            dirs_with_root(&[all()], ""),
            workspaces,
            "`pnpm -r`, `npm -ws`, and `yarn workspaces run` leave out the root"
        );
        assert_eq!(
            dirs_with_root(&[all(), PackageSelector::include_root()], ""),
            ["packages/web", "packages/api", "apps/docs", ""],
            "`yarn workspaces foreach -A` includes the root workspace"
        );
        assert_eq!(
            dirs_with_root(
                &[
                    all(),
                    PackageSelector::include_root(),
                    PackageSelector::yarn_foreach_glob("web", false)
                ],
                ""
            ),
            ["packages/web"]
        );
        assert_eq!(
            dirs_with_root(
                &[
                    all(),
                    PackageSelector::include_root(),
                    PackageSelector::yarn_foreach_glob(".", true)
                ],
                ""
            ),
            workspaces,
            "yarn matches `--exclude` against the directory too"
        );
        assert_eq!(
            dirs_with_root(&[PackageSelector::root()], "packages/web"),
            [""]
        );
        assert_eq!(
            dirs_with_root(&[PackageSelector::yarn_workspace("monorepo")], ""),
            [""]
        );
        assert_eq!(
            dirs_with_root(&[PackageSelector::pnpm_filter("monorepo")], ""),
            [""]
        );
        assert_eq!(
            dirs_with_root(&[PackageSelector::pnpm_filter("{.}")], ""),
            [""]
        );
        assert_eq!(
            dirs_with_root(&[PackageSelector::directory("../..")], "packages/web"),
            [""]
        );
        assert!(
            dirs_with_root(&[PackageSelector::npm_workspace("monorepo")], "").is_empty(),
            "npm finds no workspace with the name of the root package"
        );
        assert_eq!(
            dirs_with_root(&[PackageSelector::npm_workspaces()], ""),
            ["packages/web", "packages/api", "apps/docs"],
            "an npm workspace selection alone leaves out the root"
        );
        assert_eq!(
            dirs_with_root(
                &[
                    PackageSelector::npm_workspace("web"),
                    PackageSelector::root()
                ],
                ""
            ),
            ["packages/web", ""],
            "npm `--include-workspace-root` adds the root to a workspace selection"
        );
        assert_eq!(
            dirs_with_root(
                &[
                    PackageSelector::pnpm_filter("!web"),
                    PackageSelector::include_root()
                ],
                ""
            ),
            ["packages/api", "apps/docs", ""],
            "pnpm `--include-workspace-root` adds the root to an excluding filter"
        );
    }

    #[test]
    fn yarn_foreach_globs_match_names_or_directories() {
        let include = |glob| PackageSelector::yarn_foreach_glob(glob, false);
        assert_eq!(
            dirs(&[PackageSelector::all(), include("packages/*")], ""),
            ["packages/web", "packages/api"]
        );
        assert_eq!(
            dirs(&[PackageSelector::all(), include("@acme/*")], ""),
            ["packages/api"]
        );
    }

    #[test]
    fn relative_dirs_climb_to_the_common_parent() {
        assert_eq!(relative_dir("", "packages/web"), "packages/web");
        assert_eq!(relative_dir("packages/api", "packages/web"), "../web");
        assert_eq!(
            relative_dir("apps/docs", "packages/web"),
            "../../packages/web"
        );
        assert_eq!(relative_dir("packages/web", "packages/web"), ".");
        assert_eq!(relative_dir("packages/web", ""), "../..");
    }

    #[test]
    fn invalid_glob_selects_nothing_and_literal_special_chars_match_exact() {
        let mut packages = WorkspacePackages::default();
        packages.add("@acme/foo+bar(1)$v2.0-rc", "packages/special", None);
        packages.add("@acme/other", "packages/other", None);

        let invalid = packages.select(
            &[PackageSelector::yarn_foreach_glob("{unclosed", false)],
            "",
            "",
        );
        assert!(invalid.is_empty());

        let exact_yarn = packages.select(
            &[PackageSelector::yarn_workspace("@acme/foo+bar(1)$v2.0-rc")],
            "",
            "",
        );
        assert_eq!(exact_yarn.len(), 1);
        assert_eq!(exact_yarn[0].dir(), "packages/special");

        let exact_pnpm = packages.select(
            &[PackageSelector::pnpm_filter("@acme/foo+bar(1)$v2.0-rc")],
            "",
            "",
        );
        assert_eq!(exact_pnpm.len(), 1);
        assert_eq!(exact_pnpm[0].dir(), "packages/special");

        let glob_pnpm = packages.select(&[PackageSelector::pnpm_filter("@acme/foo+bar*")], "", "");
        assert_eq!(glob_pnpm.len(), 1);
        assert_eq!(glob_pnpm[0].dir(), "packages/special");
    }
}
