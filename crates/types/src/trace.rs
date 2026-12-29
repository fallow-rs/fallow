//! Shared trace output contracts for analysis and integration surfaces.

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;

use crate::cache_rejection::{CacheRejection, GraphCacheSkip};
use crate::duplication::{CloneInstance, RefactoringSuggestion};
use crate::output_dead_code::ReachabilityCaveat;
use crate::semantic::SemanticNamespace;
use crate::serde_path;
use crate::trace_chain::StarExportAmbiguity;

/// Result of tracing an export: why it is considered used or unused.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExportTrace {
    /// The file containing the export.
    #[serde(serialize_with = "serde_path::serialize")]
    pub file: PathBuf,
    /// The export name being traced.
    pub export_name: String,
    /// Namespace whose references are listed for the traced export. The
    /// preferred lane wins whenever it carries a reference: `value` for a
    /// value export, `type` for a type-only one. When the preferred lane
    /// carries none and the other lane resolves to the same declaration, the
    /// other lane's references are listed and this field names it, so a value
    /// export whose only credit is a bound `import type` reports `type` with
    /// `is_used: true`. `is_used` and `direct_references` follow the listed
    /// lane only, and only reachable reference sources can credit it. Legal
    /// declaration merges share one declaration group across lanes, including
    /// an `interface` next to a same-name `class` and a `class` next to a
    /// same-name `namespace`, so references to either lane credit the merged
    /// declaration. Distinct same-name declarations outside a merge remain
    /// separate and keep the preferred lane. `semantic.target.namespace`
    /// names the lane the declaration itself occupies and can therefore differ
    /// from this field. Producers always emit the field; the schema permits
    /// omission by payloads created before namespaces were exposed.
    #[cfg_attr(feature = "schema", schemars(default))]
    pub namespace: crate::semantic::SemanticNamespace,
    /// Whether the file is reachable from an entry point.
    pub file_reachable: bool,
    /// Whether the file is an entry point.
    pub is_entry_point: bool,
    /// Whether the export is considered used. With type-aware analysis, a
    /// checker-backed read in a reachable file also sets it, and then
    /// `direct_references` can be empty. `reason` names that source.
    pub is_used: bool,
    /// Files that reference this export directly.
    pub direct_references: Vec<ExportReference>,
    /// Reachable direct references grouped by namespace. This is additive to
    /// `namespace` and `direct_references`, whose winning-lane meaning remains
    /// unchanged for backwards compatibility.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct_references_by_namespace: Vec<NamespacedExportReferences>,
    /// A star-export collision that makes the traced name ambiguous. When
    /// present, `is_used: false` is an abstention rather than an unused-code
    /// verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub star_export_ambiguity: Option<StarExportAmbiguity>,
    /// Re-export chains that pass through this export.
    pub re_export_chains: Vec<ReExportChain>,
    /// The framework plugin rules that mark this export as used. The
    /// framework calls or reads the export, so no import is necessary. A
    /// credit sets `is_used` when the file is reachable. Absent when no
    /// plugin credits the export.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plugin_credits: Vec<PluginExportCredit>,
    /// The JSDoc visibility tag that keeps an export with no consumer out
    /// of `unused-export`: `public`, `internal`, `alpha` or `beta`. The
    /// `keepExportTags` config key selects the tags that do this. Absent
    /// when the export is used, or when no kept tag is on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_by_tag: Option<String>,
    /// Why `unused-type` does not report a type that no file imports: the
    /// signature of a live export of the same file uses the type. When it is
    /// present, `is_used` stays `false`, but the export must not be removed.
    /// Absent when the export is used, or when nothing keeps it for this
    /// reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_by_signature: Option<SignatureBacking>,
    /// Human-readable reason summary.
    pub reason: String,
    /// Exact checker-backed references when type-aware tracing is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic: Option<crate::semantic::SemanticSymbolTrace>,
    /// Limits on a verdict of no use. A known use does not prove that the trace lists every reference.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reachability_caveats: Vec<ReachabilityCaveat>,
    /// Up to 20 project-relative paths that the analysis did not read in full.
    #[serde(
        default,
        serialize_with = "serde_path::serialize_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub unread_sources: Vec<PathBuf>,
}

/// Result of tracing a class / enum / store member: the `--trace FILE:NAME`
/// fallback when `NAME` is not a top-level export but a member declared on one
/// (issue #1744). The trace runs on the module graph only, so it reports the
/// owning export's reachability and usage (the gating precondition for
/// member-level crediting) plus a pointer to the right
/// `--only-rules` command (for example with `unused-class-member`), rather than
/// per-member crediting provenance.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ClassMemberTrace {
    /// The file containing the member.
    #[serde(serialize_with = "serde_path::serialize")]
    pub file: PathBuf,
    /// The member name being traced.
    pub member_name: String,
    /// The member kind: `class-method`, `class-property`, `enum-member`,
    /// `store-member`, or `namespace-member`.
    pub member_kind: String,
    /// The export that declares this member (the class / enum / store name).
    pub owner_export: String,
    /// Namespace whose references credit the owning export, mirroring
    /// [`ExportTrace::namespace`] for the export this member is declared on.
    /// `owner_is_used` and `owner_direct_references` describe that lane, so a
    /// member of a value export credited only by a bound `import type` reports
    /// `type` here. `semantic.target.namespace` names the lane the checker
    /// proof covers and can therefore differ. Producers always emit the field;
    /// the schema permits omission by payloads created before the owner
    /// namespace was exposed.
    #[cfg_attr(feature = "schema", schemars(default))]
    pub owner_namespace: crate::semantic::SemanticNamespace,
    /// Whether the owning export is considered used.
    pub owner_is_used: bool,
    /// Whether the file is reachable from an entry point.
    pub owner_file_reachable: bool,
    /// Whether the file is an entry point.
    pub owner_is_entry_point: bool,
    /// Files that reference the owning export directly. The search visibility
    /// fields on each entry check the owner export name, not the member name.
    pub owner_direct_references: Vec<ExportReference>,
    /// Re-export chains through which the owning export is reachable. Populated
    /// so a machine consumer can tell "used via a barrel" (empty direct refs but
    /// non-empty chains) from "genuinely unreferenced".
    pub owner_re_export_chains: Vec<ReExportChain>,
    /// Human-readable reason summary plus the follow-up command to inspect the
    /// member finding.
    pub reason: String,
    /// Exact checker-backed member references when type-aware tracing is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic: Option<crate::semantic::SemanticSymbolTrace>,
    /// Limits on this answer. A complete answer omits this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reachability_caveats: Vec<ReachabilityCaveat>,
    /// Up to 20 project-relative paths that the analysis did not read in full.
    #[serde(
        default,
        serialize_with = "serde_path::serialize_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub unread_sources: Vec<PathBuf>,
}

/// A direct reference to an export.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExportReference {
    /// File that contains the reference.
    #[serde(serialize_with = "serde_path::serialize")]
    pub from_file: PathBuf,
    /// Reference kind, such as named import, default import, or re-export.
    pub kind: String,
    /// 1-based line of the import statement in `from_file`. Absent when the
    /// graph holds no source position for the reference or the file cannot be
    /// read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Whether a whole-word text search for the export name finds this
    /// consumer. Absent when no check applies, for example when the consumer
    /// source cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_visibility: Option<SearchVisibility>,
    /// Why a text search does not find the uses in this consumer. With
    /// `search_visibility` `found`, only `pass-through` occurs: the consumer
    /// forwards the export and does not use it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<SearchGapReason>,
    /// The name to search for in this consumer instead of the export name.
    /// Absent when the export name finds the uses or no single name does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_as: Option<String>,
}

