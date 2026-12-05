#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests use unwrap and expect to keep fixture setup concise"
    )
)]

use fallow_api as api;
use fallow_api::run::{EnvSnapshot, HostInputs, Surface};
use napi::bindgen_prelude::{AsyncTask, JsObjectValue, ToNapiValue, Unknown};
use napi::{Env, ScopedTask, Status};
use napi_derive::napi;

#[napi(object)]
#[derive(Default)]
pub struct TypeAwareOptions {
    pub enabled: Option<bool>,
    pub projects: Option<Vec<String>>,
    pub require: Option<String>,
}

#[napi(object)]
#[derive(Default)]
pub struct DeadCodeOptions {
    pub root: Option<String>,
    pub config_path: Option<String>,
    pub allow_remote_extends: Option<bool>,
    pub no_cache: Option<bool>,
    pub threads: Option<u32>,
    pub diff_file: Option<String>,
    pub production: Option<bool>,
    pub changed_since: Option<String>,
    /// Ignore the per-package refs of `workspaces.changedSince` for this call.
    pub no_package_baselines: Option<bool>,
    /// Ignore the `baselines` config section for this call, as `--no-baseline`
    /// does on the CLI.
    pub no_baseline: Option<bool>,
    pub workspace: Option<Vec<String>>,
    pub changed_workspaces: Option<String>,
    pub explain: Option<bool>,
    pub type_aware: Option<TypeAwareOptions>,
    pub unused_files: Option<bool>,
    pub unused_exports: Option<bool>,
    pub unused_deps: Option<bool>,
    pub unused_types: Option<bool>,
    pub private_type_leaks: Option<bool>,
    pub deprecated_exports_in_use: Option<bool>,
    pub unused_enum_members: Option<bool>,
    pub unused_class_members: Option<bool>,
    pub unused_namespace_members: Option<bool>,
    pub unused_protected_class_members: Option<bool>,
    pub namespace_escapes: Option<bool>,
    pub test_only_exports: Option<bool>,
    pub unused_store_members: Option<bool>,
    pub unprovided_injects: Option<bool>,
    pub unrendered_components: Option<bool>,
    pub unused_component_props: Option<bool>,
    pub absent_component_props: Option<bool>,
    pub constant_parameters: Option<bool>,
    pub unused_component_emits: Option<bool>,
    pub unused_component_inputs: Option<bool>,
    pub unused_component_outputs: Option<bool>,
    pub unused_svelte_events: Option<bool>,
    pub unused_effect_layers: Option<bool>,
    pub unused_tagged_errors: Option<bool>,
    pub unproduced_catch_tags: Option<bool>,
    pub unused_server_actions: Option<bool>,
    pub unused_load_data_keys: Option<bool>,
    pub unresolved_imports: Option<bool>,
    pub unlisted_deps: Option<bool>,
    pub unlisted_binaries: Option<bool>,
    pub duplicate_exports: Option<bool>,
    pub duplicate_export_aliases: Option<bool>,
    pub circular_deps: Option<bool>,
    pub re_export_cycles: Option<bool>,
    pub package_cycles: Option<bool>,
    pub boundary_violations: Option<bool>,
    pub policy_violations: Option<bool>,
    pub stale_suppressions: Option<bool>,
    pub unused_catalog_entries: Option<bool>,
    pub empty_catalog_groups: Option<bool>,
    pub unresolved_catalog_references: Option<bool>,
    pub unused_dependency_overrides: Option<bool>,
    pub misconfigured_dependency_overrides: Option<bool>,
    pub files: Option<Vec<String>>,
    pub include_entry_exports: Option<bool>,
    pub show_cascade: Option<bool>,
    pub finding_ids: Option<Vec<String>>,
}

/// Options for `detectArchitecture`: import cycles, boundary violations and
/// rule-pack policy violations. No selector reports every kind.
#[napi(object)]
#[derive(Default)]
pub struct ArchitectureOptions {
    pub root: Option<String>,
    pub config_path: Option<String>,
    pub allow_remote_extends: Option<bool>,
    pub no_cache: Option<bool>,
    pub threads: Option<u32>,
    pub diff_file: Option<String>,
    pub production: Option<bool>,
    pub changed_since: Option<String>,
    /// Ignore the per-package refs of `workspaces.changedSince` for this call.
    pub no_package_baselines: Option<bool>,
    /// Ignore the `baselines` config section for this call, as `--no-baseline`
    /// does on the CLI.
    pub no_baseline: Option<bool>,
    pub workspace: Option<Vec<String>>,
    pub changed_workspaces: Option<String>,
    pub explain: Option<bool>,
    /// Report only import cycles.
    pub cycles: Option<bool>,
    /// Report only boundary violations, boundary coverage and forbidden calls.
    pub boundaries: Option<bool>,
    /// Report only rule-pack policy violations.
    pub policy: Option<bool>,
    pub files: Option<Vec<String>>,
}

#[napi(object)]
#[derive(Default)]
pub struct DuplicationOptions {
    pub root: Option<String>,
    pub config_path: Option<String>,
    pub allow_remote_extends: Option<bool>,
    pub no_cache: Option<bool>,
    pub threads: Option<u32>,
    pub diff_file: Option<String>,
    pub production: Option<bool>,
    pub changed_since: Option<String>,
    /// Ignore the per-package refs of `workspaces.changedSince` for this call.
    pub no_package_baselines: Option<bool>,
    /// Ignore the `baselines` config section for this call, as `--no-baseline`
    /// does on the CLI.
    pub no_baseline: Option<bool>,
    pub workspace: Option<Vec<String>>,
    pub changed_workspaces: Option<String>,
    pub explain: Option<bool>,
    pub mode: Option<String>,
    pub near: Option<bool>,
    pub min_tokens: Option<u32>,
    pub min_lines: Option<u32>,
    /// Minimum occurrences before a clone group is reported. Must be >= 2.
    /// Defaults to 2 (current behavior).
    pub min_occurrences: Option<u32>,
    pub threshold: Option<f64>,
    pub skip_local: Option<bool>,
    /// Omit clone instances whose path is a symlink or lies under a symlinked
    /// directory. `None` defers to the project config.
    pub ignore_symlinks: Option<bool>,
    pub cross_language: Option<bool>,
    pub ignore_imports: Option<bool>,
    pub top: Option<u32>,
}

#[napi(object)]
#[derive(Default)]
pub struct SimilarCodeOptions {
    pub root: Option<String>,
    pub config_path: Option<String>,
    pub allow_remote_extends: Option<bool>,
    pub no_cache: Option<bool>,
    pub threads: Option<u32>,
    pub diff_file: Option<String>,
    pub changed_since: Option<String>,
    pub workspace: Option<Vec<String>>,
    pub changed_workspaces: Option<String>,
    pub threshold: Option<f64>,
    pub min_lines: Option<u32>,
    pub top: Option<u32>,
    pub files: Option<Vec<String>>,
    /// Exact binary path injected only by the official JS loader after
    /// package-version and Ed25519 verification.
    #[napi(js_name = "adapterProviderPath")]
    pub adapter_provider_path: Option<String>,
}

#[napi(object)]
#[derive(Default)]
pub struct FeatureFlagsOptions {
    pub root: Option<String>,
    pub config_path: Option<String>,
    pub allow_remote_extends: Option<bool>,
    pub no_cache: Option<bool>,
    pub threads: Option<u32>,
    pub diff_file: Option<String>,
    pub production: Option<bool>,
    pub changed_since: Option<String>,
    pub workspace: Option<Vec<String>>,
    pub changed_workspaces: Option<String>,
    pub explain: Option<bool>,
    pub top: Option<u32>,
}

