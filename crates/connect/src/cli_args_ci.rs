//! The `fallow ci` subcommands.

use std::path::PathBuf;

use clap::Subcommand;

use super::CiProviderArg;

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

        /// Provider API base URL. For GitHub, defaults to `GITHUB_API_URL`, then `https://api.github.com`. For GitLab, defaults to `CI_API_V4_URL`, then `https://gitlab.com/api/v4`.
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

        /// Provider API base URL. For GitHub, defaults to `GITHUB_API_URL`, then `https://api.github.com`. For GitLab, defaults to `CI_API_V4_URL`, then `https://gitlab.com/api/v4`.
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

        /// Provider API base URL. Defaults to `GITHUB_API_URL`, then `https://api.github.com`.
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

        /// Provider API base URL. For GitHub, defaults to `GITHUB_API_URL`, then `https://api.github.com`. For GitLab, defaults to `CI_API_V4_URL`, then `https://gitlab.com/api/v4`.
        #[arg(long = "api-url", help_heading = "Provider")]
        api_url: Option<String>,

        /// Print the reconciliation plan without posting notes or resolving threads.
        #[arg(long, help_heading = "Run")]
        dry_run: bool,
    },
}