impl ExportReference {
    /// A reference with no source position and no search check.
    #[must_use]
    pub const fn new(from_file: PathBuf, kind: String) -> Self {
        Self {
            from_file,
            kind,
            line: None,
            search_visibility: None,
            reason: None,
            search_as: None,
        }
    }
}

/// Whether a whole-word text search for an export name finds a consumer that
/// the module graph resolves. The levels sort from best to worst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SearchVisibility {
    /// The consumer source contains the export name, and the consumer uses it
    /// under that name.
    Found,
    /// The consumer source contains the export name, but the consumer uses
    /// the export under another local name.
    Renamed,
    /// The consumer source does not contain the export name.
    Missed,
}

/// Why a text search for an export name does not find the uses in a consumer,
/// or why a consumer is not a search target (`pass-through`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SearchGapReason {
    /// The consumer imports the export under another local name
    /// (`import { foo as bar }`).
    ImportAlias,
    /// The consumer imports a default export under another local name.
    DefaultImport,
    /// A barrel re-exports the export under another name, and the consumer
    /// imports that name.
    ReExportAlias,
    /// The consumer imports the whole module namespace and does not name the
    /// export.
    NamespaceUse,
    /// The consumer loads the module with a dynamic `import()` and does not
    /// name the export.
    DynamicImport,
    /// The consumer only forwards the export and does not use it: a barrel
    /// (`export * from`, `export { foo } from`), or a file that imports the
    /// export and only exports it again (`import { foo } from`, then a
    /// top-level `export { foo }`). A change of the export
    /// needs no edit there, and the files that import through it are checked
    /// on their own. Occurs with `found`.
    PassThrough,
}

/// Direct references that credit one namespace of an export binding.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NamespacedExportReferences {
    /// Credited namespace.
    pub namespace: SemanticNamespace,
    /// Number of reachable references in this namespace.
    pub reference_count: usize,
    /// Reachable references in deterministic graph order.
    pub references: Vec<ExportReference>,
}

/// A re-export chain showing how an export is propagated.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReExportChain {
    /// The barrel file that re-exports this symbol.
    #[serde(serialize_with = "serde_path::serialize")]
    pub barrel_file: PathBuf,
    /// The name it is re-exported as.
    pub exported_as: String,
    /// Number of references on the barrel's re-exported symbol.
    pub reference_count: usize,
}

/// Result of tracing all edges for a file.
#[derive(Debug, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FileTrace {
    /// The traced file.
    #[serde(serialize_with = "serde_path::serialize")]
    pub file: PathBuf,
    /// Whether this file is reachable from entry points.
    pub is_reachable: bool,
    /// Whether this file is an entry point.
    pub is_entry_point: bool,
    /// Exports declared by this file.
    pub exports: Vec<TracedExport>,
    /// Files that this file imports from.
    #[serde(serialize_with = "serde_path::serialize_vec")]
    pub imports_from: Vec<PathBuf>,
    /// Files that import from this file.
    #[serde(serialize_with = "serde_path::serialize_vec")]
    pub imported_by: Vec<PathBuf>,
    /// Re-exports declared by this file.
    pub re_exports: Vec<TracedReExport>,
    /// The package.json script key that makes this file an entry point, e.g.
    /// `build`. Absent when no script makes the file an entry point
    /// (issue #4175).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_script: Option<String>,
    /// The configs that make this file an entry point through Module
    /// Federation `exposes`, one per config. Absent when no Federation config
    /// exposes the file (issue #2796).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<TraceSource>,
    /// Limits on this answer. A complete answer omits this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reachability_caveats: Vec<ReachabilityCaveat>,
    /// Up to 20 project-relative paths that the analysis did not read in full.
    #[serde(
        default,
        serialize_with = "serde_path::serialize_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub unread_sources: Vec<PathBuf>,
}

/// Sources whose imports the analysis could miss.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnreadSources {
    /// Sorted paths from the project root. A path can name a directory.
    pub paths: Vec<PathBuf>,
    /// An unseen import can change which files an entry point reaches.
    pub graph_incomplete: bool,
}

impl UnreadSources {
    /// Maximum number of paths in a trace.
    pub const SAMPLE_LIMIT: usize = 20;

    pub(crate) fn merge(&mut self, other: Self) {
        self.graph_incomplete |= other.graph_incomplete;
        if !other.paths.is_empty() {
            self.paths.extend(other.paths);
            self.paths.sort_unstable();
            self.paths.dedup();
        }
    }
}

/// Which configs name which files and which dependency names, collected by one
/// analysis for the trace output.
///
/// It holds plain data, so a trace looks a file up without the rules that
/// produced it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TraceProvenance {
    unread_sources: UnreadSources,
    /// Root-relative file path and the config that names it.
    files: Vec<(PathBuf, TraceSource)>,
    /// Dependency name and the config that names it.
    dependencies: Vec<(String, TraceSource)>,
    /// Dependency name and why the unused devDependency check credits it as
    /// tooling.
    tooling_credits: FxHashMap<String, ToolingCredit>,
    /// Dependency name and an active plugin that lists it as tooling, for
    /// each plugin that found no evidence that the project uses its tool.
    uncredited_tooling: Vec<(String, String)>,
    /// Root-relative file path and an export name that a framework plugin
    /// reads as configuration, such as the Next.js `dynamic` segment option.
    config_exports: FxHashMap<PathBuf, FxHashSet<String>>,
    /// Root-relative file path, export name, and the plugin rule that marks
    /// the export as used.
    export_credits: FxHashMap<PathBuf, FxHashMap<String, Vec<PluginExportCredit>>>,
    /// Root-relative file path of a script entry point and the package.json
    /// script key that runs the file.
    entry_scripts: FxHashMap<PathBuf, String>,
    /// The packages that start the peer-dependency closure in addition to the
    /// imported packages.
    peer_seeds: PeerClosureSeeds,
    /// Root-relative file path, type export name, and why `unused-type` does
    /// not report the type although no file imports it.
    signature_backing: FxHashMap<PathBuf, FxHashMap<String, SignatureBacking>>,
}

/// The packages that start a peer-dependency closure although no file
/// imports them: packages that a script runs and packages that a plugin
/// credits.
///
/// The unused-dependency check and the dependency trace read the same seeds,
/// so the trace names the same hosts that give peer credit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerClosureSeeds {
    /// Seeds for every closure.
    shared: FxHashSet<String>,
    /// Seeds for the closure of one manifest, keyed by the absolute
    /// `package.json` path.
    by_manifest: FxHashMap<PathBuf, FxHashSet<String>>,
}

impl PeerClosureSeeds {
    /// Seeds that every closure reads.
    #[must_use]
    pub fn from_shared(names: impl IntoIterator<Item = String>) -> Self {
        Self {
            shared: names.into_iter().collect(),
            by_manifest: FxHashMap::default(),
        }
    }

    /// Record a seed for the closure of the manifest at `manifest`, an
    /// absolute `package.json` path.
    pub fn push_manifest_seed(&mut self, manifest: PathBuf, name: String) {
        self.by_manifest.entry(manifest).or_default().insert(name);
    }

