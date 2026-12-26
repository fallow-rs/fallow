//! The subcommands of `fallow coverage`.

use std::path::PathBuf;

#[derive(clap::Subcommand)]
pub enum CoverageCli {
    /// Run the resumable setup flow for runtime coverage: license check, runtime coverage add-on, capture recipe, and analysis.
    Setup {
        #[command(flatten)]
        args: crate::setup_cli::CoverageSetupCli,
    },
    /// Analyze runtime coverage from a local capture or Fallow Cloud.
    ///
    /// Cloud mode is opt-in. Setting `FALLOW_API_KEY` alone does not enable
    /// cloud mode; pass `--cloud` (or `--runtime-coverage-cloud`), or set
    /// `FALLOW_RUNTIME_COVERAGE_SOURCE=cloud`.
    Analyze(Box<AnalyzeArgs>),
    /// Upload a static function inventory to Fallow Cloud.
    ///
    /// Requires a Fallow Cloud API key. Enables the `untracked` filter in the
    /// dashboard by pairing runtime coverage with the list of all functions in
    /// the repository. Makes network calls to Fallow Cloud (`fallow dead-code`
    /// remains offline). See
    /// `https://fallow.tools/docs/analysis/runtime-coverage/`.
    ///
    /// Retries a request that did not reach the server (a DNS, connect or
    /// connect timeout error, or HTTP 429 or 503) up to 3 attempts in total,
    /// after 2 s and then 4 s, or after the `Retry-After` delay of the server.
    /// An inventory upload also registers a deployment, so a failure after the
    /// request possibly reached the server gets no retry.
    /// `FALLOW_API_RETRIES` and `FALLOW_API_RETRY_DELAY` change the attempts
    /// and the first delay.
    ///
    /// Exit codes: 0 ok, 7 network error, 10 validation error, 11 payload too
    /// large, 12 auth rejected, 13 server error.
    UploadInventory(Box<UploadInventoryArgs>),
    /// Upload JavaScript source maps to Fallow Cloud for bundled runtime coverage.
    ///
    /// Uploads `.map` files under the repository and git SHA so Fallow Cloud
    /// can map bundled runtime paths back to original source files. Run from
    /// the repository root to preserve repo-relative paths.
    ///
    /// Retries a transient failure (a DNS, connect, timeout or reset error, a
    /// response that breaks off, or HTTP 429, 502, 503 or 504) up to 3
    /// attempts in total, after 2 s and then 4 s, or after the `Retry-After`
    /// delay of the server. `FALLOW_API_RETRIES` and `FALLOW_API_RETRY_DELAY`
    /// change the attempts and the first delay.
    UploadSourceMaps(Box<UploadSourceMapsArgs>),
    /// Upload static dead-code findings to Fallow Cloud for the source viewer.
    ///
    /// Runs static analysis and uploads unused export and unused file findings
    /// under the repository and git SHA so Fallow Cloud can display them
    /// alongside runtime coverage. Each upload replaces any previous findings
    /// for the same SHA.
    ///
    /// Retries a transient failure (a DNS, connect, timeout or reset error, a
    /// response that breaks off, or HTTP 429, 502, 503 or 504) up to 3
    /// attempts in total, after 2 s and then 4 s, or after the `Retry-After`
    /// delay of the server. `FALLOW_API_RETRIES` and `FALLOW_API_RETRY_DELAY`
    /// change the attempts and the first delay.
    UploadStaticFindings {
        /// Fallow Cloud live API key (not a publishable ingest key). Overrides
        /// `$FALLOW_API_KEY`.
        ///
        /// Generate keys at `https://fallow.cloud/settings#api-keys`. Prefer
        /// `$FALLOW_API_KEY` on shared CI runners so the key does not appear in
        /// process lists (`ps`) or shell history.
        #[arg(long, value_name = "KEY", help_heading = "Fallow Cloud")]
        api_key: Option<String>,

        /// Override the Fallow Cloud API base URL. Useful for staging and
        /// self-hosted deployments; defaults to `$FALLOW_API_URL` if set.
        #[arg(long, value_name = "URL", help_heading = "Fallow Cloud")]
        api_endpoint: Option<String>,

        /// Project identifier, such as `fallow-cloud-api` or `owner/repo`.
        ///
        /// Defaults to `$GITHUB_REPOSITORY`, then `$CI_PROJECT_PATH`, then the
        /// parsed `origin` remote URL from `git remote get-url origin`.
        #[arg(long, value_name = "PROJECT_ID", help_heading = "Fallow Cloud")]
        project_id: Option<String>,

        /// Git commit SHA for these findings. Defaults to `git rev-parse HEAD`.
        /// Each upload replaces any previous findings for the same SHA.
        #[arg(long, value_name = "SHA", help_heading = "Fallow Cloud")]
        git_sha: Option<String>,

        /// Upload even if the working tree has uncommitted changes or `git status`
        /// fails.
        ///
        /// Findings are built from the working tree, so they may differ from
        /// the uploaded git SHA. Commit or stash changes first for an exact SHA
        /// match.
        #[arg(long, help_heading = "Run")]
        allow_dirty: bool,

        /// Print what would be uploaded without making any network request.
        #[arg(long, help_heading = "Run")]
        dry_run: bool,

        /// Report transient transport and server upload errors as warnings and
        /// exit 0. Validation and authentication errors still fail.
        #[arg(long, help_heading = "Run")]
        ignore_upload_errors: bool,
    },
    /// Upload test timings, static production reach, and optional mutation outcomes to Fallow Cloud.
    ///
    /// Parses CI test timing reports (Vitest/Jest JSON, JUnit XML, or generic JSON),
    /// joins each test file with its transitively reached production files from the
    /// static module graph, optionally attaches per-test mutation outcomes, and
    /// uploads the payload under the repository and git SHA.
    UploadTestIntelligence(Box<UploadTestIntelligenceArgs>),
    /// Fetch runtime coverage data for changed code from Fallow Cloud.
    ///
    /// Sends changed files or functions to the cloud review-packet endpoint and
    /// prints JSON with per-function invocation counts, tracking state, and the
    /// observation window. Runs no local analysis and does not download the
    /// full project runtime context. Without `--file` or `--function`, sends
    /// files changed against the base ref (resolved the same way as
    /// `fallow audit`: `--base`, then `$FALLOW_AUDIT_BASE`, then the merge-base
    /// with the upstream or remote default branch).
    ReviewPacket {
        /// Fallow Cloud API key. Precedence: this flag, then `$FALLOW_API_KEY`, then the key saved by `fallow cloud login`.
        #[arg(long, value_name = "KEY", help_heading = "Fallow Cloud")]
        api_key: Option<String>,

        /// Override the Fallow Cloud API base URL.
        #[arg(long, value_name = "URL", help_heading = "Fallow Cloud")]
        api_endpoint: Option<String>,

        /// Repository identifier in `owner/repo` format.
        ///
        /// Defaults to `$FALLOW_REPO`, then the parsed `origin` remote URL from
        /// `git remote get-url origin`.
        #[arg(long, value_name = "OWNER/REPO", help_heading = "Fallow Cloud")]
        repo: Option<String>,

        /// Optional project disambiguator for monorepos.
        #[arg(long, value_name = "ID", help_heading = "Fallow Cloud")]
        project_id: Option<String>,

        /// Observation window in days (1 to 90). Defaults to 30 on the server.
        #[arg(long, value_name = "DAYS", help_heading = "Fallow Cloud")]
        coverage_period: Option<u16>,

        /// Commit SHA of the deployment to query.
        #[arg(long, value_name = "SHA", help_heading = "Fallow Cloud")]
        commit_sha: Option<String>,

        /// Repo-relative file path to include (repeatable).
        #[arg(long = "file", value_name = "PATH", help_heading = "Scope")]
        files: Vec<String>,

        /// Function to include, formatted as `FILE:NAME` or `FILE:NAME:LINE` (repeatable).
        #[arg(
            long = "function",
            value_name = "FILE:NAME[:LINE]",
            help_heading = "Scope"
        )]
        functions: Vec<String>,
    },
    /// Compare runtime coverage between two deployments on Fallow Cloud.
    ///
    /// Prints JSON listing how each function changed (`new_called`,
    /// `new_not_called`, `heated_up`, `cooled_down`, `stopped`, or `unchanged`)
    /// between the target deployment and its base. Pass `--base <sha>` to pick
    /// the base deployment; otherwise Fallow Cloud uses the previous deployment
    /// with runtime coverage.
    DeploymentChanges {
        /// Fallow Cloud API key. Precedence: this flag, then `$FALLOW_API_KEY`, then the key saved by `fallow cloud login`.
        #[arg(long, value_name = "KEY", help_heading = "Fallow Cloud")]
        api_key: Option<String>,

        /// Override the Fallow Cloud API base URL.
        #[arg(long, value_name = "URL", help_heading = "Fallow Cloud")]
        api_endpoint: Option<String>,

        /// Repository identifier in `owner/repo` format.
        ///
        /// Defaults to `$FALLOW_REPO`, then the parsed `origin` remote URL from
        /// `git remote get-url origin`.
        #[arg(long, value_name = "OWNER/REPO", help_heading = "Fallow Cloud")]
        repo: Option<String>,

        /// Commit SHA of the deployment. Defaults to `git rev-parse HEAD`.
        #[arg(long, value_name = "SHA", help_heading = "Fallow Cloud")]
        sha: Option<String>,

        /// Filter results to a single change kind.
        #[arg(long, value_name = "KIND", help_heading = "Output", value_parser = [
            "stopped", "new_not_called", "heated_up", "cooled_down", "new_called", "unchanged",
        ])]
        change: Option<String>,

        /// Maximum number of results per page (1 to 200).
        #[arg(long, value_name = "N", help_heading = "Output")]
        limit: Option<u16>,

        /// Pagination cursor from `meta.cursor` of the previous page.
        #[arg(long, value_name = "CURSOR", help_heading = "Output")]
        cursor: Option<String>,
    },
    /// Fetch the Test Cost vs Protection report from Fallow Cloud.
    ///
    /// Reads `GET /v1/coverage/:repo/test-cost-report` and renders either raw
    /// JSON (`--format json`) or a human summary (`--format human`) showing
    /// test suite cost, protection scores, quadrants, and reasons.
    TestCostReport {
        /// Fallow Cloud API key. Precedence: this flag, then `$FALLOW_API_KEY`, then the key saved by `fallow cloud login`.
        #[arg(long, value_name = "KEY", help_heading = "Fallow Cloud")]
        api_key: Option<String>,

        /// Override the Fallow Cloud API base URL.
        #[arg(long, value_name = "URL", help_heading = "Fallow Cloud")]
        api_endpoint: Option<String>,

        /// Repository identifier in `owner/repo` format.
        ///
        /// Defaults to `$FALLOW_REPO`, then the parsed `origin` remote URL from
        /// `git remote get-url origin`.
        #[arg(long, value_name = "OWNER/REPO", help_heading = "Fallow Cloud")]
        repo: Option<String>,

        /// Commit SHA of the test intelligence snapshot to query.
        #[arg(
            long,
            visible_aliases = ["sha", "git-sha"],
            value_name = "SHA",
            help_heading = "Fallow Cloud"
        )]
        commit_sha: Option<String>,

        /// Filter tests to a single cost vs protection quadrant.
        #[arg(long, value_name = "QUADRANT", help_heading = "Output", value_parser = [
            "zero_reach",
            "high_cost_low_protection",
            "high_cost_high_protection",
            "low_cost_high_protection",
            "low_cost_low_protection",
        ])]
        quadrant: Option<String>,

        /// Maximum number of test rows to return (1 to 5000).
        #[arg(long, value_name = "N", help_heading = "Output")]
        limit: Option<u16>,
    },
}

