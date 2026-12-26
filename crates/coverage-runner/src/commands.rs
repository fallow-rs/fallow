use crate::coverage::AnalyzeArgsFlags;
use crate::coverage::RunContextFlags;
use crate::{
    cli_args::{CoverageCli, LicenseCli},
    coverage, coverage_upload, license,
};
use fallow_output::host::HostContext;
use std::path::Path;
use std::process::ExitCode;

#[derive(clap::Subcommand)]
pub enum CoverageCommand {
    /// Manage the license for continuous or cloud runtime coverage.
    ///
    /// Verified offline against an embedded Ed25519 public key. Stored at
    /// `~/.fallow/license.jwt` (or `$FALLOW_LICENSE_PATH`); `$FALLOW_LICENSE`
    /// takes precedence and is recommended for shared CI runners.
    License {
        #[command(subcommand)]
        subcommand: LicenseCli,
    },

    /// Set up or analyze runtime coverage.
    ///
    /// `setup` runs the resumable first-run flow: license check, runtime
    /// coverage add-on install, capture recipe, and analysis.
    Coverage {
        #[command(subcommand)]
        subcommand: CoverageCli,
    },
}

impl CoverageCommand {
    pub fn run(
        self,
        host: &HostContext,
        inputs: Option<&fallow_config::RunInputs>,
        callbacks: crate::HostCallbacks,
    ) -> ExitCode {
        let _guard = crate::callbacks::bind(host, callbacks);
        match self {
            Self::License { subcommand } => license::run(
                &map_license_subcommand(subcommand),
                host.output,
                host.json_style,
            ),
            Self::Coverage { subcommand } => coverage::run(
                map_coverage_subcommand(
                    &subcommand,
                    host.explain,
                    host.output,
                    host.changed_since.as_deref(),
                ),
                &coverage::RunContext {
                    root: &host.root,
                    config_path: &host.config_path,
                    output: host.output,
                    json_style: host.json_style,
                    flags: fallow_types::flag_set!(RunContextFlags {
                        QUIET: host.quiet,
                        NO_CACHE: host.no_cache,
                        EXPLAIN: host.explain,
                        ALLOW_REMOTE_EXTENDS: host.allow_remote_extends,
                    }),
                    threads: host.threads,
                    run_inputs: inputs,
                },
            ),
        }
    }
}

fn map_license_subcommand(sub: LicenseCli) -> license::LicenseSubcommand {
    match sub {
        LicenseCli::Activate {
            jwt,
            from_file,
            stdin,
            trial,
            email,
        } => license::LicenseSubcommand::Activate(license::ActivateArgs {
            raw_jwt: jwt,
            from_file,
            from_stdin: stdin,
            trial,
            email,
        }),
        LicenseCli::Status => license::LicenseSubcommand::Status,
        LicenseCli::Refresh { api_key } => {
            license::LicenseSubcommand::Refresh(license::RefreshArgs { api_key })
        }
        LicenseCli::Deactivate => license::LicenseSubcommand::Deactivate,
    }
}

fn map_coverage_subcommand(
    sub: &CoverageCli,
    explain: bool,
    output: fallow_config::OutputFormat,
    base: Option<&str>,
) -> coverage::CoverageSubcommand {
    match sub {
        CoverageCli::Setup { args } => args.to_subcommand(explain, output),
        CoverageCli::Analyze(args) => map_coverage_analyze(args),
        CoverageCli::UploadInventory(args) => coverage_upload::map_coverage_upload_inventory(args),
        CoverageCli::UploadSourceMaps(args) => {
            coverage_upload::map_coverage_upload_source_maps(args)
        }
        CoverageCli::UploadStaticFindings { .. } => {
            coverage_upload::map_coverage_upload_static_findings(sub)
        }
        CoverageCli::UploadTestIntelligence(args) => {
            coverage_upload::map_coverage_upload_test_intelligence(args)
        }
        CoverageCli::ReviewPacket {
            api_key,
            api_endpoint,
            repo,
            project_id,
            coverage_period,
            commit_sha,
            files,
            functions,
        } => coverage::CoverageSubcommand::ReviewPacket(coverage::ReviewPacketArgs {
            api_key: api_key.clone(),
            api_endpoint: api_endpoint.clone(),
            repo: repo.clone(),
            project_id: project_id.clone(),
            coverage_period: *coverage_period,
            commit_sha: commit_sha.clone(),
            files: files.clone(),
            functions: functions.clone(),
            base: base.map(str::to_owned),
        }),
        CoverageCli::DeploymentChanges {
            api_key,
            api_endpoint,
            repo,
            sha,
            change,
            limit,
            cursor,
        } => coverage::CoverageSubcommand::DeploymentChanges(coverage::DeploymentChangesArgs {
            api_key: api_key.clone(),
            api_endpoint: api_endpoint.clone(),
            repo: repo.clone(),
            sha: sha.clone(),
            base: base.map(str::to_owned),
            change: change.clone(),
            limit: *limit,
            cursor: cursor.clone(),
        }),
        CoverageCli::TestCostReport {
            api_key,
            api_endpoint,
            repo,
            commit_sha,
            quadrant,
            limit,
        } => coverage::CoverageSubcommand::TestCostReport(coverage::TestCostReportArgs {
            api_key: api_key.clone(),
            api_endpoint: api_endpoint.clone(),
            repo: repo.clone(),
            commit_sha: commit_sha.clone(),
            quadrant: quadrant.clone(),
            limit: *limit,
        }),
    }
}

