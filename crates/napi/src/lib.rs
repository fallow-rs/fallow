#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests use unwrap and expect to keep fixture setup concise"
    )
)]

mod reports;

use fallow_engine::programmatic as api;
use fallow_engine::programmatic::CombinedFlags;
use fallow_engine::programmatic::ComplexityFlags;
use fallow_engine::programmatic::run::{EnvSnapshot, HostInputs, Surface};
use napi::bindgen_prelude::{AsyncTask, JsObjectValue, ToNapiValue, Unknown};
use napi::{Env, ScopedTask, Status};
use napi_derive::napi;
use serde::Deserialize;
use serde_json::Value;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TypeAwareOptions {
    enabled: Option<bool>,
    projects: Option<Vec<String>>,
    require: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeadCodeOptions {
    root: Option<String>,
    config_path: Option<String>,
    allow_remote_extends: Option<bool>,
    no_cache: Option<bool>,
    threads: Option<u32>,
    diff_file: Option<String>,
    production: Option<bool>,
    changed_since: Option<String>,
    /// Ignore the per-package refs of `workspaces.changedSince` for this call.
    no_package_baselines: Option<bool>,
    /// Ignore the `baselines` config section for this call, as `--no-baseline`
    /// does on the CLI.
    no_baseline: Option<bool>,
    workspace: Option<Vec<String>>,
    changed_workspaces: Option<String>,
    explain: Option<bool>,
    type_aware: Option<TypeAwareOptions>,
    /// Report only these rule codes or groups.
    only_rules: Option<Vec<String>>,
    /// Exclude these rules from the default report.
    skip_rules: Option<Vec<String>>,
    files: Option<Vec<String>>,
    include_entry_exports: Option<bool>,
    show_cascade: Option<bool>,
    finding_ids: Option<Vec<String>>,
}

/// With no selector, the architecture report includes all three groups.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ArchitectureOptions {
    root: Option<String>,
    config_path: Option<String>,
    allow_remote_extends: Option<bool>,
    no_cache: Option<bool>,
    threads: Option<u32>,
    diff_file: Option<String>,
    production: Option<bool>,
    changed_since: Option<String>,
    /// Ignore the per-package refs of `workspaces.changedSince` for this call.
    no_package_baselines: Option<bool>,
    /// Ignore the `baselines` config section for this call, as `--no-baseline`
    /// does on the CLI.
    no_baseline: Option<bool>,
    workspace: Option<Vec<String>>,
    changed_workspaces: Option<String>,
    explain: Option<bool>,
    only_rules: Option<Vec<String>>,
    skip_rules: Option<Vec<String>>,
    files: Option<Vec<String>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DuplicationOptions {
    root: Option<String>,
    config_path: Option<String>,
    allow_remote_extends: Option<bool>,
    no_cache: Option<bool>,
    threads: Option<u32>,
    diff_file: Option<String>,
    production: Option<bool>,
    changed_since: Option<String>,
    /// Ignore the per-package refs of `workspaces.changedSince` for this call.
    no_package_baselines: Option<bool>,
    /// Ignore the `baselines` config section for this call, as `--no-baseline`
    /// does on the CLI.
    no_baseline: Option<bool>,
    workspace: Option<Vec<String>>,
    changed_workspaces: Option<String>,
    explain: Option<bool>,
    only_rules: Option<Vec<String>>,
    skip_rules: Option<Vec<String>>,
    mode: Option<String>,
    near: Option<bool>,
    min_tokens: Option<u32>,
    min_lines: Option<u32>,
    /// Minimum occurrences before a clone group is reported. Must be >= 2.
    /// Defaults to 2 (current behavior).
    min_occurrences: Option<u32>,
    threshold: Option<f64>,
    skip_local: Option<bool>,
    /// Omit clone instances whose path is a symlink or lies under a symlinked
    /// directory. `None` defers to the project config.
    ignore_symlinks: Option<bool>,
    cross_language: Option<bool>,
    ignore_imports: Option<bool>,
    top: Option<u32>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SimilarCodeOptions {
    root: Option<String>,
    config_path: Option<String>,
    allow_remote_extends: Option<bool>,
    no_cache: Option<bool>,
    threads: Option<u32>,
    diff_file: Option<String>,
    changed_since: Option<String>,
    workspace: Option<Vec<String>>,
    changed_workspaces: Option<String>,
    threshold: Option<f64>,
    min_lines: Option<u32>,
    top: Option<u32>,
    files: Option<Vec<String>>,
    /// Exact binary path injected only by the official JS loader after
    /// package-version and Ed25519 verification.
    adapter_provider_path: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FeatureFlagsOptions {
    #[serde(flatten)]
    enforcement: Enforcement,
    root: Option<String>,
    config_path: Option<String>,
    allow_remote_extends: Option<bool>,
    no_cache: Option<bool>,
    threads: Option<u32>,
    diff_file: Option<String>,
    production: Option<bool>,
    changed_since: Option<String>,
    workspace: Option<Vec<String>>,
    changed_workspaces: Option<String>,
    explain: Option<bool>,
    top: Option<u32>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ComplexityOptions {
    only_rules: Option<Vec<String>>,
    skip_rules: Option<Vec<String>>,
    runtime_coverage: Option<String>,
    min_invocations_hot: Option<u64>,
    min_observation_volume: Option<u32>,
    low_traffic_threshold: Option<f64>,
    root: Option<String>,
    config_path: Option<String>,
    allow_remote_extends: Option<bool>,
    no_cache: Option<bool>,
    threads: Option<u32>,
    diff_file: Option<String>,
    production: Option<bool>,
    changed_since: Option<String>,
    /// Ignore the `baselines` config section for this call, as `--no-baseline`
    /// does on the CLI.
    no_baseline: Option<bool>,
    workspace: Option<Vec<String>>,
    changed_workspaces: Option<String>,
    explain: Option<bool>,
    type_aware: Option<TypeAwareOptions>,
    max_cyclomatic: Option<u32>,
    max_cognitive: Option<u32>,
    max_crap: Option<f64>,
    max_file_lines: Option<u32>,
    top: Option<u32>,
    sort: Option<String>,
    complexity_breakdown: Option<bool>,
    complexity: Option<bool>,
    file_scores: Option<bool>,
    coverage_gaps: Option<bool>,
    hotspots: Option<bool>,
    ownership: Option<bool>,
    ownership_emails: Option<String>,
    targets: Option<bool>,
    css: Option<bool>,
    css_deep: Option<bool>,
    effort: Option<String>,
    score: Option<bool>,
    since: Option<String>,
    min_commits: Option<u32>,
    coverage: Option<String>,
    coverage_root: Option<String>,
}

/// The translation of one Node option object into the options of the Rust
/// API, with the environment snapshot of the call.
trait ToApiOptions {
    /// The options of the Rust API.
    type Api;

    fn to_api(self, env: EnvSnapshot) -> napi::Result<Self::Api>;
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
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
) -> napi::Result<fallow_engine::programmatic::AnalysisOptions> {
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

    let type_aware_require_explicit = input
        .type_aware
        .as_ref()
        .is_some_and(|opts| opts.require.is_some());
    let type_aware = map_type_aware_options(input.type_aware)?;
    Ok(fallow_engine::programmatic::AnalysisOptions {
        gates: api::GateOptions {
            type_aware_policy: api::TypeAwarePolicy::Configured,
            ..Default::default()
        },
        semantic_refinement: Some(fallow_type_aware::refine_programmatic_dead_code),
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
        type_aware_require_explicit,
        host: Some(HostInputs {
            surface: Surface::Node,
            env,
        }),
        // A JS embedder cannot hold a Rust cancellation token, so the napi
        // surface never carries one.
        ..fallow_engine::programmatic::AnalysisOptions::default()
    })
}

fn map_type_aware_options(
    input: Option<TypeAwareOptions>,
) -> napi::Result<fallow_engine::programmatic::TypeAwareOptions> {
    let Some(input) = input else {
        return Ok(fallow_engine::programmatic::TypeAwareOptions::default());
    };
    let require = match input.require.as_deref() {
        None | Some("best-effort") => fallow_config::TypeAwareRequire::BestEffort,
        Some("complete") => fallow_config::TypeAwareRequire::Complete,
        Some(value) => {
            return Err(invalid_enum_value(
                "typeAware.require",
                value,
                &["best-effort", "complete"],
            ));
        }
    };
    Ok(fallow_engine::programmatic::TypeAwareOptions {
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
    let suggestion = fallow_config::levenshtein::closest_match(
        &normalize_enum_literal(value),
        allowed.iter().copied(),
    )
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

fn parse_duplication_mode(
    value: Option<String>,
) -> napi::Result<Option<fallow_config::DetectionMode>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let normalized = normalize_enum_literal(&value);
    match normalized.as_str() {
        "exact" => Ok(Some(fallow_config::DetectionMode::Exact)),
        "structural" => Ok(Some(fallow_config::DetectionMode::Structural)),
        "loose" => Ok(Some(fallow_config::DetectionMode::Loose)),
        _ => {
            if let Some(replacement) = fallow_config::removed_v3_mode_replacement(&normalized) {
                Err(napi::Error::new(
                    Status::InvalidArg,
                    format!(
                        "mode '{}' was removed in v4. Use {replacement}.",
                        value.trim()
                    ),
                ))
            } else {
                Err(invalid_enum_value(
                    "mode",
                    &value,
                    &["exact", "structural", "loose"],
                ))
            }
        }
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
        "hash" => Err(napi::Error::new(
            Status::InvalidArg,
            "ownershipEmails \"hash\" was removed in v4. Use \"anonymized\".",
        )),
        _ => Err(invalid_enum_value(
            "ownershipEmails",
            &value,
            &["raw", "handle", "anonymized"],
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

impl DeadCodeOptions {
    fn selection(
        &self,
    ) -> napi::Result<fallow_types::finding_filter_set::Selection<fallow_types::rules::RuleSet>>
    {
        fallow_types::mcp_manifest::rule_selection(
            self.only_rules.as_deref(),
            self.skip_rules.as_deref(),
            fallow_types::rules::RuleSurface::DeadCode,
        )
        .map_err(|error| selection_error(&error))
    }
}

impl ToApiOptions for DeadCodeOptions {
    type Api = api::DeadCodeOptions;

    fn to_api(self, env: EnvSnapshot) -> napi::Result<api::DeadCodeOptions> {
        let value = self;
        Ok(api::DeadCodeOptions {
            selection: value.selection()?,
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
            selection: fallow_types::mcp_manifest::rule_selection(
                value.only_rules.as_deref(),
                value.skip_rules.as_deref(),
                fallow_types::rules::RuleSurface::Architecture,
            )
            .map_err(|error| selection_error(&error))?,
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
        })
    }
}

impl ToApiOptions for DuplicationOptions {
    type Api = api::DuplicationOptions;

    fn to_api(self, env: EnvSnapshot) -> napi::Result<api::DuplicationOptions> {
        let value = self;
        Ok(api::DuplicationOptions {
            selection: fallow_types::mcp_manifest::rule_selection(
                value.only_rules.as_deref(),
                value.skip_rules.as_deref(),
                fallow_types::rules::RuleSurface::Duplication,
            )
            .map_err(|error| selection_error(&error))?,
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
                    return Err(napi::Error::new(
                        Status::InvalidArg,
                        format!("minOccurrences must be at least 2 (got {n})"),
                    ));
                }
                Some(n) => Some(n as usize),
                None => None,
            },
            threshold: api::validate_duplication_threshold(value.threshold)
                .map_err(|err| napi::Error::new(Status::InvalidArg, err.message))?,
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
            selection: fallow_types::mcp_manifest::rule_selection(
                value.only_rules.as_deref(),
                value.skip_rules.as_deref(),
                fallow_types::rules::RuleSurface::Health,
            )
            .map_err(|error| selection_error(&error))?,
            runtime_coverage: value.runtime_coverage.map(Into::into).map(|path| {
                fallow_engine::health::RuntimeCoverageOptions {
                    path,
                    min_invocations_hot: value.min_invocations_hot.unwrap_or(100),
                    min_observation_volume: value.min_observation_volume,
                    low_traffic_threshold: value.low_traffic_threshold,
                }
            }),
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
            max_crap: analysis_input::max_crap(value.max_crap)?,
            max_file_lines: value.max_file_lines,
            top: value.top.map(|n| n as usize),
            sort: parse_complexity_sort(value.sort)?,
            flags: fallow_types::flag_set!(ComplexityFlags {
                COMPLEXITY_BREAKDOWN: value.complexity_breakdown.unwrap_or(false),
                COMPLEXITY: value.complexity.unwrap_or(false),
                FILE_SCORES: value.file_scores.unwrap_or(false),
                COVERAGE_GAPS: value.coverage_gaps.unwrap_or(false),
                HOTSPOTS: value.hotspots.unwrap_or(false),
                OWNERSHIP: value.ownership.unwrap_or(false),
                TARGETS: value.targets.unwrap_or(false),
                CSS: value.css.unwrap_or(false),
                CSS_DEEP: value.css_deep.unwrap_or(false),
                SCORE: value.score.unwrap_or(false),
            }),
            ownership_emails: parse_ownership_email_mode(value.ownership_emails)?,
            effort: parse_target_effort(value.effort)?,
            since: value.since,
            min_commits: value.min_commits,
            coverage: value.coverage.map(std::path::PathBuf::from),
            coverage_root: value.coverage_root.map(std::path::PathBuf::from),
        })
    }
}

fn to_napi_error(env: Env, error: fallow_output::ProgrammaticError) -> napi::Error {
    let fallow_output::ProgrammaticError {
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

    let _ = js_error.set_named_property("name", "FallowError");
    let _ = js_error.set_named_property("exitCode", u32::from(exit_code));
    let _ = js_error.set_named_property("code", code.as_deref().unwrap_or("FALLOW_ANALYSIS_ERROR"));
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

type ProgrammaticWork =
    Box<dyn FnOnce() -> Result<Value, fallow_output::ProgrammaticError> + Send + 'static>;

#[doc(hidden)]
pub struct ProgrammaticTask {
    task: Option<ProgrammaticWork>,
    summary: bool,
    error: Option<fallow_output::ProgrammaticError>,
}

impl ProgrammaticTask {
    fn new<F>(task: F) -> Self
    where
        F: FnOnce() -> Result<Value, fallow_output::ProgrammaticError> + Send + 'static,
    {
        Self {
            task: Some(Box::new(task)),
            summary: false,
            error: None,
        }
    }
}

impl<'task> ScopedTask<'task> for ProgrammaticTask {
    type Output = Value;
    type JsValue = Unknown<'task>;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        let Some(task) = self.task.take() else {
            return Err(napi::Error::new(
                Status::GenericFailure,
                "programmatic task was already consumed",
            ));
        };

        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            #[cfg(any(test, debug_assertions, feature = "test-hooks"))]
            assert!(
                std::env::var_os("FALLOW_NAPI_TEST_PANIC").is_none(),
                "FALLOW_NAPI_TEST_PANIC set: deliberate test panic"
            );
            task()
        }));

        match outcome {
            Ok(Ok(mut output)) => {
                if self.summary {
                    fallow_output::wire::retain_summary(&mut output);
                }
                Ok(output)
            }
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
                let error = fallow_output::ProgrammaticError::new(
                    format!("internal error (panic): {detail}"),
                    2,
                )
                .with_code("FALLOW_PANIC");
                let message = error.message.clone();
                self.error = Some(error);
                Err(napi::Error::new(Status::GenericFailure, message))
            }
        }
    }

    fn resolve(&mut self, env: &'task Env, output: Self::Output) -> napi::Result<Self::JsValue> {
        env.to_js_value(&output)
    }

    fn reject(&mut self, env: &'task Env, err: napi::Error) -> napi::Result<Self::JsValue> {
        let error = self.error.take().unwrap_or_else(|| {
            fallow_output::ProgrammaticError::new(err.reason.clone(), 2)
                .with_code("FALLOW_NODE_ERROR")
        });
        Err(to_napi_error(*env, error))
    }
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Enforcement {
    findings_gate: Option<bool>,
    fail_on_findings: Option<bool>,
    report_only: Option<bool>,
}

impl Enforcement {
    fn apply(self, gates: &mut api::GateOptions) -> napi::Result<()> {
        gates.findings_gate = self.findings_gate.unwrap_or(true);
        gates.fail_on_findings = self.fail_on_findings.unwrap_or(false);
        gates.report_only = self.report_only.unwrap_or(false);
        if !gates.findings_gate && gates.fail_on_findings {
            return Err(selection_error(
                "Do not combine findingsGate=false with failOnFindings=true.",
            ));
        }
        Ok(())
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> napi::Result<T> {
    serde_json::from_value(value)
        .map_err(|error| napi::Error::new(Status::InvalidArg, error.to_string()))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CombinedInput {
    #[serde(flatten)]
    enforcement: Enforcement,
    only_analyses: Option<Vec<String>>,
    skip_analyses: Option<Vec<String>>,
    #[serde(flatten)]
    common: CommonOptionsInput,
    include_entry_exports: Option<bool>,
    show_cascade: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AuditInput {
    kind: Option<AuditKind>,
    runtime_coverage: Option<std::path::PathBuf>,
    min_invocations_hot: Option<u64>,
    group_by: Option<String>,
    explain_skipped: Option<bool>,
    dead_code_baseline: Option<std::path::PathBuf>,
    duplication_baseline: Option<std::path::PathBuf>,
    health_baseline: Option<std::path::PathBuf>,
    #[serde(flatten)]
    enforcement: Enforcement,
    #[serde(flatten)]
    common: CommonOptionsInput,
    base: Option<String>,
    only_analyses: Option<Vec<String>>,
    skip_analyses: Option<Vec<String>>,
    gate: Option<fallow_config::AuditGate>,
    worsened: Option<fallow_config::AuditWorsened>,
    gate_test_files: Option<bool>,
    css: Option<bool>,
    css_deep: Option<bool>,
    max_crap: Option<f64>,
    coverage: Option<std::path::PathBuf>,
    coverage_root: Option<std::path::PathBuf>,
}

fn selection_error(message: &str) -> napi::Error {
    napi::Error::new(
        Status::InvalidArg,
        message
            .replace("only_rules", "onlyRules")
            .replace("skip_rules", "skipRules")
            .replace("only_analyses", "onlyAnalyses")
            .replace("skip_analyses", "skipAnalyses"),
    )
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum AuditKind {
    Report,
    Brief,
}

impl AuditInput {
    fn options(self, env: EnvSnapshot) -> napi::Result<api::AuditOptions> {
        let mut analysis = map_common_options(self.common, env)?;
        let mut gates = api::GateOptions::report(
            self.group_by.as_deref(),
            self.explain_skipped.unwrap_or(false),
        )
        .map_err(|e| selection_error(&e))?;
        gates.baselines = api::BaselinePaths {
            dead_code: self.dead_code_baseline,
            duplication: self.duplication_baseline,
            health: self.health_baseline,
        };
        self.enforcement.apply(&mut gates)?;
        (gates.only_analyses, gates.skip_analyses) =
            fallow_types::mcp_manifest::analysis_selection(
                self.only_analyses.as_deref(),
                self.skip_analyses.as_deref(),
                true,
            )
            .map_err(|error| selection_error(&error))?;
        analysis.gates = gates;
        if analysis.gates.includes_health() || matches!(self.kind, Some(AuditKind::Brief)) {
            analysis.semantic_refinement = Some(fallow_type_aware::refine_audit);
        }
        Ok(api::AuditOptions {
            runtime_coverage: self.runtime_coverage,
            min_invocations_hot: self.min_invocations_hot.unwrap_or(100),
            production: analysis.production,
            analysis,
            base: self.base,
            gate: self.gate,
            worsened: self.worsened,
            fail_on_findings: self.enforcement.fail_on_findings,
            gate_test_files: self.gate_test_files,
            css: self.css,
            css_deep: self.css_deep,
            max_crap: analysis_input::max_crap(self.max_crap)?,
            coverage: self.coverage,
            coverage_root: self.coverage_root,
            ..Default::default()
        })
    }
}

mod analysis_input;
use analysis_input::{take_summary, validate_analysis_input};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReportInput<T> {
    #[serde(flatten)]
    options: T,
    baseline: Option<std::path::PathBuf>,
    group_by: Option<String>,
    #[serde(flatten)]
    enforcement: Enforcement,
    explain_skipped: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeadCodeInput {
    #[serde(flatten)]
    options: DeadCodeOptions,
    baseline: Option<std::path::PathBuf>,
    group_by: Option<String>,
    #[serde(flatten)]
    enforcement: Enforcement,
    explain_skipped: Option<bool>,
    fail_on_regression: Option<bool>,
    regression_baseline: Option<std::path::PathBuf>,
    tolerance: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HealthInput {
    #[serde(flatten)]
    options: ComplexityOptions,
    baseline: Option<std::path::PathBuf>,
    group_by: Option<String>,
    #[serde(flatten)]
    enforcement: Enforcement,
    explain_skipped: Option<bool>,
    min_score: Option<f64>,
    min_severity: Option<fallow_output::FindingSeverity>,
    churn_file: Option<std::path::PathBuf>,
    trend_from: Option<std::path::PathBuf>,
    trend: Option<bool>,
    shallow_directories: Option<bool>,
    type_coupling: Option<bool>,
    group: Option<String>,
}

#[napi(js_name = "security")]
pub fn security(options: Option<Value>) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    reports::security_task(options, EnvSnapshot::capture()).map(AsyncTask::new)
}

#[napi(js_name = "project")]
pub fn project(options: Option<Value>) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    reports::project_task(options, EnvSnapshot::capture()).map(AsyncTask::new)
}

#[napi(js_name = "impactClosure")]
pub fn impact_closure(options: Value) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    reports::impact_closure_task(options, EnvSnapshot::capture()).map(AsyncTask::new)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GuardInput {
    #[serde(flatten)]
    common: CommonOptionsInput,
    files: Vec<String>,
}

#[napi(js_name = "guard")]
pub fn guard(options: Value) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let input: GuardInput = decode(options)?;
    let analysis = map_common_options(input.common, EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        api::guard::report(&analysis, &input.files)
    })))
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Target {
    File {
        file: String,
    },
    Symbol {
        file: String,
        #[serde(rename = "exportName")]
        export_name: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InspectInput {
    #[serde(flatten)]
    common: CommonOptionsInput,
    target: Target,
    symbol_chain: Option<bool>,
    include_churn: Option<bool>,
}

#[napi(js_name = "inspect")]
pub fn inspect(options: Value) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let input: InspectInput = decode(options)?;
    let mut analysis = map_common_options(input.common, EnvSnapshot::capture())?;
    analysis.explain = false;
    let target = match input.target {
        Target::File { file } => api::InspectTarget::File { file },
        Target::Symbol { file, export_name } => api::InspectTarget::Symbol { file, export_name },
    };
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        let cache = api::context::resolve_analysis_root(analysis.root.as_deref())?.join(".fallow");
        let opts = api::InspectOptions {
            analysis,
            target,
            symbol_chain: input.symbol_chain.unwrap_or(false),
            cloud: false,
            churn_cache_dir: input
                .include_churn
                .unwrap_or(false)
                .then_some(cache.as_path()),
            analysis_run_id: None,
            max_file_size: None,
        };
        api::inspect::report(
            &opts,
            &fallow_type_aware::InspectCompanion(&opts.analysis, None),
        )
    })))
}

fn combined_task(args: Value, env: EnvSnapshot) -> napi::Result<ProgrammaticTask> {
    let value: CombinedInput = decode(args)?;
    let mut analysis = map_common_options(value.common, env)?;
    value.enforcement.apply(&mut analysis.gates)?;
    (analysis.gates.only_analyses, analysis.gates.skip_analyses) =
        fallow_types::mcp_manifest::analysis_selection(
            value.only_analyses.as_deref(),
            value.skip_analyses.as_deref(),
            false,
        )
        .map_err(|error| selection_error(&error))?;
    let options = api::CombinedOptions {
        analysis,
        health_options: api::ComplexityOptions {
            flags: fallow_types::flag_set!(ComplexityFlags {
                COMPLEXITY: true,
                FILE_SCORES: true,
                HOTSPOTS: true,
                TARGETS: true
            }),
            ..Default::default()
        },
        flags: CombinedFlags::ALL_DOMAINS.with(fallow_types::flag_set!(CombinedFlags {
            INCLUDE_ENTRY_EXPORTS: value.include_entry_exports.unwrap_or(false),
            SHOW_CASCADE: value.show_cascade.unwrap_or(false),
        })),
        ..Default::default()
    };
    Ok(ProgrammaticTask::new(move || {
        api::run_combined(&options).and_then(api::serialize_combined_programmatic_json)
    }))
}

fn dead_code_task(args: Value, env: EnvSnapshot) -> napi::Result<ProgrammaticTask> {
    let input: DeadCodeInput = decode(args)?;
    let mut options = input.options.to_api(env)?;
    let mut gates = api::GateOptions::report(
        input.group_by.as_deref(),
        input.explain_skipped.unwrap_or(false),
    )
    .map_err(|e| selection_error(&e))?;
    gates.baselines.dead_code = input.baseline;
    input.enforcement.apply(&mut gates)?;
    options.analysis.gates = gates;
    analysis_input::check_tolerance(input.tolerance.as_deref())?;
    options
        .analysis
        .gates
        .regression(
            input.fail_on_regression.unwrap_or(false),
            input.regression_baseline,
            input.tolerance.as_deref(),
        )
        .map_err(|e| selection_error(&e))?;
    Ok(ProgrammaticTask::new(move || {
        api::run_dead_code(&options).and_then(api::serialize_dead_code_programmatic_json)
    }))
}

fn architecture_task(args: Value, env: EnvSnapshot) -> napi::Result<ProgrammaticTask> {
    let input: ReportInput<ArchitectureOptions> = decode(args)?;
    let mut options = input.options.to_api(env)?;
    let mut gates = api::GateOptions::report(
        input.group_by.as_deref(),
        input.explain_skipped.unwrap_or(false),
    )
    .map_err(|e| selection_error(&e))?;
    gates.baselines.dead_code = input.baseline;
    input.enforcement.apply(&mut gates)?;
    options.analysis.gates = gates;
    Ok(ProgrammaticTask::new(move || {
        api::run_architecture(&options).and_then(api::serialize_architecture_programmatic_json)
    }))
}

fn health_task(args: Value, env: EnvSnapshot) -> napi::Result<ProgrammaticTask> {
    let input: HealthInput = decode(args)?;
    let mut options = input.options.to_api(env)?;
    let mut gates = api::GateOptions::report(
        input.group_by.as_deref(),
        input.explain_skipped.unwrap_or(false),
    )
    .map_err(|e| selection_error(&e))?;
    gates.baselines.health = input.baseline;
    input.enforcement.apply(&mut gates)?;
    options.analysis.gates = gates;
    let options = api::HealthReportOptions {
        complexity: options,
        min_score: analysis_input::min_score(input.min_score)?,
        min_severity: input.min_severity,
        churn_file: input.churn_file,
        trend_from: input.trend_from,
        trend: input.trend.unwrap_or(false),
        shallow_directories: input.shallow_directories.unwrap_or(false),
        type_coupling: input.type_coupling.unwrap_or(false),
        companion: Some(fallow_type_aware::programmatic_coupling),
        group_filter: input
            .group
            .map(|names| names.split(',').map(str::to_string).collect()),
        ..Default::default()
    };
    Ok(ProgrammaticTask::new(move || {
        api::run_health(&options).and_then(api::serialize_health_programmatic_json)
    }))
}

fn duplication_task(args: Value, env: EnvSnapshot) -> napi::Result<ProgrammaticTask> {
    let input: ReportInput<DuplicationOptions> = decode(args)?;
    let mut options = input.options.to_api(env)?;
    let mut gates = api::GateOptions::report(
        input.group_by.as_deref(),
        input.explain_skipped.unwrap_or(false),
    )
    .map_err(|e| selection_error(&e))?;
    gates.baselines.duplication = input.baseline;
    input.enforcement.apply(&mut gates)?;
    options.analysis.gates = gates;
    Ok(ProgrammaticTask::new(move || {
        api::run_duplication(&options).and_then(api::serialize_duplication_programmatic_json)
    }))
}

fn flags_task(args: Value, env: EnvSnapshot) -> napi::Result<ProgrammaticTask> {
    let input = decode::<FeatureFlagsOptions>(args)?;
    let enforcement = input.enforcement;
    let mut options = input.to_api(env)?;
    enforcement.apply(&mut options.analysis.gates)?;
    Ok(ProgrammaticTask::new(move || {
        api::run_feature_flags(&options).and_then(api::serialize_feature_flags_programmatic_json)
    }))
}

#[napi(js_name = "analyze")]
pub fn analyze(options: Option<Value>) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let mut args = options.unwrap_or_else(|| serde_json::json!({}));
    let kind = args
        .as_object_mut()
        .and_then(|object| object.remove("kind"))
        .unwrap_or_else(|| Value::from("combined"));
    let summary = take_summary(&mut args)?;
    validate_analysis_input(&kind, &args)?;
    let env = EnvSnapshot::capture();
    let mut task = match kind.as_str() {
        Some("combined") => combined_task(args, env)?,
        Some("dead-code") => dead_code_task(args, env)?,
        Some("architecture") => architecture_task(args, env)?,
        Some("health") => health_task(args, env)?,
        Some("duplication") => duplication_task(args, env)?,
        Some("flags") => flags_task(args, env)?,
        _ => {
            return Err(napi::Error::new(
                Status::InvalidArg,
                "Choose kind from combined, dead-code, architecture, duplication, health or flags.",
            ));
        }
    };
    task.summary = summary;
    Ok(AsyncTask::new(task))
}

#[napi(js_name = "audit")]
pub fn audit(options: Option<Value>) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let mut args = options.unwrap_or_else(|| serde_json::json!({}));
    let summary = take_summary(&mut args)?;
    if args.get("view").is_some() {
        return Err(selection_error("Unknown parameter 'view'. Use kind."));
    }
    if args.get("failOnWarnings").is_some() {
        return Err(selection_error(
            "Unknown parameter 'failOnWarnings'. Use failOnFindings.",
        ));
    }
    validate_analysis_input(&Value::from("audit"), &args)?;
    let input = decode::<AuditInput>(args)?;
    let brief = matches!(input.kind, Some(AuditKind::Brief));
    let options = input.options(EnvSnapshot::capture())?;
    let mut task = ProgrammaticTask::new(move || {
        if brief {
            return api::run_audit_brief(options);
        }
        api::run_audit(&options).and_then(api::serialize_audit_programmatic_json)
    });
    task.summary = summary;
    Ok(AsyncTask::new(task))
}

#[napi(js_name = "similarCode")]
pub fn similar_code(options: Value) -> napi::Result<AsyncTask<ProgrammaticTask>> {
    let options = decode::<SimilarCodeOptions>(options)?.to_api(EnvSnapshot::capture())?;
    Ok(AsyncTask::new(ProgrammaticTask::new(move || {
        fallow_similar::run_similar_code(&options).and_then(|output| {
            fallow_output::serialize_similar_code_json_output(output)
                .map_err(|err| fallow_output::ProgrammaticError::new(err.to_string(), 2))
        })
    })))
}

#[cfg(test)]
#[path = "run_parity_tests.rs"]
mod run_parity_tests;

#[cfg(test)]
mod tests {
    use fallow_engine::programmatic::ComplexityFlags;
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

    #[test]
    fn selector_lists_reject_conflicts_and_suggest_registered_names() {
        for (only_rules, skip_rules, message) in [
            (
                Some(vec![]),
                Some(vec![]),
                "either `onlyRules` or `skipRules`",
            ),
            (
                Some(vec!["unused-fil".into()]),
                None,
                "Did you mean 'unused-file'",
            ),
            (None, Some(vec!["shared-state".into()]), "Unknown rule"),
            (Some(vec!["cycles".into()]), None, "kind = architecture"),
            (None, Some(vec!["--unused-files".into()]), "Unknown rule"),
        ] {
            let error = to_api(DeadCodeOptions {
                only_rules,
                skip_rules,
                ..Default::default()
            })
            .unwrap_err();
            assert_eq!(error.status, Status::InvalidArg);
            assert!(error.reason.contains(message), "{}", error.reason);
        }
    }

    #[test]
    fn empty_only_selects_nothing_and_skip_does_not_opt_in() {
        let empty = fallow_types::rules::RuleSet::empty();
        assert_eq!(
            DeadCodeOptions::default().selection().unwrap(),
            fallow_types::finding_filter_set::Selection::Default
        );
        let options = DeadCodeOptions {
            only_rules: Some(vec![]),
            ..Default::default()
        };
        assert_eq!(
            options.selection().unwrap(),
            fallow_types::finding_filter_set::Selection::Only(empty)
        );
        let options = DeadCodeOptions {
            skip_rules: Some(vec!["unused-file".into()]),
            ..Default::default()
        };
        let selection = options.selection().unwrap();
        assert_eq!(
            selection,
            fallow_types::finding_filter_set::Selection::AllExcept(
                empty.with(fallow_types::rules::Rule::UnusedFile)
            )
        );
        assert!(selection.explicit().is_empty());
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
            only_rules: Some(vec!["unused-file".into(), "unused-deps".into()]),
            skip_rules: None,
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
        assert_eq!(
            options.selection,
            fallow_types::finding_filter_set::Selection::Only(
                fallow_types::rules::RuleSet::empty()
                    .with(fallow_types::rules::Rule::UnusedFile)
                    .union(fallow_types::rules::Selector::UnusedDeps.rules())
            )
        );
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
    fn explicit_production_false_is_forwarded_as_override() {
        let options = to_api(DeadCodeOptions {
            production: Some(false),
            ..DeadCodeOptions::default()
        })
        .expect("options should map");

        assert_eq!(options.analysis.production_override, Some(false));
    }

    #[test]
    fn detect_duplication_rejects_unknown_mode() {
        let Err(error) = to_api(DuplicationOptions {
            mode: Some("strictest".to_string()),
            ..DuplicationOptions::default()
        }) else {
            panic!("option validation should fail");
        };

        assert_eq!(error.status, Status::InvalidArg);
        assert_eq!(
            error.reason,
            "invalid `mode` value `strictest`; expected one of: exact, structural, loose"
        );
    }

    #[test]
    fn detect_duplication_rejects_single_min_occurrence() {
        let reason = error_reason(to_api(DuplicationOptions {
            min_occurrences: Some(1),
            ..DuplicationOptions::default()
        }));

        assert_eq!(reason, "minOccurrences must be at least 2 (got 1)");
    }

    /// The status and the message of the error that `run` gives for `options`.
    fn refusal(
        run: fn(Value, EnvSnapshot) -> napi::Result<ProgrammaticTask>,
        options: Value,
    ) -> (Status, String) {
        match run(options, EnvSnapshot::none()) {
            Ok(_) => panic!("option validation should fail"),
            Err(error) => (error.status, error.reason),
        }
    }

    #[test]
    fn a_number_that_cannot_work_is_an_invalid_argument_with_its_option_name() {
        type Run = fn(Value, EnvSnapshot) -> napi::Result<ProgrammaticTask>;
        let audit: Run = |options, env| {
            decode::<AuditInput>(options)?
                .options(env)
                .map(|_| ProgrammaticTask::new(|| Ok(Value::Null)))
        };
        let cases: [(Run, Value, &str); 5] = [
            (
                health_task,
                serde_json::json!({ "minScore": 101 }),
                "minScore",
            ),
            (
                health_task,
                serde_json::json!({ "minScore": -1 }),
                "minScore",
            ),
            (health_task, serde_json::json!({ "maxCrap": -1 }), "maxCrap"),
            (audit, serde_json::json!({ "maxCrap": -1 }), "maxCrap"),
            (
                duplication_task,
                serde_json::json!({ "minOccurrences": 1 }),
                "minOccurrences",
            ),
        ];
        for (run, options, name) in cases {
            let (status, reason) = refusal(run, options);
            assert_eq!(status, Status::InvalidArg, "{reason}");
            assert!(reason.contains(name), "{reason}");
        }
    }

    #[test]
    fn a_tolerance_is_checked_without_the_regression_gate() {
        for tolerance in ["zz-bogus", "-1", "NaN%"] {
            let (status, reason) = refusal(
                dead_code_task,
                serde_json::json!({ "tolerance": tolerance }),
            );
            assert_eq!(status, Status::InvalidArg, "{reason}");
            assert!(reason.contains("tolerance"), "{reason}");
        }
        assert!(
            dead_code_task(
                serde_json::json!({ "tolerance": "2%" }),
                EnvSnapshot::none()
            )
            .is_ok()
        );
    }

    #[test]
    fn compute_complexity_rejects_unknown_sort() {
        let reason = error_reason(to_api(ComplexityOptions {
            sort: Some("risk".to_string()),
            ..ComplexityOptions::default()
        }));

        assert_eq!(
            reason,
            "invalid `sort` value `risk`; expected one of: cyclomatic, cognitive, lines, severity"
        );
    }

    #[test]
    fn compute_complexity_rejects_unknown_ownership_email_mode() {
        let reason = error_reason(to_api(ComplexityOptions {
            ownership_emails: Some("masked".to_string()),
            ..ComplexityOptions::default()
        }));

        assert_eq!(
            reason,
            "invalid `ownershipEmails` value `masked`; expected one of: raw, handle, anonymized"
        );
    }

    #[test]
    fn compute_complexity_rejects_removed_hash_ownership_email_mode() {
        let reason = error_reason(to_api(ComplexityOptions {
            ownership_emails: Some("hash".to_string()),
            ..ComplexityOptions::default()
        }));

        assert_eq!(
            reason,
            "ownershipEmails \"hash\" was removed in v4. Use \"anonymized\"."
        );
    }

    #[test]
    fn compute_complexity_rejects_unknown_target_effort() {
        let reason = error_reason(to_api(ComplexityOptions {
            effort: Some("tiny".to_string()),
            ..ComplexityOptions::default()
        }));

        assert_eq!(
            reason,
            "invalid `effort` value `tiny`; expected one of: low, medium, high"
        );
    }

    #[test]
    fn near_miss_enum_value_names_the_literal_the_caller_meant() {
        let reason = error_reason(to_api(ComplexityOptions {
            sort: Some("cyclomatc".to_string()),
            ..ComplexityOptions::default()
        }));

        assert_eq!(
            reason,
            "invalid `sort` value `cyclomatc` (did you mean `cyclomatic`?); \
             expected one of: cyclomatic, cognitive, lines, severity"
        );
    }

    #[test]
    fn compute_complexity_rejects_out_of_range_u16_options() {
        let reason = error_reason(to_api(ComplexityOptions {
            max_cyclomatic: Some(u32::from(u16::MAX) + 1),
            ..ComplexityOptions::default()
        }));

        assert_eq!(reason, "`maxCyclomatic` must be between 0 and 65535");
    }

    #[test]
    fn duplication_options_map_modes_thresholds_and_flags() {
        let options = to_api(DuplicationOptions {
            mode: Some(" LOOSE ".to_string()),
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

        assert!(matches!(
            options.mode,
            Some(fallow_config::DetectionMode::Loose)
        ));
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
    fn duplication_options_reject_removed_v3_modes_with_exact_replacements() {
        for (mode, replacement) in [
            ("strict", "exact"),
            ("mild", "exact"),
            ("weak", "exact with normalization.ignoreStringValues: true"),
            (
                "semantic",
                "loose (set normalization.consistentIdentifiers: false to keep v3 matches)",
            ),
        ] {
            let err = parse_duplication_mode(Some(mode.to_string()))
                .expect_err(&format!("mode {mode} must fail"));
            assert_eq!(err.status, Status::InvalidArg);
            assert!(
                err.reason.contains(&format!(
                    "mode '{mode}' was removed in v4. Use {replacement}."
                )),
                "{mode}: {}",
                err.reason
            );
        }
    }

    #[test]
    fn duplication_options_reject_invalid_threshold_and_normalize_neg_zero() {
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 101.0] {
            let err = to_api(DuplicationOptions {
                threshold: Some(invalid),
                ..DuplicationOptions::default()
            })
            .expect_err(&format!("threshold {invalid:?} must fail"));
            assert_eq!(err.status, Status::InvalidArg);
        }

        let neg_zero = to_api(DuplicationOptions {
            threshold: Some(-0.0),
            ..DuplicationOptions::default()
        })
        .expect("-0.0 must succeed");
        assert_eq!(neg_zero.threshold, Some(0.0));
        assert!(!neg_zero.threshold.unwrap().is_sign_negative());
    }

    #[test]
    fn feature_flags_options_map_common_fields_and_top() {
        let options = to_api(FeatureFlagsOptions {
            enforcement: Enforcement::default(),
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
            ownership_emails: Some("anonymized".to_string()),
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
        assert!(
            options
                .flags
                .contains(ComplexityFlags::COMPLEXITY_BREAKDOWN)
        );
        assert!(options.flags.contains(ComplexityFlags::COMPLEXITY));
        assert!(options.flags.contains(ComplexityFlags::FILE_SCORES));
        assert!(options.flags.contains(ComplexityFlags::COVERAGE_GAPS));
        assert!(options.flags.contains(ComplexityFlags::HOTSPOTS));
        assert!(options.flags.contains(ComplexityFlags::OWNERSHIP));
        assert!(matches!(
            options.ownership_emails,
            Some(api::OwnershipEmailMode::Anonymized)
        ));
        assert!(options.flags.contains(ComplexityFlags::TARGETS));
        assert!(options.flags.contains(ComplexityFlags::CSS));
        assert!(options.flags.contains(ComplexityFlags::CSS_DEEP));
        assert!(matches!(options.effort, Some(api::TargetEffort::High)));
        assert!(options.flags.contains(ComplexityFlags::SCORE));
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
            analysis: fallow_engine::programmatic::AnalysisOptions {
                root: Some(project.path().to_path_buf()),
                no_cache: true,
                threads: Some(1),
                ..fallow_engine::programmatic::AnalysisOptions::default()
            },
            selection: fallow_types::finding_filter_set::Selection::Only(
                fallow_types::rules::RuleSet::empty().with(fallow_types::rules::Rule::UnusedExport),
            ),
            ..api::DeadCodeOptions::default()
        };
        let mut task = ProgrammaticTask::new(move || {
            api::run_dead_code(&options).and_then(api::serialize_dead_code_programmatic_json)
        });

        let output = task.compute().expect("task should succeed");
        let json = output;
        assert_eq!(json["kind"], "dead-code");
        assert_eq!(unused_export_names(&json), vec!["dead"]);

        let consumed = task.compute().expect_err("task should only run once");
        assert!(consumed.reason.contains("already consumed"));

        let mut failing_task = ProgrammaticTask::new(|| {
            Err(fallow_output::ProgrammaticError::new("analysis failed", 2)
                .with_code("FALLOW_TEST_FAILURE"))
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
                    .and_then(api::serialize_duplication_programmatic_json)
            });
            let json = task.compute().expect("task should succeed");
            let mut groups: Vec<Vec<String>> = json["findings"]
                .as_array()
                .expect("clone groups array")
                .iter()
                .map(|group| {
                    let mut files: Vec<String> = group["details"]["instances"]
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

        assert_eq!(clone_files(None), vec![real.clone()]);
        assert_eq!(clone_files(Some(false)), vec![real.clone(), linked]);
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
        json["findings"]
            .as_array()
            .expect("unused exports array")
            .iter()
            .filter(|row| row["rule"] == "unused-export")
            .map(|row| &row["details"])
            .map(|item| {
                item["name"]
                    .as_str()
                    .or_else(|| item["export_name"].as_str())
                    .expect("unused export name")
            })
            .collect()
    }
}