#[napi(object)]
#[derive(Default)]
pub struct ComplexityOptions {
    pub root: Option<String>,
    pub config_path: Option<String>,
    pub allow_remote_extends: Option<bool>,
    pub no_cache: Option<bool>,
    pub threads: Option<u32>,
    pub diff_file: Option<String>,
    pub production: Option<bool>,
    pub changed_since: Option<String>,
    /// Ignore the `baselines` config section for this call, as `--no-baseline`
    /// does on the CLI.
    pub no_baseline: Option<bool>,
    pub workspace: Option<Vec<String>>,
    pub changed_workspaces: Option<String>,
    pub explain: Option<bool>,
    pub type_aware: Option<TypeAwareOptions>,
    pub max_cyclomatic: Option<u32>,
    pub max_cognitive: Option<u32>,
    pub max_crap: Option<f64>,
    pub max_file_lines: Option<u32>,
    pub top: Option<u32>,
    pub sort: Option<String>,
    pub complexity_breakdown: Option<bool>,
    pub complexity: Option<bool>,
    pub file_scores: Option<bool>,
    pub coverage_gaps: Option<bool>,
    pub hotspots: Option<bool>,
    pub ownership: Option<bool>,
    pub ownership_emails: Option<String>,
    pub targets: Option<bool>,
    pub css: Option<bool>,
    pub css_deep: Option<bool>,
    pub effort: Option<String>,
    pub score: Option<bool>,
    pub since: Option<String>,
    pub min_commits: Option<u32>,
    pub coverage: Option<String>,
    pub coverage_root: Option<String>,
}

/// The translation of one Node option object into the options of the Rust
/// API, with the environment snapshot of the call.
trait ToApiOptions {
    /// The options of the Rust API.
    type Api;

    fn to_api(self, env: EnvSnapshot) -> napi::Result<Self::Api>;
}

struct CommonOptionsInput {
    root: Option<String>,
    config_path: Option<String>,
    allow_remote_extends: Option<bool>,
    no_cache: Option<bool>,
    threads: Option<u32>,
    diff_file: Option<String>,
    production: Option<bool>,
    changed_since: Option<String>,
    no_package_baselines: Option<bool>,
    no_baseline: Option<bool>,
    workspace: Option<Vec<String>>,
    changed_workspaces: Option<String>,
    explain: Option<bool>,
    type_aware: Option<TypeAwareOptions>,
}

/// The shared options of a Node call. `env` is the environment snapshot of
/// the call, which each exported function captures once.
fn map_common_options(
    input: CommonOptionsInput,
    env: EnvSnapshot,
) -> napi::Result<api::AnalysisOptions> {
    let threads = input
        .threads
        .map(usize::try_from)
        .transpose()
        .map_err(|_| {
            napi::Error::new(
                Status::InvalidArg,
                "`threads` does not fit into usize".to_string(),
            )
        })?;

    let type_aware = map_type_aware_options(input.type_aware)?;
    Ok(api::AnalysisOptions {
        root: input.root.map(std::path::PathBuf::from),
        config_path: input.config_path.map(std::path::PathBuf::from),
        allow_remote_extends: input.allow_remote_extends.unwrap_or(false),
        no_cache: input.no_cache.unwrap_or(false),
        threads,
        diff_file: input.diff_file.map(std::path::PathBuf::from),
        production: input.production.unwrap_or(false),
        production_override: input.production,
        changed_since: input.changed_since,
        no_package_baselines: input.no_package_baselines.unwrap_or(false),
        no_baseline: input.no_baseline.unwrap_or(false),
        workspace: input.workspace,
        changed_workspaces: input.changed_workspaces,
        explain: input.explain.unwrap_or(false),
        type_aware,
        host: Some(HostInputs {
            surface: Surface::Node,
            env,
        }),
        // A JS embedder cannot hold a Rust cancellation token, so the napi
        // surface never carries one.
        ..api::AnalysisOptions::default()
    })
}

fn map_type_aware_options(input: Option<TypeAwareOptions>) -> napi::Result<api::TypeAwareOptions> {
    let Some(input) = input else {
        return Ok(api::TypeAwareOptions::default());
    };
    let require = match input.require.as_deref() {
        None | Some("best-effort") => api::TypeAwareRequire::BestEffort,
        Some("complete") => api::TypeAwareRequire::Complete,
        Some(value) => {
            return Err(invalid_enum_value(
                "typeAware.require",
                value,
                &["best-effort", "complete"],
            ));
        }
    };
    Ok(api::TypeAwareOptions {
        enabled: input.enabled,
        projects: input
            .projects
            .unwrap_or_default()
            .into_iter()
            .map(std::path::PathBuf::from)
            .collect(),
        require,
    })
}

/// Refusal for a string option that is not one of a field's accepted literals.
///
/// The accepted set is in hand at the refusal point, so a near miss names the
/// literal the caller meant. Novel values get no suggestion, because a guess
/// that is not one edit away is worse than the plain list.
fn invalid_enum_value(field: &str, value: &str, allowed: &[&str]) -> napi::Error {
    let suggestion = api::closest_match(&normalize_enum_literal(value), allowed.iter().copied())
        .map_or_else(String::new, |nearest| {
            format!(" (did you mean `{nearest}`?)")
        });
    napi::Error::new(
        Status::InvalidArg,
        format!(
            "invalid `{field}` value `{value}`{suggestion}; expected one of: {}",
            allowed.join(", ")
        ),
    )
}

