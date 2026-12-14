use std::path::{Path, PathBuf};

use fallow_types::suppress::is_valid_policy_identifier;
use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};

use crate::config::glob_validation::compile_user_glob;
use crate::config::{BoundaryConfig, Severity};

/// Supported rule-pack file extensions. TOML is intentionally not supported:
/// JSON Schema autocomplete is the headline authoring feature and TOML
/// editors do not consume it.
const RULE_PACK_EXTENSIONS: &[&str] = &["json", "jsonc"];

/// The rule-pack format version this fallow build understands.
const SUPPORTED_PACK_VERSION: u32 = 1;

/// Which check a rule-pack rule performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum RulePackRuleKind {
    /// Ban call sites whose callee path matches one of `callees`.
    BannedCall,
    /// Ban imports and re-exports whose raw specifier matches one of
    /// `specifiers`.
    BannedImport,
    /// Ban call sites whose catalogue-derived effect matches one of `effects`.
    BannedEffect,
    /// Ban exported names that match one of `exports`.
    BannedExport,
    /// Restrict gdp-ts proof factory calls to explicitly allowed modules.
    /// Same check as `proof-producer` with the fixed factory
    /// `@gdp-ts/core` `defineProof`.
    GdpProofProducer,
    /// Restrict calls of the configured proof or brand `factories` to
    /// explicitly allowed modules.
    ProofProducer,
}

impl RulePackRuleKind {
    /// The kebab-case identifier used in rule packs and output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BannedCall => "banned-call",
            Self::BannedImport => "banned-import",
            Self::BannedEffect => "banned-effect",
            Self::BannedExport => "banned-export",
            Self::GdpProofProducer => "gdp-proof-producer",
            Self::ProofProducer => "proof-producer",
        }
    }

    /// Whether the kind restricts where proof factories may be called.
    #[must_use]
    pub const fn is_proof_producer(self) -> bool {
        matches!(self, Self::GdpProofProducer | Self::ProofProducer)
    }
}

/// The package that a `gdp-proof-producer` rule checks.
pub const GDP_PACKAGE: &str = "@gdp-ts/core";
/// The factory export that a `gdp-proof-producer` rule checks.
pub const GDP_FACTORY: &str = "defineProof";

/// The proof types of `@gdp-ts/core` that a `gdp-proof-producer` rule
/// protects from forging.
const GDP_PROOF_TYPES: [&str; 2] = ["Proof", "Named"];

/// One exported symbol named by a rule: an export of an npm package or of a
/// project module. Set exactly one of `package` and `module`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RulePackSymbol {
    /// Import specifier of an npm package, matched exactly against the
    /// written specifier. A subpath such as `effect/Brand` is allowed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// Project-root-relative path of the module that exports the symbol,
    /// such as `src/auth/proofs.ts`. Fallow follows re-exports of this module
    /// to the module that declares the symbol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// Export name, with a dot-separated member path for a namespace member
    /// (`Brand.refined`). Use `default` for a default export.
    pub export: String,
}

impl RulePackSymbol {
    /// A display label: `<package>.<export>` or `<module>#<export>`, with the
    /// normalized module path.
    #[must_use]
    pub fn label(&self) -> String {
        match (&self.package, &self.module) {
            (Some(package), _) => format!("{package}.{}", self.export),
            (None, Some(_)) => format!(
                "{}#{}",
                self.normalized_module().unwrap_or_default(),
                self.export
            ),
            (None, None) => self.export.clone(),
        }
    }

    /// The `module` path with `\\` as `/` and without empty or `.`
    /// segments, as fallow compares it with project-root-relative paths.
    #[must_use]
    pub fn normalized_module(&self) -> Option<String> {
        let module = self.module.as_deref()?.replace('\\', "/");
        let segments: Vec<&str> = module
            .split('/')
            .filter(|segment| !segment.is_empty() && *segment != ".")
            .collect();
        Some(segments.join("/"))
    }

    /// The export name followed by its member path.
    #[must_use]
    pub fn export_path(&self) -> Vec<String> {
        self.export.split('.').map(str::to_owned).collect()
    }
}

/// Internal side-effect taxonomy derived from security catalogue rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum EffectKind {
    /// No observable side effect.
    Pure,
    /// Structured-data read/query evaluation (XML external entities, XPath).
    Read,
    /// In-memory state mutation (mass assignment, prototype pollution).
    Write,
    /// Network I/O (HTTP clients, request-forgery sinks).
    Network,
    /// Filesystem access (path traversal, file permission changes).
    Storage,
    /// In-process code evaluation (`eval`, `Function`, string timers).
    Process,
    /// OS shell command execution.
    Shell,
    /// Cryptographic primitives (weak algorithm or key usage).
    Crypto,
    /// Random-number generation in security-sensitive contexts.
    Randomness,
    /// DOM injection (`innerHTML`-style XSS sinks).
    Dom,
    /// Database query execution (SQL/NoSQL injection sinks).
    Database,
    /// Callback invoked by a framework rather than a direct effect.
    FrameworkCallback,
    /// Effect the catalogue cannot classify.
    Unknown,
}

impl EffectKind {
    /// The kebab-case identifier used in catalogue rows, rule-pack `effects`
    /// lists, and diagnostics (matches the serde `rename_all` spelling).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pure => "pure",
            Self::Read => "read",
            Self::Write => "write",
            Self::Network => "network",
            Self::Storage => "storage",
            Self::Process => "process",
            Self::Shell => "shell",
            Self::Crypto => "crypto",
            Self::Randomness => "randomness",
            Self::Dom => "dom",
            Self::Database => "database",
            Self::FrameworkCallback => "framework-callback",
            Self::Unknown => "unknown",
        }
    }
}

