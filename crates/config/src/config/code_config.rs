//! Executable code-config (`fallow.config.{ts,mts,js,mjs}`) contracts, trust
//! policy, evaluator trait, and typed evaluation state.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::rules::Severity;

/// Environment variable controlling code-config execution trust (`allow` or `deny`).
pub const CODE_CONFIG_ENV: &str = "FALLOW_CODE_CONFIG";

/// Trust policy governing whether Fallow executes `fallow.config.{ts,mts,js,mjs}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeConfigTrust {
    /// Default in 4.x on the CLI when neither `--code-config` nor
    /// `FALLOW_CODE_CONFIG` is set: discovered code configs are not executed
    /// (discovery emits a notice and keeps searching parent directories), while
    /// an explicit code config path fails with `FALLOW_CODE_CONFIG_UNTRUSTED`.
    #[default]
    Unset,
    /// Permit evaluating code configs in a worker child process.
    Allow,
    /// Explicitly refuse discovered and explicit code configs with exit 2
    /// (`FALLOW_CODE_CONFIG_UNTRUSTED`).
    Deny,
}

impl CodeConfigTrust {
    /// Canonical lowercase string form for CLI flags, env vars, and diagnostics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unset => "unset",
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }
}

/// Parses an explicit `allow` or `deny` trust value (trimmed, ASCII case-insensitive).
#[must_use]
pub fn parse_code_config_trust_value(raw: &str) -> Option<CodeConfigTrust> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("allow") {
        Some(CodeConfigTrust::Allow)
    } else if trimmed.eq_ignore_ascii_case("deny") {
        Some(CodeConfigTrust::Deny)
    } else {
        None
    }
}

/// Request passed to a [`CodeConfigEvaluator`].
#[derive(Debug)]
pub struct CodeConfigRequest<'a> {
    /// Canonical path to the code config file to evaluate.
    pub path: &'a Path,
    /// Project root directory for the evaluation context.
    pub root: &'a Path,
}

/// Metadata for a custom rule extracted from `customRules` in a code config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRuleMeta {
    /// Rule namespace (maps to `PolicyViolation.pack`).
    pub namespace: String,
    /// Rule identifier (maps to `PolicyViolation.rule_id`).
    pub id: String,
    /// Configured default severity (`None` inherits `rules."policy-violation"`).
    pub severity: Option<Severity>,
    /// Root-relative inclusion globs (empty means all files).
    pub files: Vec<String>,
    /// Root-relative exclusion globs.
    pub exclude: Vec<String>,
}

/// Manifest of code-only extensions returned alongside the evaluated static config IR.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeManifest {
    /// Custom rules sorted by `(namespace, id)`.
    pub rules: Vec<CodeRuleMeta>,
}

/// One local module or `ctx.fs` file read during code-config evaluation, with
/// its read-time SHA-256 hex digest (`None` when the file did not exist).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeFileInput {
    /// Absolute path to the file.
    pub path: PathBuf,
    /// SHA-256 hex digest taken at read time, or `None` when absent.
    pub sha256: Option<String>,
}

/// One `ctx.fs.glob` query recorded during code-config evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeGlobInput {
    /// Glob pattern key (patterns joined with `\0`).
    pub pattern: String,
    /// SHA-256 hex digest of the sorted match list.
    pub sha256: String,
}

/// One environment variable read through `ctx.env.get` during code-config
/// evaluation, recording only a hash of its value (never raw secret text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeEnvInput {
    /// Environment variable name.
    pub name: String,
    /// SHA-256 hex digest of the value, or `None` when unset.
    pub sha256: Option<String>,
}

/// One discovered workspace passed to `ctx.workspaces` during code-config
/// evaluation.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CodeWorkspaceInput {
    /// Workspace package name.
    pub name: String,
    /// Root-relative workspace path using forward slashes.
    pub root: String,
}

/// All filesystem, module, environment, and workspace inputs observed while
/// evaluating a code config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeInputs {
    /// Local module files loaded by the config, sorted by path.
    pub modules: Vec<CodeFileInput>,
    /// Project files read through `ctx.fs`, sorted by path.
    pub files: Vec<CodeFileInput>,
    /// Glob queries executed through `ctx.fs.glob`, sorted by pattern.
    pub globs: Vec<CodeGlobInput>,
    /// Environment variables read through `ctx.env.get`, sorted by name.
    pub env: Vec<CodeEnvInput>,
    /// Discovered workspaces passed to `ctx.workspaces`, sorted by `(root, name)`.
    pub workspaces: Vec<CodeWorkspaceInput>,
    /// Whether the config imported at least one bare package specifier.
    pub bare_imports: bool,
}

