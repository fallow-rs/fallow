use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;
use serde::{Deserialize, Serialize};

use crate::config::{BoundaryConfig, Severity};

/// Helper for `serde` defaults that are `true`.
const fn default_true() -> bool {
    true
}

/// Helper for `skip_serializing_if` on boolean fields defaulting to `true`.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires &T"
)]
const fn is_true(value: &bool) -> bool {
    *value
}

/// One entry in `rulePacks`: either a project-root-relative path to a `.json`
/// or `.jsonc` rule-pack file, or an inline [`RulePackDef`] object.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum RulePackRef {
    /// Path to a standalone JSON or JSONC rule-pack file.
    Path(String),
    /// Inline rule-pack definition embedded directly in config (for example
    /// returned from `fallow.config.ts`).
    Inline(Box<RulePackDef>),
}

impl RulePackRef {
    /// Returns the file path when this entry references an external pack file.
    #[must_use]
    pub fn as_path(&self) -> Option<&str> {
        match self {
            Self::Path(path) => Some(path.as_str()),
            Self::Inline(_) => None,
        }
    }

    /// Returns the inline pack definition when this entry is embedded inline.
    #[must_use]
    pub fn as_inline(&self) -> Option<&RulePackDef> {
        match self {
            Self::Path(_) => None,
            Self::Inline(def) => Some(def),
        }
    }

    /// Stable label used in diagnostics, zone validation, and source tracking.
    #[must_use]
    pub fn source_label(&self) -> String {
        match self {
            Self::Path(path) => path.clone(),
            Self::Inline(def) => format!("<inline:{}>", def.name),
        }
    }
}

impl From<String> for RulePackRef {
    fn from(path: String) -> Self {
        Self::Path(path)
    }
}

impl From<&str> for RulePackRef {
    fn from(path: &str) -> Self {
        Self::Path(path.to_owned())
    }
}

impl<'de> Deserialize<'de> for RulePackRef {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct RulePackRefVisitor;

        impl<'de> serde::de::Visitor<'de> for RulePackRefVisitor {
            type Value = RulePackRef;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a rule-pack file path string or an inline rule-pack object")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(RulePackRef::Path(value.to_owned()))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(RulePackRef::Path(value))
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let def =
                    RulePackDef::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                Ok(RulePackRef::Inline(Box::new(def)))
            }
        }

        deserializer.deserialize_any(RulePackRefVisitor)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for RulePackRef {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("RulePackRef")
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let string_schema = generator.subschema_for::<String>();
        let inline_schema = generator.subschema_for::<RulePackDef>();
        schemars::json_schema!({
            "description": "Path to a JSON/JSONC rule-pack file or an inline rule-pack object.",
            "anyOf": [string_schema, inline_schema]
        })
    }
}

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
    /// Path of the module that exports the symbol, such as
    /// `src/auth/proofs.ts`, relative to the directory of the config file. Fallow follows re-exports of this module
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
    /// segments, relative to the directory of the config file.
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
    /// specifier. For an import deny list, use `denyNames`. For a call-site
    /// ban, use `banned-call` with `three.Mesh`. `banned-call` reports calls
    /// and `new` expressions; it does not report imports, re-exports,
    /// `extends Mesh`, or value references.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_names: Vec<String>,
    /// Imported names that a matched specifier must not bind (`banned-import`
    /// only). Mutually exclusive with `allowNames`. Each entry is an exact
    /// imported name, with no globs. `"default"` bans a default import.
    /// Namespace imports, star re-exports, and non-destructured `require()` or
    /// `import()` forms always report because fallow cannot prove they exclude
    /// the denied names; side-effect imports (`import "pkg"`) do not report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_names: Vec<String>,
    /// Whether `specifiers` entries in a `banned-import` rule also match
    /// subpaths (default: `true`). Set to `false` to match only the exact
    /// specifier (for example `"effect"` without matching `"effect/Schema"`).
    /// Applies only to `banned-import` rules and cannot be combined with a
    /// trailing `/*` specifier pattern.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub match_subpaths: bool,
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
    /// Globs, relative to the directory of the config file, of the files that
    /// are allowed to call the factories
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
    /// Optional include globs, relative to the directory of the config file.
    /// Empty or absent means the rule applies to every analyzed file.
    /// A single `*` stays within one path segment; use `**` to match across directories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Optional exclude globs, relative to the directory of the config file,
    /// applied after `files`.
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

