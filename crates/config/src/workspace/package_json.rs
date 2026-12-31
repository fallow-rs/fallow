use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error, IgnoredAny, MapAccess, Visitor},
};

use fallow_io::snapshot_checkout::{CheckoutPath, checkout_path};

use super::pnpm_catalog::PnpmCatalogData;

#[path = "package_json_exports.rs"]
mod exports;
#[path = "package_json_wireit.rs"]
mod wireit;
use exports::extract_exports_subdirectories;

/// Type alias for standard `HashMap` used in serde-deserialized structs.
/// `rustc-hash` v2 does not have a `serde` feature, so fields deserialized
/// from JSON must use `std::collections::HashMap`.
#[expect(
    clippy::disallowed_types,
    reason = "rustc-hash v2 lacks serde feature — JSON deserialization needs std HashMap"
)]
type StdHashMap<K, V> = std::collections::HashMap<K, V>;

fn deserialize_optional_bool_lenient<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(serde_json::Value::Bool(value)) => Some(value),
        _ => None,
    })
}

fn deserialize_string_array_lenient<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(serde_json::Value::Array(values)) => values
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    })
}

fn deserialize_optional_string_lenient<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(serde_json::Value::String(value)) if !value.trim().is_empty() => Some(value),
        _ => None,
    })
}

fn deserialize_optional_napi_config<'de, D>(deserializer: D) -> Result<Option<NapiConfig>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        Some(serde_json::Value::Object(map)) => {
            serde_json::from_value(serde_json::Value::Object(map))
                .map(Some)
                .map_err(D::Error::custom)
        }
        _ => Ok(None),
    }
}

/// The text of a manifest such as `package.json` or `deno.json`. The file
/// must be a regular file with a size limit, at a location that
/// [`manifest_location`] accepts.
fn read_manifest(path: &std::path::Path) -> Result<String, String> {
    read_manifest_in(None, path)
}

/// [`read_manifest`] with the project scope base `scope` (see
/// [`crate::project_scope_base`]). `None` takes the scope base from the
/// location of the manifest.
pub(super) fn read_manifest_in(
    scope: Option<&std::path::Path>,
    path: &std::path::Path,
) -> Result<String, String> {
    crate::manifest_pass::read_kept(scope, path, || {
        let place = if path.symlink_metadata().is_ok() {
            manifest_location(scope, path).ok_or_else(|| {
                format!(
                    "refusing to read {}: it resolves to a location outside its package",
                    path.display()
                )
            })?
        } else {
            Cow::Borrowed(path)
        };
        fallow_io::read_guard::read_to_string_bounded(
            &place,
            fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
        )
        .map_err(|e| e.to_string())
    })
}

/// The place to read the manifest at `path` from, or `None` when `path`
/// resolves to a place that is not allowed. A relative `path` is taken
/// relative to the current directory. The place is `path` itself, except for
/// a workspace package that an installed link of an audit base snapshot
/// points to: then it is the base version in the snapshot (see
/// [`fallow_io::snapshot_checkout`]).
///
/// - Below a `node_modules` directory, the resolved directory that holds the
///   first such segment and the resolved file must both be inside the
///   project scope base `scope`. That covers the `.pnpm` and `.bun` stores
///   of the project, a pnpm link from a workspace package into the store at
///   the root, and a workspace link such as
///   `node_modules/@x/pkg -> ../packages/pkg`. A link to a package of a pnpm
///   global virtual store is also accepted (see [`fallow_io::global_store`]).
///   Any other link out of the project and a `node_modules` directory above
///   the scope base are refused.
/// - Elsewhere, the resolved file must be in the resolved directory of
///   `path`. When that directory is a link, it must resolve inside `scope`
///   or inside the directory that holds the link.
///
/// When `scope` is `None`, the scope base is the one of the directory that
/// holds the first `node_modules` segment, or of the directory that holds
/// the package directory.
fn manifest_location<'p>(
    scope: Option<&std::path::Path>,
    path: &'p std::path::Path,
) -> Option<Cow<'p, std::path::Path>> {
    use std::path::Component;
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let lexical = fallow_io::path_guard::lexically_normalized(&absolute);
    let scope_base = |dir: &std::path::Path| {
        scope.map_or_else(
            || crate::project_scope_base(dir),
            std::path::Path::to_path_buf,
        )
    };
    let mut prefix = std::path::PathBuf::new();
    for component in lexical.components() {
        if matches!(component, Component::Normal(name) if name == "node_modules") {
            let base = scope_base(&prefix);
            if !fallow_io::canonical_cache::canonicalize_dir(&prefix)
                .is_ok_and(|holder| holder.starts_with(&base))
            {
                return None;
            }
            let target = fallow_io::canonical_cache::canonicalize(path).ok()?;
            if target.starts_with(&base) || fallow_io::global_store::is_package_file(path, &target)
            {
                return Some(Cow::Borrowed(path));
            }
            return match checkout_path(&base, &target)? {
                CheckoutPath::Shared { .. } => Some(Cow::Borrowed(path)),
                CheckoutPath::BaseVersion(place) => Some(Cow::Owned(place)),
            };
        }
        prefix.push(component);
    }
    let dir = lexical.parent()?;
    let is_plain = |path: &std::path::Path, want_dir: bool| {
        path.symlink_metadata().is_ok_and(|meta| {
            !meta.file_type().is_symlink()
                && if want_dir {
                    meta.is_dir()
                } else {
                    meta.is_file()
                }
        })
    };
    // A plain file in a plain directory resolves to its own name in the
    // resolved directory, so the checks below would pass. Two `lstat` calls
    // answer that case, which is the case of each member manifest. A `..`
    // component can pass through a link, so then the lexical path can name
    // another file, and the full check runs.
    let has_parent_dir = path
        .components()
        .any(|component| matches!(component, Component::ParentDir));
    if !has_parent_dir && is_plain(&lexical, false) && is_plain(dir, true) {
        return Some(Cow::Borrowed(path));
    }
    let target = fallow_io::canonical_cache::canonicalize(path).ok()?;
    let canonical_dir = fallow_io::canonical_cache::canonicalize_dir(dir).ok()?;
    if target.parent() != Some(canonical_dir.as_path()) {
        return None;
    }
    let dir_is_link = dir
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink());
    let inside = !dir_is_link
        || dir.parent().is_some_and(|holder| {
            target.starts_with(scope_base(holder))
                || fallow_io::canonical_cache::canonicalize_dir(holder)
                    .is_ok_and(|holder| target.starts_with(holder))
        });
    inside.then_some(Cow::Borrowed(path))
}

/// The `package.json` keys that hold the inline config of a built-in plugin
/// ([`PackageJson::inline_tool_config`]). The npm `config` object holds the
/// `commitizen` settings. Script analysis reads `wireit`.
pub const INLINE_TOOL_CONFIG_KEYS: &[&str] = &[
    "auto",
    "ava",
    "babel",
    "browserslist",
    "builders",
    "c8",
    "commit-and-tag-version",
    "commitlint",
    "config",
    "eslintConfig",
    "graphql",
    "jest",
    "lingui",
    "mocha",
    "ng-update",
    "nodemonConfig",
    "nyc",
    "oclif",
    "postcss",
    "prettier",
    "prisma",
    "release",
    "release-it",
    "remarkConfig",
    "schematics",
    "steiger",
    "stylelint",
    "textlint",
    "tsd",
    "tsdown",
    "tsup",
    "typedocOptions",
    "vuePlugins",
    "wireit",
];

/// Keeps the value of each [`INLINE_TOOL_CONFIG_KEYS`] key raw. A repeated key
/// keeps its last value, as `JSON.parse` does, and any value is accepted, so
/// these keys never fail manifest parsing.
fn deserialize_inline_tool_configs<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<&'static str, serde_json::Value>, D::Error>
where
    D: Deserializer<'de>,
{
    struct InlineToolConfigs;

    impl<'de> Visitor<'de> for InlineToolConfigs {
        type Value = BTreeMap<&'static str, serde_json::Value>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a package.json object")
        }

        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut configs = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                match INLINE_TOOL_CONFIG_KEYS.iter().find(|known| **known == key) {
                    Some(known) => {
                        configs.insert(*known, map.next_value()?);
                    }
                    None => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            Ok(configs)
        }
    }

    deserializer.deserialize_map(InlineToolConfigs)
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PeerDependencyMeta {
    #[serde(default)]
    pub optional: bool,
}