/// JavaScript runtime information reported by the worker for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRuntimeInfo {
    /// Runtime family (`"node"`, `"bun"`, or `"deno"`).
    pub name: String,
    /// Runtime version string.
    pub version: String,
}

/// One local `extends` file observed while loading a code config, capturing
/// its lexical path, resolved canonical target, and read-time bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeExtendsSnapshot {
    /// Lexical absolute path as referenced in `extends` (preserves symlinks).
    pub path: PathBuf,
    /// Resolved canonical target at parse time, if resolvable.
    pub canonical: Option<PathBuf>,
    /// File bytes captured at parse time, if readable within the size bound.
    pub bytes: Option<Vec<u8>>,
}

/// Non-JSON state attached to a loaded [`crate::FallowConfig`] and
/// [`crate::ResolvedConfig`] produced from a code config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeConfigState {
    /// Manifest of code-only extensions (such as Phase 3 custom rules).
    pub manifest: CodeManifest,
    /// Tracked module, file, and glob inputs for watch/LSP invalidation and audit triggers.
    pub inputs: CodeInputs,
    /// Runtime that evaluated the config.
    pub runtime: CodeRuntimeInfo,
    /// Canonical path to the evaluated code config file.
    pub config_path: PathBuf,
    /// Additional module-resolution fallback roots captured from the host.
    pub fallback_roots: Vec<PathBuf>,
    /// Local `extends` files resolved after evaluating the code config,
    /// capturing each lexical entry path, canonical target, and parse-time bytes.
    pub extends_files: Vec<CodeExtendsSnapshot>,
    /// Whether the worker had `module.registerHooks` active during evaluation.
    pub load_hook: bool,
    /// Pre-config worker cache directory resolved from CLI or environment.
    pub worker_cache_dir: Option<PathBuf>,
}

impl CodeConfigState {
    /// Stable digest covering custom rules and every tracked module, file,
    /// glob, and `ctx.env.get` input. Returns `None` when `manifest.rules` is
    /// empty so JSON configs and code configs without `customRules` keep their
    /// existing `af1:` identity unchanged.
    #[must_use]
    pub fn code_digest(&self, root: &Path) -> Option<String> {
        if self.manifest.rules.is_empty() {
            return None;
        }
        let mut parts: Vec<String> = Vec::new();
        parts.push("code-rules-v1".to_owned());
        for rule in &self.manifest.rules {
            parts.push(format!(
                "rule:{}/{}:{}:{}:{}",
                rule.namespace,
                rule.id,
                rule.severity.map_or("inherit", |s| match s {
                    Severity::Error => "error",
                    Severity::Warn => "warn",
                    Severity::Off => "off",
                }),
                rule.files.join(","),
                rule.exclude.join(","),
            ));
        }
        let canonical_root = dunce::canonicalize(root).ok();
        let config_dir = self.config_path.parent();
        let norm_path = |p: &Path| -> String {
            let rel = canonical_root
                .as_deref()
                .and_then(|base| p.strip_prefix(base).ok())
                .or_else(|| p.strip_prefix(root).ok())
                .or_else(|| config_dir.and_then(|base| p.strip_prefix(base).ok()))
                .unwrap_or(p);
            rel.to_string_lossy().replace('\\', "/")
        };
        for module in &self.inputs.modules {
            parts.push(format!(
                "mod:{}:{}",
                norm_path(&module.path),
                module.sha256.as_deref().unwrap_or("<missing>"),
            ));
        }
        for file in &self.inputs.files {
            parts.push(format!(
                "file:{}:{}",
                norm_path(&file.path),
                file.sha256.as_deref().unwrap_or("<missing>"),
            ));
        }
        for glob in &self.inputs.globs {
            parts.push(format!("glob:{}:{}", glob.pattern, glob.sha256));
        }
        for env in &self.inputs.env {
            parts.push(format!(
                "env:{}:{}",
                env.name,
                env.sha256.as_deref().unwrap_or("<unset>"),
            ));
        }
        for ws in &self.inputs.workspaces {
            parts.push(format!("ws:{}:{}", ws.root, ws.name));
        }
        let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
        Some(fallow_types::identity::fnv1a64_parts(&refs))
    }
}