    /// The seeds of the closure for the manifest at `manifest`: the shared
    /// seeds and the seeds of that manifest.
    pub fn for_manifest<'a>(&'a self, manifest: &Path) -> impl Iterator<Item = &'a str> {
        self.shared
            .iter()
            .chain(self.by_manifest.get(manifest).into_iter().flatten())
            .map(String::as_str)
    }
}

impl TraceProvenance {
    /// Record the type exports that `unused-type` keeps because a same-file
    /// signature uses them. `root` makes each path root-relative.
    pub fn push_signature_backed_types(
        &mut self,
        root: &Path,
        types: impl IntoIterator<Item = SignatureBackedType>,
    ) {
        let relative = |path: &Path| path.strip_prefix(root).unwrap_or(path).to_path_buf();
        for kept in types {
            let reason = match kept.backing.reason {
                SignatureBackingReason::DeclarationEmit { config } => {
                    SignatureBackingReason::DeclarationEmit {
                        config: relative(&config),
                    }
                }
                reason @ SignatureBackingReason::PrivateTypeLeak => reason,
            };
            self.signature_backing
                .entry(relative(&kept.path))
                .or_default()
                .insert(
                    kept.export_name,
                    SignatureBacking {
                        backers: kept.backing.backers,
                        reason,
                    },
                );
        }
    }

    /// Why `unused-type` keeps the type export `name` of the root-relative
    /// `file`, when a same-file signature keeps it.
    #[must_use]
    pub fn signature_backing(&self, file: &Path, name: &str) -> Option<&SignatureBacking> {
        self.signature_backing.get(file)?.get(name)
    }

    /// Record that a framework plugin reads the export `name` of the
    /// root-relative `file` as configuration.
    pub fn push_config_export(&mut self, file: PathBuf, name: String) {
        self.config_exports.entry(file).or_default().insert(name);
    }

    /// Whether a framework plugin reads the export `name` of the
    /// root-relative `file` as configuration.
    #[must_use]
    pub fn is_config_export(&self, file: &Path, name: &str) -> bool {
        self.config_exports
            .get(file)
            .is_some_and(|names| names.contains(name))
    }

    /// Record the plugin rules that mark exports of the root-relative `file`
    /// as used, as pairs of an export name and a credit.
    pub fn push_export_credits(
        &mut self,
        file: PathBuf,
        credits: impl IntoIterator<Item = (String, PluginExportCredit)>,
    ) {
        let by_name = self.export_credits.entry(file).or_default();
        for (name, credit) in credits {
            let known = by_name.entry(name).or_default();
            if !known.contains(&credit) {
                known.push(credit);
            }
        }
    }

    /// The plugin rules that mark the export `name` of the root-relative
    /// `file` as used.
    #[must_use]
    pub fn export_credits(&self, file: &Path, name: &str) -> Vec<PluginExportCredit> {
        self.export_credits
            .get(file)
            .and_then(|by_name| by_name.get(name))
            .cloned()
            .unwrap_or_default()
    }

    /// Record that `source` names the root-relative `file`.
    pub fn push_file(&mut self, file: PathBuf, source: TraceSource) {
        if !self
            .files
            .iter()
            .any(|(known, known_source)| *known == file && *known_source == source)
        {
            self.files.push((file, source));
        }
    }

    /// Record that `source` names the dependency `name`.
    pub fn push_dependency(&mut self, name: String, source: TraceSource) {
        if !self
            .dependencies
            .iter()
            .any(|(known, known_source)| *known == name && *known_source == source)
        {
            self.dependencies.push((name, source));
        }
    }

    /// The configs that name `file`, a root-relative path.
    #[must_use]
    pub fn file_sources(&self, file: &std::path::Path) -> Vec<TraceSource> {
        self.files
            .iter()
            .filter(|(known, _)| known == file)
            .map(|(_, source)| source.clone())
            .collect()
    }

    /// The configs that name the dependency `name`.
    #[must_use]
    pub fn dependency_sources(&self, name: &str) -> Vec<TraceSource> {
        self.dependencies
            .iter()
            .filter(|(known, _)| known == name)
            .map(|(_, source)| source.clone())
            .collect()
    }

    /// Record the package.json script of each script entry point in
    /// `entries`, by path relative to `root`.
    pub fn push_entry_scripts(&mut self, root: &Path, entries: &[crate::discover::EntryPoint]) {
        for entry in entries {
            if let Some(script) = entry.source.script() {
                let file = entry.path.strip_prefix(root).unwrap_or(&entry.path);
                self.entry_scripts
                    .entry(file.to_path_buf())
                    .or_insert_with(|| script.to_string());
            }
        }
    }

    /// The package.json script key that makes the root-relative `file` an
    /// entry point, if a script does.
    #[must_use]
    pub fn entry_script(&self, file: &Path) -> Option<&str> {
        self.entry_scripts.get(file).map(String::as_str)
    }

    /// Record why the dependency `name` is credited as tooling. The first
    /// credit recorded for a name wins.
    pub fn push_tooling_credit(&mut self, name: String, credit: ToolingCredit) {
        self.tooling_credits.entry(name).or_insert(credit);
    }

    /// Collect unread sources, signature types and dependency credits from the analysis.
    pub fn take_analysis_facts(
        &mut self,
        root: &Path,
        results: &mut crate::results::AnalysisResults,
    ) {
        self.unread_sources = std::mem::take(&mut results.unread_sources);
        self.push_signature_backed_types(root, std::mem::take(&mut results.signature_backed_types));
        // The unused-dependency check also seeds the peer-dependency closure
        // with these names, as with every plugin-referenced name.
        for (name, credit) in std::mem::take(&mut results.analysis_dependency_credits) {
            self.peer_seeds.shared.insert(name.clone());
            self.push_tooling_credit(name, credit);
        }
    }

    /// Record that the active `plugin` lists the dependency `name` as
    /// tooling, but found no evidence that the project uses its tool.
    pub fn push_uncredited_tooling(&mut self, name: String, plugin: String) {
        if !self
            .uncredited_tooling
            .iter()
            .any(|(known, known_plugin)| *known == name && *known_plugin == plugin)
        {
            self.uncredited_tooling.push((name, plugin));
        }
    }

    /// The active plugins that list the dependency `name` as tooling without
    /// evidence of use, in record order.
    #[must_use]
    pub fn uncredited_tooling(&self, name: &str) -> Vec<String> {
        self.uncredited_tooling
            .iter()
            .filter(|(known, _)| known == name)
            .map(|(_, plugin)| plugin.clone())
            .collect()
    }

    /// Why the dependency `name` is credited as tooling, if it is.
    #[must_use]
    pub fn tooling_credit(&self, name: &str) -> Option<ToolingCredit> {
        self.tooling_credits.get(name).cloned()
    }

    /// Set the packages that start the peer-dependency closure in addition to
    /// the imported packages.
    #[must_use]
    pub fn with_peer_seeds(mut self, seeds: PeerClosureSeeds) -> Self {
        self.peer_seeds = seeds;
        self
    }

    /// The packages that start the peer-dependency closure in addition to the
    /// imported packages.
    #[must_use]
    pub const fn peer_seeds(&self) -> &PeerClosureSeeds {
        &self.peer_seeds
    }
}