fn map_coverage_analyze(args: &crate::cli_args::AnalyzeArgs) -> coverage::CoverageSubcommand {
    let crate::cli_args::AnalyzeArgs {
        runtime_coverage,
        cloud,
        api_key,
        api_endpoint,
        repo,
        project_id,
        coverage_period,
        environment,
        commit_sha,
        production,
        min_invocations_hot,
        min_observation_volume,
        low_traffic_threshold,
        top,
        blast_radius,
        importance,
        debug_unmatched,
    } = args;
    coverage::CoverageSubcommand::Analyze(coverage::AnalyzeArgs {
        runtime_coverage: runtime_coverage.clone(),
        flags: fallow_types::flag_set!(AnalyzeArgsFlags {
            CLOUD: *cloud,
            PRODUCTION: *production,
            BLAST_RADIUS: *blast_radius,
            IMPORTANCE: *importance,
            DEBUG_UNMATCHED: *debug_unmatched,
        }),
        api_key: api_key.clone(),
        api_endpoint: api_endpoint.clone(),
        repo: repo.clone(),
        project_id: project_id.clone(),
        coverage_period: *coverage_period,
        environment: environment.clone(),
        commit_sha: commit_sha.clone(),
        min_invocations_hot: *min_invocations_hot,
        min_observation_volume: *min_observation_volume,
        low_traffic_threshold: *low_traffic_threshold,
        top: *top,
    })
}

/// Benchmark hook for local runtime coverage analysis and compact JSON
/// rendering with an in-process sidecar response. This is not a supported API.
#[doc(hidden)]
pub fn benchmark_runtime_coverage_analyze_json(
    root: &Path,
    runtime_coverage_path: &Path,
    response_bytes: &[u8],
    threads: usize,
) -> (ExitCode, usize, usize, usize, String) {
    match coverage::benchmark_local_json(root, runtime_coverage_path, response_bytes, threads) {
        Ok((finding_count, hot_path_count, request_bytes, rendered)) => (
            ExitCode::SUCCESS,
            finding_count,
            hot_path_count,
            request_bytes,
            rendered,
        ),
        Err(code) => (code, 0, 0, 0, String::new()),
    }
}

impl CoverageCommand {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::License { .. } => "license",
            Self::Coverage { .. } => "coverage",
        }
    }
    pub const fn force_json(&self) -> bool {
        matches!(self.payload_json(), Some(true))
            || matches!(
                self,
                Self::Coverage {
                    subcommand: CoverageCli::ReviewPacket { .. }
                        | CoverageCli::DeploymentChanges { .. }
                }
            )
    }
    pub const fn payload_json(&self) -> Option<bool> {
        match self {
            Self::Coverage { subcommand } => match subcommand {
                CoverageCli::Setup { args } if args.json => Some(true),
                CoverageCli::Setup { .. }
                | CoverageCli::ReviewPacket { .. }
                | CoverageCli::DeploymentChanges { .. }
                | CoverageCli::TestCostReport { .. }
                | CoverageCli::UploadTestIntelligence(_)
                | CoverageCli::Analyze(_) => None,
                _ => Some(false),
            },
            Self::License { .. } => None,
        }
    }
    pub const fn kind(&self) -> Option<fallow_config::CommandKind> {
        match self {
            Self::Coverage {
                subcommand: CoverageCli::Analyze(_),
            } => Some(fallow_config::CommandKind::CoverageAnalyze),
            Self::Coverage {
                subcommand:
                    CoverageCli::UploadSourceMaps(_) | CoverageCli::UploadTestIntelligence(_),
            } => Some(fallow_config::CommandKind::CoverageUpload),
            _ => None,
        }
    }
    pub const fn inventory_upload(&self) -> bool {
        matches!(
            self,
            Self::Coverage {
                subcommand: CoverageCli::UploadInventory(_)
                    | CoverageCli::UploadStaticFindings { .. }
            }
        )
    }
    pub const fn production(&self) -> bool {
        matches!(self, Self::Coverage { subcommand: CoverageCli::Analyze(args) } if args.production)
    }
    pub fn capture_path(&self) -> Option<&Path> {
        if let Self::Coverage {
            subcommand: CoverageCli::Analyze(args),
        } = self
        {
            args.runtime_coverage.as_deref()
        } else {
            None
        }
    }
}