/// Validates custom-rule namespaces, ids, globs, and collisions with reserved
/// or configured rule-pack names.
///
/// # Errors
///
/// Returns a [`CodeConfigError`] with [`CodeConfigErrorKind::InvalidExport`] on
/// invalid identifiers, duplicate `(namespace, id)` pairs, bad globs, or
/// collisions with `banned-dependencies` or any pack name in `pack_names`.
pub fn validate_code_custom_rules(
    config_path: &Path,
    rules: &[CodeRuleMeta],
    pack_names: &[&str],
) -> Result<(), Box<CodeConfigError>> {
    let invalid = |message: String| {
        Box::new(CodeConfigError {
            kind: CodeConfigErrorKind::InvalidExport,
            path: config_path.to_path_buf(),
            message,
            hint: None,
            location: None,
            stderr_tail: None,
            inputs: None,
        })
    };
    let mut seen: rustc_hash::FxHashSet<(&str, &str)> = rustc_hash::FxHashSet::default();
    for rule in rules {
        if !fallow_types::suppress::is_valid_policy_identifier(&rule.namespace) {
            return Err(invalid(format!(
                "custom rule namespace '{}' is invalid; use lowercase ASCII letters, digits, hyphens, or underscores",
                rule.namespace
            )));
        }
        if !fallow_types::suppress::is_valid_policy_identifier(&rule.id) {
            return Err(invalid(format!(
                "custom rule id '{}' in namespace '{}' is invalid; use lowercase ASCII letters, digits, hyphens, or underscores",
                rule.id, rule.namespace
            )));
        }
        if rule.namespace == fallow_types::suppress::BANNED_DEPENDENCIES_PACK {
            return Err(invalid(format!(
                "custom rule namespace '{}' is reserved for top-level `bannedDependencies`",
                rule.namespace
            )));
        }
        if pack_names.contains(&rule.namespace.as_str()) {
            return Err(invalid(format!(
                "custom rule namespace '{}' collides with configured rule pack '{}'",
                rule.namespace, rule.namespace
            )));
        }
        if !seen.insert((rule.namespace.as_str(), rule.id.as_str())) {
            return Err(invalid(format!(
                "duplicate custom rule '{}/{}'; each custom rule must have a unique namespace/id pair",
                rule.namespace, rule.id
            )));
        }
        for glob in rule.files.iter().chain(rule.exclude.iter()) {
            if let Err(err) = crate::compile_path_glob(glob) {
                return Err(invalid(format!(
                    "custom rule '{}/{}' has invalid glob '{}': {err}",
                    rule.namespace, rule.id, glob
                )));
            }
        }
    }
    Ok(())
}

/// Output of one successful [`CodeConfigEvaluator::evaluate`] call.
#[derive(Debug, Clone)]
pub struct CodeConfigEvaluation {
    /// Evaluated static config JSON value ready for `extends` merging and deserialization.
    pub config: serde_json::Value,
    /// Non-JSON state (manifest, tracked inputs, runtime metadata).
    pub state: CodeConfigState,
}

/// Source location associated with a code-config evaluation error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeConfigErrorLocation {
    /// Path to the file where the error occurred.
    pub path: PathBuf,
    /// 1-based line number.
    pub line: u32,
    /// 1-based column number.
    pub col: u32,
}

/// Structured error categories for code-config loading and evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeConfigErrorKind {
    /// Trust policy refused execution of the code config.
    Untrusted,
    /// No supported JS runtime (`node`, `bun`, or `deno`) was found on `PATH`.
    RuntimeNotFound,
    /// Found JS runtime is below the minimum supported version floor.
    RuntimeTooOld,
    /// User code threw during evaluation.
    EvalFailed,
    /// Missing default export or non-JSON value in evaluated config.
    InvalidExport,
    /// Worker startup or evaluation exceeded its time limit.
    Timeout,
    /// Worker crashed, violated protocol framing, or failed integrity verification.
    Protocol,
    /// An `extends` entry targeted a code config file.
    Extends,
    /// A custom rule `check(ctx)` function threw an unhandled error.
    RuleFailed,
}

impl CodeConfigErrorKind {
    /// Stable public error code string for JSON, CLI, LSP, and MCP surfaces.
    #[must_use]
    pub const fn error_code(self) -> &'static str {
        match self {
            Self::Untrusted => "FALLOW_CODE_CONFIG_UNTRUSTED",
            Self::RuntimeNotFound => "FALLOW_CODE_RUNTIME_NOT_FOUND",
            Self::RuntimeTooOld => "FALLOW_CODE_RUNTIME_TOO_OLD",
            Self::EvalFailed => "FALLOW_CODE_CONFIG_EVAL_FAILED",
            Self::InvalidExport => "FALLOW_CODE_CONFIG_INVALID_EXPORT",
            Self::Timeout => "FALLOW_CODE_CONFIG_TIMEOUT",
            Self::Protocol => "FALLOW_CODE_CONFIG_PROTOCOL",
            Self::Extends => "FALLOW_CODE_CONFIG_EXTENDS",
            Self::RuleFailed => "FALLOW_CODE_RULE_FAILED",
        }
    }

    /// Whether this error kind quotes no user config text and can safely pass
    /// its help text through outside-root redaction.
    #[must_use]
    pub const fn is_safe_unredacted(self) -> bool {
        matches!(
            self,
            Self::Untrusted | Self::RuntimeNotFound | Self::RuntimeTooOld | Self::Timeout
        )
    }
}