/// Why the unused-dependency check counts a dependency as used tooling
/// although no source file imports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolingCredit {
    /// The evidence: `plugin-config` when the plugin that declares the
    /// dependency found its own config file, `plugin-reference` when a
    /// package.json script, a CI workflow or a git hook runs one of that
    /// plugin's packages, `plugin-dependency` when a manifest lists the
    /// tooling of an active plugin in `dependencies`, `implicit-dependency`
    /// for a name such as `react-dom` or an `@types/` package that the check
    /// never reports in `dependencies` or `optionalDependencies`,
    /// `ambient-types` for a type package that declares globals,
    /// `types-target` when the project declares or imports the
    /// package that a `@types/` package types, `types-config` when a config
    /// file, such as a tsconfig `types` entry, names the type package,
    /// `known-tooling` for a library from the tooling catalogue,
    /// `known-tooling-config` when a command-line tool from the catalogue has
    /// its own config file, `own-peer` when the same manifest lists the
    /// devDependency in `peerDependencies`, `virtual-module-import` when
    /// a source file imports a virtual module that the package provides, such
    /// as the SvelteKit `$app/state`, `jsx-runtime` when a file with JSX
    /// and no runtime pragma uses the automatic JSX runtime,
    /// `component-runtime` when a reachable `.vue` or `.svelte` component file
    /// compiles against its framework runtime package,
    /// `config-reference` when a config or a package.json key that an active
    /// plugin reads names the package, `platform-binary` for a platform binary
    /// package such as `@esbuild/darwin-arm64` in `optionalDependencies`,
    /// `workspace-link` for a root `link:` or `file:` entry that is the only
    /// declaration of a workspace, `iconify-icons` for an Iconify icon set
    /// that a source file uses by icon name, and `inline-loader` for a loader
    /// that an inline loader request such as `raw-loader!./file.txt` names.
    /// The set is open.
    pub reason: String,
    /// The plugin that declares the dependency as tooling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// The config file found, relative to the project root, for
    /// `plugin-config` and `known-tooling-config`. A `package.json` path when
    /// the config is a package.json key. For `own-peer`, the manifest that
    /// lists the dependency. For `plugin-dependency`, the first manifest,
    /// root first, that lists the dependency in `dependencies`. For
    /// `implicit-dependency`, the first manifest, root first, that lists it
    /// in `dependencies` or `optionalDependencies`. For
    /// `virtual-module-import`, the first source file in path order that
    /// imports one of the virtual modules. For `jsx-runtime`, the config or
    /// manifest file that selects the automatic JSX runtime. For
    /// `config-reference`, the config or package.json that names the package,
    /// when known. For `platform-binary`, the first manifest, root first,
    /// that lists the package. For `workspace-link`, the root `package.json`.
    #[serde(
        serialize_with = "serde_path::serialize_option",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub config: Option<PathBuf>,
    /// The package that a script, CI workflow or git hook runs, for
    /// `plugin-reference`, or the package that a `@types/` package types,
    /// for `types-target`. For `virtual-module-import`, the imported
    /// specifier. For `jsx-runtime`, the first JSX file in path order that
    /// uses the automatic runtime. For `component-runtime`, the first
    /// reachable component file in path order that relies on the framework
    /// runtime. For `config-reference`, the package that
    /// the config needs, when the traced package is another package that
    /// also provides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

/// A config that names a traced file or a traced dependency, and the key that
/// names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TraceSource {
    /// The mechanism that names the file or the dependency:
    /// `module-federation`. The set is open.
    pub kind: String,
    /// The plugin that read the config, as it labels itself:
    /// `module-federation` for a standalone `module-federation.config.*`,
    /// or the bundler plugin (`webpack`, `rspack`, `rsbuild`, `vite`,
    /// `nextjs`) that read the same options inline from its own config.
    pub plugin: String,
    /// The file that names the file or the dependency, relative to the
    /// project root: the config file, or the source file of a Module
    /// Federation runtime call.
    #[serde(serialize_with = "serde_path::serialize")]
    pub config: PathBuf,
    /// The config key or the runtime function that names the file or the
    /// dependency: `exposes` for an exposed file, `remotes` for a remote
    /// alias, and `registerRemotes`, `loadRemote`, `init` or `createInstance`
    /// for a remote that a runtime call names. The set is open.
    pub key: String,
}

/// An export with usage information.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TracedExport {
    /// Export name.
    pub name: String,
    /// Whether the export is type-only.
    pub is_type_only: bool,
    /// Number of references to this export.
    pub reference_count: usize,
    /// Files that reference this export.
    pub referenced_by: Vec<ExportReference>,
    /// The framework plugin rules that mark this export as used. Absent when
    /// no plugin credits the export.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plugin_credits: Vec<PluginExportCredit>,
}

/// Why `unused-type` keeps a type export that no file imports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SignatureBacking {
    /// The live exports of the same file whose signatures use the type.
    pub backers: Vec<String>,
    /// Why a signature use keeps the export.
    pub reason: SignatureBackingReason,
}

/// Why the signature use of a type keeps its export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SignatureBackingReason {
    /// The `private-type-leak` rule is on for the file. Without the export,
    /// the rule reports the signature.
    PrivateTypeLeak,
    /// The project emits TypeScript declarations. Without the export, the
    /// declaration of another module that holds the value can fail to name
    /// the type (TS4023).
    DeclarationEmit {
        /// The tsconfig that emits declarations, or the package.json that
        /// publishes them.
        #[serde(serialize_with = "serde_path::serialize")]
        #[cfg_attr(feature = "schema", schemars(with = "String"))]
        config: PathBuf,
    },
}

/// A type export that `unused-type` keeps because a same-file signature uses
/// it. The analysis records it so that a trace can give the same reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureBackedType {
    /// The file of the type export.
    pub path: PathBuf,
    /// The name of the type export.
    pub export_name: String,
    /// The backing exports and the reason.
    pub backing: SignatureBacking,
    /// The reason is an assumption: the tsconfig of the file, or a config
    /// that it extends, did not load, so fallow cannot tell whether the
    /// project emits declarations.
    pub assumed: bool,
}

impl ExportTrace {
    /// Add the reason that `provenance` records when `unused-type` keeps this
    /// export because a same-file signature uses it.
    pub fn apply_signature_backing(&mut self, provenance: &TraceProvenance) {
        if self.is_used {
            return;
        }
        let Some(backing) = provenance.signature_backing(&self.file, &self.export_name) else {
            return;
        };
        let backers = backing
            .backers
            .iter()
            .map(|backer| format!("`{backer}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let why = match &backing.reason {
            SignatureBackingReason::PrivateTypeLeak => {
                "the private-type-leak rule is on for this file".to_string()
            }
            SignatureBackingReason::DeclarationEmit { config } => format!(
                "{} emits declarations",
                config.display().to_string().replace('\\', "/")
            ),
        };
        self.reason = format!(
            "No references found, but the signature of exported {backers} uses the type and {why}, so unused-type keeps the export"
        );
        self.kept_by_signature = Some(backing.clone());
    }
}

/// A framework plugin rule that marks an export as used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PluginExportCredit {
    /// The plugin that gives the rule, for example `nextjs`.
    pub plugin: String,
    /// The project-relative file pattern of the rule.
    pub pattern: String,
}

impl ExportTrace {
    /// Add the plugin credits that `provenance` records for the traced export.
    ///
    /// The analysis does not report a credited export of a reachable file,
    /// so the trace then marks the export as used. A star re-export
    /// collision keeps its abstention.
    pub fn apply_plugin_credits(&mut self, provenance: &TraceProvenance) {
        let credits = provenance.export_credits(&self.file, &self.export_name);
        if credits.is_empty() {
            return;
        }
        if self.file_reachable && !self.is_used && self.star_export_ambiguity.is_none() {
            let mut plugins: Vec<&str> = Vec::new();
            for credit in &credits {
                if !plugins.contains(&credit.plugin.as_str()) {
                    plugins.push(&credit.plugin);
                }
            }
            self.is_used = true;
            self.kept_by_tag = None;
            self.reason = format!(
                "Used by the framework: the {} plugin marks this export as used",
                plugins.join(", ")
            );
        }
        self.plugin_credits = credits;
    }
}