fn normalize_enum_literal(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn parse_duplication_mode(value: Option<String>) -> napi::Result<Option<api::DuplicationMode>> {
    let Some(value) = value else {
        return Ok(None);
    };
    match normalize_enum_literal(&value).as_str() {
        "strict" => Ok(Some(api::DuplicationMode::Strict)),
        "mild" => Ok(Some(api::DuplicationMode::Mild)),
        "weak" => Ok(Some(api::DuplicationMode::Weak)),
        "semantic" => Ok(Some(api::DuplicationMode::Semantic)),
        _ => Err(invalid_enum_value(
            "mode",
            &value,
            &["strict", "mild", "weak", "semantic"],
        )),
    }
}

fn parse_complexity_sort(value: Option<String>) -> napi::Result<api::ComplexitySort> {
    let Some(value) = value else {
        return Ok(api::ComplexitySort::Cyclomatic);
    };
    match normalize_enum_literal(&value).as_str() {
        "cyclomatic" => Ok(api::ComplexitySort::Cyclomatic),
        "cognitive" => Ok(api::ComplexitySort::Cognitive),
        "lines" => Ok(api::ComplexitySort::Lines),
        "severity" => Ok(api::ComplexitySort::Severity),
        _ => Err(invalid_enum_value(
            "sort",
            &value,
            &["cyclomatic", "cognitive", "lines", "severity"],
        )),
    }
}

fn parse_ownership_email_mode(
    value: Option<String>,
) -> napi::Result<Option<api::OwnershipEmailMode>> {
    let Some(value) = value else {
        return Ok(None);
    };
    match normalize_enum_literal(&value).as_str() {
        "raw" => Ok(Some(api::OwnershipEmailMode::Raw)),
        "handle" => Ok(Some(api::OwnershipEmailMode::Handle)),
        "anonymized" => Ok(Some(api::OwnershipEmailMode::Anonymized)),
        "hash" => Ok(Some(api::OwnershipEmailMode::Hash)),
        _ => Err(invalid_enum_value(
            "ownershipEmails",
            &value,
            &["raw", "handle", "anonymized", "hash"],
        )),
    }
}

fn narrow_to_u16(field: &str, value: u32) -> napi::Result<u16> {
    u16::try_from(value).map_err(|_| {
        napi::Error::new(
            Status::InvalidArg,
            format!("`{field}` must be between 0 and {}", u16::MAX),
        )
    })
}

fn parse_target_effort(value: Option<String>) -> napi::Result<Option<api::TargetEffort>> {
    let Some(value) = value else {
        return Ok(None);
    };
    match normalize_enum_literal(&value).as_str() {
        "low" => Ok(Some(api::TargetEffort::Low)),
        "medium" => Ok(Some(api::TargetEffort::Medium)),
        "high" => Ok(Some(api::TargetEffort::High)),
        _ => Err(invalid_enum_value(
            "effort",
            &value,
            &["low", "medium", "high"],
        )),
    }
}

impl ToApiOptions for DeadCodeOptions {
    type Api = api::DeadCodeOptions;

    fn to_api(self, env: EnvSnapshot) -> napi::Result<api::DeadCodeOptions> {
        let value = self;
        Ok(api::DeadCodeOptions {
            finding_ids: value.finding_ids.unwrap_or_default(),
            analysis: map_common_options(
                CommonOptionsInput {
                    root: value.root,
                    config_path: value.config_path,
                    allow_remote_extends: value.allow_remote_extends,
                    no_cache: value.no_cache,
                    threads: value.threads,
                    diff_file: value.diff_file,
                    production: value.production,
                    changed_since: value.changed_since,
                    no_package_baselines: value.no_package_baselines,
                    no_baseline: value.no_baseline,
                    workspace: value.workspace,
                    changed_workspaces: value.changed_workspaces,
                    explain: value.explain,
                    type_aware: value.type_aware,
                },
                env,
            )?,
            filters: api::DeadCodeFilters {
                shared_state: false,
                unused_files: value.unused_files.unwrap_or(false),
                unused_exports: value.unused_exports.unwrap_or(false),
                unused_deps: value.unused_deps.unwrap_or(false),
                unused_types: value.unused_types.unwrap_or(false),
                private_type_leaks: value.private_type_leaks.unwrap_or(false),
                deprecated_exports_in_use: value.deprecated_exports_in_use.unwrap_or(false),
                unused_enum_members: value.unused_enum_members.unwrap_or(false),
                unused_class_members: value.unused_class_members.unwrap_or(false),
                unused_namespace_members: value.unused_namespace_members.unwrap_or(false),
                unused_protected_class_members: value
                    .unused_protected_class_members
                    .unwrap_or(false),
                namespace_escapes: value.namespace_escapes.unwrap_or(false),
                test_only_exports: value.test_only_exports.unwrap_or(false),
                unused_store_members: value.unused_store_members.unwrap_or(false),
                unprovided_injects: value.unprovided_injects.unwrap_or(false),
                unrendered_components: value.unrendered_components.unwrap_or(false),
                unused_component_props: value.unused_component_props.unwrap_or(false),
                absent_component_props: value.absent_component_props.unwrap_or(false),
                constant_parameters: value.constant_parameters.unwrap_or(false),
                unused_component_emits: value.unused_component_emits.unwrap_or(false),
                unused_component_inputs: value.unused_component_inputs.unwrap_or(false),
                unused_component_outputs: value.unused_component_outputs.unwrap_or(false),
                unused_svelte_events: value.unused_svelte_events.unwrap_or(false),
                unused_effect_layers: value.unused_effect_layers.unwrap_or(false),
                unused_tagged_errors: value.unused_tagged_errors.unwrap_or(false),
                unproduced_catch_tags: value.unproduced_catch_tags.unwrap_or(false),
                unused_server_actions: value.unused_server_actions.unwrap_or(false),
                unused_load_data_keys: value.unused_load_data_keys.unwrap_or(false),
                unresolved_imports: value.unresolved_imports.unwrap_or(false),
                unlisted_deps: value.unlisted_deps.unwrap_or(false),
                unlisted_binaries: value.unlisted_binaries.unwrap_or(false),
                duplicate_exports: value.duplicate_exports.unwrap_or(false),
                duplicate_export_aliases: value.duplicate_export_aliases.unwrap_or(false),
                circular_deps: value.circular_deps.unwrap_or(false),
                re_export_cycles: value.re_export_cycles.unwrap_or(false),
                package_cycles: value.package_cycles.unwrap_or(false),
                boundary_violations: value.boundary_violations.unwrap_or(false),
                policy_violations: value.policy_violations.unwrap_or(false),
                stale_suppressions: value.stale_suppressions.unwrap_or(false),
                unused_catalog_entries: value.unused_catalog_entries.unwrap_or(false),
                empty_catalog_groups: value.empty_catalog_groups.unwrap_or(false),
                unresolved_catalog_references: value.unresolved_catalog_references.unwrap_or(false),
                unused_dependency_overrides: value.unused_dependency_overrides.unwrap_or(false),
                misconfigured_dependency_overrides: value
                    .misconfigured_dependency_overrides
                    .unwrap_or(false),
            },
            files: value
                .files
                .unwrap_or_default()
                .into_iter()
                .map(std::path::PathBuf::from)
                .collect(),
            include_entry_exports: value.include_entry_exports.unwrap_or(false),
            show_cascade: value.show_cascade.unwrap_or(false),
        })
    }
}

impl ToApiOptions for ArchitectureOptions {
    type Api = api::ArchitectureOptions;

    fn to_api(self, env: EnvSnapshot) -> napi::Result<api::ArchitectureOptions> {
        let value = self;
        Ok(api::ArchitectureOptions {
            shared_state: false,
            analysis: map_common_options(
                CommonOptionsInput {
                    root: value.root,
                    config_path: value.config_path,
                    allow_remote_extends: value.allow_remote_extends,
                    no_cache: value.no_cache,
                    threads: value.threads,
                    diff_file: value.diff_file,
                    production: value.production,
                    changed_since: value.changed_since,
                    no_package_baselines: value.no_package_baselines,
                    no_baseline: value.no_baseline,
                    workspace: value.workspace,
                    changed_workspaces: value.changed_workspaces,
                    explain: value.explain,
                    type_aware: None,
                },
                env,
            )?,
            files: value
                .files
                .unwrap_or_default()
                .into_iter()
                .map(std::path::PathBuf::from)
                .collect(),
            cycles: value.cycles.unwrap_or(false),
            boundaries: value.boundaries.unwrap_or(false),
            policy: value.policy.unwrap_or(false),
        })
    }
}

impl ToApiOptions for DuplicationOptions {
    type Api = api::DuplicationOptions;

    fn to_api(self, env: EnvSnapshot) -> napi::Result<api::DuplicationOptions> {
        let value = self;
        Ok(api::DuplicationOptions {
            analysis: map_common_options(
                CommonOptionsInput {
                    root: value.root,
                    config_path: value.config_path,
                    allow_remote_extends: value.allow_remote_extends,
                    no_cache: value.no_cache,
                    threads: value.threads,
                    diff_file: value.diff_file,
                    production: value.production,
                    changed_since: value.changed_since,
                    no_package_baselines: value.no_package_baselines,
                    no_baseline: value.no_baseline,
                    workspace: value.workspace,
                    changed_workspaces: value.changed_workspaces,
                    explain: value.explain,
                    type_aware: None,
                },
                env,
            )?,
            mode: parse_duplication_mode(value.mode)?,
            near: value.near,
            min_tokens: value.min_tokens.map(|n| n as usize),
            min_lines: value.min_lines.map(|n| n as usize),
            min_occurrences: match value.min_occurrences {
                Some(n) if n < 2 => {
                    return Err(napi::Error::from_reason(format!(
                        "min_occurrences must be at least 2 (got {n})"
                    )));
                }
                Some(n) => Some(n as usize),
                None => None,
            },
            threshold: value.threshold,
            skip_local: value.skip_local,
            ignore_symlinks: value.ignore_symlinks,
            cross_language: value.cross_language,
            // `None` defers to the project config (default `true`); `Some(false)`
            // forces import blocks to be counted. No `unwrap_or` so the
            // defer-to-config semantics survive (#1224).
            ignore_imports: value.ignore_imports,
            // The node bindings mirror the CLI, where fragments are on by
            // default; `None` defers to that default. Only MCP suppresses
            // fragments, and it does so through its own params struct.
            include_fragments: None,
            top: value.top.map(|n| n as usize),
        })
    }
}

impl ToApiOptions for SimilarCodeOptions {
    type Api = api::SimilarCodeOptions;

    fn to_api(self, env: EnvSnapshot) -> napi::Result<api::SimilarCodeOptions> {
        let value = self;
        if value
            .threshold
            .is_some_and(|threshold| !threshold.is_finite() || !(0.0..=1.0).contains(&threshold))
        {
            return Err(napi::Error::new(
                Status::InvalidArg,
                "`threshold` must be a finite number from 0 through 1".to_owned(),
            ));
        }
        if value.min_lines == Some(0) {
            return Err(napi::Error::new(
                Status::InvalidArg,
                "`minLines` must be greater than zero".to_owned(),
            ));
        }
        if value.top == Some(0) {
            return Err(napi::Error::new(
                Status::InvalidArg,
                "`top` must be greater than zero".to_owned(),
            ));
        }
        Ok(api::SimilarCodeOptions {
            analysis: map_common_options(
                CommonOptionsInput {
                    root: value.root,
                    config_path: value.config_path,
                    allow_remote_extends: value.allow_remote_extends,
                    no_cache: value.no_cache,
                    threads: value.threads,
                    diff_file: value.diff_file,
                    production: None,
                    changed_since: value.changed_since,
                    no_package_baselines: None,
                    no_baseline: None,
                    workspace: value.workspace,
                    changed_workspaces: value.changed_workspaces,
                    explain: Some(true),
                    type_aware: None,
                },
                env,
            )?,
            threshold: value.threshold,
            min_lines: value.min_lines.map(|value| value as usize),
            top: value.top.map(|value| value as usize),
            files: value
                .files
                .unwrap_or_default()
                .into_iter()
                .map(std::path::PathBuf::from)
                .collect(),
            adapter_provider_path: value.adapter_provider_path.map(std::path::PathBuf::from),
        })
    }
}

impl ToApiOptions for FeatureFlagsOptions {
    type Api = api::FeatureFlagsOptions;

    fn to_api(self, env: EnvSnapshot) -> napi::Result<api::FeatureFlagsOptions> {
        let value = self;
        Ok(api::FeatureFlagsOptions {
            analysis: map_common_options(
                CommonOptionsInput {
                    root: value.root,
                    config_path: value.config_path,
                    allow_remote_extends: value.allow_remote_extends,
                    no_cache: value.no_cache,
                    threads: value.threads,
                    diff_file: value.diff_file,
                    production: value.production,
                    changed_since: value.changed_since,
                    no_package_baselines: None,
                    no_baseline: None,
                    workspace: value.workspace,
                    changed_workspaces: value.changed_workspaces,
                    explain: value.explain,
                    type_aware: None,
                },
                env,
            )?,
            top: value.top.map(|n| n as usize),
            retirement: None,
        })
    }
}

impl ToApiOptions for ComplexityOptions {
    type Api = api::ComplexityOptions;

    fn to_api(self, env: EnvSnapshot) -> napi::Result<api::ComplexityOptions> {
        let value = self;
        Ok(api::ComplexityOptions {
            analysis: map_common_options(
                CommonOptionsInput {
                    root: value.root,
                    config_path: value.config_path,
                    allow_remote_extends: value.allow_remote_extends,
                    no_cache: value.no_cache,
                    threads: value.threads,
                    diff_file: value.diff_file,
                    production: value.production,
                    changed_since: value.changed_since,
                    no_package_baselines: None,
                    no_baseline: value.no_baseline,
                    workspace: value.workspace,
                    changed_workspaces: value.changed_workspaces,
                    explain: value.explain,
                    type_aware: value.type_aware,
                },
                env,
            )?,
            max_cyclomatic: value
                .max_cyclomatic
                .map(|n| narrow_to_u16("maxCyclomatic", n))
                .transpose()?,
            max_cognitive: value
                .max_cognitive
                .map(|n| narrow_to_u16("maxCognitive", n))
                .transpose()?,
            max_crap: value.max_crap,
            max_file_lines: value.max_file_lines,
            top: value.top.map(|n| n as usize),
            sort: parse_complexity_sort(value.sort)?,
            complexity_breakdown: value.complexity_breakdown.unwrap_or(false),
            complexity: value.complexity.unwrap_or(false),
            file_scores: value.file_scores.unwrap_or(false),
            coverage_gaps: value.coverage_gaps.unwrap_or(false),
            config_activates_coverage_gaps: false,
            hotspots: value.hotspots.unwrap_or(false),
            ownership: value.ownership.unwrap_or(false),
            ownership_emails: parse_ownership_email_mode(value.ownership_emails)?,
            targets: value.targets.unwrap_or(false),
            css: value.css.unwrap_or(false),
            css_deep: value.css_deep.unwrap_or(false),
            effort: parse_target_effort(value.effort)?,
            score: value.score.unwrap_or(false),
            since: value.since,
            min_commits: value.min_commits,
            coverage: value.coverage.map(std::path::PathBuf::from),
            coverage_root: value.coverage_root.map(std::path::PathBuf::from),
            coverage_relocated: false,
        })
    }
}

fn to_napi_error(env: Env, error: api::ProgrammaticError) -> napi::Error {
    let api::ProgrammaticError {
        message,
        exit_code,
        code,
        help,
        context,
    } = error;

    let Ok(mut js_error) = env.create_error(napi::Error::new(Status::GenericFailure, &message))
    else {
        return napi::Error::new(Status::GenericFailure, message);
    };

    let _ = js_error.set_named_property("name", "FallowNodeError");
    let _ = js_error.set_named_property("exitCode", u32::from(exit_code));
    if let Some(code) = code {
        let _ = js_error.set_named_property("code", code);
    }
    if let Some(help) = help {
        let _ = js_error.set_named_property("help", help);
    }
    if let Some(context) = context {
        let _ = js_error.set_named_property("context", context);
    }

    match js_error.into_unknown(&env) {
        Ok(js_error) => napi::Error::from(js_error),
        Err(_) => napi::Error::new(Status::GenericFailure, message),
    }
}

#[derive(Debug)]
#[doc(hidden)]
pub enum ProgrammaticOutput {
    DeadCode(Box<api::DeadCodeProgrammaticOutput>),
    CircularDependencies(Box<api::CircularDependenciesProgrammaticOutput>),
    BoundaryViolations(Box<api::BoundaryViolationsProgrammaticOutput>),
    Architecture(Box<api::ArchitectureProgrammaticOutput>),
    Duplication(Box<api::DuplicationProgrammaticOutput>),
    FeatureFlags(Box<api::FeatureFlagsProgrammaticOutput>),
    Health(Box<api::HealthProgrammaticOutput>),
    SimilarCode(Box<api::SimilarCodeOutput>),
}

impl ProgrammaticOutput {
    fn serialize_json_compat(self) -> Result<serde_json::Value, api::ProgrammaticError> {
        match self {
            Self::DeadCode(output) => api::serialize_dead_code_programmatic_json(*output),
            Self::CircularDependencies(output) => {
                api::serialize_circular_dependencies_programmatic_json(*output)
            }
            Self::BoundaryViolations(output) => {
                api::serialize_boundary_violations_programmatic_json(*output)
            }
            Self::Architecture(output) => api::serialize_architecture_programmatic_json(*output),
            Self::Duplication(output) => api::serialize_duplication_programmatic_json(*output),
            Self::FeatureFlags(output) => api::serialize_feature_flags_programmatic_json(*output),
            Self::Health(output) => api::serialize_health_programmatic_json(*output),
            Self::SimilarCode(output) => {
                api::serialize_similar_code_json_output(*output).map_err(|error| {
                    api::ProgrammaticError::new(
                        format!("failed to serialize similar-code output: {error}"),
                        2,
                    )
                })
            }
        }
    }
}

type ProgrammaticWork =
    Box<dyn FnOnce() -> Result<ProgrammaticOutput, api::ProgrammaticError> + Send + 'static>;

#[doc(hidden)]
pub struct ProgrammaticTask {
    task: Option<ProgrammaticWork>,
    error: Option<api::ProgrammaticError>,
}

impl ProgrammaticTask {
    fn new<F>(task: F) -> Self
    where
        F: FnOnce() -> Result<ProgrammaticOutput, api::ProgrammaticError> + Send + 'static,
    {
        Self {
            task: Some(Box::new(task)),
            error: None,
        }
    }
}

impl<'task> ScopedTask<'task> for ProgrammaticTask {
    type Output = ProgrammaticOutput;
    type JsValue = Unknown<'task>;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        let Some(task) = self.task.take() else {
            return Err(napi::Error::new(
                Status::GenericFailure,
                "programmatic task was already consumed",
            ));
        };

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert!(
                std::env::var_os("FALLOW_NAPI_TEST_PANIC").is_none(),
                "FALLOW_NAPI_TEST_PANIC set: deliberate test panic"
            );
            task()
        }));

        match outcome {
            Ok(Ok(output)) => Ok(output),
            Ok(Err(error)) => {
                let message = error.message.clone();
                self.error = Some(error);
                Err(napi::Error::new(Status::GenericFailure, message))
            }
            Err(payload) => {
                let detail = payload
                    .downcast_ref::<&str>()
                    .map(ToString::to_string)
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown panic".to_string());
                let error =
                    api::ProgrammaticError::new(format!("internal error (panic): {detail}"), 2)
                        .with_code("FALLOW_PANIC");
                let message = error.message.clone();
                self.error = Some(error);
                Err(napi::Error::new(Status::GenericFailure, message))
            }
        }
    }

    fn resolve(&mut self, env: &'task Env, output: Self::Output) -> napi::Result<Self::JsValue> {
        let json = output
            .serialize_json_compat()
            .map_err(|error| to_napi_error(*env, error))?;
        env.to_js_value(&json)
    }

    fn reject(&mut self, env: &'task Env, err: napi::Error) -> napi::Result<Self::JsValue> {
        let error = self.error.take().unwrap_or_else(|| {
            api::ProgrammaticError::new(err.reason.clone(), 2).with_code("FALLOW_NODE_ERROR")
        });
        Err(to_napi_error(*env, error))
    }
}