/// A declarative rule pack loaded from a standalone JSON or JSONC file or
/// embedded inline in the `rulePacks` config key.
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
        write!(
            f,
            "{}: {}",
            fallow_types::display_text::display_path(&self.path),
            fallow_types::display_text::display_text(&self.message)
        )
    }
}

/// Load and validate every rule pack listed in the `rulePacks` config key.
///
/// Paths are relative to `root`. Every failure is collected (missing file,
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
    pack_refs: &[RulePackRef],
) -> Result<Vec<RulePackDef>, Vec<RulePackError>> {
    let mut packs = Vec::new();
    let mut pack_sources: Vec<String> = Vec::new();
    let mut errors = Vec::new();
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());

    let mut seen_paths: FxHashSet<PathBuf> = FxHashSet::default();
    let mut repeated_paths: FxHashSet<PathBuf> = FxHashSet::default();
    for entry in pack_refs {
        match entry {
            RulePackRef::Path(path_str) => {
                let path = root.join(path_str);
                let key = dunce::canonicalize(&path).unwrap_or_else(|_| path.clone());
                if seen_paths.insert(key.clone()) {
                    let before = packs.len();
                    load_one_rule_pack(root, path_str, &canonical_root, &mut packs, &mut errors);
                    if packs.len() > before {
                        pack_sources.push(path_str.clone());
                    }
                } else if repeated_paths.insert(key) {
                    errors.push(RulePackError {
                        path,
                        message: "rule pack is listed more than once in `rulePacks`".to_owned(),
                    });
                }
            }
            RulePackRef::Inline(def) => {
                let source = entry.source_label();
                let label = root.join(&source);
                let before = errors.len();
                validate_pack(def, &label, &mut errors);
                if errors.len() == before {
                    packs.push((**def).clone());
                    pack_sources.push(source);
                }
            }
        }
    }

    push_duplicate_pack_name_errors(root, &packs, &pack_sources, &mut errors);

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
    pack_refs: &[RulePackRef],
    packs: &[RulePackDef],
) -> Vec<RulePackError> {
    validate_rule_pack_zones_from(root, root, boundaries, pack_refs, packs)
}

/// Validate rule-pack `zones` references against boundary zones expanded on
/// `root`, reporting pack paths under `rule_pack_root`.
#[must_use]
pub fn validate_rule_pack_zones_from(
    root: &Path,
    rule_pack_root: &Path,
    boundaries: &BoundaryConfig,
    pack_refs: &[RulePackRef],
    packs: &[RulePackDef],
) -> Vec<RulePackError> {
    if packs
        .iter()
        .all(|pack| pack.rules.iter().all(|rule| rule.zones.is_empty()))
    {
        return Vec::new();
    }
    let zone_names = expanded_zone_names(boundaries.clone(), root);
    zone_reference_errors(rule_pack_root, pack_refs, packs, &zone_names)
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
    pack_refs: &[RulePackRef],
    packs: &[RulePackDef],
    zone_names: &[String],
) -> Vec<RulePackError> {
    let configured_zones: FxHashSet<&str> = zone_names.iter().map(String::as_str).collect();
    let configured_zone_list = configured_zone_list(&configured_zones);

    let mut errors = Vec::new();
    for (pack_index, pack) in packs.iter().enumerate() {
        let path = pack_refs.get(pack_index).map_or_else(
            || root.to_path_buf(),
            |entry| root.join(entry.source_label()),
        );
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
    let content = match fallow_io::read_guard::read_to_string_inside(
        canonical_root,
        &path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    ) {
        Ok(content) => content,
        Err(fallow_io::read_guard::ReadRefusal::OutsideRoot { .. }) => {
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
    pack_sources: &[String],
    errors: &mut Vec<RulePackError>,
) {
    let mut seen_names: rustc_hash::FxHashMap<&str, &str> = rustc_hash::FxHashMap::default();
    for (pack, source) in packs.iter().zip(pack_sources.iter()) {
        if let Some(first_source) = seen_names.insert(pack.name.as_str(), source.as_str()) {
            errors.push(RulePackError {
                path: root.join(source),
                message: format!(
                    "rule pack name '{}' is declared by both '{}' and '{}'; pack names must be \
                     unique because findings are identified as '<pack>/<rule-id>'",
                    pack.name, first_source, source
                ),
            });
        }
    }
}

/// Validate a parsed pack. Pushes one error per problem so a pack with three
/// bad rules reports all three.
#[path = "rule_pack_validate.rs"]
mod validate;
use validate::validate_pack;

#[cfg(test)]
#[path = "rule_pack_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "rule_pack_budget_tests.rs"]
mod budget_tests;