impl FileTrace {
    /// Add the plugin credits that `provenance` records for each export.
    pub fn apply_plugin_credits(&mut self, provenance: &TraceProvenance) {
        for export in &mut self.exports {
            export.plugin_credits = provenance.export_credits(&self.file, &export.name);
        }
    }

    /// Set the package.json script that `provenance` records for this file
    /// when the file is an entry point.
    pub fn apply_entry_script(&mut self, provenance: &TraceProvenance) {
        self.entry_script = if self.is_entry_point {
            provenance.entry_script(&self.file).map(str::to_string)
        } else {
            None
        };
    }
}

/// A re-export with source information.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TracedReExport {
    /// Source file being re-exported from.
    #[serde(serialize_with = "serde_path::serialize")]
    pub source_file: PathBuf,
    /// Imported symbol name.
    pub imported_name: String,
    /// Exported symbol name.
    pub exported_name: String,
}

/// Result of tracing a dependency: where it is used.
#[derive(Debug, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DependencyTrace {
    /// The dependency name being traced.
    pub package_name: String,
    /// Files that import this dependency, each listed once.
    #[serde(serialize_with = "serde_path::serialize_vec")]
    pub imported_by: Vec<PathBuf>,
    /// Files whose every import of this dependency is type-only, each listed
    /// once.
    #[serde(serialize_with = "serde_path::serialize_vec")]
    pub type_only_imported_by: Vec<PathBuf>,
    /// Whether the dependency is invoked from package.json scripts, CI configs
    /// or git hooks.
    pub used_in_scripts: bool,
    /// Whether the dependency is used at all: imported, invoked from scripts,
    /// or listed as a peer by a used package (`peer_of`).
    pub is_used: bool,
    /// Number of files that import this dependency.
    pub import_count: usize,
    /// Used packages that list this dependency in their installed
    /// `peerDependencies`, required or optional, sorted by name. The
    /// unused-dependency check credits such a peer, because the package that
    /// lists it loads it at runtime. Absent when no used package lists it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peer_of: Vec<String>,
    /// The configs that declare this name as a Module Federation remote alias
    /// under `remotes`, one per config. A remote alias is provided by a
    /// remote container at runtime, not by an npm package. Absent when no
    /// Federation config declares the name (issue #2796).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<TraceSource>,
    /// Why the unused-dependency check credits the dependency as tooling
    /// when no file imports it and no script, CI workflow or git hook runs it.
    /// When present, `is_used` is `true`. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooling_credit: Option<ToolingCredit>,
    /// The active plugins that list the dependency in `toolingDependencies`
    /// but found no evidence that the project uses their tool: no config file
    /// of the plugin, no package.json key of the plugin, and no package.json
    /// script, CI workflow or git hook that runs one of the plugin's packages.
    /// The unused-dependency check credits plugin tooling only with such
    /// evidence. Absent when the report does not flag the dependency or no
    /// plugin lists it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tooling_without_evidence: Vec<String>,
    /// The manifests that the unused-dependency check flags for this name,
    /// relative to the project root and sorted. The check reads each
    /// declaring manifest on its own. An import credits the nearest manifest
    /// that installs the package, so a name that one workspace uses can still
    /// be unused in the root manifest or in another workspace. Absent when no
    /// manifest is flagged.
    #[serde(
        default,
        serialize_with = "serde_path::serialize_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub unused_in: Vec<PathBuf>,
    /// The manifests that the type-only-dependency check flags for this name,
    /// relative to the project root and sorted. Only a `--production` run
    /// reports type-only dependencies. An import counts only for the nearest
    /// manifest that installs the package, so a runtime import in a workspace
    /// that declares the package does not count for the root manifest. Absent
    /// when no manifest is flagged.
    #[serde(
        default,
        serialize_with = "serde_path::serialize_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub type_only_in: Vec<PathBuf>,
    /// How the code uses each imported name of the dependency. Present on
    /// `fallow trace --dependency`, and on the MCP `trace` tool with `kind: "dependency"`
    /// when a usage parameter is set. Absent on
    /// `fallow dead-code --trace-dependency`. The object has its own
    /// `schema_version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<crate::trace_usage::DependencyUsage>,
    /// Limits on a verdict of no use, including a declaration in `unused_in`.
    /// A known use does not prove that the trace lists every importer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reachability_caveats: Vec<ReachabilityCaveat>,
    /// Up to 20 project-relative paths that the analysis did not read in full.
    #[serde(
        default,
        serialize_with = "serde_path::serialize_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub unread_sources: Vec<PathBuf>,
}

impl DependencyTrace {
    /// Record the manifests that the unused-dependency and
    /// type-only-dependency reports flag for this name, so the trace names
    /// each declaration that the reports list.
    pub fn apply_unused_declarations(
        &mut self,
        results: &crate::results::AnalysisResults,
        root: &Path,
    ) {
        let flagged = results
            .unused_dependencies
            .iter()
            .map(|finding| (&finding.dep, &finding.reachability_caveats))
            .chain(
                results
                    .unused_dev_dependencies
                    .iter()
                    .map(|finding| (&finding.dep, &finding.reachability_caveats)),
            )
            .chain(
                results
                    .unused_optional_dependencies
                    .iter()
                    .map(|finding| (&finding.dep, &finding.reachability_caveats)),
            );
        for (dep, caveats) in flagged {
            if dep.package_name == self.package_name {
                self.unused_in.push(
                    dep.path
                        .strip_prefix(root)
                        .unwrap_or(&dep.path)
                        .to_path_buf(),
                );
                self.reachability_caveats.extend_from_slice(caveats);
            }
        }
        self.unused_in.sort();
        self.unused_in.dedup();

        let type_only = results
            .type_only_dependencies
            .iter()
            .map(|finding| &finding.dep)
            .filter(|dep| dep.package_name == self.package_name)
            .map(|dep| {
                dep.path
                    .strip_prefix(root)
                    .unwrap_or(&dep.path)
                    .to_path_buf()
            });
        self.type_only_in.extend(type_only);
        self.type_only_in.sort();
        self.type_only_in.dedup();
    }

    /// Attach the tooling credit of an otherwise unused dependency and count
    /// the dependency as used, so the trace agrees with the unused-dependency
    /// report. A dependency that an import or a script already uses keeps no
    /// credit, because the credit does not decide its status.
    pub fn apply_tooling_credit(&mut self, credit: Option<ToolingCredit>) {
        if self.is_used {
            return;
        }
        if let Some(credit) = credit {
            self.is_used = true;
            self.tooling_credit = Some(credit);
        }
    }

    /// Name the active plugins that list a reported dependency as tooling
    /// without evidence of use. Call it after
    /// [`Self::apply_unused_declarations`]: a dependency that the report does
    /// not flag keeps no such list, because another rule can credit it.
    pub fn apply_uncredited_tooling(&mut self, plugins: Vec<String>) {
        if !self.is_used && !self.unused_in.is_empty() {
            self.tooling_without_evidence = plugins;
        }
    }
}