/// One declarative policy rule inside a rule pack.
///
/// `callees` applies only to `banned-call` rules; `specifiers`,
/// `allowNames` and `ignoreTypeOnly` apply only to `banned-import` rules; `effects` applies
/// only to `banned-effect` rules; `exports` applies only to `banned-export`
/// rules. `allowedFiles`, `proofKinds`, `uniqueKinds`, `strictProvenance`,
/// `noExportedProvers`, `noProofForging` and `proofTypes` apply only to
/// `proof-producer` and `gdp-proof-producer` rules; `factories`
/// applies only to `proof-producer` rules. `zones` can scope any rule kind to files classified into one of the
/// named boundary zones. Setting a field on the wrong kind is a load error
/// (fail loud, never silently ignore policy).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RulePackRule {
    /// Rule id, unique within the pack. Must use only ASCII letters, digits,
    /// `.`, `_`, and `-` so `"<pack>/<id>"` is unambiguous in output,
    /// baselines, and scoped suppression comments.
    pub id: String,
    /// Which check this rule performs.
    pub kind: RulePackRuleKind,
    /// Callee patterns to ban (`banned-call` only). A pattern matches a call
    /// (`Date()`) and a constructor call (`new Date()`). Matching is
    /// segment-aware and import-resolved, identical to
    /// `boundaries.calls.forbidden`: `child_process.*` covers
    /// `import { exec } from "node:child_process"`, the bare specifier, and
    /// namespace/default imports; a leading `*.member` matches any object. A
    /// bare pattern matches the written name, so it also matches a local
    /// function or class with that name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub callees: Vec<String>,
    /// Import specifiers to ban (`banned-import` only). Matched segment-aware
    /// against the RAW specifier across static imports, re-exports, literal
    /// `require()` / `import x = require()`, and literal dynamic `import()`:
    /// `moment` covers `moment` and `moment/locale/nl` but not `moment-timezone`.
    /// A trailing `/*` form, such as `@org/ui/*`, matches subpaths only
    /// (`@org/ui/internal`) and not the package root (`@org/ui`). Aliased or
    /// rewritten specifiers (e.g. `npm:moment`) are not matched.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub specifiers: Vec<String>,
    /// Imported names that a matched specifier may still bind (`banned-import`
    /// only). Each entry is an exact imported name, with no globs. `"default"`
    /// allows a default import. The rule compares the source-side name, so
    /// `import { Mesh as Vector3 }` binds `Mesh`. The list applies to every
    /// `specifiers` entry and to its subpaths.
    ///
    /// Destructured `require()` and `import()` bindings and direct
    /// `(await import(...)).name` reads allow listed names. Namespace, star,
    /// side-effect, and other `require()` or `import()` forms always report,
    /// because fallow cannot prove that they stay in the list.
    ///
    /// A nonempty list changes `matched` to `<specifier>: <binding>`, so it
    /// changes the baseline keys of the rule. Empty or absent keeps the raw
    /// specifier. For a deny list, use `banned-call` with `three.Mesh`.
    /// `banned-call` reports calls and `new` expressions. It does not report the
    /// import, a re-export, `extends Mesh` or a value reference.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_names: Vec<String>,
    /// Effect classes to ban (`banned-effect` only). Effects are derived from
    /// `security_matchers.toml` catalogue rows and matched against captured
    /// call sites after import-resolution canonicalization. `banned-effect`
    /// reads call expressions only. It does not read `new` expressions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<EffectKind>,
    /// Export names to ban (`banned-export` only). `"default"` matches the
    /// default export; any other entry matches an exported name exactly; a
    /// single trailing `*` makes it a prefix match (`internal*`). No other
    /// glob syntax is supported. Re-exports are out of scope for this rule.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exports: Vec<String>,
    /// Proof or brand factories that a `proof-producer` rule restricts
    /// (`proof-producer` only). At least one entry is required. Fallow
    /// resolves each call through imports and re-export chains to its
    /// declaring package or module.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub factories: Vec<RulePackSymbol>,
    /// Project-root-relative globs allowed to call the factories
    /// (`proof-producer` and `gdp-proof-producer` only; `gdp-proof-producer`
    /// checks `@gdp-ts/core.defineProof`). At least one pattern is required.
    /// A single `*` stays within one path segment; use `**` to match across directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_files: Vec<String>,
    /// Exact literal proof labels checked by a proof producer rule.
    /// Empty or absent checks every recognized factory call, including calls
    /// with dynamic labels. A nonempty list checks only static string labels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proof_kinds: Vec<String>,
    /// Report each factory call whose static first argument (the proof kind or
    /// brand tag) is also used by another factory call of the rule, also in
    /// allowed files. Defaults to `true` for `proof-producer` and `false` for
    /// `gdp-proof-producer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_kinds: Option<bool>,
    /// Report calls outside `allowedFiles` that fallow cannot trace to one
    /// origin, when the written callee ends with the last segment of a
    /// factory export. Defaults to `false`: such calls pass.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strict_provenance: bool,
    /// Report each export of a prover: the value that a factory call returns
    /// and that a top-level `const` keeps, such as
    /// `export const Admin = defineProof("Admin")`. The rule also reports
    /// each re-export outside `allowedFiles` that forwards a prover, also
    /// through `export *` and barrel chains. A prover mints proofs without
    /// the check, so a trusted module exports only the proof type and the
    /// check function. Defaults to `true` for `gdp-proof-producer` and
    /// `false` for `proof-producer`, because a brand constructor that a
    /// factory returns is often the checked public API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_exported_provers: Option<bool>,
    /// Report each site outside `allowedFiles` that forges a proof type: a
    /// type assertion (`x as T`, `<T>x`), a definite assignment
    /// (`let x!: T`), an ambient declaration (`declare const x: T`,
    /// `declare function f(): T`), and a module augmentation of a module
    /// that declares proof types. The proof types are the exports of the
    /// modules in `allowedFiles` and the `proofTypes` entries. Fallow
    /// resolves each type reference through imports and re-export chains,
    /// also type-only ones. Defaults to `true` for `gdp-proof-producer` and
    /// `false` for `proof-producer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_proof_forging: Option<bool>,
    /// Library proof or brand types that `noProofForging` protects, in the
    /// same shape as `factories`. A `gdp-proof-producer` rule also protects
    /// `@gdp-ts/core.Proof` and `@gdp-ts/core.Named`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proof_types: Vec<RulePackSymbol>,
    /// When `true`, type-only imports (`import type ...`, `import type X = require(...)`,
    /// and type-only re-exports) are ignored by `banned-import`; type-only exports are
    /// ignored by `banned-export`. Defaults to `false`: type-only sites are flagged too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_type_only: bool,
    /// Optional include globs (project-root-relative). Empty or absent means
    /// the rule applies to every analyzed file.
    /// A single `*` stays within one path segment; use `**` to match across directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Optional exclude globs (project-root-relative), applied after `files`.
    /// A single `*` stays within one path segment; use `**` to match across directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// Optional boundary zones this rule applies to. Empty or absent means the
    /// rule applies regardless of zone; non-empty values require matching
    /// configured boundaries and combine with `files`/`exclude` as AND.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<String>,
    /// Author-provided message naming the sanctioned alternative. Rendered
    /// next to each finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Per-rule severity overriding the `rules."policy-violation"` master.
    /// `off` disables this rule. When the master itself is `off`, the whole
    /// evaluator is disabled and per-rule severity cannot resurrect it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<Severity>,
}

impl RulePackRule {
    /// The factories that a proof producer rule restricts. A
    /// `gdp-proof-producer` rule checks `@gdp-ts/core.defineProof`; other
    /// kinds have none.
    #[must_use]
    pub fn proof_factories(&self) -> Vec<RulePackSymbol> {
        match self.kind {
            RulePackRuleKind::GdpProofProducer => vec![RulePackSymbol {
                package: Some(GDP_PACKAGE.to_owned()),
                module: None,
                export: GDP_FACTORY.to_owned(),
            }],
            RulePackRuleKind::ProofProducer => self.factories.clone(),
            RulePackRuleKind::BannedCall
            | RulePackRuleKind::BannedImport
            | RulePackRuleKind::BannedEffect
            | RulePackRuleKind::BannedExport => Vec::new(),
        }
    }

    /// Whether the rule needs the calls that a module makes of its own
    /// functions: a `proof-producer` rule with a `module` factory.
    #[must_use]
    pub fn reads_local_factory_calls(&self) -> bool {
        self.kind == RulePackRuleKind::ProofProducer
            && self.severity != Some(Severity::Off)
            && self
                .factories
                .iter()
                .any(|factory| factory.module.is_some())
    }

    /// Whether a proof producer rule reports duplicate proof kinds.
    #[must_use]
    pub fn checks_unique_kinds(&self) -> bool {
        self.unique_kinds
            .unwrap_or(self.kind == RulePackRuleKind::ProofProducer)
    }

    /// Whether an enabled proof producer rule reports forged proof types.
    #[must_use]
    pub fn checks_proof_forging(&self) -> bool {
        self.kind.is_proof_producer()
            && self.severity != Some(Severity::Off)
            && self
                .no_proof_forging
                .unwrap_or(self.kind == RulePackRuleKind::GdpProofProducer)
    }

    /// The library proof types that `noProofForging` protects: the
    /// `proofTypes` entries, plus `@gdp-ts/core.Proof` and
    /// `@gdp-ts/core.Named` for a `gdp-proof-producer` rule.
    #[must_use]
    pub fn library_proof_types(&self) -> Vec<RulePackSymbol> {
        let mut types = self.proof_types.clone();
        if self.kind == RulePackRuleKind::GdpProofProducer {
            types.extend(GDP_PROOF_TYPES.iter().map(|export| RulePackSymbol {
                package: Some(GDP_PACKAGE.to_owned()),
                module: None,
                export: (*export).to_owned(),
            }));
        }
        types
    }

