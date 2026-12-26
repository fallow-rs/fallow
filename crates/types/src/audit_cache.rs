//! Typed audit cache-key inputs.

use serde::Serialize;

use crate::source_fingerprint::SourceFingerprint;

/// Filesystem state of one bounded audit context input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditContextPathState {
    /// The path does not exist.
    Missing,
    /// The path exists and was read successfully.
    Present,
    /// The path exists, but its metadata or contents could not be read.
    Unreadable(String),
}

/// Fingerprint of one file that can affect base-worktree resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditContextFileFingerprint {
    /// Project-root-relative, forward-slash path.
    pub path: String,
    /// Presence or read-error state.
    pub state: AuditContextPathState,
    /// Source metadata when readable.
    pub source: Option<SourceFingerprint>,
    /// Stable content hash when readable.
    pub content_hash: Option<String>,
}

/// Fingerprint of one host directory materialized into an audit base worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditContextDirectoryFingerprint {
    /// Directory name relative to the analysis root.
    pub name: String,
    /// Presence or metadata-error state.
    pub state: AuditContextPathState,
    /// Canonical source identity when available.
    pub canonical_path: Option<String>,
    /// Root directory metadata when readable.
    pub source: Option<SourceFingerprint>,
    /// Bounded marker files whose contents affect resolution.
    pub markers: Vec<AuditContextFileFingerprint>,
}

/// One workspace package symlink inside a materialized `node_modules`
/// directory that the base snapshot rewrites to point into the snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditWorkspaceLinkFingerprint {
    /// Materialized `node_modules` directory relative to the analysis root.
    pub slot: String,
    /// Symlink name relative to `slot` (for example `sib` or `@scope/sib`).
    pub link: String,
    /// Linked workspace package directory relative to the analysis root.
    pub target: String,
}

/// Bounded fingerprint of the Git-ignored outputs inside one linked
/// workspace package that the base snapshot shares with the checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditIgnoredPackageFingerprint {
    /// Package directory relative to the analysis root, forward-slash separated.
    pub package: String,
    /// Number of entries hashed below the package's ignored outputs.
    pub entry_count: u64,
    /// Stable hash over the sorted relative paths and metadata fingerprints
    /// of entries below the package's ignored outputs.
    pub digest: String,
    /// True when traversal hit the entry or depth cap or failed to enumerate a
    /// directory or entry, so the digest does not cover every file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

/// The installed files that a cached base result depends on. The result is
/// valid only while each record still holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct InstalledContextRecord {
    /// The files that the run read, sorted by path.
    pub files: Vec<InstalledFileRecord>,
    /// The `extends` lookups of installed presets, sorted.
    pub lookups: Vec<InstalledLookupRecord>,
}

/// One `extends` lookup of an installed tsconfig preset.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, bitcode::Encode, bitcode::Decode)]
pub struct InstalledLookupRecord {
    /// Absolute path of the folder of the config with the specifier.
    pub config_dir: String,
    /// The specifier as the config wrote it.
    pub specifier: String,
    /// The resolved target, or `None` when the lookup found no file.
    pub target: Option<String>,
}

/// One installed file that a cached base result depends on, with the state
/// that the run saw when it read the file.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct InstalledFileRecord {
    /// Absolute path that the reader asked for. It can go through links.
    pub path: String,
    /// Modification time (see [`SourceFingerprint::mtime_ns`]).
    pub mtime_ns: u64,
    /// Inode change time (see [`SourceFingerprint::ctime_ns`]). `0` when only
    /// the content hash can prove that the file is the same.
    pub ctime_ns: u64,
    /// File size in bytes.
    pub file_size: u64,
    /// xxh3 hash of the content.
    pub content_hash: u64,
}

/// Bounded host context shared with an audit base worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditMaterializedContextFingerprint {
    /// Current package-manager lockfiles at the analysis root.
    pub lockfiles: Vec<AuditContextFileFingerprint>,
    /// Dependency and generated-context directories shared with the base view.
    pub directories: Vec<AuditContextDirectoryFingerprint>,
    /// Workspace package symlinks discovered in materialized `node_modules`
    /// directories, sorted by `(slot, link, target)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_links: Vec<AuditWorkspaceLinkFingerprint>,
    /// Git-ignored outputs inside linked workspace packages shared with the
    /// base view.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored_outputs: Vec<AuditIgnoredPackageFingerprint>,
}

