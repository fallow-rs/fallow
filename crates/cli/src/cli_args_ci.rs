//! The `fallow ci` subcommands.

use std::path::PathBuf;

use clap::Subcommand;

#[derive(Subcommand)]
pub enum CiCli {
    /// Compute the provider action for a sticky PR summary comment.
    PlanPrComment {
        /// Path to the rendered PR comment Markdown file.
        #[arg(long)]
        body: PathBuf,

        /// Sticky marker ID embedded in the rendered comment.
        #[arg(long)]
        marker_id: String,

        /// Treat the rendered comment as a clean result with no findings.
        #[arg(long)]
        clean: bool,

        /// Existing provider comment ID, if a matching sticky comment already exists.
        #[arg(long)]
        existing_comment_id: Option<String>,

        /// Path to the existing comment body file, used to skip unchanged updates.
        #[arg(long)]
        existing_body: Option<PathBuf>,
    },

    /// Post, update, or skip a sticky PR summary comment.
    PostPrComment {
        /// Git hosting provider (GitHub or GitLab).
        #[arg(long, value_enum, help_heading = "Provider")]
        provider: CiProviderArg,

        /// GitHub pull request number.
        #[arg(long, help_heading = "Provider")]
        pr: Option<String>,

        /// GitLab merge request IID.
        #[arg(long, help_heading = "Provider")]
        mr: Option<String>,

        /// Path to the rendered PR comment Markdown file.
        #[arg(long, help_heading = "Input")]
        body: PathBuf,

        /// Path to the structured PR comment JSON file, if available.
        #[arg(long, help_heading = "Input")]
        envelope: Option<PathBuf>,

        /// Sticky marker ID embedded in the rendered comment.
        #[arg(long, help_heading = "Input")]
        marker_id: String,

        /// Treat the rendered comment as a clean result with no findings.
        #[arg(long, help_heading = "Input")]
        clean: bool,

        /// GitHub repository in `owner/name` format. Defaults to `GH_REPO` or `GITHUB_REPOSITORY`.
        #[arg(long, help_heading = "Provider")]
        repo: Option<String>,

        /// GitLab project ID or path. Defaults to `CI_PROJECT_ID`.
        #[arg(long = "project-id", help_heading = "Provider")]
        project_id: Option<String>,

        /// Provider API base URL. Defaults to `github.com`, or `CI_API_V4_URL` (falling back to `gitlab.com`).
        #[arg(long = "api-url", help_heading = "Provider")]
        api_url: Option<String>,

        /// Print the planned action without creating or updating a comment.
        #[arg(long, help_heading = "Run")]
        dry_run: bool,
    },

    /// Post a rendered review payload as a provider review or summary comment.
    PostReview {
        /// Git hosting provider (GitHub or GitLab).
        #[arg(long, value_enum, help_heading = "Provider")]
        provider: CiProviderArg,

        /// GitHub pull request number.
        #[arg(long, help_heading = "Provider")]
        pr: Option<String>,

        /// GitLab merge request IID.
        #[arg(long, help_heading = "Provider")]
        mr: Option<String>,

        /// Path to a `review-github` or `review-gitlab` JSON file.
        #[arg(long, help_heading = "Input")]
        envelope: PathBuf,

        /// GitHub repository in `owner/name` format. Defaults to `GH_REPO` or `GITHUB_REPOSITORY`.
        #[arg(long, help_heading = "Provider")]
        repo: Option<String>,

        /// GitLab project ID or path. Defaults to `CI_PROJECT_ID`.
        #[arg(long = "project-id", help_heading = "Provider")]
        project_id: Option<String>,

        /// Provider API base URL. Defaults to `github.com`, or `CI_API_V4_URL` (falling back to `gitlab.com`).
        #[arg(long = "api-url", help_heading = "Provider")]
        api_url: Option<String>,

        /// Print the planned action without posting comments.
        #[arg(long, help_heading = "Run")]
        dry_run: bool,
    },

    /// Post a GitHub Check Run from a PR decision JSON file.
    PostCheckRun {
        /// Git hosting provider. Only GitHub is supported.
        #[arg(long, value_enum, help_heading = "Provider")]
        provider: CiProviderArg,

        /// Path to a PR decision JSON file (`fallow-pr-decision/v1` schema).
        #[arg(long, help_heading = "Input")]
        decision: PathBuf,

        /// GitHub repository in `owner/name` format.
        #[arg(long, help_heading = "Provider")]
        repo: String,

        /// Commit SHA to attach the check run to.
        #[arg(long = "head-sha", help_heading = "Provider")]
        head_sha: String,

        /// Provider API base URL. Defaults to `github.com`.
        #[arg(long = "api-url", help_heading = "Provider")]
        api_url: Option<String>,

        /// Post one check run per gate instead of a single combined check run.
        #[arg(long = "split-gates", help_heading = "Output")]
        split_gates: bool,

        /// Print the check run payload without posting it.
        #[arg(long, help_heading = "Run")]
        dry_run: bool,
    },

    /// Validate a review JSON payload and compute a reconciliation plan.
    ReconcileReview {
        /// Git hosting provider (GitHub or GitLab).
        #[arg(long, value_enum, help_heading = "Provider")]
        provider: CiProviderArg,

        /// GitHub pull request number.
        #[arg(long, help_heading = "Provider")]
        pr: Option<String>,

        /// GitLab merge request IID.
        #[arg(long, help_heading = "Provider")]
        mr: Option<String>,

        /// Path to a `review-github` or `review-gitlab` JSON file.
        #[arg(long, help_heading = "Input")]
        envelope: PathBuf,

        /// GitHub repository in `owner/name` format. Defaults to `GH_REPO` or `GITHUB_REPOSITORY`.
        #[arg(long, help_heading = "Provider")]
        repo: Option<String>,

        /// GitLab project ID or path. Defaults to `CI_PROJECT_ID`.
        #[arg(long = "project-id", help_heading = "Provider")]
        project_id: Option<String>,

        /// Provider API base URL. Defaults to `github.com`, or `CI_API_V4_URL` (falling back to `gitlab.com`).
        #[arg(long = "api-url", help_heading = "Provider")]
        api_url: Option<String>,

        /// Print the reconciliation plan without posting notes or resolving threads.
        #[arg(long, help_heading = "Run")]
        dry_run: bool,
    },
}

#[derive(clap::Subcommand)]
pub enum CiTemplateCli {
    /// Print or vendor the GitLab CI template and MR integration helpers.
    Gitlab {
        /// Write the template and helper scripts under `DIR/ci/` instead of
        /// printing to stdout. Omit `DIR` to write into the current directory.
        #[arg(long, value_name = "DIR", num_args = 0..=1, default_missing_value = ".")]
        vendor: Option<PathBuf>,

        /// Overwrite existing files that differ from the bundled template.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum CiProviderArg {
    Github,
    Gitlab,
}