#[derive(clap::Args)]
#[group(skip)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct AnalyzeArgs {
    /// Path to a local runtime coverage file or directory. A single local
    /// capture is free; continuous or multi-capture monitoring requires a
    /// license (see `fallow license`).
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "cloud",
        help_heading = "Input"
    )]
    pub runtime_coverage: Option<PathBuf>,

    /// Fetch the latest runtime coverage data from Fallow Cloud for the selected repository.
    #[arg(long, visible_alias = "runtime-coverage-cloud", help_heading = "Input")]
    pub cloud: bool,

    /// Fallow Cloud API key. Precedence: this flag, then `$FALLOW_API_KEY`, then the key saved by `fallow cloud login`.
    #[arg(long, value_name = "KEY", help_heading = "Fallow Cloud")]
    pub api_key: Option<String>,

    /// Override the Fallow Cloud API base URL.
    #[arg(long, value_name = "URL", help_heading = "Fallow Cloud")]
    pub api_endpoint: Option<String>,

    /// Repository identifier in `owner/repo` format.
    ///
    /// Defaults to `$FALLOW_REPO`, then the parsed `origin` remote URL from
    /// `git remote get-url origin`.
    #[arg(long, value_name = "OWNER/REPO", help_heading = "Fallow Cloud")]
    pub repo: Option<String>,

    /// Optional project disambiguator for monorepos.
    #[arg(long, value_name = "ID", help_heading = "Fallow Cloud")]
    pub project_id: Option<String>,

    /// Observation window in days to request from Fallow Cloud (1 to 90, default: 30).
    #[arg(
        long,
        value_name = "DAYS",
        default_value_t = 30,
        help_heading = "Fallow Cloud"
    )]
    pub coverage_period: u16,

    /// Not supported: the command refuses this flag. Fallow Cloud stores no
    /// environment label, and its runtime-context read covers every origin
    /// except test and ci.
    #[arg(long, value_name = "ENV", help_heading = "Fallow Cloud")]
    pub environment: Option<String>,

    /// Filter cloud runtime coverage to a specific commit SHA.
    #[arg(long, value_name = "SHA", help_heading = "Fallow Cloud")]
    pub commit_sha: Option<String>,

    /// Analyze production code only.
    #[arg(long, help_heading = "Detection")]
    pub production: bool,

    /// Minimum invocation count to classify a function as a hot path.
    #[arg(long, default_value_t = 100, help_heading = "Detection")]
    pub min_invocations_hot: u64,

    /// Minimum total trace volume required for high-confidence verdicts.
    #[arg(long, value_name = "N", help_heading = "Detection")]
    pub min_observation_volume: Option<u32>,

    /// Fraction of total traces below which an invoked function is classified as low traffic.
    #[arg(long, value_name = "RATIO", help_heading = "Detection")]
    pub low_traffic_threshold: Option<f64>,

    /// Show only the top N runtime findings and hot paths.
    #[arg(long, help_heading = "Output")]
    pub top: Option<usize>,

    /// Include the blast-radius section in human output.
    #[arg(long, help_heading = "Output")]
    pub blast_radius: bool,

    /// Include the importance section in human output.
    #[arg(long, help_heading = "Output")]
    pub importance: bool,

    /// Print cloud functions with no matching local function to stderr.
    #[arg(long, help_heading = "Output")]
    pub debug_unmatched: bool,
}