/// The NAPI-RS `napi` block of a `package.json`, used to recognize the
/// per-platform artifact packages a native addon generates so they are not
/// reported as unused dependencies. All fields deserialize leniently: a
/// wrong-typed value becomes `None`/empty instead of failing manifest parsing.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct NapiConfig {
    /// The `binaryName` field: basename of the generated `.node` binary.
    #[serde(
        default,
        rename = "binaryName",
        deserialize_with = "deserialize_optional_string_lenient"
    )]
    pub binary_name: Option<String>,
    /// The `packageName` field: base npm package name from which per-platform
    /// artifact package names (`<name>-<triple>`) are derived.
    #[serde(
        default,
        rename = "packageName",
        deserialize_with = "deserialize_optional_string_lenient"
    )]
    pub package_name: Option<String>,
    /// The `targets` field: platform triples the addon is built for.
    #[serde(default, deserialize_with = "deserialize_string_array_lenient")]
    pub targets: Vec<String>,
}

/// Parsed package.json with fields relevant to fallow.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PackageJson {
    /// The `name` field: the package's npm name, used to identify workspace
    /// packages and match `public_packages` config entries.
    #[serde(default)]
    pub name: Option<String>,
    /// The `version` field. Non-string or blank values become `None` rather
    /// than failing manifest parsing.
    #[serde(default, deserialize_with = "deserialize_optional_string_lenient")]
    pub version: Option<String>,
    /// The `private` field. Non-boolean values become `None` rather than
    /// failing manifest parsing.
    #[serde(default, deserialize_with = "deserialize_optional_bool_lenient")]
    pub private: Option<bool>,
    /// The `main` field: CommonJS entry-point path, seeded as an entry point.
    #[serde(default)]
    pub main: Option<String>,
    /// The `module` field: ESM entry-point path, seeded as an entry point.
    #[serde(default)]
    pub module: Option<String>,
    /// The `types` field: type-declaration entry-point path.
    #[serde(default)]
    pub types: Option<String>,
    /// The `typings` field: legacy spelling of `types`.
    #[serde(default)]
    pub typings: Option<String>,
    /// The `source` field: unbundled source entry point used by bundler-based
    /// packages (Parcel convention).
    #[serde(default)]
    pub source: Option<String>,
    /// The `svelte` field: Svelte library entry point (commonly pointing into
    /// `dist/` for `svelte-package` libraries).
    #[serde(default, deserialize_with = "deserialize_optional_string_lenient")]
    pub svelte: Option<String>,
    /// The `style` field: the stylesheet that a bundler loads for a CSS or Sass
    /// import of the package.
    #[serde(default, deserialize_with = "deserialize_optional_string_lenient")]
    pub style: Option<String>,
    /// The `sass` field: the stylesheet that a bundler loads for a Sass import
    /// of the package, before `style`.
    #[serde(default, deserialize_with = "deserialize_optional_string_lenient")]
    pub sass: Option<String>,
    /// The `files` field: publish allowlist patterns. Non-array values become
    /// empty rather than failing manifest parsing.
    #[serde(default, deserialize_with = "deserialize_string_array_lenient")]
    pub files: Vec<String>,
    /// The `publishConfig` field, kept raw because its presence marks a
    /// package as configured for publishing.
    #[serde(default, rename = "publishConfig")]
    pub publish_config: Option<serde_json::Value>,
    /// The `browser` field, kept raw because it is either a string entry point
    /// or a path-remap object.
    #[serde(default)]
    pub browser: Option<serde_json::Value>,
    /// The `bin` field, kept raw because it is either a string path or a
    /// name-to-path object; every referenced file is an entry point.
    #[serde(default)]
    pub bin: Option<serde_json::Value>,
    /// The `typescript` field, kept raw. Its `contentMapper.exec` command
    /// names a script that TypeScript runs.
    #[serde(default)]
    pub typescript: Option<serde_json::Value>,
    /// The `exports` field, kept raw because of its many shapes (string,
    /// conditions object, subpath map); referenced files are entry points and
    /// the map drives subpath resolution.
    #[serde(default)]
    pub exports: Option<serde_json::Value>,
    /// The `imports` field (`#`-prefixed internal subpath map), kept raw and
    /// consumed by the module resolver.
    #[serde(default)]
    pub imports: Option<serde_json::Value>,
    /// The `dependencies` map (package name to version range), the base set
    /// for unused/unlisted-dependency accounting.
    #[serde(default)]
    pub dependencies: Option<StdHashMap<String, String>>,
    /// The `devDependencies` map, checked by `unused-dev-dependency` and
    /// `dev-dependency-in-production`.
    #[serde(default, rename = "devDependencies")]
    pub dev_dependencies: Option<StdHashMap<String, String>>,
    /// The `peerDependencies` map. Peers are provided by the consumer, so
    /// they are exempt from unused-dependency reporting.
    #[serde(default, rename = "peerDependencies")]
    pub peer_dependencies: Option<StdHashMap<String, String>>,
    /// The `peerDependenciesMeta` map, marking which peers are optional.
    #[serde(default, rename = "peerDependenciesMeta")]
    pub peer_dependencies_meta: Option<StdHashMap<String, PeerDependencyMeta>>,
    /// The `optionalDependencies` map, checked by
    /// `unused-optional-dependency`.
    #[serde(default, rename = "optionalDependencies")]
    pub optional_dependencies: Option<StdHashMap<String, String>>,
    /// The `scripts` map, scanned so packages invoked from scripts count as
    /// used tooling dependencies.
    #[serde(default)]
    pub scripts: Option<StdHashMap<String, String>>,
    /// The NAPI-RS `napi` block; see [`NapiConfig`]. Non-object values become
    /// `None` rather than failing manifest parsing.
    #[serde(default, deserialize_with = "deserialize_optional_napi_config")]
    pub napi: Option<NapiConfig>,
    /// The `workspaces` field, kept raw because it is either a pattern array
    /// or an object with a `packages` array; drives workspace discovery.
    #[serde(default)]
    pub workspaces: Option<serde_json::Value>,
    /// The `packageManager` field (e.g. `"pnpm@9.1.0"`), used to determine
    /// the canonical package manager for the project.
    #[serde(
        default,
        rename = "packageManager",
        deserialize_with = "deserialize_optional_string_lenient"
    )]
    pub package_manager: Option<String>,
    /// The Egg.js `egg` block (for example `framework` and `tscompiler`),
    /// kept raw so that an unexpected shape does not fail manifest parsing.
    #[serde(default)]
    pub egg: Option<serde_json::Value>,
    /// The Egg.js `eggPlugin` block of a plugin package, kept raw.
    #[serde(default, rename = "eggPlugin")]
    pub egg_plugin: Option<serde_json::Value>,
    /// The tegg `eggModule` block of a module package, kept raw.
    #[serde(default, rename = "eggModule")]
    pub egg_module: Option<serde_json::Value>,
    /// The `n8n` block of an n8n node package (`nodes` and `credentials`),
    /// kept raw so that an unexpected shape does not fail manifest parsing.
    #[serde(default)]
    pub n8n: Option<serde_json::Value>,
    /// The value of each [`INLINE_TOOL_CONFIG_KEYS`] key that the manifest
    /// has, kept raw. See [`PackageJson::inline_tool_config`].
    #[serde(default, flatten, deserialize_with = "deserialize_inline_tool_configs")]
    pub inline_tool_configs: BTreeMap<&'static str, serde_json::Value>,
}

/// The package.json field that declares an entry point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageEntryField {
    /// The `main` field.
    Main,
    /// The `module` field.
    Module,
    /// The `types` field.
    Types,
    /// The `typings` field.
    Typings,
    /// The `source` field.
    Source,
    /// The `browser` field, as a string or as a map of replacement paths.
    Browser,
    /// The `bin` field, as a string or as a map of command names.
    Bin,
    /// The `exports` field, at any depth of conditions and subpaths.
    Exports,
}