/// Sub-phase attribution inside the entry-point discovery stage.
///
/// `PipelineTimings::entry_points_ms` is a single opaque number; these are the
/// consecutive wall-clock spans that make it up, so a slow discovery stage can
/// be attributed instead of guessed at. The spans cover the discovery sections
/// only, so they sum to slightly less than `entry_points_ms`: the summary and
/// count that follow discovery are not attributed to any span.
#[derive(Debug, Clone, Copy, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EntryPointSpans {
    /// Root-package discovery: manual entry globs, root `package.json` fields,
    /// and the nested `package.json` scan under the conventional monorepo
    /// directories.
    pub root_ms: f64,
    /// Runtime script seed collection plus per-workspace discovery.
    pub workspaces_ms: f64,
    /// Plugin entry-point glob compilation and matching.
    pub plugins_ms: f64,
    /// The part of `plugins_ms` spent compiling plugin patterns into a glob
    /// set. Scales with active pattern count, not with project size.
    pub plugin_glob_build_ms: f64,
    /// The part of `plugins_ms` spent matching the compiled set against every
    /// discovered file. Scales with file count times pattern count.
    pub plugin_glob_match_ms: f64,
    /// Infrastructure config-file probing at the project root.
    pub infrastructure_ms: f64,
    /// Configured `dynamicallyLoaded` glob expansion. Zero when unconfigured.
    pub dynamic_ms: f64,
    /// Sorting and deduplicating the merged entry set.
    pub dedup_ms: f64,
    /// True when the entry-point stage ran at the same time as the import
    /// resolution. The two stage times then overlap.
    pub beside_resolve_imports: bool,
}

/// Deterministic work counts for one dead-code pipeline run.
///
/// Every count is exact for a given project, commit and cache state. It does
/// not depend on the thread count, the machine or the load, so a regression
/// test can compare it with exact equality where a millisecond value is too
/// noisy. A count is zero when its stage did no work, for example the resolver
/// counts on a run that reused the persisted module graph.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PipelineCounters {
    /// Source files whose bytes the parse stage read from disk. A warm cache
    /// hit on file metadata reads no bytes. `cache_misses` counts the files
    /// that were parsed.
    pub files_read: u64,
    /// Bytes of source read from disk by the parse stage.
    pub source_bytes_read: u64,
    /// Bytes of the persisted parse cache read from disk. Zero when the run
    /// had no parse cache or used `--no-cache`.
    pub parse_cache_bytes_read: u64,
    /// Bytes of stylesheet source that the parse stage passed through the CSS
    /// comment mask. The parse masks each stylesheet once, so this value is
    /// the size of the parsed stylesheets. A higher value shows a repeated
    /// mask. Zero when no stylesheet was parsed.
    pub css_masked_bytes: u64,
    /// Specifier resolutions that the import sites asked for: one for each
    /// static import binding, re-export, `require()`, `import()` and module
    /// mock. Internal retries inside the resolver are not counted here.
    pub resolve_specifier_calls: u64,
    /// Distinct `(specifier, style)` pairs for each importing file,
    /// summed over all files. A ratio of `resolve_specifier_calls` to this
    /// value above 1.0 shows bindings that share a specifier. The resolver
    /// runs at most once for each of these pairs. A pair that returns before
    /// the resolver, such as an external URL, makes no resolver call.
    pub unique_specifiers: u64,
    /// Calls into the module resolver, including fallback retries.
    pub oxc_resolve_calls: u64,
    /// Path canonicalize calls that import resolution needs: each direct call,
    /// plus one for each distinct path that goes through the canonicalize
    /// cache. Resolver setup is not counted.
    pub canonicalize_calls: u64,
}

/// Pipeline performance timings.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PipelineTimings {
    /// Time spent discovering files.
    pub discover_files_ms: f64,
    /// Number of discovered files.
    pub file_count: usize,
    /// Time spent discovering workspaces.
    pub workspaces_ms: f64,
    /// Number of discovered workspaces.
    pub workspace_count: usize,
    /// Time spent running plugin discovery.
    pub plugins_ms: f64,
    /// Time spent analyzing package scripts and CI configuration.
    pub script_analysis_ms: f64,
    /// Wall-clock time spent parsing and extracting modules.
    pub parse_extract_ms: f64,
    /// Summed parser CPU time across workers.
    pub parse_cpu_ms: f64,
    /// The part of `parse_extract_ms` that reads and decodes the persisted
    /// parse cache. Zero with `--no-cache`.
    pub parse_cache_load_ms: f64,
    /// Number of extracted modules.
    pub module_count: usize,
    /// Number of files loaded from the parse cache.
    pub cache_hits: usize,
    /// Number of files parsed without a cache hit.
    pub cache_misses: usize,
    /// Why the persisted parse cache was not reused, when it was not. `None`
    /// means the cache was loaded; the hit and miss counts then describe how
    /// much of it applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_rejection: Option<CacheRejection>,
    /// Why the persisted module-graph cache was not reused, when it was not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_cache_rejection: Option<CacheRejection>,
    /// Why this run stored no module-graph cache, when it did not. Each later
    /// run then resolves every import again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_cache_skip: Option<GraphCacheSkip>,
    /// Time spent updating the parse cache.
    pub cache_update_ms: f64,
    /// Time spent categorizing entry points.
    pub entry_points_ms: f64,
    /// Sub-phase attribution for `entry_points_ms`.
    pub entry_point_spans: EntryPointSpans,
    /// Number of entry points considered.
    pub entry_point_count: usize,
    /// Time spent resolving imports.
    pub resolve_imports_ms: f64,
    /// Time spent building the module graph.
    pub build_graph_ms: f64,
    /// Time spent running analysis.
    pub analyze_ms: f64,
    /// Time spent scanning test-side importers of unused exports and types
    /// during a production run, when the scan ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_side_scan_ms: Option<f64>,
    /// Time spent running duplicate-code analysis, when included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplication_ms: Option<f64>,
    /// Total pipeline time.
    pub total_ms: f64,
    /// Deterministic work counts for this run.
    pub counters: PipelineCounters,
}

/// Result of computing the impact closure for a single file as the seed.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImpactClosureTrace {
    /// The seed file, root-relative.
    pub seed: String,
    /// Root-relative paths transitively affected by the seed.
    pub affected_not_shown: Vec<String>,
    /// Coordination gaps between the seed and consumers.
    pub coordination_gap: Vec<ImpactClosureGap>,
    /// Limits on this answer. A complete answer omits this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reachability_caveats: Vec<ReachabilityCaveat>,
    /// Up to 20 project-relative paths that the analysis did not read in full.
    #[serde(
        default,
        serialize_with = "serde_path::serialize_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub unread_sources: Vec<PathBuf>,
}

/// Wire-version discriminator for [`ImportPathTrace`]. Independent from the
/// global `SchemaVersion`: the import-path payload versions on its own cadence,
/// like the other independently-versioned envelopes. Serializes as a string
/// `const` so JSON consumers can switch on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ImportPathTraceSchemaVersion {
    /// First release of the `fallow trace --path` shape.
    #[serde(rename = "1")]
    V1,
}