/// Fingerprint of one rule pack file read from the head root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditRulePackFingerprint {
    /// Configured path in `rulePacks`.
    pub path: String,
    /// Stable content hash when readable inside the head root.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
}

/// Fingerprint of the resolved config that can affect audit output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditConfigFingerprint {
    /// Path of the config file that was loaded, or `None` when no config exists.
    pub path: Option<String>,
    /// Stable hash of the resolved config object.
    pub resolved_hash: Option<String>,
    /// Fingerprints of the configured head rule packs, in config order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rule_packs: Vec<AuditRulePackFingerprint>,
}

/// Fingerprint of the coverage input of the base pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditCoverageFingerprint {
    /// The coverage path that the base pass gets.
    pub path: String,
    /// Each file that the coverage reader selects for `path`, in the order
    /// of the reader.
    pub files: Vec<AuditCoverageFileFingerprint>,
    /// The selection error, when the reader selects no file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Fingerprint of one selected coverage file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditCoverageFileFingerprint {
    /// Path of the selected file.
    pub path: String,
    /// Metadata freshness of the file, when it was readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceFingerprint>,
    /// Stable content hash of the file, when it was readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
    /// File length in bytes, when it was readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub len: Option<usize>,
    /// I/O error kind, when the file was not readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The type-aware selection of a base pass that runs the type-aware
/// companion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditTypeAwareFingerprint {
    /// The TypeScript project configs, in the order of the run.
    pub projects: Vec<String>,
    /// The completeness policy.
    pub require: String,
}

/// Typed payload hashed to address an audit base-snapshot cache entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The cache format stores each field separately"
)]
pub struct AuditCacheKeyPayload {
    /// Audit base snapshot cache schema version.
    pub cache_version: u32,
    /// Fallow CLI version that produced the key.
    pub cli_version: String,
    /// Resolved git SHA for the base ref.
    pub base_sha: String,
    /// Config fingerprint.
    pub config_file: AuditConfigFingerprint,
    /// Changed files normalized to git-root-relative, forward-slash paths.
    pub changed_files: Vec<String>,
    /// Host dependency and generated context materialized into the base view.
    pub materialized_context: AuditMaterializedContextFingerprint,
    /// Global production mode.
    pub production: bool,
    /// Dead-code-specific production override.
    pub production_dead_code: Option<bool>,
    /// Health-specific production override.
    pub production_health: Option<bool>,
    /// Duplication-specific production override.
    pub production_duplication: Option<bool>,
    /// Workspace filters.
    pub workspace: Option<Vec<String>>,
    /// Changed-workspaces base ref, when enabled.
    pub changed_workspaces: Option<String>,
    /// Grouping mode.
    pub group_by: Option<String>,
    /// Whether entry exports are analyzed.
    pub include_entry_exports: bool,
    /// Keep the export and member findings of unused files (`--show-cascade`).
    pub show_cascade: bool,
    /// Whether the base pass ran for the review brief (`--brief`). Only a
    /// brief base pass computes the public-export set of the snapshot.
    pub brief: bool,
    /// Normalized `--critical-entry` selectors of a brief base pass. A base
    /// pass records the eager closure of each one. An empty list stays out
    /// of the key bytes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub critical_entries: Vec<String>,
    /// CRAP threshold override.
    pub max_crap: Option<f64>,
    /// Coverage input fingerprint.
    pub coverage: Option<AuditCoverageFingerprint>,
    /// Coverage root override.
    pub coverage_root: Option<String>,
    /// Whether audit ran the dead-code sub-analysis for the base snapshot.
    pub dead_code: bool,
    /// Whether audit ran the health sub-analysis for the base snapshot.
    pub health: bool,
    /// Whether audit ran the duplication sub-analysis for the base snapshot.
    pub duplication: bool,
    /// Which dead-code findings the selection keeps: `all`, `only` (the
    /// architecture findings) or `exclude` (all but the architecture findings).
    pub architecture: String,
    /// Whether audit health computed styling keys for the base snapshot.
    pub css: bool,
    /// Whether audit health used deep CSS analysis for the base snapshot.
    pub css_deep: bool,
    /// Experimental type-aware backend selection. The default backend leaves
    /// it out, so the key bytes of a default run do not change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_aware_backend: Option<String>,
    /// Whether trusted external code execution (TypeScript content mappers) is
    /// enabled for the type-aware pass. Left out when false so default key
    /// bytes do not change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub type_aware_run_external_code: bool,
    /// The effective type-aware selection. A syntactic base pass leaves
    /// it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_aware: Option<AuditTypeAwareFingerprint>,
}