impl From<PackageEntryField> for fallow_types::discover::EntryPointSource {
    fn from(field: PackageEntryField) -> Self {
        match field {
            PackageEntryField::Main => Self::PackageJsonMain,
            PackageEntryField::Module => Self::PackageJsonModule,
            PackageEntryField::Types => Self::PackageJsonTypes,
            PackageEntryField::Typings => Self::PackageJsonTypings,
            PackageEntryField::Source => Self::PackageJsonSource,
            PackageEntryField::Browser => Self::PackageJsonBrowser,
            PackageEntryField::Bin => Self::PackageJsonBin,
            PackageEntryField::Exports => Self::PackageJsonExports,
        }
    }
}

/// Collects the paths of a field that holds one string or a map of strings.
/// `keep_map_value` filters the map values: a `browser` map also holds bare
/// package names, which are not files of the package.
fn push_string_values(
    entries: &mut Vec<(PackageEntryField, String)>,
    field: PackageEntryField,
    value: &serde_json::Value,
    keep_map_value: impl Fn(&str) -> bool,
) {
    match value {
        serde_json::Value::String(path) => entries.push((field, path.clone())),
        serde_json::Value::Object(map) => {
            let paths = map
                .values()
                .filter_map(serde_json::Value::as_str)
                .filter(|path| keep_map_value(path));
            entries.extend(paths.map(|path| (field, path.to_owned())));
        }
        _ => {}
    }
}

impl PackageJson {
    /// Extract the target package name from an `npm:` alias specifier (such as
    /// `"npm:moment@^2.30.0"` or `"npm:@scope/pkg@1.0.0"`).
    #[must_use]
    pub fn npm_alias_name(spec: &str) -> Option<&str> {
        npm_alias_name(spec)
    }

    /// The raw value of the tool config key `key`, such as `prettier` or
    /// `nodemonConfig`. Returns `None` when the manifest has no such key, or
    /// when `key` is not in [`INLINE_TOOL_CONFIG_KEYS`].
    #[must_use]
    pub fn inline_tool_config(&self, key: &str) -> Option<&serde_json::Value> {
        self.inline_tool_configs.get(key)
    }