    /// Whether an enabled proof producer rule reports exported provers.
    #[must_use]
    pub fn checks_exported_provers(&self) -> bool {
        self.kind.is_proof_producer()
            && self.severity != Some(Severity::Off)
            && self
                .no_exported_provers
                .unwrap_or(self.kind == RulePackRuleKind::GdpProofProducer)
    }
}

/// A declarative rule pack loaded from a standalone JSON or JSONC file listed
/// in the `rulePacks` config key.
///
/// Rule packs are pure data: loading a pack never executes project code. They
/// encode project-specific policy (banned calls, banned imports, and
/// catalogue-backed banned effects) evaluated over fallow's static extraction
/// data, reporting as `policy-violation`
/// findings.
///
/// ```jsonc
/// {
///   "$schema": "https://raw.githubusercontent.com/fallow-rs/fallow/main/rule-pack-schema.json",
///   "version": 1,
///   "name": "team-policy",
///   "description": "House rules for the platform team",
///   "rules": [
///     {
///       "id": "no-child-process",
///       "kind": "banned-call",
///       "callees": ["child_process.*"],
///       "message": "Use the sandboxed runner instead.",
///       "severity": "error"
///     },
///     {
///       "id": "no-network",
///       "kind": "banned-effect",
///       "effects": ["network"],
///       "message": "Keep this package side-effect free."
///     },
///     {
///       "id": "no-moment",
///       "kind": "banned-import",
///       "specifiers": ["moment"],
///       "message": "Use date-fns."
///     }
///   ]
/// }
/// ```
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RulePackDef {
    /// JSON Schema reference (ignored during deserialization).
    #[serde(rename = "$schema", default, skip_serializing)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub schema: Option<String>,
    /// Pack format version. Must be `1`; the field exists so future rule
    /// kinds can be added without breaking older fallow builds silently.
    pub version: u32,
    /// Pack name, unique across all loaded packs. Must use only ASCII
    /// letters, digits, `.`, `_`, and `-` so `"<pack>/<id>"` is unambiguous in
    /// output, baselines, and scoped suppression comments.
    pub name: String,
    /// Optional human description of the pack's intent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The policy rules this pack enforces. Must be non-empty: an empty pack
    /// would silently enforce nothing.
    pub rules: Vec<RulePackRule>,
}

impl RulePackDef {
    /// Generate JSON Schema for the rule-pack format (consumed by
    /// `fallow rule-pack-schema` for editor autocomplete).
    #[must_use]
    #[cfg(feature = "schema")]
    pub fn json_schema() -> serde_json::Value {
        serde_json::to_value(schemars::schema_for!(RulePackDef)).unwrap_or_default()
    }
}

/// One rule-pack load or validation failure, anchored at the offending pack
/// file.
#[derive(Debug, Clone)]
pub struct RulePackError {
    /// The pack file (as listed in `rulePacks`, root-joined).
    pub path: PathBuf,
    /// What went wrong, including the rule id when the error is rule-scoped.
    pub message: String,
}

impl std::fmt::Display for RulePackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

/// Load and validate every rule pack listed in the `rulePacks` config key.
///
/// Paths are project-root-relative. Every failure is collected (missing file,
/// unsupported extension, parse error, schema violation) so the user sees all
/// problems in one run. A pack that fails any check fails the whole load:
/// silently skipping policy would be worse than failing.
///
/// # Errors
///
/// Returns the accumulated list of [`RulePackError`] entries when any listed
/// pack is missing, unparsable, or invalid.
pub fn load_rule_packs(
    root: &Path,
    pack_paths: &[String],
) -> Result<Vec<RulePackDef>, Vec<RulePackError>> {
    let mut packs = Vec::new();
    let mut errors = Vec::new();
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());

    let mut seen_paths: FxHashSet<PathBuf> = FxHashSet::default();
    let mut repeated_paths: FxHashSet<PathBuf> = FxHashSet::default();
    for path_str in pack_paths {
        let path = root.join(path_str);
        let key = dunce::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen_paths.insert(key.clone()) {
            load_one_rule_pack(root, path_str, &canonical_root, &mut packs, &mut errors);
        } else if repeated_paths.insert(key) {
            errors.push(RulePackError {
                path,
                message: "rule pack is listed more than once in `rulePacks`".to_owned(),
            });
        }
    }

    push_duplicate_pack_name_errors(root, &packs, &mut errors);

    if errors.is_empty() {
        Ok(packs)
    } else {
        Err(errors)
    }
}

/// Validate that rule-pack `zones` references point at configured boundary
/// zones.
///
/// Zone names come from the boundary config after preset and auto-discover
/// expansion, which is the same zone set that analysis resolves. The zone
/// globs are not compiled, and the expansion is skipped when no rule has a
/// `zones` scope.
#[must_use]
pub fn validate_rule_pack_zones(
    root: &Path,
    boundaries: &BoundaryConfig,
    pack_paths: &[String],
    packs: &[RulePackDef],
) -> Vec<RulePackError> {
    validate_rule_pack_zones_from(root, root, boundaries, pack_paths, packs)
}

/// Validate rule-pack `zones` references against boundary zones expanded on
/// `root`, reporting pack paths under `rule_pack_root`.
#[must_use]
pub fn validate_rule_pack_zones_from(
    root: &Path,
    rule_pack_root: &Path,
    boundaries: &BoundaryConfig,
    pack_paths: &[String],
    packs: &[RulePackDef],
) -> Vec<RulePackError> {
    if packs
        .iter()
        .all(|pack| pack.rules.iter().all(|rule| rule.zones.is_empty()))
    {
        return Vec::new();
    }
    let zone_names = expanded_zone_names(boundaries.clone(), root);
    zone_reference_errors(rule_pack_root, pack_paths, packs, &zone_names)
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "lib.rs glob-reexports rule_pack; pub(crate) keeps this helper crate-internal"
)]
pub(crate) fn expanded_zone_names(mut boundaries: BoundaryConfig, root: &Path) -> Vec<String> {
    crate::config::expand_boundary_preset(&mut boundaries, root);
    let _logical_groups = boundaries.expand_auto_discover(root);
    boundaries.zones.into_iter().map(|zone| zone.name).collect()
}

/// The most `unknown zone` errors that one rule gets. One more error gives
/// the count of the other unknown zones.
const MAX_UNKNOWN_ZONE_ERRORS: usize = 10;

/// The most bytes of zone names that an `unknown zone` error lists.
const MAX_ZONE_LIST_BYTES: usize = 512;

/// The sorted names of the configured zones for an error message, with at
/// most [`MAX_ZONE_LIST_BYTES`] of names and the count of the others.
#[expect(
    clippy::redundant_pub_crate,
    reason = "lib.rs glob-reexports rule_pack; pub(crate) keeps this helper crate-internal"
)]
pub(crate) fn configured_zone_list(configured_zones: &FxHashSet<&str>) -> String {
    if configured_zones.is_empty() {
        return "none".to_owned();
    }
    let mut zones: Vec<&str> = configured_zones.iter().copied().collect();
    zones.sort_unstable();
    let mut list = String::new();
    for (index, zone) in zones.iter().enumerate() {
        if index > 0 && list.len() + zone.len() > MAX_ZONE_LIST_BYTES {
            list.push_str(" and ");
            list.push_str(&(zones.len() - index).to_string());
            list.push_str(" more");
            break;
        }
        if index > 0 {
            list.push_str(", ");
        }
        if zone.len() > MAX_ZONE_LIST_BYTES {
            let end = zone.floor_char_boundary(MAX_ZONE_LIST_BYTES);
            list.push_str(&zone[..end]);
            list.push_str("...");
        } else {
            list.push_str(zone);
        }
    }
    list
}