#[derive(clap::Args)]
#[group(skip)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct UploadInventoryArgs {
    /// Fallow Cloud API key (bearer token). Overrides `$FALLOW_API_KEY`.
    ///
    /// Generate keys at `https://fallow.cloud/settings#api-keys`. Prefer
    /// `$FALLOW_API_KEY` on shared CI runners so the key does not appear in
    /// process lists (`ps`) or shell history.
    #[arg(long, value_name = "KEY", help_heading = "Fallow Cloud")]
    pub api_key: Option<String>,

    /// Override the Fallow Cloud API base URL. Useful for staging and
    /// self-hosted deployments; defaults to `$FALLOW_API_URL` if set.
    #[arg(long, value_name = "URL", help_heading = "Fallow Cloud")]
    pub api_endpoint: Option<String>,

    /// Project identifier, such as `fallow-cloud-api` or `owner/repo`.
    ///
    /// Defaults to `$GITHUB_REPOSITORY`, then `$CI_PROJECT_PATH`, then the
    /// parsed `origin` remote URL from `git remote get-url origin`.
    #[arg(long, value_name = "PROJECT_ID", help_heading = "Fallow Cloud")]
    pub project_id: Option<String>,

    /// Git commit SHA for this inventory. Defaults to `git rev-parse HEAD`.
    ///
    /// Fallow Cloud keys the inventory on this SHA and backfills matching
    /// hourly buckets.
    #[arg(long, value_name = "SHA", help_heading = "Fallow Cloud")]
    pub git_sha: Option<String>,

    /// Bind the upload to a Vercel deployment. Defaults to
    /// `$VERCEL_DEPLOYMENT_ID` when `$VERCEL=1`. With Vercel OIDC
    /// authentication, Fallow Cloud verifies the deployment against the
    /// supplied git SHA.
    #[arg(long, value_name = "DEPLOYMENT_ID", help_heading = "Fallow Cloud")]
    pub vercel_deployment_id: Option<String>,

    /// Upload only files that match these glob patterns (repeatable).
    /// Applies to the inventory, caller edges, and routes. Applied after
    /// standard Fallow ignore rules; `--exclude-paths` wins over it.
    ///
    /// Globs match project-relative paths with the rules of config globs:
    /// `*` stays inside one folder, and `**` crosses folders.
    #[arg(long, value_name = "GLOB", num_args = 1.., help_heading = "Input")]
    pub include_paths: Vec<String>,

    /// Additional glob patterns to exclude from the upload (repeatable).
    /// Applies to the inventory, caller edges, and routes. Applied after
    /// standard Fallow ignore rules.
    #[arg(long, value_name = "GLOB", num_args = 0.., help_heading = "Input")]
    pub exclude_paths: Vec<String>,

    /// Path prefix to match the runtime environment, such as `/app` for
    /// Docker or `/var/task` for Lambda. Defaults to repo-relative paths.
    /// Must start with `/` and use POSIX separators.
    #[arg(long, value_name = "PREFIX", help_heading = "Input")]
    pub path_prefix: Option<String>,

    /// Print what would be uploaded without making any network request.
    #[arg(long, help_heading = "Run")]
    pub dry_run: bool,

    /// Also upload importer edges and framework entry routes that can reach
    /// each function. Runs full static analysis to build the module graph
    /// instead of a per-file scan; cached graphs keep repeat CI steps fast.
    #[arg(long, help_heading = "Input")]
    pub with_callers: bool,

    /// Upload even if the working tree has uncommitted changes or `git status`
    /// fails.
    ///
    /// The inventory is built from the working tree, so it may differ from
    /// the uploaded git SHA. Commit or stash changes first for an exact SHA
    /// match.
    #[arg(long, help_heading = "Run")]
    pub allow_dirty: bool,

    /// Report transient transport and server upload errors as warnings and
    /// exit 0. Validation and authentication errors still fail.
    #[arg(long, help_heading = "Run")]
    pub ignore_upload_errors: bool,
}