    /// Load from a package.json file.
    ///
    /// # Errors
    ///
    /// Returns an error string when the file cannot be read or parsed as JSON.
    ///
    /// The file must be a regular file of at most
    /// [`fallow_io::read_guard::DEFAULT_MAX_READ_BYTES`]. A `package.json`
    /// that is a link must resolve to a file in its own directory or in a
    /// `node_modules` directory. The parse error names the position, not the
    /// bad value.
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let content = read_manifest(path)?;
        Self::parse_named(path, &content)
    }

    /// [`Self::load`] for a manifest that dependency resolution finds, such
    /// as `node_modules/<name>/package.json`, with the project scope base
    /// `scope` from [`crate::project_scope_base`]. A manifest below
    /// `node_modules` may resolve anywhere inside `scope`.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::load`].
    pub fn load_in_scope(scope: &std::path::Path, path: &std::path::Path) -> Result<Self, String> {
        let content = read_manifest_in(Some(scope), path)?;
        Self::parse_named(path, &content)
    }

    /// [`Self::load`] for a manifest of the project, for example the root
    /// `package.json` or the one of a workspace member: the file must
    /// resolve inside `root`.
    ///
    /// # Errors
    ///
    /// Returns an error string when the file resolves outside `root`, cannot
    /// be read, or does not parse.
    pub fn load_inside(root: &std::path::Path, path: &std::path::Path) -> Result<Self, String> {
        let content = fallow_io::read_guard::read_to_string_inside(
            root,
            path,
            fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
        )
        .map_err(|e| e.to_string())?;
        Self::parse_named(path, &content)
    }

    fn parse_named(path: &std::path::Path, content: &str) -> Result<Self, String> {
        Self::parse(content).map_err(|e| {
            format!(
                "Failed to parse {}: {}",
                path.display(),
                crate::parse_error::describe_json(&e)
            )
        })
    }

    /// Read the text of a package.json file without a leading UTF-8 byte
    /// order mark, for a parser that reads the raw JSON. The mark sits on
    /// line 1, so line numbers do not change. The read has the same file
    /// checks as [`Self::load`].
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the file cannot be read as UTF-8 text, or
    /// a `PermissionDenied` error when a check refuses the file.
    pub fn read_source(path: &std::path::Path) -> std::io::Result<String> {
        Self::read_source_in(None, path)
    }

    /// [`Self::read_source`] with the project scope base `scope`, as
    /// [`Self::load_in_scope`] takes it.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::read_source`].
    pub fn read_source_in_scope(
        scope: &std::path::Path,
        path: &std::path::Path,
    ) -> std::io::Result<String> {
        Self::read_source_in(Some(scope), path)
    }

    fn read_source_in(
        scope: Option<&std::path::Path>,
        path: &std::path::Path,
    ) -> std::io::Result<String> {
        let mut source = read_manifest_in(scope, path).map_err(|message| {
            if path.symlink_metadata().is_err() {
                std::io::Error::new(std::io::ErrorKind::NotFound, message)
            } else {
                std::io::Error::new(std::io::ErrorKind::PermissionDenied, message)
            }
        })?;
        if source.starts_with('\u{FEFF}') {
            source.drain(..'\u{FEFF}'.len_utf8());
        }
        Ok(source)
    }

    /// Parse package.json source text. A leading UTF-8 byte order mark is
    /// ignored, as npm and Node.js do.
    ///
    /// # Errors
    ///
    /// Returns the JSON error when the text is not a valid manifest.
    pub fn parse(source: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(source.trim_start_matches('\u{FEFF}'))
    }

    /// Whether `name` is declared in `dependencies`, `devDependencies`,
    /// `peerDependencies`, or `optionalDependencies`.
    #[must_use]
    pub fn has_dependency(&self, name: &str) -> bool {
        self.dependencies
            .as_ref()
            .is_some_and(|d| d.contains_key(name))
            || self
                .dev_dependencies
                .as_ref()
                .is_some_and(|d| d.contains_key(name))
            || self
                .peer_dependencies
                .as_ref()
                .is_some_and(|d| d.contains_key(name))
            || self
                .optional_dependencies
                .as_ref()
                .is_some_and(|d| d.contains_key(name))
    }

    /// The version specifiers declared for `name` in `dependencies`,
    /// `devDependencies`, and `optionalDependencies`.
    pub fn concrete_dependency_specs(&self, name: &str) -> impl Iterator<Item = &str> {
        [
            self.dependencies
                .as_ref()
                .and_then(|deps| deps.get(name))
                .map(String::as_str),
            self.dev_dependencies
                .as_ref()
                .and_then(|deps| deps.get(name))
                .map(String::as_str),
            self.optional_dependencies
                .as_ref()
                .and_then(|deps| deps.get(name))
                .map(String::as_str),
        ]
        .into_iter()
        .flatten()
    }

    /// The version specifier declared for `name` in `peerDependencies`.
    #[must_use]
    pub fn peer_dependency_spec(&self, name: &str) -> Option<&str> {
        self.peer_dependencies
            .as_ref()
            .and_then(|deps| deps.get(name))
            .map(String::as_str)
    }

    /// Get all dependency names (production + dev + peer + optional).
    #[must_use]
    pub fn all_dependency_names(&self) -> Vec<String> {
        let mut deps = Vec::new();
        if let Some(d) = &self.dependencies {
            deps.extend(d.keys().cloned());
        }
        if let Some(d) = &self.dev_dependencies {
            deps.extend(d.keys().cloned());
        }
        if let Some(d) = &self.peer_dependencies {
            deps.extend(d.keys().cloned());
        }
        if let Some(d) = &self.optional_dependencies {
            deps.extend(d.keys().cloned());
        }
        deps
    }

    /// Get production dependency names only.
    #[must_use]
    pub fn production_dependency_names(&self) -> Vec<String> {
        self.dependencies
            .as_ref()
            .map_or_default(|d| d.keys().cloned().collect())
    }

    /// Get dev dependency names only.
    #[must_use]
    pub fn dev_dependency_names(&self) -> Vec<String> {
        self.dev_dependencies
            .as_ref()
            .map_or_default(|d| d.keys().cloned().collect())
    }

    /// Get optional dependency names only.
    #[must_use]
    pub fn optional_dependency_names(&self) -> Vec<String> {
        self.optional_dependencies
            .as_ref()
            .map_or_default(|d| d.keys().cloned().collect())
    }

    /// Every peer name, required or optional. A name can come two times.
    ///
    /// Some packages, such as `knex` and `sequelize`, name their optional
    /// peers only in `peerDependenciesMeta`. pnpm reads such an entry as an
    /// optional peer with the range `*`, so it counts here too.
    pub fn peer_names(&self) -> impl Iterator<Item = &str> {
        let declared = self.peer_dependencies.iter().flat_map(StdHashMap::keys);
        let optional = self.peer_dependencies_meta.iter().flatten();
        declared
            .chain(
                optional
                    .filter(|(_, meta)| meta.optional)
                    .map(|(name, _)| name),
            )
            .map(String::as_str)
    }

    /// Get every peer dependency name one time, sorted; see [`Self::peer_names`].
    #[must_use]
    pub fn peer_dependency_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.peer_names().map(str::to_owned).collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// Whether `peerDependenciesMeta` marks the peer `dep` as optional.
    #[must_use]
    pub fn peer_dependency_is_optional(&self, dep: &str) -> bool {
        self.peer_dependencies_meta
            .as_ref()
            .and_then(|meta| meta.get(dep))
            .is_some_and(|meta| meta.optional)
    }

    /// Extract entry points from package.json fields.
    #[must_use]
    pub fn entry_points(&self) -> Vec<String> {
        self.entry_points_by_field()
            .into_iter()
            .map(|(_, entry)| entry)
            .collect()
    }

    /// Extract entry points from package.json fields, each with the field
    /// that declares it, in field order: `main`, `module`, `types`,
    /// `typings`, `source`, `browser`, `bin`, `exports`.
    #[must_use]
    pub fn entry_points_by_field(&self) -> Vec<(PackageEntryField, String)> {
        let mut entries = Vec::new();

        for (field, value) in [
            (PackageEntryField::Main, &self.main),
            (PackageEntryField::Module, &self.module),
            (PackageEntryField::Types, &self.types),
            (PackageEntryField::Typings, &self.typings),
            (PackageEntryField::Source, &self.source),
        ] {
            if let Some(entry) = value {
                entries.push((field, entry.clone()));
            }
        }

        if let Some(browser) = &self.browser {
            // Like `exports`, a `browser` path with a `..` segment is never
            // followed out of the package.
            push_string_values(&mut entries, PackageEntryField::Browser, browser, |path| {
                path.starts_with("./")
            });
            entries.retain(|(field, path)| {
                *field != PackageEntryField::Browser || !has_dot_dot_segment(path)
            });
        }

        if let Some(bin) = &self.bin {
            push_string_values(&mut entries, PackageEntryField::Bin, bin, |_| true);
        }

        if let Some(exports) = &self.exports {
            let mut exported = Vec::new();
            extract_exports_entries(exports, &mut exported);
            entries.extend(
                exported
                    .into_iter()
                    .map(|entry| (PackageEntryField::Exports, entry)),
            );
        }

        entries
    }

    /// Extract unique subdirectory names referenced by the `exports` field keys.
    ///
    /// For exports like `"./compat": { ... }`, `"./hooks/client": { ... }`,
    /// this returns `["compat", "hooks"]`. Used to discover sub-packages in
    /// projects that define their internal package structure via the exports map
    /// (e.g., preact with `compat/`, `hooks/`, `debug/` sub-packages).
    #[must_use]
    pub fn exports_subdirectories(&self) -> Vec<String> {
        self.exports
            .as_ref()
            .map_or_else(Vec::new, extract_exports_subdirectories)
    }

    /// Extract workspace patterns from package.json.
    #[must_use]
    pub fn workspace_patterns(&self) -> Vec<String> {
        match &self.workspaces {
            Some(serde_json::Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
            Some(serde_json::Value::Object(obj)) => obj
                .get("packages")
                .and_then(|v| v.as_array())
                .map_or_default(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                }),
            _ => Vec::new(),
        }
    }

    /// Dependencies with a `link:` or `file:` spec in `dependencies`,
    /// `devDependencies` or `optionalDependencies`, as `(name, target)` pairs
    /// sorted by name.
    ///
    /// The target is the path as written, relative to this manifest's
    /// directory. The caller decides which targets are real package
    /// directories.
    #[must_use]
    pub fn local_link_dependencies(&self) -> Vec<(String, String)> {
        let mut links: Vec<(String, String)> = [
            &self.dependencies,
            &self.dev_dependencies,
            &self.optional_dependencies,
        ]
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|(name, spec)| {
            let target = spec
                .strip_prefix("link:")
                .or_else(|| spec.strip_prefix("file:"))?
                .trim();
            (!target.is_empty()).then(|| (name.clone(), target.to_string()))
        })
        .collect();
        links.sort_unstable();
        links.dedup();
        links
    }

    /// The workspace package that the dependency `name` is an alias of.
    ///
    /// pnpm installs `"vite": "workspace:@scope/core@*"` as the workspace
    /// package `@scope/core` under the name `vite`. A `workspace:` spec with
    /// only a range (`workspace:*`, `workspace:^1.0.0`) or a path
    /// (`workspace:../core`) is not an alias.
    #[must_use]
    pub fn workspace_alias_target(&self, name: &str) -> Option<&str> {
        [
            &self.dependencies,
            &self.dev_dependencies,
            &self.optional_dependencies,
            &self.peer_dependencies,
        ]
        .into_iter()
        .flatten()
        .find_map(|deps| deps.get(name))
        .and_then(|spec| workspace_alias_name(spec))
    }

    /// Every dependency that the manifest installs under an npm alias, as
    /// `(alias, aliased package)` pairs.
    ///
    /// `"@typescript/native": "npm:typescript@~7.0.2"` installs the package
    /// `typescript` in `node_modules/@typescript/native`, so the alias
    /// provides the binaries of `typescript`.
    #[must_use]
    pub fn npm_aliases(&self) -> Vec<(String, String)> {
        self.npm_aliases_with_catalogs(None)
    }

    /// Every npm alias of the manifest, as [`Self::npm_aliases`] gives, plus
    /// every alias that a `catalog:` reference gets from `catalogs`.
    ///
    /// `"@typescript/native": "catalog:"` with the catalog entry
    /// `"@typescript/native": npm:typescript@~7.0.2` installs `typescript`
    /// under the alias, the same as the inline spec.
    #[must_use]
    pub fn npm_aliases_with_catalogs(
        &self,
        catalogs: Option<&PnpmCatalogData>,
    ) -> Vec<(String, String)> {
        let mut aliases: Vec<(String, String)> = [
            &self.dependencies,
            &self.dev_dependencies,
            &self.optional_dependencies,
            &self.peer_dependencies,
        ]
        .into_iter()
        .flatten()
        .flat_map(|deps| deps.iter())
        .filter_map(|(name, spec)| {
            let spec = catalogs
                .and_then(|data| data.resolve_reference(name, spec))
                .unwrap_or(spec);
            let target = npm_alias_name(spec)?;
            (target != name).then(|| (name.clone(), target.to_string()))
        })
        .collect();
        aliases.sort_unstable();
        aliases.dedup();
        aliases
    }
}

/// The package name in a `workspace:<name>@<range>` dependency spec.
fn workspace_alias_name(spec: &str) -> Option<&str> {
    let rest = spec.trim().strip_prefix("workspace:")?;
    let separator = if let Some(scoped) = rest.strip_prefix('@') {
        scoped.find('@')? + 1
    } else {
        rest.find('@')?
    };
    valid_package_name(&rest[..separator])
}

/// The package name in an `npm:<name>@<range>` or `npm:<name>` dependency
/// spec. Yarn also writes `npm:<range>`, which names no other package.
#[must_use]
fn npm_alias_name(spec: &str) -> Option<&str> {
    let rest = spec.trim().strip_prefix("npm:")?;
    if is_version_range(rest) {
        return None;
    }
    let separator = if let Some(scoped) = rest.strip_prefix('@') {
        scoped.find('@').map_or(rest.len(), |at| at + 1)
    } else {
        rest.find('@').unwrap_or(rest.len())
    };
    valid_package_name(&rest[..separator])
}