/// Result of asking how one module reaches another: the shortest import path.
///
/// `reachable` is the only field that separates "no route exists" from "the
/// route is empty because both ends are the same module". Both report
/// `hops: 0`, so a consumer must read `reachable`, never the hop count.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(title = "fallow trace --path"))]
pub struct ImportPathTrace {
    /// Wire-shape version of this payload.
    pub schema_version: ImportPathTraceSchemaVersion,
    /// The module the walk started from, root-relative.
    pub from: String,
    /// The module the walk was looking for, root-relative.
    pub to: String,
    /// Whether `to` is reachable from `from` by following import edges.
    pub reachable: bool,
    /// Number of import edges on the reported route. `0` both when the two ends
    /// are the same module and when there is no route at all.
    pub hops: usize,
    /// The route, in import order. Empty whenever `hops` is `0`.
    pub path: Vec<ImportPathHop>,
    /// Human-readable summary of the outcome.
    pub reason: String,
    /// Limits on this answer. A complete answer omits this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reachability_caveats: Vec<ReachabilityCaveat>,
    /// Up to 20 project-relative paths that the analysis did not read in full.
    #[serde(
        default,
        serialize_with = "serde_path::serialize_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub unread_sources: Vec<PathBuf>,
}

/// An unreachable file can hide an edge, but it cannot make an export reachable.
#[derive(Clone, Copy)]
enum TraceScope<'a> {
    Export(&'a Path),
    Edges(&'a Path),
    Dependency,
}

impl TraceProvenance {
    fn caveats_for(&self, scope: TraceScope<'_>) -> (Vec<ReachabilityCaveat>, Vec<PathBuf>) {
        let sources = &self.unread_sources;
        let (file, incomplete) = match scope {
            TraceScope::Export(file) => (Some(file), sources.graph_incomplete),
            TraceScope::Edges(file) => (Some(file), !sources.paths.is_empty()),
            TraceScope::Dependency => (None, !sources.paths.is_empty()),
        };
        let target = file.and_then(|file| {
            sources
                .paths
                .binary_search_by(|path| path.as_path().cmp(file))
                .ok()
        });
        let mut caveats = Vec::new();
        if target.is_some() {
            caveats.push(ReachabilityCaveat::IncompleteFileAnalysis);
        }
        if incomplete {
            caveats.push(ReachabilityCaveat::IncompleteImportGraph);
        }
        if caveats.is_empty() {
            return (caveats, Vec::new());
        }
        let limit = UnreadSources::SAMPLE_LIMIT;
        let mut paths: Vec<_> = sources.paths.iter().take(limit).cloned().collect();
        // Keep the traced file in the sorted sample even when it sorts after the limit.
        if let Some(index) = target.filter(|&index| index >= limit) {
            paths[limit - 1].clone_from(&sources.paths[index]);
        }
        (caveats, paths)
    }

    fn explain_unread_sources(&self, reason: &mut String) {
        use std::fmt::Write as _;

        let paths = &self.unread_sources.paths;
        if paths.is_empty() {
            return;
        }
        if !reason.ends_with('.') {
            reason.push('.');
        }
        reason.push_str(" Fallow did not fully read ");
        for (index, path) in paths.iter().take(3).enumerate() {
            if index != 0 {
                reason.push_str(", ");
            }
            let _ = write!(reason, "`{}`", path.to_string_lossy().replace('\\', "/"));
        }
        if paths.len() > 3 {
            let _ = write!(reason, " and {} more", paths.len() - 3);
        }
        reason.push_str(". The trace can miss imports.");
    }
}

impl ExportTrace {
    /// Apply framework and signature evidence before the reachability check.
    pub fn apply_provenance(&mut self, provenance: &TraceProvenance) {
        self.apply_plugin_credits(provenance);
        self.apply_signature_backing(provenance);
        if self.is_used || self.star_export_ambiguity.is_some() {
            return;
        }
        (self.reachability_caveats, self.unread_sources) =
            provenance.caveats_for(TraceScope::Export(&self.file));
        if self.reachability_caveats.is_empty() {
            return;
        }
        if self.file_reachable
            && !self.is_entry_point
            && self.kept_by_tag.is_none()
            && self.kept_by_signature.is_none()
            && self.re_export_chains.is_empty()
        {
            "Fallow found no references in the files it read.".clone_into(&mut self.reason);
        }
        provenance.explain_unread_sources(&mut self.reason);
    }
}

impl ClassMemberTrace {
    /// The trace checks the owner. It cannot prove a use of the member.
    pub fn apply_provenance(&mut self, provenance: &TraceProvenance) {
        (self.reachability_caveats, self.unread_sources) =
            provenance.caveats_for(TraceScope::Edges(&self.file));
        if self.reachability_caveats.is_empty() {
            return;
        }
        if !self.owner_file_reachable || !self.owner_is_used {
            self.reason = format!(
                "'{}' is a {} of '{}', not a top-level export. Fallow found no use of '{}' in the files it read.",
                self.member_name, self.member_kind, self.owner_export, self.owner_export
            );
        }
        provenance.explain_unread_sources(&mut self.reason);
    }
}

impl FileTrace {
    /// Include entry points, framework credits and limits on the import lists.
    pub fn apply_provenance(&mut self, provenance: &TraceProvenance) {
        self.sources = provenance.file_sources(&self.file);
        self.apply_plugin_credits(provenance);
        self.apply_entry_script(provenance);
        (self.reachability_caveats, self.unread_sources) =
            provenance.caveats_for(TraceScope::Edges(&self.file));
    }
}

impl DependencyTrace {
    /// A use in one workspace does not settle a declaration in another.
    pub fn apply_provenance(&mut self, provenance: &TraceProvenance) {
        if self.is_used && self.unused_in.is_empty() {
            return;
        }
        let (caveats, paths) = provenance.caveats_for(TraceScope::Dependency);
        self.reachability_caveats.extend(caveats);
        self.reachability_caveats.sort_unstable();
        self.reachability_caveats.dedup();
        self.unread_sources = paths;
    }
}

impl ImpactClosureTrace {
    /// Missing imports can hide files that depend on the seed.
    pub fn apply_provenance(&mut self, provenance: &TraceProvenance) {
        (self.reachability_caveats, self.unread_sources) =
            provenance.caveats_for(TraceScope::Edges(Path::new(&self.seed)));
    }
}

impl ImportPathTrace {
    /// An observed route proves reachability even if the graph lacks other edges.
    pub fn apply_provenance(&mut self, provenance: &TraceProvenance) {
        if !self.reachable {
            (self.reachability_caveats, self.unread_sources) =
                provenance.caveats_for(TraceScope::Edges(Path::new(&self.from)));
            provenance.explain_unread_sources(&mut self.reason);
        }
    }
}

impl crate::trace_chain::SymbolChainTrace {
    /// Missing imports can hide callers and callees.
    pub fn apply_provenance(&mut self, provenance: &TraceProvenance) {
        (self.reachability_caveats, self.unread_sources) =
            provenance.caveats_for(TraceScope::Edges(&self.file));
        provenance.explain_unread_sources(&mut self.reason);
    }
}

/// One import edge on an [`ImportPathTrace`].
#[derive(Debug, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImportPathHop {
    /// The importing module, root-relative.
    pub from: String,
    /// The imported module, root-relative.
    pub to: String,
    /// Whether every symbol on this edge is type-only, so the hop is erased at
    /// build time. Type-only hops are reported, never skipped: an `import type`
    /// chain is a real compile-time coupling.
    pub type_only: bool,
    /// Whether the edge carries a runtime value but no static one: the target
    /// loads only on demand (`import()`, a lazy glob or template pattern) or
    /// on another thread (a worker URL, a worker loader request,
    /// `child_process.fork`). False for a
    /// static hop and for a type-only hop.
    pub dynamic: bool,
    /// 1-based line in `from` of the imported binding that creates this edge:
    /// the first value-carrying symbol on the import, or the first symbol when
    /// every symbol is type-only. On a multi-line import that is the binding's
    /// own line, not the `import` keyword's. Absent when the edge carries no
    /// span or the source could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_line: Option<u32>,
}