#[derive(clap::Args)]
#[group(skip)]
pub struct UploadSourceMapsArgs {
    /// Directory to scan recursively for source maps.
    #[arg(
        long,
        value_name = "PATH",
        default_value = "dist",
        help_heading = "Input"
    )]
    pub dir: PathBuf,

    /// Glob pattern relative to `--dir` selecting source maps to upload.
    #[arg(
        long,
        value_name = "GLOB",
        default_value = "**/*.map",
        help_heading = "Input"
    )]
    pub include: String,

    /// Glob pattern relative to `--dir` selecting files to skip (repeatable).
    /// Defaults to `**/node_modules/**`.
    #[arg(
        long,
        value_name = "GLOB",
        default_value = "**/node_modules/**",
        help_heading = "Input"
    )]
    pub exclude: Vec<String>,

    /// Repository name used in the API path. Defaults to `package.json`
    /// `repository.url`, then `git remote get-url origin`.
    #[arg(long, value_name = "NAME", help_heading = "Fallow Cloud")]
    pub repo: Option<String>,

    /// Commit SHA to key uploads under. Defaults to `$GITHUB_SHA`,
    /// `$CI_COMMIT_SHA`, `$COMMIT_SHA`, then `git rev-parse HEAD`.
    #[arg(long, value_name = "SHA", help_heading = "Fallow Cloud")]
    pub git_sha: Option<String>,

    /// Bind the upload to a Vercel deployment. Defaults to
    /// `$VERCEL_DEPLOYMENT_ID` when `$VERCEL=1`. With Vercel OIDC
    /// authentication, Fallow Cloud verifies the deployment against the
    /// supplied git SHA.
    #[arg(long, value_name = "DEPLOYMENT_ID", help_heading = "Fallow Cloud")]
    pub vercel_deployment_id: Option<String>,

    /// Override the Fallow Cloud API base URL.
    #[arg(long, value_name = "URL", help_heading = "Fallow Cloud")]
    pub endpoint: Option<String>,

    /// Send only the file basename as `fileName` (default: true).
    ///
    /// Pass `--strip-path=false` if runtime coverage reports paths relative
    /// to the build directory, such as `assets/app.js`. If two source maps
    /// share a basename, Fallow sends their build-relative paths so neither
    /// overwrites the other.
    #[arg(long, value_name = "BOOL", default_value_t = true, action = clap::ArgAction::Set, help_heading = "Input")]
    pub strip_path: bool,

    /// Print what would be uploaded without making any network request.
    #[arg(long, help_heading = "Run")]
    pub dry_run: bool,

    /// Maximum number of parallel uploads.
    #[arg(long, value_name = "N", default_value_t = 4, help_heading = "Run")]
    pub concurrency: usize,

    /// Stop on the first upload error.
    #[arg(long, help_heading = "Run")]
    pub fail_fast: bool,
}