/// Builder for audit base-snapshot cache keys.
#[derive(Debug, Clone)]
pub struct AuditCacheKeyBuilder {
    payload: AuditCacheKeyPayload,
}

impl AuditCacheKeyBuilder {
    /// Start a cache-key payload with the invariant identity fields.
    #[must_use]
    pub fn new(
        cache_version: u32,
        cli_version: impl Into<String>,
        base_sha: impl Into<String>,
        config_file: AuditConfigFingerprint,
        changed_files: Vec<String>,
        materialized_context: AuditMaterializedContextFingerprint,
    ) -> Self {
        Self {
            payload: AuditCacheKeyPayload {
                cache_version,
                cli_version: cli_version.into(),
                base_sha: base_sha.into(),
                config_file,
                changed_files,
                materialized_context,
                production: false,
                production_dead_code: None,
                production_health: None,
                production_duplication: None,
                workspace: None,
                changed_workspaces: None,
                group_by: None,
                include_entry_exports: false,
                show_cascade: false,
                brief: false,
                critical_entries: Vec::new(),
                max_crap: None,
                coverage: None,
                coverage_root: None,
                dead_code: true,
                health: true,
                duplication: true,
                architecture: "all".to_string(),
                css: false,
                css_deep: false,
                type_aware_backend: None,
                type_aware_run_external_code: false,
                type_aware: None,
            },
        }
    }

    /// Set production-mode options.
    #[must_use]
    pub const fn production(
        mut self,
        production: bool,
        dead_code: Option<bool>,
        health: Option<bool>,
        duplication: Option<bool>,
    ) -> Self {
        self.payload.production = production;
        self.payload.production_dead_code = dead_code;
        self.payload.production_health = health;
        self.payload.production_duplication = duplication;
        self
    }

    /// Set scope and grouping options.
    #[must_use]
    pub fn scope(
        mut self,
        workspace: Option<Vec<String>>,
        changed_workspaces: Option<String>,
        group_by: Option<String>,
        include_entry_exports: bool,
    ) -> Self {
        self.payload.workspace = workspace;
        self.payload.changed_workspaces = changed_workspaces;
        self.payload.group_by = group_by;
        self.payload.include_entry_exports = include_entry_exports;
        self
    }

    /// Set whether the export and member findings of unused files stay in
    /// the report.
    #[must_use]
    pub const fn show_cascade(mut self, show_cascade: bool) -> Self {
        self.payload.show_cascade = show_cascade;
        self
    }

    /// Set whether the base pass ran for the review brief (`--brief`).
    #[must_use]
    pub const fn brief(mut self, brief: bool) -> Self {
        self.payload.brief = brief;
        self
    }

    /// Set the `--critical-entry` selectors of a brief base pass.
    #[must_use]
    pub fn critical_entries(mut self, selectors: Vec<String>) -> Self {
        self.payload.critical_entries = selectors;
        self
    }

    /// Set health and coverage options.
    #[must_use]
    pub fn health(
        mut self,
        max_crap: Option<f64>,
        coverage: Option<AuditCoverageFingerprint>,
        coverage_root: Option<String>,
    ) -> Self {
        self.payload.max_crap = max_crap;
        self.payload.coverage = coverage;
        self.payload.coverage_root = coverage_root;
        self
    }

    /// Set which sub-analyses ran for the base snapshot, and which dead-code
    /// findings the architecture selection kept.
    #[must_use]
    pub fn analyses(
        mut self,
        dead_code: bool,
        health: bool,
        duplication: bool,
        architecture: impl Into<String>,
    ) -> Self {
        self.payload.dead_code = dead_code;
        self.payload.health = health;
        self.payload.duplication = duplication;
        self.payload.architecture = architecture.into();
        self
    }

    /// Set styling-analysis options that affect base health snapshot keys.
    #[must_use]
    pub const fn styling(mut self, css: bool, css_deep: bool) -> Self {
        self.payload.css = css;
        self.payload.css_deep = css_deep;
        self
    }