#[napi(js_name = "detectDeadCode")]
pub fn detect_dead_code(
    options: Option<DeadCodeOptions>,
) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let options = options.unwrap_or_default().to_api(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::run_dead_code(&options)
            .map(Box::new)
            .map(ProgrammaticOutput::DeadCode)
    })))
}

#[napi(js_name = "detectCircularDependencies")]
pub fn detect_circular_dependencies(
    options: Option<DeadCodeOptions>,
) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let options = options.unwrap_or_default().to_api(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::run_circular_dependencies(&options)
            .map(Box::new)
            .map(ProgrammaticOutput::CircularDependencies)
    })))
}

#[napi(js_name = "detectBoundaryViolations")]
pub fn detect_boundary_violations(
    options: Option<DeadCodeOptions>,
) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let options = options.unwrap_or_default().to_api(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::run_boundary_violations(&options)
            .map(Box::new)
            .map(ProgrammaticOutput::BoundaryViolations)
    })))
}

#[napi(js_name = "detectArchitecture")]
pub fn detect_architecture(
    options: Option<ArchitectureOptions>,
) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let options = options.unwrap_or_default().to_api(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::run_architecture(&options)
            .map(Box::new)
            .map(ProgrammaticOutput::Architecture)
    })))
}

#[napi(js_name = "detectDuplication")]
pub fn detect_duplication(
    options: Option<DuplicationOptions>,
) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let options = options.unwrap_or_default().to_api(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::run_duplication(&options)
            .map(Box::new)
            .map(ProgrammaticOutput::Duplication)
    })))
}