/// Whether `text` starts with a semver version or comparator, such as `^7`,
/// `7.25.0-beta.1`, `1.x` or `*`. A package name can start with a digit
/// (`7zip-bin`, `3-way-merge`).
fn is_version_range(text: &str) -> bool {
    if text.starts_with(['^', '~', '<', '>', '=', '*']) {
        return true;
    }
    // `name@range` starts with a name.
    if text.contains('@') {
        return false;
    }
    let version = text.split_whitespace().next().unwrap_or_default();
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    // Only a full version can have a prerelease or a build suffix.
    if let Some((release, _)) = version.split_once(['-', '+']) {
        return release.split('.').count() == 3 && release.split('.').all(is_number);
    }
    version.starts_with(|first: char| first.is_ascii_digit())
        && version
            .split('.')
            .all(|part| matches!(part, "x" | "X" | "*") || is_number(part))
}

/// `name` when it has the shape of a package name: `name` or `@scope/name`.
fn valid_package_name(name: &str) -> Option<&str> {
    let is_package_name = !name.is_empty()
        && !name.starts_with('.')
        && match name.strip_prefix('@') {
            Some(scoped) => scoped
                .split_once('/')
                .is_some_and(|(scope, base)| !scope.is_empty() && !base.is_empty()),
            None => !name.contains('/'),
        };
    is_package_name.then_some(name)
}

/// True when `name` is exactly one normal path component on every platform.
fn is_plain_dir_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\\', ':'])
        && matches!(
            std::path::Path::new(name)
                .components()
                .collect::<Vec<_>>()
                .as_slice(),
            [std::path::Component::Normal(_)]
        )
}

/// True when a `/` or `\\` separated path has a `..` segment.
fn has_dot_dot_segment(path: &str) -> bool {
    path.split(['/', '\\']).any(|segment| segment == "..")
}