    /// Set the type-aware backend selection.
    #[must_use]
    pub fn type_aware_backend(mut self, backend: Option<String>) -> Self {
        self.payload.type_aware_backend = backend;
        self
    }

    /// Set whether trusted external code execution is enabled for the
    /// type-aware pass.
    #[must_use]
    pub const fn type_aware_run_external_code(mut self, enabled: bool) -> Self {
        self.payload.type_aware_run_external_code = enabled;
        self
    }

    /// Set the effective type-aware selection.
    #[must_use]
    pub fn type_aware(mut self, selection: Option<AuditTypeAwareFingerprint>) -> Self {
        self.payload.type_aware = selection;
        self
    }

    /// Borrow the completed payload.
    #[must_use]
    pub const fn payload(&self) -> &AuditCacheKeyPayload {
        &self.payload
    }

    /// Serialize the completed payload into stable JSON bytes for hashing.
    ///
    /// # Errors
    ///
    /// Returns a serde error when a payload field cannot be serialized.
    pub fn to_json_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(&self.payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> AuditConfigFingerprint {
        AuditConfigFingerprint {
            path: Some("fallow.toml".to_string()),
            resolved_hash: Some("abc".to_string()),
            rule_packs: Vec::new(),
        }
    }

    fn context() -> AuditMaterializedContextFingerprint {
        AuditMaterializedContextFingerprint {
            lockfiles: Vec::new(),
            directories: Vec::new(),
            workspace_links: Vec::new(),
            ignored_outputs: Vec::new(),
        }
    }

    #[test]
    fn audit_cache_key_builder_preserves_typed_fields() {
        let coverage = AuditCoverageFingerprint {
            path: "coverage".to_string(),
            files: vec![AuditCoverageFileFingerprint {
                path: "coverage/coverage-final.json".to_string(),
                source: Some(SourceFingerprint::new(12, 34)),
                content_hash: Some("hash".to_string()),
                len: Some(34),
                error: None,
            }],
            error: None,
        };

        let builder = AuditCacheKeyBuilder::new(
            3,
            "1.2.3",
            "abc123",
            config(),
            vec!["src/a.ts".to_string()],
            context(),
        )
        .production(true, Some(false), Some(true), None)
        .scope(
            Some(vec!["web".to_string()]),
            Some("main".to_string()),
            Some("Package".to_string()),
            true,
        )
        .health(Some(42.0), Some(coverage), Some("/workspace".to_string()))
        .styling(true, true);

        let payload = builder.payload();
        assert_eq!(payload.cache_version, 3);
        assert_eq!(payload.base_sha, "abc123");
        assert_eq!(payload.workspace.as_deref(), Some(&["web".to_string()][..]));
        assert!(payload.include_entry_exports);
        assert!(payload.css);
        assert!(payload.css_deep);
        assert_eq!(payload.coverage.as_ref().map(|c| c.files.len()), Some(1));
        assert_eq!(
            payload
                .coverage
                .as_ref()
                .and_then(|c| c.files.first())
                .and_then(|f| f.source),
            Some(SourceFingerprint::new(12, 34))
        );
    }

    #[test]
    fn audit_cache_key_bytes_reflect_changed_file_order() {
        let first = AuditCacheKeyBuilder::new(
            1,
            "1.0.0",
            "base",
            config(),
            vec!["src/a.ts".to_string(), "src/b.ts".to_string()],
            context(),
        )
        .to_json_bytes()
        .expect("payload should serialize");
        let second = AuditCacheKeyBuilder::new(
            1,
            "1.0.0",
            "base",
            config(),
            vec!["src/b.ts".to_string(), "src/a.ts".to_string()],
            context(),
        )
        .to_json_bytes()
        .expect("payload should serialize");

        assert_ne!(first, second);
    }

    #[test]
    fn audit_cache_key_bytes_include_the_analysis_selection() {
        let build = |dead_code, health, duplication, architecture: &str| {
            AuditCacheKeyBuilder::new(
                1,
                "1.0.0",
                "base",
                config(),
                vec!["src/a.ts".to_string()],
                context(),
            )
            .analyses(dead_code, health, duplication, architecture)
            .to_json_bytes()
            .expect("payload should serialize")
        };

        let all = build(true, true, true, "all");
        assert_ne!(all, build(false, true, true, "all"));
        assert_ne!(all, build(true, false, true, "all"));
        assert_ne!(all, build(true, true, false, "all"));
        assert_ne!(all, build(true, true, true, "exclude"));
    }

    #[test]
    fn audit_cache_key_bytes_include_only_a_selected_type_aware_backend() {
        let build = |backend: Option<&str>| {
            AuditCacheKeyBuilder::new(1, "1.0.0", "base", config(), Vec::new(), context())
                .type_aware_backend(backend.map(str::to_string))
                .to_json_bytes()
                .expect("payload should serialize")
        };

        let default = build(None);
        assert!(!String::from_utf8_lossy(&default).contains("type_aware_backend"));
        assert_ne!(default, build(Some("tsrs")));
    }

    #[test]
    fn audit_cache_key_bytes_include_only_an_enabled_type_aware_selection() {
        let build = |selection: Option<AuditTypeAwareFingerprint>| {
            AuditCacheKeyBuilder::new(1, "1.0.0", "base", config(), Vec::new(), context())
                .type_aware(selection)
                .to_json_bytes()
                .expect("payload should serialize")
        };
        let selection = |projects: &[&str]| AuditTypeAwareFingerprint {
            projects: projects.iter().map(|p| (*p).to_string()).collect(),
            require: "BestEffort".to_string(),
        };

        let syntactic = build(None);
        assert!(!String::from_utf8_lossy(&syntactic).contains("\"type_aware\""));
        let default_projects = build(Some(selection(&[])));
        assert_ne!(syntactic, default_projects);
        assert_ne!(
            default_projects,
            build(Some(selection(&["tsconfig.app.json"])))
        );
    }

    #[test]
    fn audit_cache_key_bytes_include_materialized_context() {
        let missing = context();
        let present = AuditMaterializedContextFingerprint {
            lockfiles: vec![AuditContextFileFingerprint {
                path: "pnpm-lock.yaml".to_string(),
                state: AuditContextPathState::Present,
                source: Some(SourceFingerprint::new(1, 10)),
                content_hash: Some("lock-hash".to_string()),
            }],
            directories: Vec::new(),
            workspace_links: Vec::new(),
            ignored_outputs: Vec::new(),
        };
        let build = |materialized_context| {
            AuditCacheKeyBuilder::new(
                5,
                "1.0.0",
                "base",
                config(),
                vec!["src/a.ts".to_string()],
                materialized_context,
            )
            .to_json_bytes()
            .expect("payload should serialize")
        };

        let missing_json = build(missing);
        let present_json = build(present);

        assert_ne!(missing_json, present_json);
        assert!(
            String::from_utf8(present_json)
                .expect("utf8 json")
                .contains("pnpm-lock.yaml")
        );

        let with_ignored = build(AuditMaterializedContextFingerprint {
            lockfiles: Vec::new(),
            directories: Vec::new(),
            workspace_links: vec![AuditWorkspaceLinkFingerprint {
                slot: "node_modules".to_string(),
                link: "sib".to_string(),
                target: "packages/sib".to_string(),
            }],
            ignored_outputs: vec![AuditIgnoredPackageFingerprint {
                package: "packages/sib".to_string(),
                entry_count: 1,
                digest: "0123456789abcdef".to_string(),
                incomplete: false,
            }],
        });
        assert_ne!(missing_json, with_ignored);
        assert!(
            String::from_utf8(with_ignored)
                .expect("utf8 json")
                .contains("packages/sib")
        );
    }

    #[test]
    fn type_aware_run_external_code_isolates_audit_cache_key_without_changing_default() {
        let base = AuditCacheKeyBuilder::new(
            5,
            "1.0.0",
            "base",
            config(),
            vec!["src/a.ts".to_string()],
            AuditMaterializedContextFingerprint {
                lockfiles: Vec::new(),
                directories: Vec::new(),
                workspace_links: Vec::new(),
                ignored_outputs: Vec::new(),
            },
        );
        let default_bytes = base.to_json_bytes().expect("default key");
        let disabled_bytes = base
            .clone()
            .type_aware_run_external_code(false)
            .to_json_bytes()
            .expect("disabled key");
        let enabled_bytes = base
            .type_aware_run_external_code(true)
            .to_json_bytes()
            .expect("enabled key");

        assert_eq!(default_bytes, disabled_bytes);
        assert_ne!(default_bytes, enabled_bytes);
        assert!(
            String::from_utf8(enabled_bytes)
                .expect("utf8")
                .contains("\"type_aware_run_external_code\":true")
        );
    }
}