#[napi(js_name = "detectSimilarCode")]
pub fn detect_similar_code(
    options: Option<SimilarCodeOptions>,
) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let options = options.unwrap_or_default().to_api(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::run_similar_code(&options)
            .map(Box::new)
            .map(ProgrammaticOutput::SimilarCode)
    })))
}

#[napi(js_name = "detectFeatureFlags")]
pub fn detect_feature_flags(
    options: Option<FeatureFlagsOptions>,
) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let options = options.unwrap_or_default().to_api(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::run_feature_flags(&options)
            .map(Box::new)
            .map(ProgrammaticOutput::FeatureFlags)
    })))
}

#[napi(js_name = "computeComplexity")]
pub fn compute_complexity(
    options: Option<ComplexityOptions>,
) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let options = options.unwrap_or_default().to_api(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::run_complexity_with_runner(&options, &api::EngineHealthRunner)
            .map(Box::new)
            .map(ProgrammaticOutput::Health)
    })))
}

#[napi(js_name = "computeHealth")]
pub fn compute_health(
    options: Option<ComplexityOptions>,
) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let options = options.unwrap_or_default().to_api(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::run_health_with_runner(&options, &api::EngineHealthRunner)
            .map(Box::new)
            .map(ProgrammaticOutput::Health)
    })))
}