fn zone_reference_errors(
    root: &Path,
    pack_paths: &[String],
    packs: &[RulePackDef],
    zone_names: &[String],
) -> Vec<RulePackError> {
    let configured_zones: FxHashSet<&str> = zone_names.iter().map(String::as_str).collect();
    let configured_zone_list = configured_zone_list(&configured_zones);

    let mut errors = Vec::new();
    for (pack_index, pack) in packs.iter().enumerate() {
        let path = pack_paths
            .get(pack_index)
            .map_or_else(|| root.to_path_buf(), |path| root.join(path));
        for rule in &pack.rules {
            if rule.zones.is_empty() {
                continue;
            }
            if configured_zones.is_empty() {
                errors.push(RulePackError {
                    path: path.clone(),
                    message: format!(
                        "rule '{}': `zones` requires configured boundary zones, but none are configured",
                        rule.id
                    ),
                });
                continue;
            }
            let mut unknown: Vec<&str> = Vec::new();
            let mut seen_unknown: FxHashSet<&str> = FxHashSet::default();
            for zone in &rule.zones {
                if !configured_zones.contains(zone.as_str()) && seen_unknown.insert(zone) {
                    unknown.push(zone);
                }
            }
            for zone in unknown.iter().take(MAX_UNKNOWN_ZONE_ERRORS) {
                errors.push(RulePackError {
                    path: path.clone(),
                    message: format!(
                        "rule '{}': unknown zone '{}' in `zones`; configured zones: {}",
                        rule.id, zone, configured_zone_list
                    ),
                });
            }
            if unknown.len() > MAX_UNKNOWN_ZONE_ERRORS {
                errors.push(RulePackError {
                    path: path.clone(),
                    message: format!(
                        "rule '{}': {} more unknown zones in `zones`",
                        rule.id,
                        unknown.len() - MAX_UNKNOWN_ZONE_ERRORS
                    ),
                });
            }
        }
    }
    errors
}

/// Load, validate, and stage a single listed rule pack, collecting any failure.
fn load_one_rule_pack(
    root: &Path,
    path_str: &str,
    canonical_root: &Path,
    packs: &mut Vec<RulePackDef>,
    errors: &mut Vec<RulePackError>,
) {
    let path = root.join(path_str);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !RULE_PACK_EXTENSIONS.contains(&ext) {
        errors.push(RulePackError {
            path: path.clone(),
            message: format!("unsupported rule pack extension '.{ext}'; expected .json or .jsonc"),
        });
        return;
    }
    // The root check runs before the read, and a missing file outside the
    // root gets the same error as a file there that exists.
    let outside = || RulePackError {
        path: path.clone(),
        message: "resolves outside the project root".to_owned(),
    };
    match crate::project_read::project_entry(canonical_root, Path::new(path_str)) {
        crate::project_read::ProjectEntry::Outside => {
            errors.push(outside());
            return;
        }
        crate::project_read::ProjectEntry::Missing | crate::project_read::ProjectEntry::Inside => {}
    }
    let content = match fallow_types::read_guard::read_to_string_inside(
        canonical_root,
        &path,
        fallow_types::read_guard::DEFAULT_MAX_READ_BYTES,
    ) {
        Ok(content) => content,
        Err(fallow_types::read_guard::ReadRefusal::OutsideRoot { .. }) => {
            errors.push(outside());
            return;
        }
        Err(e) => {
            errors.push(RulePackError {
                path,
                message: format!("failed to read rule pack: {e}"),
            });
            return;
        }
    };
    let parsed: Result<RulePackDef, String> = if ext == "jsonc" {
        crate::jsonc::parse_to_value::<RulePackDef>(&content).map_err(|e| e.to_string())
    } else {
        serde_json::from_str::<RulePackDef>(&content).map_err(|e| e.to_string())
    };
    match parsed {
        Ok(pack) => {
            let before = errors.len();
            validate_pack(&pack, &path, errors);
            if errors.len() == before {
                packs.push(pack);
            }
        }
        Err(message) => {
            errors.push(RulePackError {
                path,
                message: format!("failed to parse rule pack: {message}"),
            });
        }
    }
}

/// Push one error per pack name declared by more than one loaded pack.
fn push_duplicate_pack_name_errors(
    root: &Path,
    packs: &[RulePackDef],
    errors: &mut Vec<RulePackError>,
) {
    let mut seen_names: FxHashSet<&str> = FxHashSet::default();
    for pack in packs {
        if !seen_names.insert(pack.name.as_str()) {
            errors.push(RulePackError {
                path: root.to_path_buf(),
                message: format!(
                    "rule pack name '{}' is declared by more than one pack; pack names must be \
                     unique because findings are identified as '<pack>/<rule-id>'",
                    pack.name
                ),
            });
        }
    }
}

/// Validate a parsed pack. Pushes one error per problem so a pack with three
/// bad rules reports all three.
fn validate_pack(pack: &RulePackDef, path: &Path, errors: &mut Vec<RulePackError>) {
    let err = |message: String| RulePackError {
        path: path.to_path_buf(),
        message,
    };

    if pack.version != SUPPORTED_PACK_VERSION {
        errors.push(err(format!(
            "unsupported rule pack version {}; this fallow build supports version \
             {SUPPORTED_PACK_VERSION}",
            pack.version
        )));
    }
    if pack.name.trim().is_empty() {
        errors.push(err("pack `name` must not be empty".to_owned()));
    } else if !is_valid_policy_identifier(&pack.name) {
        errors.push(err(format!(
            "pack `name` '{}' must use only ASCII letters, digits, '.', '_', and '-'",
            pack.name
        )));
    }
    if pack.rules.is_empty() {
        errors.push(err(
            "pack declares no rules; an empty pack would silently enforce nothing".to_owned(),
        ));
    }

    let mut seen_ids: FxHashSet<&str> = FxHashSet::default();
    for rule in &pack.rules {
        if rule.id.trim().is_empty() {
            errors.push(err("rule `id` must not be empty".to_owned()));
            continue;
        }
        if !is_valid_policy_identifier(&rule.id) {
            errors.push(err(format!(
                "rule `id` '{}' must use only ASCII letters, digits, '.', '_', and '-'",
                rule.id
            )));
            continue;
        }
        if !seen_ids.insert(rule.id.as_str()) {
            errors.push(err(format!(
                "duplicate rule id '{}'; rule ids must be unique within a pack",
                rule.id
            )));
        }
        validate_rule(rule, path, errors);
    }
}

/// Validate one rule's kind-specific fields and patterns.
fn validate_rule(rule: &RulePackRule, path: &Path, errors: &mut Vec<RulePackError>) {
    let err = |message: String| RulePackError {
        path: path.to_path_buf(),
        message: format!("rule '{}': {message}", rule.id),
    };

    match rule.kind {
        RulePackRuleKind::BannedCall => validate_banned_call_rule(rule, &err, errors),
        RulePackRuleKind::BannedImport => validate_banned_import_rule(rule, &err, errors),
        RulePackRuleKind::BannedEffect => validate_banned_effect_rule(rule, &err, errors),
        RulePackRuleKind::BannedExport => validate_banned_export_rule(rule, &err, errors),
        RulePackRuleKind::GdpProofProducer | RulePackRuleKind::ProofProducer => {
            validate_producer_rule(rule, &err, errors);
        }
    }

    if !rule.kind.is_proof_producer() {
        for (field, is_set) in [
            ("allowedFiles", !rule.allowed_files.is_empty()),
            ("proofKinds", !rule.proof_kinds.is_empty()),
            ("uniqueKinds", rule.unique_kinds.is_some()),
            ("strictProvenance", rule.strict_provenance),
            ("noExportedProvers", rule.no_exported_provers.is_some()),
            ("noProofForging", rule.no_proof_forging.is_some()),
            ("proofTypes", !rule.proof_types.is_empty()),
        ] {
            if is_set {
                errors.push(err(format!(
                    "`{field}` applies only to proof-producer and gdp-proof-producer rules"
                )));
            }
        }
    }
    if rule.kind != RulePackRuleKind::ProofProducer && !rule.factories.is_empty() {
        errors.push(err(
            "`factories` applies only to proof-producer rules".to_owned()
        ));
    }

    if rule.kind != RulePackRuleKind::BannedImport && !rule.allow_names.is_empty() {
        errors.push(err(
            "`allowNames` applies only to banned-import rules".to_owned()
        ));
    }

    validate_rule_file_globs(rule, &err, errors);
}