/// Typed error returned by [`CodeConfigEvaluator::evaluate`] and carried through
/// `miette::Report` from `FallowConfig::load_for_root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeConfigError {
    /// Structured error category.
    pub kind: CodeConfigErrorKind,
    /// Config file path being loaded.
    pub path: PathBuf,
    /// Primary error message.
    pub message: String,
    /// Optional actionable help text.
    pub hint: Option<String>,
    /// Optional source location inside the config or helper module.
    pub location: Option<CodeConfigErrorLocation>,
    /// Optional bounded stderr tail (never exposed on MCP or LSP).
    pub stderr_tail: Option<String>,
    /// Tracked config inputs observed before an evaluation failure, when available.
    pub inputs: Option<Box<CodeInputs>>,
}

impl CodeConfigError {
    /// Constructs an `Untrusted` error for `path`.
    #[must_use]
    pub fn untrusted(path: &Path) -> Self {
        Self {
            kind: CodeConfigErrorKind::Untrusted,
            path: path.to_path_buf(),
            message: format!(
                "Refusing to execute code config {}: code config execution is not trusted.",
                path.display()
            ),
            hint: Some(
                "Pass --code-config allow or set FALLOW_CODE_CONFIG=allow to run JavaScript/TypeScript configs."
                    .to_owned(),
            ),
            location: None,
            stderr_tail: None,
            inputs: None,
        }
    }

    /// Constructs an `Extends` error for a code config referenced in `extends`.
    #[must_use]
    pub fn extends(path: &Path) -> Self {
        Self {
            kind: CodeConfigErrorKind::Extends,
            path: path.to_path_buf(),
            message: format!(
                "Cannot extend code config file {}: `extends` supports static JSON, TOML, npm:, and https:// configs only.",
                path.display()
            ),
            hint: Some("Import the file from fallow.config.ts instead.".to_owned()),
            location: None,
            stderr_tail: None,
            inputs: None,
        }
    }
}

impl fmt::Display for CodeConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CodeConfigError {}

impl miette::Diagnostic for CodeConfigError {
    fn code<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        Some(Box::new(self.kind.error_code()))
    }

    fn help<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        self.hint
            .as_deref()
            .map(|hint| Box::new(hint) as Box<dyn fmt::Display + 'a>)
    }
}

/// Extracts a [`CodeConfigError`] from a `miette::Report` returned by
/// `FallowConfig::load*` without requiring callers to depend on `miette`.
#[must_use]
pub fn code_error_from_report(report: &miette::Report) -> Option<&CodeConfigError> {
    report.downcast_ref::<CodeConfigError>()
}

/// Host-injected evaluator for executable code config files.
pub trait CodeConfigEvaluator: Send + Sync + fmt::Debug {
    /// Evaluates the code config described by `request`.
    ///
    /// # Errors
    ///
    /// Returns a [`CodeConfigError`] when runtime discovery, worker execution,
    /// or JSON validation fails.
    fn evaluate(
        &self,
        request: &CodeConfigRequest<'_>,
    ) -> Result<CodeConfigEvaluation, Box<CodeConfigError>>;
}

/// Access policy and evaluator handle for code config files during loading.
#[derive(Debug, Clone, Default)]
pub enum CodeConfigAccess {
    /// 4.x CLI default: skip discovered code configs (keep parent climb),
    /// reject explicit code configs with [`CodeConfigErrorKind::Untrusted`].
    #[default]
    Unset,
    /// Refuse both discovered and explicit code configs with
    /// [`CodeConfigErrorKind::Untrusted`].
    Denied,
    /// Evaluate code configs using the supplied host evaluator.
    Evaluate(Arc<dyn CodeConfigEvaluator>),
}

impl CodeConfigAccess {
    /// Corresponding [`CodeConfigTrust`] state.
    #[must_use]
    pub const fn trust(&self) -> CodeConfigTrust {
        match self {
            Self::Unset => CodeConfigTrust::Unset,
            Self::Denied => CodeConfigTrust::Deny,
            Self::Evaluate(_) => CodeConfigTrust::Allow,
        }
    }
}