/// Recursively extract file paths from package.json exports field.
///
/// Node.js accepts only `./` targets without a `..` segment, so a target
/// that is `../x` or has a `..` segment is skipped, and so is the value of a
/// key with a `..` segment. Such a path is never followed out of the
/// package.
fn extract_exports_entries(value: &serde_json::Value, entries: &mut Vec<String>) {
    match value {
        serde_json::Value::String(s) if s.starts_with("./") && !has_dot_dot_segment(s) => {
            entries.push(s.clone());
        }
        serde_json::Value::Object(map) => {
            for (key, v) in map {
                if !has_dot_dot_segment(key) {
                    extract_exports_entries(v, entries);
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for v in arr {
                extract_exports_entries(v, entries);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_dependency_link_to_another_node_modules_dir_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        crate::project_read::set_test_ceiling(&dunce::canonicalize(dir.path()).unwrap());
        let other = dir.path().join("other/node_modules/pkg");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("package.json"), r#"{"name": "pkg"}"#).unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join("node_modules")).unwrap();
        std::os::unix::fs::symlink(&other, project.join("node_modules/pkg")).unwrap();
        assert!(PackageJson::load(&project.join("node_modules/pkg/package.json")).is_err());
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_package_dir_link_out_of_its_parent_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        crate::project_read::set_test_ceiling(&dunce::canonicalize(dir.path()).unwrap());
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("package.json"), r#"{"name": "x"}"#).unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join("packages")).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("packages/x")).unwrap();
        assert!(PackageJson::load(&project.join("packages/x/package.json")).is_err());
    }

    /// A `..` after a directory link names the file next to the link target,
    /// not the plain file that the same text names without the link.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_dot_dot_through_a_link_out_of_the_scope_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(outside.join("inner")).unwrap();
        std::fs::create_dir_all(outside.join("pkg")).unwrap();
        std::fs::write(outside.join("pkg/package.json"), r#"{"name": "out"}"#).unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join("packages/pkg")).unwrap();
        std::fs::write(
            project.join("packages/pkg/package.json"),
            r#"{"name": "in"}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(outside.join("inner"), project.join("packages/link")).unwrap();
        let scope = dunce::canonicalize(&project).unwrap();
        let through_link = project.join("packages/link/../pkg/package.json");
        assert!(read_manifest_in(Some(&scope), &through_link).is_err());
        let plain = project.join("packages/pkg/package.json");
        assert!(read_manifest_in(Some(&scope), &plain).is_ok_and(|text| text.contains("in")));
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_manifest_link_in_its_own_dir_and_a_plain_manifest_load() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("package.base.json"), r#"{"name": "a"}"#).unwrap();
        std::os::unix::fs::symlink("package.base.json", dir.path().join("package.json")).unwrap();
        assert!(PackageJson::load(&dir.path().join("package.json")).is_ok());
        std::fs::create_dir(dir.path().join("b")).unwrap();
        std::fs::write(dir.path().join("b/package.json"), r#"{"name": "b"}"#).unwrap();
        assert!(PackageJson::load(&dir.path().join("b/package.json")).is_ok());
    }

    #[test]
    fn exports_subdirectories_take_one_plain_first_segment() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{"exports": {
                "./ok/x": "./ok/x.js",
                "plain/x": "./plain.js",
                "./back\\slash/x": "./b.js",
                "./c:d/x": "./c.js",
                ".//abs/x": "./e.js",
                "./": "./f.js",
                "./g": "./g.js"
            }}"#,
        )
        .unwrap();
        let mut dirs = pkg.exports_subdirectories();
        dirs.sort();
        assert_eq!(dirs, vec!["g", "ok"]);
    }

    #[test]
    fn browser_paths_with_dot_dot_segments_are_not_followed() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{"browser": {
                "./a.js": "./a.browser.js",
                "./b.js": "../outside/b.js",
                "./c.js": "./x/../../c.js"
            }}"#,
        )
        .unwrap();
        let entries: Vec<String> = pkg
            .entry_points_by_field()
            .into_iter()
            .map(|(_, entry)| entry)
            .collect();
        assert_eq!(entries, vec!["./a.browser.js"]);
    }

    #[test]
    fn exports_with_dot_dot_segments_are_not_followed() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{"exports": {
                ".": "./src/index.ts",
                "./../outside": "./src/a.ts",
                "./a": "../outside/a.ts",
                "./b": "./src/../../outside/b.ts",
                "./c": { "import": "./src/c.ts", "default": "./x/../../y.ts" }
            }}"#,
        )
        .unwrap();
        let entries: Vec<String> = pkg
            .entry_points_by_field()
            .into_iter()
            .map(|(_, entry)| entry)
            .collect();
        assert_eq!(entries, vec!["./src/index.ts", "./src/c.ts"]);
        let mut dirs = pkg.exports_subdirectories();
        dirs.sort();
        assert_eq!(dirs, vec!["a", "b", "c"]);
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_manifest_link_out_of_its_package_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(dir.path().join("outside.json"), r#"{"name": "outside"}"#).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("outside.json"),
            project.join("package.json"),
        )
        .unwrap();
        assert!(PackageJson::load(&project.join("package.json")).is_err());
        assert!(PackageJson::read_source(&project.join("package.json")).is_err());
        assert!(PackageJson::load_inside(&project, &project.join("package.json")).is_err());
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_dependency_manifest_in_a_node_modules_store_loads() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir
            .path()
            .join("node_modules/.pnpm/pkg@1.0.0/node_modules/pkg");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("package.json"), r#"{"name": "pkg"}"#).unwrap();
        let linked = dir.path().join("node_modules/pkg");
        std::os::unix::fs::symlink(&store, &linked).unwrap();
        let pkg = PackageJson::load(&linked.join("package.json")).unwrap();
        assert_eq!(pkg.name.as_deref(), Some("pkg"));
    }

    #[cfg(unix)]
    fn store_package(root: &std::path::Path, store: &str, name: &str) -> std::path::PathBuf {
        let dir = root.join(format!(
            "node_modules/{store}/{name}@1.0.0/node_modules/{name}"
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), format!(r#"{{"name": "{name}"}}"#)).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn workspace_package_links_into_the_root_store_load() {
        for store in [".pnpm", ".bun"] {
            let dir = tempfile::tempdir().unwrap();
            let root = dunce::canonicalize(dir.path()).unwrap();
            let stored = store_package(&root, store, "react-dom");
            let member = root.join("packages/a/node_modules");
            std::fs::create_dir_all(&member).unwrap();
            std::os::unix::fs::symlink(&stored, member.join("react-dom")).unwrap();
            let manifest = member.join("react-dom/package.json");

            let pkg = PackageJson::load_in_scope(&root, &manifest).unwrap();
            assert_eq!(pkg.name.as_deref(), Some("react-dom"), "{store}");
            std::fs::create_dir(root.join(".git")).unwrap();
            assert!(PackageJson::load(&manifest).is_ok(), "{store}");
        }
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_workspace_link_in_node_modules_loads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("packages/pkg")).unwrap();
        std::fs::write(
            root.join("packages/pkg/package.json"),
            r#"{"name": "@x/pkg"}"#,
        )
        .unwrap();
        std::fs::create_dir_all(root.join("node_modules/@x")).unwrap();
        std::os::unix::fs::symlink("../../packages/pkg", root.join("node_modules/@x/pkg")).unwrap();
        let manifest = root.join("node_modules/@x/pkg/package.json");

        let pkg = PackageJson::load_in_scope(&root, &manifest).unwrap();
        assert_eq!(pkg.name.as_deref(), Some("@x/pkg"));
        std::fs::create_dir(root.join(".git")).unwrap();
        assert!(PackageJson::load(&manifest).is_ok());
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_relative_manifest_path_loads() {
        // A unit test runs in the directory of its crate, two levels below
        // the `package.json` of the repository.
        let pkg = PackageJson::load(std::path::Path::new("../../package.json")).unwrap();
        assert!(pkg.name.is_some());

        // A relative path with a leading `..` before `node_modules`.
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::write(root.join("node_modules/x/package.json"), r#"{"name": "x"}"#).unwrap();
        let cwd = dunce::canonicalize(std::env::current_dir().unwrap()).unwrap();
        let prefix = |path: &std::path::Path| {
            path.components()
                .find(|part| matches!(part, std::path::Component::Prefix(_)))
                .map(|part| part.as_os_str().to_owned())
        };
        // A relative path cannot change the drive, so the check needs the
        // temp dir on the drive of the crate.
        if prefix(&cwd) == prefix(&root) {
            let mut relative = std::path::PathBuf::new();
            for part in cwd.components() {
                if matches!(part, std::path::Component::Normal(_)) {
                    relative.push("..");
                }
            }
            for part in root.components() {
                if let std::path::Component::Normal(name) = part {
                    relative.push(name);
                }
            }
            relative.push("node_modules/x/package.json");
            let pkg = PackageJson::load(&relative).unwrap();
            assert_eq!(pkg.name.as_deref(), Some("x"));
        }
    }

    /// A workspace without a `.git` entry, with the member `packages/a` and
    /// the root file `manifest` that lists it.
    #[cfg(unix)]
    fn workspace_without_git(manifest: (&str, &str)) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        crate::project_read::set_test_ceiling(&root);
        std::fs::create_dir_all(root.join("packages/a/node_modules")).unwrap();
        std::fs::write(root.join(manifest.0), manifest.1).unwrap();
        (dir, root)
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_member_root_without_git_loads_the_manifests_of_the_workspace() {
        // pnpm: the member links into the store at the workspace root.
        let (_dir, root) =
            workspace_without_git(("pnpm-workspace.yaml", "packages:\n  - packages/*\n"));
        let stored = store_package(&root, ".pnpm", "react");
        let member = root.join("packages/a");
        std::os::unix::fs::symlink(&stored, member.join("node_modules/react")).unwrap();
        let scope = crate::project_scope_base(&member);
        let pkg =
            PackageJson::load_in_scope(&scope, &member.join("node_modules/react/package.json"));
        assert_eq!(pkg.unwrap().name.as_deref(), Some("react"));

        // npm: the package is in the `node_modules` of the workspace root.
        let (_dir, root) =
            workspace_without_git(("package.json", r#"{"workspaces": ["packages/*"]}"#));
        std::fs::create_dir_all(root.join("node_modules/react")).unwrap();
        std::fs::write(
            root.join("node_modules/react/package.json"),
            r#"{"name": "react"}"#,
        )
        .unwrap();
        let scope = crate::project_scope_base(&root.join("packages/a"));
        let pkg = PackageJson::load_in_scope(&scope, &root.join("node_modules/react/package.json"));
        assert_eq!(pkg.unwrap().name.as_deref(), Some("react"));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_node_modules_dir_outside_the_scope_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dunce::canonicalize(dir.path()).unwrap();
        let root = outer.join("project");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(outer.join("node_modules/x")).unwrap();
        std::fs::write(
            outer.join("node_modules/x/package.json"),
            r#"{"name": "x"}"#,
        )
        .unwrap();
        let manifest = outer.join("node_modules/x/package.json");

        assert!(PackageJson::load_in_scope(&root, &manifest).is_err());
        assert!(PackageJson::load_in_scope(&outer, &manifest).is_ok());
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_node_modules_link_out_of_the_scope_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dunce::canonicalize(dir.path()).unwrap();
        let elsewhere = outer.join("elsewhere/node_modules/x");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("package.json"), r#"{"name": "x"}"#).unwrap();
        let root = outer.join("project");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("node_modules/x")).unwrap();
        let manifest = root.join("node_modules/x/package.json");

        assert!(PackageJson::load_in_scope(&root, &manifest).is_err());
        assert!(PackageJson::load(&manifest).is_err());
        assert!(PackageJson::read_source_in_scope(&root, &manifest).is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn manifest_parse_errors_name_the_position_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package.json");
        std::fs::write(&path, "{\n  \"dependencies\": {\"a\": 7654321}\n}").unwrap();
        let err = PackageJson::load(&path).unwrap_err();
        assert!(!err.contains("7654321"), "{err}");
        assert!(err.contains("line 2"), "{err}");
    }

    #[test]
    fn inline_tool_config_keeps_the_last_value_of_a_repeated_key() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{"name": "app", "jest": {}, "devDependencies": {"jest": "1"}, "jest": {"x": 1}}"#,
        )
        .unwrap();
        assert_eq!(
            pkg.inline_tool_config("jest"),
            Some(&serde_json::json!({ "x": 1 }))
        );
        assert_eq!(pkg.name.as_deref(), Some("app"));
        assert_eq!(pkg.dev_dependency_names(), vec!["jest"]);
    }

    #[test]
    fn repeated_unknown_key_parses() {
        let pkg: PackageJson =
            serde_json::from_str(r#"{"name": "app", "custom": 1, "custom": {"y": 2}}"#).unwrap();
        assert_eq!(pkg.name.as_deref(), Some("app"));
        assert!(pkg.inline_tool_configs.is_empty());
    }

    #[test]
    fn inline_tool_config_keeps_any_value_shape() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{"prettier": "@acme/prettier-config", "jest": 5, "mocha": null, "tsup": [1, "a"]}"#,
        )
        .unwrap();
        assert_eq!(
            pkg.inline_tool_config("prettier"),
            Some(&serde_json::json!("@acme/prettier-config"))
        );
        assert_eq!(pkg.inline_tool_config("jest"), Some(&serde_json::json!(5)));
        assert_eq!(
            pkg.inline_tool_config("mocha"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(
            pkg.inline_tool_config("tsup"),
            Some(&serde_json::json!([1, "a"]))
        );
        assert_eq!(pkg.inline_tool_config("custom"), None);
    }

    #[test]
    fn package_json_workspace_patterns_array() {
        let pkg: PackageJson =
            serde_json::from_str(r#"{"workspaces": ["packages/*", "apps/*"]}"#).unwrap();
        let patterns = pkg.workspace_patterns();
        assert_eq!(patterns, vec!["packages/*", "apps/*"]);
    }

    #[test]
    fn read_source_strips_a_leading_byte_order_mark() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("package.json");
        std::fs::write(&path, "\u{FEFF}{\"name\":\"a\"}\n").expect("write");
        assert_eq!(
            PackageJson::read_source(&path).expect("read"),
            "{\"name\":\"a\"}\n"
        );
    }

    #[test]
    fn parse_ignores_a_leading_byte_order_mark() {
        let pkg = PackageJson::parse("\u{FEFF}{\"dependencies\":{\"react\":\"^18.0.0\"}}")
            .expect("a BOM-prefixed manifest is valid");
        assert_eq!(pkg.all_dependency_names(), ["react"]);
    }

    #[test]
    fn package_json_workspace_patterns_object() {
        let pkg: PackageJson =
            serde_json::from_str(r#"{"workspaces": {"packages": ["packages/*"]}}"#).unwrap();
        let patterns = pkg.workspace_patterns();
        assert_eq!(patterns, vec!["packages/*"]);
    }

    #[test]
    fn package_json_workspace_patterns_none() {
        let pkg: PackageJson = serde_json::from_str(r#"{"name": "test"}"#).unwrap();
        let patterns = pkg.workspace_patterns();
        assert!(patterns.is_empty());
    }

    #[test]
    fn package_json_private_non_bool_values_are_ignored() {
        for raw in [
            r#"{"private": "true"}"#,
            r#"{"private": 1}"#,
            r#"{"private": null}"#,
        ] {
            let pkg: PackageJson = serde_json::from_str(raw).unwrap();
            assert_eq!(pkg.private, None);
        }

        let pkg: PackageJson = serde_json::from_str(r#"{"private": true}"#).unwrap();
        assert_eq!(pkg.private, Some(true));

        let pkg: PackageJson = serde_json::from_str(r#"{"private": false}"#).unwrap();
        assert_eq!(pkg.private, Some(false));
    }

    #[test]
    fn package_json_files_preserves_string_array_values() {
        let pkg: PackageJson =
            serde_json::from_str(r#"{"files": ["index.js", "template-*", "dist"]}"#).unwrap();
        assert_eq!(pkg.files, vec!["index.js", "template-*", "dist"]);
    }

    #[test]
    fn package_json_files_missing_or_unexpected_shapes_are_ignored() {
        let pkg: PackageJson = serde_json::from_str(r#"{"name": "pkg"}"#).unwrap();
        assert!(pkg.files.is_empty());

        let pkg: PackageJson = serde_json::from_str(r#"{"files": "dist"}"#).unwrap();
        assert!(pkg.files.is_empty());

        let pkg: PackageJson =
            serde_json::from_str(r#"{"files": ["template-*", 42, false, null]}"#).unwrap();
        assert_eq!(pkg.files, vec!["template-*"]);
    }

    #[test]
    fn package_json_napi_config_preserves_current_string_fields() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
                "napi": {
                    "binaryName": "srcmap-codec",
                    "packageName": "@srcmap/codec",
                    "targets": [
                        "aarch64-apple-darwin",
                        "x86_64-unknown-linux-gnu"
                    ]
                }
            }"#,
        )
        .unwrap();

        let napi = pkg.napi.expect("napi config");
        assert_eq!(napi.binary_name.as_deref(), Some("srcmap-codec"));
        assert_eq!(napi.package_name.as_deref(), Some("@srcmap/codec"));
        assert_eq!(
            napi.targets,
            vec![
                "aarch64-apple-darwin".to_string(),
                "x86_64-unknown-linux-gnu".to_string()
            ]
        );
    }

    #[test]
    fn package_json_napi_config_ignores_unexpected_shapes() {
        let pkg: PackageJson = serde_json::from_str(r#"{"napi": "enabled"}"#).unwrap();
        assert!(pkg.napi.is_none());

        let pkg: PackageJson = serde_json::from_str(
            r#"{
                "napi": {
                    "binaryName": 42,
                    "packageName": "",
                    "targets": ["x86_64-apple-darwin", false, null]
                }
            }"#,
        )
        .unwrap();

        let napi = pkg.napi.expect("napi config");
        assert!(napi.binary_name.is_none());
        assert!(napi.package_name.is_none());
        assert_eq!(napi.targets, vec!["x86_64-apple-darwin"]);
    }

    #[test]
    fn package_json_load_missing_file() {
        let result = PackageJson::load(std::path::Path::new("/nonexistent/package.json"));
        assert!(result.is_err());
    }

    #[test]
    fn package_json_entry_points_combined() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "main": "dist/index.js",
            "module": "dist/index.mjs",
            "types": "dist/index.d.ts",
            "typings": "dist/types.d.ts"
        }"#,
        )
        .unwrap();
        let entries = pkg.entry_points();
        assert_eq!(entries.len(), 4);
        assert!(entries.contains(&"dist/index.js".to_string()));
        assert!(entries.contains(&"dist/index.mjs".to_string()));
        assert!(entries.contains(&"dist/index.d.ts".to_string()));
        assert!(entries.contains(&"dist/types.d.ts".to_string()));
    }

    #[test]
    fn package_json_exports_nested() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "exports": {
                ".": {
                    "import": "./dist/index.mjs",
                    "require": "./dist/index.cjs"
                },
                "./utils": {
                    "import": "./dist/utils.mjs"
                }
            }
        }"#,
        )
        .unwrap();
        let entries = pkg.entry_points();
        assert!(entries.contains(&"./dist/index.mjs".to_string()));
        assert!(entries.contains(&"./dist/index.cjs".to_string()));
        assert!(entries.contains(&"./dist/utils.mjs".to_string()));
    }

    #[test]
    fn package_json_exports_array() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "exports": {
                ".": ["./dist/index.mjs", "./dist/index.cjs"]
            }
        }"#,
        )
        .unwrap();
        let entries = pkg.entry_points();
        assert!(entries.contains(&"./dist/index.mjs".to_string()));
        assert!(entries.contains(&"./dist/index.cjs".to_string()));
    }

    #[test]
    fn extract_exports_ignores_non_relative() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "exports": {
                ".": "not-a-relative-path"
            }
        }"#,
        )
        .unwrap();
        let entries = pkg.entry_points();
        assert!(entries.is_empty());
    }

    #[test]
    fn package_json_source_field() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "main": "dist/index.js",
            "source": "src/index.ts"
        }"#,
        )
        .unwrap();
        let entries = pkg.entry_points();
        assert!(entries.contains(&"src/index.ts".to_string()));
        assert!(entries.contains(&"dist/index.js".to_string()));
    }

    #[test]
    fn package_json_browser_field_string() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "browser": "./dist/browser.js"
        }"#,
        )
        .unwrap();
        let entries = pkg.entry_points();
        assert!(entries.contains(&"./dist/browser.js".to_string()));
    }

    #[test]
    fn package_json_browser_field_object() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "browser": {
                "./server.js": "./browser.js",
                "module-name": false
            }
        }"#,
        )
        .unwrap();
        let entries = pkg.entry_points();
        assert!(entries.contains(&"./browser.js".to_string()));
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn package_json_exports_string() {
        let pkg: PackageJson = serde_json::from_str(r#"{"exports": "./dist/index.js"}"#).unwrap();
        let entries = pkg.entry_points();
        assert_eq!(entries, vec!["./dist/index.js"]);
    }

    #[test]
    fn package_json_all_dependency_names() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "dependencies": {"react": "^18", "react-dom": "^18"},
            "devDependencies": {"typescript": "^5"},
            "peerDependencies": {"node": ">=18"},
            "optionalDependencies": {"fsevents": "^2"}
        }"#,
        )
        .unwrap();
        let deps = pkg.all_dependency_names();
        assert_eq!(deps.len(), 5);
        assert!(deps.contains(&"react".to_string()));
        assert!(deps.contains(&"react-dom".to_string()));
        assert!(deps.contains(&"typescript".to_string()));
        assert!(deps.contains(&"node".to_string()));
        assert!(deps.contains(&"fsevents".to_string()));
    }

    #[test]
    fn package_json_production_dependency_names() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "dependencies": {"react": "^18"},
            "devDependencies": {"typescript": "^5"}
        }"#,
        )
        .unwrap();
        let prod = pkg.production_dependency_names();
        assert_eq!(prod, vec!["react"]);
        let dev = pkg.dev_dependency_names();
        assert_eq!(dev, vec!["typescript"]);
    }

    #[test]
    fn package_json_bin_field_string() {
        let pkg: PackageJson = serde_json::from_str(r#"{"bin": "./cli.js"}"#).unwrap();
        let entries = pkg.entry_points();
        assert!(entries.contains(&"./cli.js".to_string()));
    }

    #[test]
    fn package_json_bin_field_object() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{"bin": {"my-cli": "./bin/cli.js", "my-tool": "./bin/tool.js"}}"#,
        )
        .unwrap();
        let entries = pkg.entry_points();
        assert!(entries.contains(&"./bin/cli.js".to_string()));
        assert!(entries.contains(&"./bin/tool.js".to_string()));
    }

    #[test]
    fn package_json_peer_dependency_names_include_optional_peers() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "peerDependencies": {"react": "^18", "typescript": "^5"},
            "peerDependenciesMeta": {"typescript": {"optional": true}}
        }"#,
        )
        .unwrap();
        assert_eq!(pkg.peer_dependency_names(), ["react", "typescript"]);
    }

    /// An entry that is not optional and not in `peerDependencies` names no
    /// peer, as in pnpm.
    #[test]
    fn package_json_peer_dependency_names_include_optional_peers_only_in_meta() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "peerDependencies": {"pg-query-stream": "^4"},
            "peerDependenciesMeta": {
                "pg-query-stream": {"optional": true},
                "pg": {"optional": true},
                "mysql": {"optional": false},
                "tedious": {}
            }
        }"#,
        )
        .unwrap();
        assert_eq!(pkg.peer_dependency_names(), ["pg", "pg-query-stream"]);
    }

    #[test]
    fn package_json_browser_array_ignored() {
        let pkg: PackageJson =
            serde_json::from_str(r#"{"browser": ["./a.js", "./b.js"]}"#).unwrap();
        let entries = pkg.entry_points();
        assert!(
            entries.is_empty(),
            "array browser field should not produce entries"
        );
    }

    #[test]
    fn package_json_browser_object_non_relative_skipped() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{"browser": {"crypto": false, "./local.js": "./browser-local.js"}}"#,
        )
        .unwrap();
        let entries = pkg.entry_points();
        assert_eq!(entries.len(), 1);
        assert!(entries.contains(&"./browser-local.js".to_string()));
    }

    #[test]
    fn package_json_exports_null_value() {
        let pkg: PackageJson =
            serde_json::from_str(r#"{"exports": {".": "./dist/index.js", "./internal": null}}"#)
                .unwrap();
        let entries = pkg.entry_points();
        assert_eq!(entries.len(), 1);
        assert!(entries.contains(&"./dist/index.js".to_string()));
    }

    #[test]
    fn package_json_workspace_patterns_object_missing_packages() {
        let pkg: PackageJson =
            serde_json::from_str(r#"{"workspaces": {"nohoist": ["**/react-native"]}}"#).unwrap();
        let patterns = pkg.workspace_patterns();
        assert!(patterns.is_empty());
    }

    #[test]
    fn package_json_bin_object_non_string_values_skipped() {
        let pkg: PackageJson =
            serde_json::from_str(r#"{"bin": {"cli": "./bin/cli.js", "bad": 42}}"#).unwrap();
        let entries = pkg.entry_points();
        assert_eq!(entries.len(), 1);
        assert!(entries.contains(&"./bin/cli.js".to_string()));
    }

    #[test]
    fn exports_subdirectories_preact_style() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "exports": {
                ".": "./dist/index.js",
                "./compat": { "import": "./compat/dist/compat.mjs" },
                "./hooks": { "import": "./hooks/dist/hooks.mjs" },
                "./debug": { "import": "./debug/dist/debug.mjs" },
                "./jsx-runtime": { "import": "./jsx-runtime/dist/jsx.mjs" },
                "./package.json": "./package.json"
            }
        }"#,
        )
        .unwrap();
        let mut dirs = pkg.exports_subdirectories();
        dirs.sort();
        assert_eq!(dirs, vec!["compat", "debug", "hooks", "jsx-runtime"]);
    }

    #[test]
    fn exports_subdirectories_skips_dist_dirs() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
            "exports": {
                "./dist/index.js": "./dist/index.js",
                "./build/bundle.js": "./build/bundle.js",
                "./lib/utils": "./lib/utils.js",
                "./compat": "./compat/index.js"
            }
        }"#,
        )
        .unwrap();
        let dirs = pkg.exports_subdirectories();
        assert_eq!(dirs, vec!["compat"]);
    }

    #[test]
    fn exports_subdirectories_no_exports() {
        let pkg: PackageJson = serde_json::from_str(r#"{"main": "index.js"}"#).unwrap();
        assert!(pkg.exports_subdirectories().is_empty());
    }

    #[test]
    fn exports_subdirectories_dot_only() {
        let pkg: PackageJson =
            serde_json::from_str(r#"{"exports": {".": "./dist/index.js"}}"#).unwrap();
        assert!(pkg.exports_subdirectories().is_empty());
    }

    #[test]
    fn npm_aliases_read_the_aliased_package_name() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
                "dependencies": {"plain": "npm:left-pad@^1.3.0", "range": "^1.0.0"},
                "devDependencies": {
                    "@typescript/native": "npm:typescript@~7.0.2",
                    "typescript": "npm:@typescript/typescript6@^6.0.2",
                    "bare": "npm:eslint",
                    "same": "npm:same@1.0.0",
                    "path": "npm:./local",
                    "caret": "npm:^7.25.0",
                    "exact": "npm:7.25.0-beta.1",
                    "digit": "npm:7zip-bin",
                    "digit-dash": "npm:3-way-merge",
                    "digit-dash-version": "npm:3-way-merge@1.0.0",
                    "union": "npm:7 || 8",
                    "bad-scope": "npm:@scope@1.0.0",
                    "workspace": "workspace:@scope/core@*"
                }
            }"#,
        )
        .unwrap();
        assert_eq!(
            pkg.npm_aliases(),
            [
                ("@typescript/native", "typescript"),
                ("bare", "eslint"),
                ("digit", "7zip-bin"),
                ("digit-dash", "3-way-merge"),
                ("digit-dash-version", "3-way-merge"),
                ("plain", "left-pad"),
                ("typescript", "@typescript/typescript6"),
            ]
            .map(|(alias, target)| (alias.to_string(), target.to_string()))
        );
    }

    #[test]
    fn npm_aliases_with_catalogs_resolves_catalog_references() {
        let catalogs = super::super::pnpm_catalog::parse_pnpm_catalog_data(
            "catalog:\n  \"@typescript/native\": npm:typescript@~7.0.2\n  react: ^18.2.0\ncatalogs:\n  tools:\n    vite-next: npm:vite@^7.0.0\n",
        )
        .unwrap();
        let pkg: PackageJson = serde_json::from_str(
            r#"{
                "devDependencies": {
                    "@typescript/native": "catalog:",
                    "react": "catalog:default",
                    "vite-next": "catalog:tools",
                    "missing": "catalog:tools",
                    "inline": "npm:left-pad@1"
                }
            }"#,
        )
        .unwrap();
        assert_eq!(
            pkg.npm_aliases_with_catalogs(Some(&catalogs)),
            [
                ("@typescript/native", "typescript"),
                ("inline", "left-pad"),
                ("vite-next", "vite"),
            ]
            .map(|(alias, target)| (alias.to_string(), target.to_string()))
        );
        assert_eq!(
            pkg.npm_aliases(),
            [("inline".to_string(), "left-pad".to_string())]
        );
    }

    #[test]
    fn workspace_alias_target_reads_the_aliased_package_name() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
                "dependencies": {
                    "vite": "workspace:@scope/core@*",
                    "plain": "workspace:other@^1.0.0",
                    "range": "workspace:*",
                    "caret": "workspace:^1.0.0",
                    "path": "workspace:../core",
                    "npm": "npm:@scope/core@1.0.0",
                    "bad-scope": "workspace:@scope@1.0.0"
                },
                "devDependencies": {"tool": "workspace:@scope/tool@workspace:*"}
            }"#,
        )
        .unwrap();
        assert_eq!(pkg.workspace_alias_target("vite"), Some("@scope/core"));
        assert_eq!(pkg.workspace_alias_target("plain"), Some("other"));
        assert_eq!(pkg.workspace_alias_target("tool"), Some("@scope/tool"));
        for name in ["range", "caret", "path", "npm", "bad-scope", "missing"] {
            assert_eq!(pkg.workspace_alias_target(name), None, "{name}");
        }
    }

    #[test]
    fn has_dependency_checks_all_four_dependency_maps() {
        let pkg: PackageJson = serde_json::from_str(
            r#"{
                "dependencies": { "prod-pkg": "^1.0.0" },
                "devDependencies": { "dev-pkg": "^1.0.0" },
                "peerDependencies": { "peer-pkg": "^1.0.0" },
                "optionalDependencies": { "opt-pkg": "^1.0.0" }
            }"#,
        )
        .unwrap();
        for declared in ["prod-pkg", "dev-pkg", "peer-pkg", "opt-pkg"] {
            assert!(pkg.has_dependency(declared), "{declared} should match");
        }
        assert!(!pkg.has_dependency("missing-pkg"));
    }
}