fn validate_producer_rule(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    let kind = rule.kind.as_str();
    if rule.allowed_files.is_empty() {
        errors.push(err(format!(
            "{kind} rules must list at least one `allowedFiles` pattern"
        )));
    }
    if rule.kind == RulePackRuleKind::ProofProducer {
        if rule.factories.is_empty() {
            errors.push(err(
                "proof-producer rules must list at least one `factories` entry".to_owned(),
            ));
        }
        for factory in &rule.factories {
            validate_symbol("factory", factory, err, errors);
        }
    }
    for proof_type in &rule.proof_types {
        validate_symbol("proof type", proof_type, err, errors);
    }
    for (field, values) in [
        ("callees", &rule.callees),
        ("specifiers", &rule.specifiers),
        ("exports", &rule.exports),
    ] {
        if !values.is_empty() {
            errors.push(err(format!("`{field}` does not apply to {kind} rules")));
        }
    }
    if !rule.effects.is_empty() || rule.ignore_type_only {
        errors.push(err(format!(
            "`effects` and `ignoreTypeOnly` do not apply to {kind} rules"
        )));
    }
    for pattern in &rule.allowed_files {
        if pattern.trim().is_empty() {
            errors.push(err("`allowedFiles` patterns must not be empty".to_owned()));
            continue;
        }
        if let Err(error) = compile_user_glob(pattern, "rulePacks rules[].allowedFiles") {
            errors.push(err(format!(
                "invalid `allowedFiles` glob `{pattern}`: {error}"
            )));
        }
    }
}

/// Validate a `factories` or `proofTypes` entry. `label` names the field
/// entry in the messages.
fn validate_symbol(
    label: &str,
    factory: &RulePackSymbol,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    match (&factory.package, &factory.module) {
        (Some(_), Some(_)) | (None, None) => errors.push(err(format!(
            "{label} `{}` must set exactly one of `package` and `module`",
            factory.export
        ))),
        (Some(package), None) if package.trim().is_empty() => {
            errors.push(err(format!("{label} `package` must not be empty")));
        }
        (None, Some(module))
            if module.trim().is_empty()
                || module.starts_with(['/', '\\'])
                || module.as_bytes().get(1) == Some(&b':')
                || module.split(['/', '\\']).any(|segment| segment == "..")
                || module.contains('*') =>
        {
            errors.push(err(format!(
                "{label} `module` `{module}` must be a project-root-relative file path"
            )));
        }
        _ => {}
    }
    if factory
        .export
        .split('.')
        .any(|segment| segment.trim().is_empty())
    {
        errors.push(err(format!(
            "{label} `export` `{}` must be a name or a dot-separated member path",
            factory.export
        )));
    }
}

/// Validate a `banned-call` rule's required and cross-kind fields.
fn validate_banned_call_rule(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    if rule.callees.is_empty() {
        errors.push(err(
            "banned-call rules must list at least one `callees` pattern".to_owned(),
        ));
    }
    if !rule.specifiers.is_empty() {
        errors.push(err(
            "`specifiers` applies only to banned-import rules".to_owned()
        ));
    }
    if !rule.effects.is_empty() {
        errors.push(err(
            "`effects` applies only to banned-effect rules".to_owned()
        ));
    }
    if !rule.exports.is_empty() {
        errors.push(err(
            "`exports` applies only to banned-export rules".to_owned()
        ));
    }
    if rule.ignore_type_only {
        errors.push(err(
            "`ignoreTypeOnly` applies only to banned-import rules".to_owned()
        ));
    }
    for pattern in &rule.callees {
        if let Some(reason) = callee_pattern_error(pattern) {
            errors.push(err(format!("callee pattern `{pattern}` {reason}")));
        }
    }
}

/// Validate a `banned-import` rule's required and cross-kind fields.
fn validate_banned_import_rule(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    if rule.specifiers.is_empty() {
        errors.push(err(
            "banned-import rules must list at least one `specifiers` entry".to_owned(),
        ));
    }
    if !rule.callees.is_empty() {
        errors.push(err("`callees` applies only to banned-call rules".to_owned()));
    }
    if !rule.effects.is_empty() {
        errors.push(err(
            "`effects` applies only to banned-effect rules".to_owned()
        ));
    }
    if !rule.exports.is_empty() {
        errors.push(err(
            "`exports` applies only to banned-export rules".to_owned()
        ));
    }
    for specifier in &rule.specifiers {
        if specifier.trim().is_empty() {
            errors.push(err("specifier must not be empty".to_owned()));
        } else if let Some(prefix) = specifier.strip_suffix("/*") {
            if prefix.is_empty() || prefix.contains('*') {
                errors.push(err(format!(
                    "specifier `{specifier}` contains `*`; specifier matching is segment-aware, \
                     not glob. Only a single trailing `/*` deep-import form is allowed"
                )));
            }
        } else if specifier.contains('*') {
            errors.push(err(format!(
                "specifier `{specifier}` contains `*`; specifier matching is \
                 segment-aware, not glob. List the package or path prefix; subpaths are \
                 covered automatically, or use a single trailing `/*` to match subpaths only"
            )));
        }
    }
    for name in &rule.allow_names {
        if name.trim().is_empty() {
            errors.push(err("`allowNames` entries must not be empty".to_owned()));
        } else if name.contains('*') {
            errors.push(err(format!(
                "`allowNames` entry `{name}` contains `*`; entries are exact imported names, \
                 not globs"
            )));
        }
    }
}

/// Validate a `banned-effect` rule's required and cross-kind fields.
fn validate_banned_effect_rule(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    if rule.effects.is_empty() {
        errors.push(err(
            "banned-effect rules must list at least one `effects` entry".to_owned(),
        ));
    }
    if !rule.callees.is_empty() {
        errors.push(err("`callees` applies only to banned-call rules".to_owned()));
    }
    if !rule.specifiers.is_empty() {
        errors.push(err(
            "`specifiers` applies only to banned-import rules".to_owned()
        ));
    }
    if !rule.exports.is_empty() {
        errors.push(err(
            "`exports` applies only to banned-export rules".to_owned()
        ));
    }
    if rule.ignore_type_only {
        errors.push(err(
            "`ignoreTypeOnly` applies only to banned-import and banned-export rules".to_owned(),
        ));
    }
}

/// Validate a `banned-export` rule's required and cross-kind fields.
fn validate_banned_export_rule(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    if rule.exports.is_empty() {
        errors.push(err(
            "banned-export rules must list at least one `exports` entry".to_owned(),
        ));
    }
    if !rule.callees.is_empty() {
        errors.push(err("`callees` applies only to banned-call rules".to_owned()));
    }
    if !rule.specifiers.is_empty() {
        errors.push(err(
            "`specifiers` applies only to banned-import rules".to_owned()
        ));
    }
    if !rule.effects.is_empty() {
        errors.push(err(
            "`effects` applies only to banned-effect rules".to_owned()
        ));
    }
    for export in &rule.exports {
        if export.trim().is_empty() {
            errors.push(err("export pattern must not be empty".to_owned()));
        } else if let Some(stripped) = export.strip_suffix('*') {
            if stripped.is_empty() || stripped.contains('*') {
                errors.push(err(format!(
                    "export pattern `{export}` may only use a single trailing `*` after a prefix"
                )));
            }
        } else if export.contains('*') {
            errors.push(err(format!(
                "export pattern `{export}` may only use `*` as a single trailing prefix wildcard"
            )));
        }
    }
}