#[cfg(test)]
#[path = "run_parity_tests.rs"]
mod run_parity_tests;

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// The translation with an empty environment.
    fn to_api<T: ToApiOptions>(value: T) -> napi::Result<T::Api> {
        value.to_api(EnvSnapshot::none())
    }

    fn error_reason<T>(result: napi::Result<T>) -> String {
        match result {
            Ok(_) => panic!("option validation should fail"),
            Err(error) => error.reason,
        }
    }

    fn assert_every_filter_on(filters: &api::DeadCodeFilters) {
        assert!(filters.unused_files);
        assert!(filters.unused_exports);
        assert!(filters.unused_deps);
        assert!(filters.unused_types);
        assert!(filters.private_type_leaks);
        assert!(filters.deprecated_exports_in_use);
        assert!(filters.unused_enum_members);
        assert!(filters.unused_class_members);
        assert!(filters.unused_store_members);
        assert!(filters.absent_component_props);
        assert!(filters.constant_parameters);
        assert!(filters.unresolved_imports);
        assert!(filters.unlisted_deps);
        assert!(filters.duplicate_exports);
        assert!(filters.circular_deps);
        assert!(filters.re_export_cycles);
        assert!(filters.package_cycles);
        assert!(filters.boundary_violations);
        assert!(filters.stale_suppressions);
        assert!(filters.unused_catalog_entries);
        assert!(filters.empty_catalog_groups);
        assert!(filters.unresolved_catalog_references);
        assert!(filters.unused_dependency_overrides);
        assert!(filters.misconfigured_dependency_overrides);
    }

    #[test]
    fn absent_component_prop_opt_in_maps_without_enabling_unused_props() {
        let options = to_api(DeadCodeOptions {
            absent_component_props: Some(true),
            ..DeadCodeOptions::default()
        })
        .expect("options");
        assert!(options.filters.absent_component_props);
        assert!(!options.filters.unused_component_props);
        let defaults = to_api(DeadCodeOptions::default()).expect("defaults");
        assert!(!defaults.filters.absent_component_props);
    }

    #[test]
    fn constant_parameter_opt_in_maps_to_its_filter() {
        let options = to_api(DeadCodeOptions {
            constant_parameters: Some(true),
            ..DeadCodeOptions::default()
        })
        .expect("options");
        assert!(options.filters.constant_parameters);
        let defaults = to_api(DeadCodeOptions::default()).expect("defaults");
        assert!(!defaults.filters.constant_parameters);
    }

    #[test]
    fn dead_code_options_map_common_fields_filters_and_files() {
        let options = to_api(DeadCodeOptions {
            root: Some("/repo".to_string()),
            config_path: Some("/repo/fallow.toml".to_string()),
            allow_remote_extends: Some(true),
            no_cache: Some(true),
            threads: Some(4),
            diff_file: Some("/tmp/diff.patch".to_string()),
            production: Some(true),
            changed_since: Some("origin/main".to_string()),
            no_package_baselines: Some(true),
            no_baseline: Some(true),
            workspace: Some(vec!["apps/web".to_string()]),
            changed_workspaces: None,
            explain: Some(true),
            type_aware: Some(TypeAwareOptions {
                enabled: Some(true),
                projects: Some(vec!["tsconfig.json".to_string()]),
                require: Some("complete".to_string()),
            }),
            unused_files: Some(true),
            unused_exports: Some(true),
            unused_deps: Some(true),
            unused_types: Some(true),
            private_type_leaks: Some(true),
            deprecated_exports_in_use: Some(true),
            unused_enum_members: Some(true),
            unused_class_members: Some(true),
            unused_namespace_members: Some(true),
            unused_protected_class_members: Some(true),
            namespace_escapes: Some(true),
            test_only_exports: Some(true),
            unused_store_members: Some(true),
            unprovided_injects: Some(true),
            unrendered_components: Some(true),
            unused_component_props: Some(true),
            absent_component_props: Some(true),
            constant_parameters: Some(true),
            unused_component_emits: Some(true),
            unused_component_inputs: Some(true),
            unused_component_outputs: Some(true),
            unused_svelte_events: Some(true),
            unused_effect_layers: Some(true),
            unused_tagged_errors: Some(true),
            unproduced_catch_tags: Some(true),
            unused_server_actions: Some(true),
            unused_load_data_keys: Some(true),
            unresolved_imports: Some(true),
            unlisted_deps: Some(true),
            unlisted_binaries: None,
            duplicate_exports: Some(true),
            duplicate_export_aliases: Some(true),
            circular_deps: Some(true),
            re_export_cycles: Some(true),
            package_cycles: Some(true),
            boundary_violations: Some(true),
            policy_violations: Some(true),
            stale_suppressions: Some(true),
            unused_catalog_entries: Some(true),
            empty_catalog_groups: Some(true),
            unresolved_catalog_references: Some(true),
            unused_dependency_overrides: Some(true),
            misconfigured_dependency_overrides: Some(true),
            files: Some(vec!["src/app.ts".to_string(), "src/lib.ts".to_string()]),
            include_entry_exports: Some(true),
            show_cascade: Some(true),
            finding_ids: None,
        })
        .expect("options should map");

        assert_eq!(options.analysis.root.as_deref(), Some(Path::new("/repo")));
        let config_path = options.analysis.config_path.as_deref();
        assert_eq!(config_path, Some(Path::new("/repo/fallow.toml")));
        assert!(options.analysis.no_cache);
        assert_eq!(options.analysis.threads, Some(4));
        assert_eq!(
            options.analysis.diff_file.as_deref(),
            Some(Path::new("/tmp/diff.patch"))
        );
        assert!(options.analysis.no_baseline);
        assert!(options.analysis.no_package_baselines);
        assert!(options.analysis.production);
        assert_eq!(options.analysis.production_override, Some(true));
        assert_eq!(
            options.analysis.changed_since.as_deref(),
            Some("origin/main")
        );
        assert_eq!(
            options.analysis.workspace,
            Some(vec!["apps/web".to_string()])
        );
        assert!(options.analysis.explain);
        assert_every_filter_on(&options.filters);
        assert_eq!(
            options.files,
            vec![Path::new("src/app.ts"), Path::new("src/lib.ts")]
        );
        assert!(options.include_entry_exports);
        assert!(options.show_cascade);
    }

    #[test]
    fn dead_code_options_map_finding_ids() {
        let id = "dc1:unused-export:0123456789abcdef".to_string();
        let options = to_api(DeadCodeOptions {
            finding_ids: Some(vec![id.clone()]),
            ..DeadCodeOptions::default()
        })
        .expect("options should map");

        assert_eq!(options.finding_ids, vec![id]);
    }

    #[test]
    fn omitted_production_option_defers_to_config() {
        let options = to_api(DeadCodeOptions::default()).expect("options should map");

        assert_eq!(options.analysis.production_override, None);
    }

    #[test]
    fn explicit_production_false_is_forwarded_as_override() {
        let options = to_api(DeadCodeOptions {
            production: Some(false),
            ..DeadCodeOptions::default()
        })
        .expect("options should map");

        assert_eq!(options.analysis.production_override, Some(false));
    }

    #[test]
    fn detect_duplication_accepts_normalized_mode() {
        let task = detect_duplication(Some(DuplicationOptions {
            mode: Some(" STRICT ".to_string()),
            ..DuplicationOptions::default()
        }));

        assert!(task.is_ok());
    }

    #[test]
    fn detect_duplication_rejects_unknown_mode() {
        let Err(error) = detect_duplication(Some(DuplicationOptions {
            mode: Some("strictest".to_string()),
            ..DuplicationOptions::default()
        })) else {
            panic!("option validation should fail");
        };

        assert_eq!(error.status, Status::InvalidArg);
        assert_eq!(
            error.reason,
            "invalid `mode` value `strictest`; expected one of: strict, mild, weak, semantic"
        );
    }

    #[test]
    fn detect_duplication_rejects_single_min_occurrence() {
        let reason = error_reason(detect_duplication(Some(DuplicationOptions {
            min_occurrences: Some(1),
            ..DuplicationOptions::default()
        })));

        assert_eq!(reason, "min_occurrences must be at least 2 (got 1)");
    }

    #[test]
    fn compute_complexity_accepts_normalized_enum_options() {
        let task = compute_complexity(Some(ComplexityOptions {
            sort: Some(" LINES ".to_string()),
            ownership_emails: Some("HASH".to_string()),
            effort: Some("Medium".to_string()),
            ..ComplexityOptions::default()
        }));

        assert!(task.is_ok());
    }

    #[test]
    fn compute_complexity_rejects_unknown_sort() {
        let reason = error_reason(compute_complexity(Some(ComplexityOptions {
            sort: Some("risk".to_string()),
            ..ComplexityOptions::default()
        })));

        assert_eq!(
            reason,
            "invalid `sort` value `risk`; expected one of: cyclomatic, cognitive, lines, severity"
        );
    }

    #[test]
    fn compute_complexity_rejects_unknown_ownership_email_mode() {
        let reason = error_reason(compute_complexity(Some(ComplexityOptions {
            ownership_emails: Some("masked".to_string()),
            ..ComplexityOptions::default()
        })));

        assert_eq!(
            reason,
            "invalid `ownershipEmails` value `masked`; expected one of: raw, handle, anonymized, hash"
        );
    }

    #[test]
    fn compute_complexity_rejects_unknown_target_effort() {
        let reason = error_reason(compute_complexity(Some(ComplexityOptions {
            effort: Some("tiny".to_string()),
            ..ComplexityOptions::default()
        })));

        assert_eq!(
            reason,
            "invalid `effort` value `tiny`; expected one of: low, medium, high"
        );
    }

    #[test]
    fn near_miss_enum_value_names_the_literal_the_caller_meant() {
        let reason = error_reason(compute_complexity(Some(ComplexityOptions {
            sort: Some("cyclomatc".to_string()),
            ..ComplexityOptions::default()
        })));

        assert_eq!(
            reason,
            "invalid `sort` value `cyclomatc` (did you mean `cyclomatic`?); \
             expected one of: cyclomatic, cognitive, lines, severity"
        );
    }

    #[test]
    fn compute_complexity_rejects_out_of_range_u16_options() {
        let reason = error_reason(compute_complexity(Some(ComplexityOptions {
            max_cyclomatic: Some(u32::from(u16::MAX) + 1),
            ..ComplexityOptions::default()
        })));

        assert_eq!(reason, "`maxCyclomatic` must be between 0 and 65535");
    }

    #[test]
    fn duplication_options_map_modes_thresholds_and_flags() {
        let options = to_api(DuplicationOptions {
            mode: Some(" SEMANTIC ".to_string()),
            near: Some(true),
            min_tokens: Some(30),
            min_lines: Some(4),
            min_occurrences: Some(3),
            threshold: Some(2.5),
            skip_local: Some(true),
            ignore_symlinks: Some(true),
            cross_language: Some(true),
            ignore_imports: Some(true),
            top: Some(7),
            ..DuplicationOptions::default()
        })
        .expect("options should map");

        assert!(matches!(options.mode, Some(api::DuplicationMode::Semantic)));
        assert_eq!(options.near, Some(true));
        assert_eq!(options.min_tokens, Some(30));
        assert_eq!(options.min_lines, Some(4));
        assert_eq!(options.min_occurrences, Some(3));
        assert_eq!(options.threshold, Some(2.5));
        assert_eq!(options.skip_local, Some(true));
        assert_eq!(options.ignore_symlinks, Some(true));
        assert_eq!(options.cross_language, Some(true));
        assert_eq!(options.ignore_imports, Some(true));
        assert_eq!(options.top, Some(7));
    }

    #[test]
    fn feature_flags_options_map_common_fields_and_top() {
        let options = to_api(FeatureFlagsOptions {
            root: Some("/repo".to_string()),
            config_path: Some("/repo/fallow.toml".to_string()),
            allow_remote_extends: Some(true),
            no_cache: Some(true),
            threads: Some(2),
            diff_file: Some("/tmp/flags.diff".to_string()),
            production: Some(false),
            changed_since: Some("HEAD".to_string()),
            workspace: Some(vec!["apps/web".to_string()]),
            changed_workspaces: Some("origin/main".to_string()),
            explain: Some(true),
            top: Some(3),
        })
        .expect("feature flag options should map");

        assert_eq!(options.analysis.root.as_deref(), Some(Path::new("/repo")));
        assert_eq!(
            options.analysis.config_path.as_deref(),
            Some(Path::new("/repo/fallow.toml"))
        );
        assert!(options.analysis.no_cache);
        assert_eq!(options.analysis.threads, Some(2));
        assert_eq!(
            options.analysis.diff_file.as_deref(),
            Some(Path::new("/tmp/flags.diff"))
        );
        assert!(!options.analysis.production);
        assert_eq!(options.analysis.production_override, Some(false));
        assert_eq!(options.analysis.changed_since.as_deref(), Some("HEAD"));
        assert_eq!(
            options.analysis.workspace,
            Some(vec!["apps/web".to_string()])
        );
        assert_eq!(
            options.analysis.changed_workspaces.as_deref(),
            Some("origin/main")
        );
        assert!(options.analysis.explain);
        assert_eq!(options.top, Some(3));
    }

    #[test]
    fn complexity_options_map_sections_sort_ownership_effort_and_coverage() {
        let options = to_api(ComplexityOptions {
            max_cyclomatic: Some(42),
            max_cognitive: Some(21),
            max_crap: Some(18.5),
            max_file_lines: Some(500),
            top: Some(5),
            sort: Some(" Severity ".to_string()),
            complexity_breakdown: Some(true),
            complexity: Some(true),
            file_scores: Some(true),
            coverage_gaps: Some(true),
            hotspots: Some(true),
            ownership: Some(true),
            ownership_emails: Some("hash".to_string()),
            targets: Some(true),
            css: Some(true),
            css_deep: Some(true),
            effort: Some("HIGH".to_string()),
            score: Some(true),
            since: Some("90d".to_string()),
            min_commits: Some(3),
            coverage: Some("coverage/coverage-final.json".to_string()),
            coverage_root: Some("/ci/workspace".to_string()),
            ..ComplexityOptions::default()
        })
        .expect("options should map");

        assert_eq!(options.max_cyclomatic, Some(42));
        assert_eq!(options.max_cognitive, Some(21));
        assert_eq!(options.max_crap, Some(18.5));
        assert_eq!(options.max_file_lines, Some(500));
        assert_eq!(options.top, Some(5));
        assert!(matches!(options.sort, api::ComplexitySort::Severity));
        assert!(options.complexity_breakdown);
        assert!(options.complexity);
        assert!(options.file_scores);
        assert!(options.coverage_gaps);
        assert!(options.hotspots);
        assert!(options.ownership);
        assert!(matches!(
            options.ownership_emails,
            Some(api::OwnershipEmailMode::Hash)
        ));
        assert!(options.targets);
        assert!(options.css);
        assert!(options.css_deep);
        assert!(matches!(options.effort, Some(api::TargetEffort::High)));
        assert!(options.score);
        assert_eq!(options.since.as_deref(), Some("90d"));
        assert_eq!(options.min_commits, Some(3));
        assert_eq!(
            options.coverage.as_deref(),
            Some(Path::new("coverage/coverage-final.json"))
        );
        assert_eq!(
            options.coverage_root.as_deref(),
            Some(Path::new("/ci/workspace"))
        );
    }

    #[test]
    fn programmatic_task_runs_once_and_preserves_compute_errors() {
        let project = tiny_dead_code_project();
        let options = api::DeadCodeOptions {
            analysis: api::AnalysisOptions {
                root: Some(project.path().to_path_buf()),
                no_cache: true,
                threads: Some(1),
                ..api::AnalysisOptions::default()
            },
            filters: api::DeadCodeFilters {
                shared_state: false,
                unused_exports: true,
                ..api::DeadCodeFilters::default()
            },
            ..api::DeadCodeOptions::default()
        };
        let mut task = ProgrammaticTask::new(move || {
            api::run_dead_code(&options)
                .map(Box::new)
                .map(ProgrammaticOutput::DeadCode)
        });

        let output = task.compute().expect("task should succeed");
        let json = output
            .serialize_json_compat()
            .expect("typed output should serialize");
        assert_eq!(json["kind"], "dead-code");
        assert_eq!(unused_export_names(&json), vec!["dead"]);

        let consumed = task.compute().expect_err("task should only run once");
        assert!(consumed.reason.contains("already consumed"));

        let mut failing_task = ProgrammaticTask::new(|| {
            Err(api::ProgrammaticError::new("analysis failed", 2).with_code("FALLOW_TEST_FAILURE"))
        });

        let error = failing_task.compute().expect_err("task should fail");
        assert_eq!(error.reason, "analysis failed");
        let stored = failing_task
            .error
            .as_ref()
            .expect("programmatic error should be retained for reject");
        assert_eq!(stored.code.as_deref(), Some("FALLOW_TEST_FAILURE"));
    }

    /// `ignoreSymlinks` must reach the engine: the pair that only exists
    /// because `link.ts` is a symlink to `real.ts` leaves the report.
    #[cfg(unix)]
    #[test]
    fn duplication_ignore_symlinks_reaches_the_engine() {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        let block = |name: &str| {
            (0..4)
                .map(|index| {
                    format!(
                        "export function {name}{index}(a: number, b: number): number {{\n  const x = a * {index} + b;\n  const y = x - {index} * b;\n  if (x > y) {{\n    return x + y + {index};\n  }}\n  return x - y - {index};\n}}\n"
                    )
                })
                .collect::<Vec<_>>()
                .concat()
        };
        std::fs::create_dir(root.join("src")).expect("src dir");
        std::fs::write(root.join("package.json"), r#"{"name":"napi-symlinks"}"#).expect("package");
        std::fs::write(root.join("src/real.ts"), block("linked")).expect("real");
        std::os::unix::fs::symlink("real.ts", root.join("src/link.ts")).expect("link");
        std::fs::write(root.join("src/a.ts"), block("copied")).expect("a");
        std::fs::write(root.join("src/b.ts"), block("copied")).expect("b");

        let clone_files = |ignore_symlinks: Option<bool>| -> Vec<Vec<String>> {
            let options = to_api(DuplicationOptions {
                root: Some(root.to_string_lossy().into_owned()),
                no_cache: Some(true),
                threads: Some(1),
                ignore_symlinks,
                ..DuplicationOptions::default()
            })
            .expect("options should map");
            let mut task = ProgrammaticTask::new(move || {
                api::run_duplication(&options)
                    .map(Box::new)
                    .map(ProgrammaticOutput::Duplication)
            });
            let json = task
                .compute()
                .expect("task should succeed")
                .serialize_json_compat()
                .expect("typed output should serialize");
            let mut groups: Vec<Vec<String>> = json["clone_groups"]
                .as_array()
                .expect("clone groups array")
                .iter()
                .map(|group| {
                    let mut files: Vec<String> = group["instances"]
                        .as_array()
                        .expect("instances array")
                        .iter()
                        .map(|instance| instance["file"].as_str().expect("file").to_owned())
                        .collect();
                    files.sort();
                    files
                })
                .collect();
            groups.sort();
            groups
        };
        let real = vec!["src/a.ts".to_owned(), "src/b.ts".to_owned()];
        let linked = vec!["src/link.ts".to_owned(), "src/real.ts".to_owned()];

        assert_eq!(clone_files(None), vec![real.clone(), linked]);
        assert_eq!(clone_files(Some(true)), vec![real]);
    }

    fn tiny_dead_code_project() -> tempfile::TempDir {
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        std::fs::create_dir(root.join("src")).expect("src dir");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"napi-dead-code","main":"src/index.ts"}"#,
        )
        .expect("package");
        std::fs::write(
            root.join("src/index.ts"),
            "import './feature';\nexport const entry = 1;\nconsole.log(entry);\n",
        )
        .expect("entry");
        std::fs::write(root.join("src/feature.ts"), "export const dead = 1;\n").expect("feature");
        project
    }

    fn unused_export_names(json: &serde_json::Value) -> Vec<&str> {
        json["unused_exports"]
            .as_array()
            .expect("unused exports array")
            .iter()
            .map(|item| {
                item["name"]
                    .as_str()
                    .or_else(|| item["export_name"].as_str())
                    .expect("unused export name")
            })
            .collect()
    }

    /// Drift guard: the addon's `#[napi(js_name = ...)]` function exports must match the
    /// `napi_export` column of the cross-surface capability parity table
    /// (`fallow_types::mcp_manifest::CAPABILITY_PARITY`). A new export that is
    /// not recorded in the table, or a stale table entry, fails here. Mirrors
    /// the include_str source-scan the schemars-alias guards use.
    fn scanned_function_exports() -> std::collections::BTreeSet<String> {
        let source = include_str!("lib.rs");
        let mut scanned = std::collections::BTreeSet::new();
        let mut lines = source.lines();
        while let Some(line) = lines.next() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("#[napi(js_name = \"") {
                let name = rest.split('"').next().expect("js_name literal is closed");
                let declaration = lines.next().unwrap_or_default().trim_start();
                if declaration.starts_with("pub fn ") {
                    scanned.insert(name.to_string());
                }
            }
        }
        scanned
    }

    /// Drift guard: the root README and the package README name every
    /// `#[napi(js_name = ...)]` function export.
    #[test]
    fn readmes_list_every_napi_export() {
        let manifest_dir = std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
        );
        for relative in ["README.md", "../../README.md"] {
            let path = manifest_dir.join(relative);
            let readme = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
            let missing: Vec<String> = scanned_function_exports()
                .into_iter()
                .filter(|name| !readme.contains(&format!("`{name}")))
                .collect();
            assert!(
                missing.is_empty(),
                "{} does not name these Node exports: {missing:?}",
                path.display()
            );
        }
    }

    #[test]
    fn napi_exports_match_capability_parity_table() {
        use std::collections::BTreeSet;

        let scanned: BTreeSet<String> = scanned_function_exports();
        assert_eq!(
            scanned.len(),
            9,
            "expected nine #[napi(js_name = ...)] function exports, scanned {scanned:?}"
        );

        let table: BTreeSet<String> = fallow_types::mcp_manifest::CAPABILITY_PARITY
            .iter()
            .filter_map(|row| row.napi_export)
            .map(str::to_string)
            .collect();

        assert_eq!(
            scanned, table,
            "the #[napi(js_name = ...)] exports must equal the CAPABILITY_PARITY napi_export \
             column exactly (missing => a new export is not in the table; extra => a stale \
             table entry)"
        );
    }
}