#[derive(clap::Args)]
#[group(skip)]
pub struct UploadTestIntelligenceArgs {
    /// Path to a CI test timing report (Vitest/Jest JSON, JUnit XML, or generic JSON).
    #[arg(long, value_name = "PATH", help_heading = "Input")]
    pub(crate) timings: PathBuf,

    /// Path to a `fallow mutation --kill-matrix --format json` report for per-test mutation scores.
    #[arg(long, value_name = "PATH", help_heading = "Input")]
    pub(crate) mutation_report: Option<PathBuf>,

    /// Fallow Cloud live API key (not a publishable ingest key). Overrides
    /// `$FALLOW_API_KEY`.
    #[arg(long, value_name = "KEY", help_heading = "Fallow Cloud")]
    pub(crate) api_key: Option<String>,

    /// Override the Fallow Cloud API base URL. Defaults to `$FALLOW_API_URL` if set.
    #[arg(long, value_name = "URL", help_heading = "Fallow Cloud")]
    pub(crate) api_endpoint: Option<String>,

    /// Repository identifier in `owner/repo` format.
    ///
    /// Defaults to `$FALLOW_REPO`, `$GITHUB_REPOSITORY`, `$CI_PROJECT_PATH`,
    /// then the parsed `origin` remote URL.
    #[arg(
        long,
        visible_alias = "project-id",
        value_name = "OWNER/REPO",
        help_heading = "Fallow Cloud"
    )]
    pub(crate) repo: Option<String>,

    /// Git commit SHA for this test intelligence upload. Defaults to `git rev-parse HEAD`.
    #[arg(
        long,
        visible_aliases = ["sha", "git-sha"],
        value_name = "SHA",
        help_heading = "Fallow Cloud"
    )]
    pub(crate) commit_sha: Option<String>,

    /// Upload even if the working tree has uncommitted changes or `git status` fails.
    #[arg(long, help_heading = "Run")]
    pub(crate) allow_dirty: bool,

    /// Print what would be uploaded without making any network request.
    #[arg(long, help_heading = "Run")]
    pub(crate) dry_run: bool,

    /// Report transient transport and server upload errors as warnings and
    /// exit 0. Validation and authentication errors still fail.
    #[arg(long, help_heading = "Run")]
    pub(crate) ignore_upload_errors: bool,
}