/// Validate a rule's `files` and `exclude` include/exclude globs.
fn validate_rule_file_globs(
    rule: &RulePackRule,
    err: &impl Fn(String) -> RulePackError,
    errors: &mut Vec<RulePackError>,
) {
    for (field, patterns) in [("files", &rule.files), ("exclude", &rule.exclude)] {
        for pattern in patterns {
            if let Err(e) = compile_user_glob(pattern, "rulePacks rules[].files/exclude") {
                errors.push(err(format!("invalid `{field}` glob `{pattern}`: {e}")));
            }
        }
    }
}

/// Reject callee patterns the segment-aware matcher cannot honor, using the
/// same rules as `boundaries.calls.forbidden` (`validate_call_rules`).
fn callee_pattern_error(pattern: &str) -> Option<String> {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return Some("must not be empty".to_owned());
    }
    if trimmed == "*" {
        return Some(
            "matches nothing: a bare `*` has no callee segments. Name a specific callee such as \
             `console.*` or `child_process.exec`"
                .to_owned(),
        );
    }
    if trimmed.split('.').any(|segment| segment.trim().is_empty()) {
        return Some("contains an empty path segment".to_owned());
    }
    crate::config::wildcard_placement_error(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_gdp_producer_permissions_and_kind_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "gdp.json",
            r#"{
            "version": 1, "name": "gdp",
            "rules": [
                {"id": "trusted", "kind": "gdp-proof-producer", "allowedFiles": ["src/proofs/**"]},
                {"id": "owner", "kind": "gdp-proof-producer", "allowedFiles": ["src/proofs/delete.ts"], "proofKinds": ["CanDeleteProject"]}
            ]
        }"#,
        );
        let loaded = load_rule_packs(dir.path(), &[path]);
        assert!(loaded.is_ok(), "gdp proof rules must load: {loaded:?}");
        let pack = &loaded.unwrap()[0];
        let rules = serde_json::to_value(&pack.rules).unwrap();
        assert_eq!(
            rules[0]["allowedFiles"],
            serde_json::json!(["src/proofs/**"])
        );
        assert_eq!(
            rules[1]["proofKinds"],
            serde_json::json!(["CanDeleteProject"])
        );
    }

    #[test]
    fn rejects_empty_gdp_producer_location_patterns() {
        let dir = tempfile::tempdir().unwrap();
        for pattern in ["", "   "] {
            let content = serde_json::json!({
                "version": 1, "name": "gdp",
                "rules": [{"id": "trusted", "kind": "gdp-proof-producer", "allowedFiles": [pattern]}]
            });
            let path = write_pack(dir.path(), "gdp.json", &content.to_string());
            let result = load_rule_packs(dir.path(), &[path]);
            assert!(
                result.is_err(),
                "empty producer permission must fail: {pattern:?}"
            );
        }
        let path = write_pack(
            dir.path(),
            "gdp.json",
            r#"{
            "version": 1, "name": "gdp", "rules": [
                {"id": "trusted", "kind": "gdp-proof-producer", "allowedFiles": ["src/proofs/**"]}
            ]
        }"#,
        );
        assert_eq!(
            load_rule_packs(dir.path(), &[path]).unwrap()[0].rules[0].allowed_files,
            ["src/proofs/**"]
        );
    }

    #[test]
    fn validates_proof_producer_factories_and_producer_only_fields() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            (
                serde_json::json!({"id": "r", "kind": "proof-producer", "allowedFiles": ["src/**"]}),
                "at least one `factories` entry",
            ),
            (
                serde_json::json!({"id": "r", "kind": "proof-producer", "allowedFiles": ["src/**"],
                    "factories": [{"package": "effect", "module": "src/a.ts", "export": "x"}]}),
                "exactly one of `package` and `module`",
            ),
            (
                serde_json::json!({"id": "r", "kind": "proof-producer", "allowedFiles": ["src/**"],
                    "factories": [{"module": "../outside.ts", "export": "x"}]}),
                "project-root-relative file path",
            ),
            (
                serde_json::json!({"id": "r", "kind": "proof-producer", "allowedFiles": ["src/**"],
                    "factories": [{"module": "C:\\client\\src\\a.ts", "export": "x"}]}),
                "project-root-relative file path",
            ),
            (
                serde_json::json!({"id": "r", "kind": "proof-producer", "allowedFiles": ["src/**"],
                    "factories": [{"package": "effect", "export": "Brand..refined"}]}),
                "dot-separated member path",
            ),
            (
                serde_json::json!({"id": "r", "kind": "gdp-proof-producer", "allowedFiles": ["src/**"],
                    "factories": [{"package": "effect", "export": "x"}]}),
                "`factories` applies only to proof-producer rules",
            ),
            (
                serde_json::json!({"id": "r", "kind": "banned-call", "callees": ["fetch"], "uniqueKinds": true}),
                "`uniqueKinds` applies only to",
            ),
            (
                serde_json::json!({"id": "r", "kind": "banned-call", "callees": ["fetch"], "strictProvenance": true}),
                "`strictProvenance` applies only to",
            ),
        ];
        for (rule, expected) in cases {
            let content = serde_json::json!({"version": 1, "name": "proofs", "rules": [rule]});
            let path = write_pack(dir.path(), "proofs.json", &content.to_string());
            let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
            assert!(
                errors.iter().any(|error| error.message.contains(expected)),
                "{expected}: {errors:?}"
            );
        }
        let path = write_pack(
            dir.path(),
            "proofs.json",
            r#"{"version": 1, "name": "proofs", "rules": [
                {"id": "brands", "kind": "proof-producer", "allowedFiles": ["src/brands/**"],
                 "factories": [{"package": "effect", "export": "Brand.refined"},
                               {"module": "src/auth/proofs.ts", "export": "mintProof"}],
                 "strictProvenance": true},
                {"id": "gdp", "kind": "gdp-proof-producer", "allowedFiles": ["src/proofs/**"], "uniqueKinds": true}
            ]}"#,
        );
        let packs = load_rule_packs(dir.path(), &[path]).unwrap();
        let rules = &packs[0].rules;
        assert!(rules[0].checks_unique_kinds());
        assert!(rules[1].checks_unique_kinds());
        assert_eq!(
            rules[0]
                .proof_factories()
                .iter()
                .map(RulePackSymbol::label)
                .collect::<Vec<_>>(),
            ["effect.Brand.refined", "src/auth/proofs.ts#mintProof"]
        );
        assert_eq!(
            rules[1].proof_factories()[0].label(),
            "@gdp-ts/core.defineProof"
        );
    }

    fn write_pack(dir: &Path, name: &str, content: &str) -> String {
        std::fs::write(dir.join(name), content).unwrap();
        name.to_owned()
    }

    fn valid_pack_json() -> &'static str {
        r#"{
            "version": 1,
            "name": "team-policy",
            "description": "House rules",
            "rules": [
                {
                    "id": "no-child-process",
                    "kind": "banned-call",
                    "callees": ["child_process.*", "execa"],
                    "files": ["src/**"],
                    "exclude": ["src/tooling/**"],
                    "message": "Use the sandboxed runner instead.",
                    "severity": "error"
                },
                {
                    "id": "no-network",
                    "kind": "banned-effect",
                    "effects": ["network"],
                    "message": "Keep this package side-effect free."
                },
                {
                    "id": "no-moment",
                    "kind": "banned-import",
                    "specifiers": ["moment"],
                    "ignoreTypeOnly": true,
                    "message": "Use date-fns."
                }
            ]
        }"#
    }

    #[test]
    fn loads_valid_json_pack() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(dir.path(), "policy.json", valid_pack_json());
        let packs = load_rule_packs(dir.path(), &[path]).unwrap();
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].name, "team-policy");
        assert_eq!(packs[0].rules.len(), 3);
        assert_eq!(packs[0].rules[0].kind, RulePackRuleKind::BannedCall);
        assert_eq!(packs[0].rules[0].severity, Some(Severity::Error));
        assert_eq!(packs[0].rules[1].kind, RulePackRuleKind::BannedEffect);
        assert_eq!(packs[0].rules[1].effects, vec![EffectKind::Network]);
        assert_eq!(packs[0].rules[2].kind, RulePackRuleKind::BannedImport);
        assert!(packs[0].rules[2].ignore_type_only);
        assert_eq!(packs[0].rules[2].severity, None);
    }

    #[test]
    fn loads_jsonc_pack_with_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.jsonc",
            r#"{
                // why: keep the domain layer pure
                "version": 1,
                "name": "jsonc-policy",
                "rules": [
                    { "id": "no-console", "kind": "banned-call", "callees": ["console.*"] },
                ]
            }"#,
        );
        let packs = load_rule_packs(dir.path(), &[path]).unwrap();
        assert_eq!(packs[0].name, "jsonc-policy");
    }

    #[test]
    fn parses_zone_scoped_rules() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "domain-network", "kind": "banned-effect",
                  "effects": ["network"], "zones": ["domain"] }
            ] }"#,
        );
        let packs = load_rule_packs(dir.path(), &[path]).unwrap();
        assert_eq!(packs[0].rules[0].zones, vec!["domain"]);
    }

    #[test]
    fn validates_rule_pack_zones_against_resolved_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "domain-network", "kind": "banned-effect",
                  "effects": ["network"], "zones": ["unknown"] }
            ] }"#,
        );
        let packs = load_rule_packs(dir.path(), std::slice::from_ref(&path)).unwrap();
        let boundaries = BoundaryConfig {
            zones: vec![crate::config::BoundaryZone {
                name: "domain".to_owned(),
                patterns: vec!["src/domain/**".to_owned()],
                auto_discover: Vec::new(),
                root: None,
                public_files: vec![],
            }],
            ..BoundaryConfig::default()
        };

        let errors = validate_rule_pack_zones(dir.path(), &boundaries, &[path], &packs);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains("unknown zone 'unknown'"));
        assert!(errors[0].message.contains("configured zones: domain"));
    }

    #[test]
    fn accepts_rule_pack_zones_that_match_configured_zones() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "domain-network", "kind": "banned-effect",
                  "effects": ["network"], "zones": ["domain"] }
            ] }"#,
        );
        let packs = load_rule_packs(dir.path(), std::slice::from_ref(&path)).unwrap();
        let boundaries = BoundaryConfig {
            zones: vec![crate::config::BoundaryZone {
                name: "domain".to_owned(),
                patterns: vec!["src/domain/**".to_owned()],
                auto_discover: Vec::new(),
                root: None,
                public_files: vec![],
            }],
            ..BoundaryConfig::default()
        };

        assert!(validate_rule_pack_zones(dir.path(), &boundaries, &[path], &packs).is_empty());
    }

    #[test]
    fn accepts_rule_pack_zones_of_the_deep_modules_preset() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/features/billing")).unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "module-network", "kind": "banned-effect",
                  "effects": ["network"], "zones": ["modules/billing", "app"] }
            ] }"#,
        );
        let packs = load_rule_packs(dir.path(), std::slice::from_ref(&path)).unwrap();
        let boundaries = BoundaryConfig {
            preset: Some(crate::config::BoundaryPreset::DeepModules),
            ..BoundaryConfig::default()
        };

        assert!(validate_rule_pack_zones(dir.path(), &boundaries, &[path], &packs).is_empty());
    }

    #[test]
    fn rule_packs_without_zone_scopes_need_no_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "no-network", "kind": "banned-effect", "effects": ["network"] }
            ] }"#,
        );
        let packs = load_rule_packs(dir.path(), std::slice::from_ref(&path)).unwrap();

        assert!(
            validate_rule_pack_zones(dir.path(), &BoundaryConfig::default(), &[path], &packs)
                .is_empty()
        );
    }

    #[test]
    fn rejects_rule_pack_zones_when_boundaries_are_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "domain-network", "kind": "banned-effect",
                  "effects": ["network"], "zones": ["domain"] }
            ] }"#,
        );
        let packs = load_rule_packs(dir.path(), std::slice::from_ref(&path)).unwrap();
        let errors =
            validate_rule_pack_zones(dir.path(), &BoundaryConfig::default(), &[path], &packs);
        assert_eq!(errors.len(), 1);
        assert!(
            errors[0]
                .message
                .contains("`zones` requires configured boundary zones")
        );
    }

    #[test]
    fn rejects_unsupported_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 2, "name": "p", "rules": [
                { "id": "a", "kind": "banned-call", "callees": ["fetch"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert!(
            errors[0]
                .message
                .contains("unsupported rule pack version 2")
        );
    }

    #[test]
    fn rejects_unknown_kind_with_expected_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-thing", "callees": ["fetch"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert!(errors[0].message.contains("banned-thing"));
        assert!(errors[0].message.contains("banned-effect"));
        assert!(errors[0].message.contains("banned-call"));
        assert!(errors[0].message.contains("banned-import"));
        assert!(errors[0].message.contains("banned-export"));
    }

    #[test]
    fn rejects_unknown_field() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-call", "callees": ["fetch"], "file": ["src/**"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert!(errors[0].message.contains("file"));
    }

    #[test]
    fn rejects_empty_rules_and_empty_pack_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": " ", "rules": [] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        let joined = errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("declares no rules"));
        assert!(joined.contains("`name` must not be empty"));
    }

    #[test]
    fn rejects_pack_names_that_cannot_be_scoped_suppression_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "team/policy", "rules": [
                { "id": "no-child-process", "kind": "banned-call", "callees": ["fetch"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert!(errors[0].message.contains("pack `name` 'team/policy'"));
        assert!(errors[0].message.contains("ASCII letters"));
    }

    #[test]
    fn rejects_rule_ids_that_cannot_be_scoped_suppression_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "team-policy", "rules": [
                { "id": "no:child-process", "kind": "banned-call", "callees": ["fetch"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert!(errors[0].message.contains("rule `id` 'no:child-process'"));
        assert!(errors[0].message.contains("ASCII letters"));
    }

    #[test]
    fn rejects_duplicate_rule_ids_within_pack() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-call", "callees": ["fetch"] },
                { "id": "a", "kind": "banned-import", "specifiers": ["moment"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert!(errors[0].message.contains("duplicate rule id 'a'"));
    }

    #[test]
    fn rejects_duplicate_pack_names() {
        let dir = tempfile::tempdir().unwrap();
        let a = write_pack(
            dir.path(),
            "a.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-call", "callees": ["fetch"] }
            ] }"#,
        );
        let b = write_pack(
            dir.path(),
            "b.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "b", "kind": "banned-call", "callees": ["eval"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[a, b]).unwrap_err();
        assert!(errors[0].message.contains("rule pack name 'p'"));
    }

    #[test]
    fn rejects_cross_kind_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-call", "callees": ["fetch"],
                  "specifiers": ["moment"], "effects": ["network"], "exports": ["default"],
                  "ignoreTypeOnly": true },
                { "id": "b", "kind": "banned-import", "specifiers": ["moment"],
                  "callees": ["fetch"], "effects": ["network"], "exports": ["default"] },
                { "id": "c", "kind": "banned-effect", "effects": ["network"],
                  "callees": ["fetch"], "specifiers": ["moment"], "exports": ["default"],
                  "ignoreTypeOnly": true },
                { "id": "d", "kind": "banned-export", "exports": ["default"],
                  "callees": ["fetch"], "specifiers": ["moment"], "effects": ["network"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        let joined = errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("`specifiers` applies only to banned-import"));
        assert!(
            joined.contains("`ignoreTypeOnly` applies only to banned-import and banned-export")
        );
        assert!(joined.contains("`callees` applies only to banned-call"));
        assert!(joined.contains("`effects` applies only to banned-effect"));
        assert!(joined.contains("`exports` applies only to banned-export"));
    }

    #[test]
    fn accepts_allow_names_on_banned_import_rules() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-import", "specifiers": ["three"],
                  "allowNames": ["Vector3", "default"] }
            ] }"#,
        );
        let packs = load_rule_packs(dir.path(), &[path]).unwrap();
        assert_eq!(packs[0].rules[0].allow_names, ["Vector3", "default"]);
    }

    #[test]
    fn rejects_allow_names_on_other_kinds_and_inexact_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-call", "callees": ["fetch"], "allowNames": ["x"] },
                { "id": "b", "kind": "banned-effect", "effects": ["network"], "allowNames": ["x"] },
                { "id": "c", "kind": "banned-export", "exports": ["default"], "allowNames": ["x"] },
                { "id": "d", "kind": "gdp-proof-producer", "allowedFiles": ["src/**"], "allowNames": ["x"] },
                { "id": "e", "kind": "banned-import", "specifiers": ["three"],
                  "allowNames": ["Vector*", "*", " "] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        let joined = errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
            .join("\n");
        for id in ["a", "b", "c", "d"] {
            assert!(
                joined.contains(&format!(
                    "rule '{id}': `allowNames` applies only to banned-import rules"
                )),
                "{joined}"
            );
        }
        assert!(
            joined.contains(
                "rule 'e': `allowNames` entry `Vector*` contains `*`; entries are exact imported names, not globs"
            ),
            "{joined}"
        );
        assert!(
            joined.contains("rule 'e': `allowNames` entry `*` contains `*`"),
            "{joined}"
        );
        assert!(
            joined.contains("rule 'e': `allowNames` entries must not be empty"),
            "{joined}"
        );
    }

    #[test]
    fn rejects_missing_kind_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-call" },
                { "id": "b", "kind": "banned-import" },
                { "id": "c", "kind": "banned-effect" },
                { "id": "d", "kind": "banned-export" }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        let joined = errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("must list at least one `callees` pattern"));
        assert!(joined.contains("must list at least one `specifiers` entry"));
        assert!(joined.contains("must list at least one `effects` entry"));
        assert!(joined.contains("must list at least one `exports` entry"));
    }

    #[test]
    fn loads_banned_export_rule() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "no-default", "kind": "banned-export",
                  "exports": ["default", "internal*"], "ignoreTypeOnly": true }
            ] }"#,
        );
        let packs = load_rule_packs(dir.path(), &[path]).unwrap();
        assert_eq!(packs[0].rules[0].kind, RulePackRuleKind::BannedExport);
        assert_eq!(packs[0].rules[0].exports, vec!["default", "internal*"]);
        assert!(packs[0].rules[0].ignore_type_only);
    }

    #[test]
    fn rejects_invalid_banned_export_patterns() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "bad", "kind": "banned-export",
                  "exports": ["", "*", "a*b"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        let joined = errors
            .iter()
            .map(|e| e.message.clone())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("export pattern must not be empty"));
        assert!(joined.contains("may only use a single trailing `*` after a prefix"));
        assert!(joined.contains("may only use `*` as a single trailing prefix wildcard"));
    }

    #[test]
    fn rejects_inert_callee_patterns() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-call",
                  "callees": ["*", "a..b", "child*", "a.*.b"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert_eq!(errors.len(), 4);
    }

    #[test]
    fn rejects_glob_specifiers() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-import", "specifiers": ["moment/**"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert!(errors[0].message.contains("segment-aware, not glob"));
    }

    #[test]
    fn accepts_trailing_star_deep_import_specifier() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "no-ui-deep-imports", "kind": "banned-import",
                  "specifiers": ["@org/ui/*"] }
            ] }"#,
        );
        let packs = load_rule_packs(dir.path(), &[path]).unwrap();
        assert_eq!(packs[0].rules[0].specifiers, vec!["@org/ui/*"]);
    }

    #[test]
    fn rejects_non_trailing_star_import_specifier() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "bad-deep-imports", "kind": "banned-import",
                  "specifiers": ["@org/*/x"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert!(errors[0].message.contains("single trailing `/*`"));
    }

    #[test]
    fn rejects_traversal_globs() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_pack(
            dir.path(),
            "policy.json",
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-call", "callees": ["fetch"],
                  "files": ["../outside/**"] }
            ] }"#,
        );
        let errors = load_rule_packs(dir.path(), &[path]).unwrap_err();
        assert!(errors[0].message.contains("invalid `files` glob"));
    }

    #[test]
    fn rejects_missing_pack_file_and_bad_extension() {
        let dir = tempfile::tempdir().unwrap();
        write_pack(dir.path(), "policy.toml", "version = 1");
        let errors = load_rule_packs(
            dir.path(),
            &["missing.json".to_owned(), "policy.toml".to_owned()],
        )
        .unwrap_err();
        assert_eq!(errors.len(), 2);
        assert!(errors[0].message.contains("failed to read rule pack"));
        assert!(
            errors[1]
                .message
                .contains("unsupported rule pack extension")
        );
    }

    #[test]
    fn rejects_paths_outside_root() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("project");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(
            dir.path().join("outside.json"),
            r#"{ "version": 1, "name": "p", "rules": [
                { "id": "a", "kind": "banned-call", "callees": ["fetch"] }
            ] }"#,
        )
        .unwrap();
        let errors = load_rule_packs(&inner, &["../outside.json".to_owned()]).unwrap_err();
        assert!(errors[0].message.contains("outside the project root"));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn outside_paths_get_one_message_whether_or_not_they_exist() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("project");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(dir.path().join("outside.json"), "{}").unwrap();
        let existing = load_rule_packs(&inner, &["../outside.json".to_owned()]).unwrap_err();
        let missing = load_rule_packs(&inner, &["../missing.json".to_owned()]).unwrap_err();
        assert!(existing[0].message.contains("outside the project root"));
        assert_eq!(existing[0].message, missing[0].message);
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn rejects_a_pack_link_to_a_device_outside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/dev/null", dir.path().join("policy.json")).unwrap();
        let errors = load_rule_packs(dir.path(), &["policy.json".to_owned()]).unwrap_err();
        assert!(
            errors[0].message.contains("outside the project root"),
            "{}",
            errors[0].message
        );
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn rejects_a_pack_link_to_a_pipe_inside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new("mkfifo")
            .arg(dir.path().join("pipe"))
            .status()
            .expect("run mkfifo");
        assert!(status.success(), "mkfifo must create the test pipe");
        std::os::unix::fs::symlink("pipe", dir.path().join("policy.json")).unwrap();
        let errors = load_rule_packs(dir.path(), &["policy.json".to_owned()]).unwrap_err();
        assert!(
            errors[0].message.contains("not a regular file"),
            "{}",
            errors[0].message
        );
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_dot_dot_after_a_pack_link_is_outside_whether_or_not_the_file_exists() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dunce::canonicalize(dir.path()).unwrap();
        let root = outer.join("project");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(outer.join("policy.json"), valid_pack_json()).unwrap();
        std::os::unix::fs::symlink(&root, root.join("sub/home")).unwrap();
        let existing =
            load_rule_packs(&root, &["sub/home/../../policy.json".to_owned()]).unwrap_err();
        let missing =
            load_rule_packs(&root, &["sub/home/../../missing.json".to_owned()]).unwrap_err();
        assert!(existing[0].message.contains("outside the project root"));
        assert_eq!(existing[0].message, missing[0].message);
    }

    #[cfg(feature = "schema")]
    #[test]
    fn schema_validates_doc_example_shape() {
        let schema = RulePackDef::json_schema();
        for key in ["version", "name", "rules"] {
            assert!(schema["properties"].get(key).is_some(), "missing {key}");
        }

        let pack: RulePackDef = serde_json::from_str(valid_pack_json()).unwrap();
        assert_eq!(pack.version, 1);
    }
}

#[cfg(test)]
#[path = "rule_pack_budget_tests.rs"]
mod budget_tests;