/// One coordination-gap entry in an [`ImpactClosureTrace`].
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImpactClosureGap {
    /// Root-relative path of the consumer module.
    pub consumer_file: String,
    /// Exported symbol names the consumer references.
    pub consumed_symbols: Vec<String>,
    /// Scope note for the syntactic trace.
    pub note: String,
    /// Whether a whole-word text search for the consumed symbol names finds
    /// this consumer. When the consumer uses more than one symbol, the worst
    /// level wins (`missed`, then `renamed`, then `found`). Absent when no
    /// check applies, for example when the consumer source cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_visibility: Option<SearchVisibility>,
    /// Why a text search does not find the uses of the worst symbol. With
    /// `search_visibility` `found`, only `pass-through` occurs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<SearchGapReason>,
    /// The name to search for in this consumer instead of the symbol name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_as: Option<String>,
    /// The entry of `consumed_symbols` that `search_visibility`, `reason`
    /// and `search_as` describe: the worst symbol, `default` for a default
    /// export. Present when `search_visibility` is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_symbol: Option<String>,
}

/// Result of tracing a clone: all groups containing the code at a source
/// location or addressed by a stable clone fingerprint.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CloneTrace {
    /// File passed to the trace request, root-relative when a group matches.
    #[serde(serialize_with = "serde_path::serialize")]
    pub file: PathBuf,
    /// 1-based line passed to the trace request or representative group line.
    pub line: usize,
    /// The matched clone instance, if one exists.
    pub matched_instance: Option<CloneInstance>,
    /// Clone groups matched by the trace request.
    pub clone_groups: Vec<TracedCloneGroup>,
}

/// One clone group returned from a clone trace request.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TracedCloneGroup {
    /// Content fingerprint with 16 hex digits and an optional collision suffix.
    pub fingerprint: String,
    /// Number of tokens in the duplicated block.
    pub token_count: usize,
    /// Number of lines in the duplicated block.
    pub line_count: usize,
    /// Maximum directory-tree or same-file line distance between instances.
    pub spread: usize,
    /// Lowest all-pairs similarity for a near-miss clone group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "f64"))]
    pub similarity: Option<f64>,
    /// Root-relative clone instances in this group.
    pub instances: Vec<CloneInstance>,
    /// Group-level refactoring suggestion.
    pub suggestion: RefactoringSuggestion,
    /// Best-effort name for the extracted function. Advisory only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_sample_still_names_the_unread_target() {
        let mut provenance = TraceProvenance::default();
        provenance.unread_sources.paths = (0..=20)
            .map(|index| PathBuf::from(format!("src/{index:02}.ts")))
            .collect();
        let mut trace = file_trace("src/20.ts", false);
        trace.apply_provenance(&provenance);
        assert_eq!(trace.unread_sources.len(), 20);
        assert!(trace.unread_sources.is_sorted());
        assert_eq!(trace.unread_sources.last(), Some(&trace.file));
    }

    fn unreferenced_trace(file_reachable: bool) -> ExportTrace {
        ExportTrace {
            reachability_caveats: Vec::new(),
            unread_sources: Vec::new(),
            file: PathBuf::from("app/page.tsx"),
            export_name: "default".to_string(),
            namespace: SemanticNamespace::Value,
            file_reachable,
            is_entry_point: true,
            is_used: false,
            direct_references: Vec::new(),
            direct_references_by_namespace: Vec::new(),
            star_export_ambiguity: None,
            re_export_chains: Vec::new(),
            plugin_credits: Vec::new(),
            kept_by_tag: None,
            kept_by_signature: None,
            reason: "No references".to_string(),
            semantic: None,
        }
    }

    fn page_provenance() -> TraceProvenance {
        let mut provenance = TraceProvenance::default();
        let credit = PluginExportCredit {
            plugin: "nextjs".to_string(),
            pattern: "app/**/page.tsx".to_string(),
        };
        provenance.push_export_credits(
            PathBuf::from("app/page.tsx"),
            [
                ("default".to_string(), credit.clone()),
                ("default".to_string(), credit),
            ],
        );
        provenance
    }

    #[test]
    fn a_plugin_credit_marks_an_export_of_a_reachable_file_as_used() {
        let mut trace = unreferenced_trace(true);
        trace.apply_plugin_credits(&page_provenance());
        assert!(trace.is_used);
        assert_eq!(trace.plugin_credits.len(), 1);
        assert!(trace.reason.contains("nextjs"), "{}", trace.reason);
    }

    #[test]
    fn a_plugin_credit_does_not_mark_an_unreachable_file_as_used() {
        let mut trace = unreferenced_trace(false);
        trace.apply_plugin_credits(&page_provenance());
        assert!(!trace.is_used);
        assert_eq!(trace.plugin_credits.len(), 1);
        assert_eq!(trace.reason, "No references");
    }

    #[test]
    fn a_star_export_collision_keeps_its_abstention() {
        let mut trace = unreferenced_trace(true);
        trace.star_export_ambiguity = Some(StarExportAmbiguity {
            sources: vec![PathBuf::from("a.ts"), PathBuf::from("b.ts")],
            namespaces: vec![SemanticNamespace::Value],
        });
        trace.apply_plugin_credits(&page_provenance());
        assert!(!trace.is_used);
    }

    #[test]
    fn an_export_without_a_credit_keeps_its_trace() {
        let mut trace = unreferenced_trace(true);
        trace.export_name = "helper".to_string();
        trace.apply_plugin_credits(&page_provenance());
        assert!(!trace.is_used);
        assert!(trace.plugin_credits.is_empty());
    }

    fn file_trace(file: &str, is_entry_point: bool) -> FileTrace {
        FileTrace {
            file: PathBuf::from(file),
            is_reachable: true,
            is_entry_point,
            exports: Vec::new(),
            imports_from: Vec::new(),
            imported_by: Vec::new(),
            re_exports: Vec::new(),
            ..FileTrace::default()
        }
    }

    fn script_provenance() -> TraceProvenance {
        use crate::discover::{EntryPoint, EntryPointSource};
        let mut provenance = TraceProvenance::default();
        provenance.push_entry_scripts(
            Path::new("/project"),
            &[
                EntryPoint {
                    path: PathBuf::from("/project/scripts/build.js"),
                    source: EntryPointSource::PackageJsonScript {
                        script: "build".to_string(),
                    },
                },
                EntryPoint {
                    path: PathBuf::from("/project/src/index.js"),
                    source: EntryPointSource::PackageJsonMain,
                },
            ],
        );
        provenance
    }

    #[test]
    fn a_script_entry_point_names_its_script() {
        let mut trace = file_trace("scripts/build.js", true);
        trace.apply_entry_script(&script_provenance());
        assert_eq!(trace.entry_script.as_deref(), Some("build"));
    }

    #[test]
    fn an_entry_point_of_another_source_names_no_script() {
        let mut trace = file_trace("src/index.js", true);
        trace.apply_entry_script(&script_provenance());
        assert_eq!(trace.entry_script, None);
    }

    #[test]
    fn a_file_that_is_not_an_entry_point_names_no_script() {
        let mut trace = file_trace("scripts/build.js", false);
        trace.apply_entry_script(&script_provenance());
        assert_eq!(trace.entry_script, None);
    }
}
