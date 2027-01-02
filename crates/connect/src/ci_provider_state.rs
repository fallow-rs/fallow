//! The load of the existing review comments of a pull or merge request, and
//! the split of its failures into setup errors and lookup errors.

use fallow_output::ReviewId;

use super::*;

pub(super) fn github_token() -> Result<String, String> {
    ["GH_TOKEN", "GITHUB_TOKEN"]
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()))
        .ok_or_else(|| "GitHub reconciliation requires GH_TOKEN or GITHUB_TOKEN".to_owned())
}

/// The REST address of GitHub: `--api-url`, then `GITHUB_API_URL` of the
/// runner, then the public address. The token of a runner belongs to its own
/// server.
pub(super) fn github_api_url(explicit: Option<&str>) -> String {
    github_api_url_from(explicit, process_env)
}

fn github_api_url_from(explicit: Option<&str>, env: impl Fn(&str) -> Option<String>) -> String {
    explicit
        .map(str::to_owned)
        .or_else(|| env("GITHUB_API_URL").filter(|url| !url.trim().is_empty()))
        .unwrap_or_else(|| "https://api.github.com".to_owned())
        .trim()
        .trim_end_matches('/')
        .to_owned()
}

/// The REST address of GitLab: `--api-url`, then `CI_API_V4_URL` of the
/// runner, then the public address.
pub(super) fn gitlab_api_url(explicit: Option<&str>) -> String {
    gitlab_api_url_from(explicit, process_env)
}

fn gitlab_api_url_from(explicit: Option<&str>, env: impl Fn(&str) -> Option<String>) -> String {
    explicit
        .map(str::to_owned)
        .or_else(|| env("CI_API_V4_URL").filter(|url| !url.trim().is_empty()))
        .unwrap_or_else(|| "https://gitlab.com/api/v4".to_owned())
        .trim()
        .trim_end_matches('/')
        .to_owned()
}

/// The runner can name a separate GraphQL endpoint. An explicit REST override
/// for a different server must keep the requests on that server, and any
/// runner-provided GraphQL URL must share the API origin.
pub(super) fn github_graphql_url(api: &str) -> Result<String, String> {
    github_graphql_url_from(
        api,
        std::env::var("GITHUB_API_URL").ok().as_deref(),
        std::env::var("GITHUB_GRAPHQL_URL").ok().as_deref(),
    )
}

fn github_graphql_url_from(
    api: &str,
    runner_api: Option<&str>,
    runner_graphql: Option<&str>,
) -> Result<String, String> {
    let api_origin = crate::http::validate_api_origin(api)?;
    if runner_api.is_some_and(|runner| runner.trim().trim_end_matches('/') == api)
        && let Some(raw) = runner_graphql
    {
        let url = raw.trim();
        if !url.is_empty() {
            let gql_origin = crate::http::validate_api_origin(url)
                .map_err(|err| format!("invalid GITHUB_GRAPHQL_URL: {err}"))?;
            if !api_origin.same_origin(&gql_origin) {
                return Err(
                    "GITHUB_GRAPHQL_URL must share scheme, host, and port with the GitHub API URL"
                        .to_owned(),
                );
            }
            return Ok(url.to_owned());
        }
    }
    if let Some(server) = api.strip_suffix("/api/v3") {
        return Ok(format!("{server}/api/graphql"));
    }
    Ok(format!("{api}/graphql"))
}

/// Why the provider review state did not load.
#[derive(Debug)]
pub(super) enum ProviderStateError {
    /// A required target, repository, token or HTTP client is missing.
    Setup(String),
    /// The provider API failed or returned state that fallow cannot read, so
    /// fallow cannot tell which comments already exist.
    Lookup(ProviderRequestError),
}

impl ProviderStateError {
    /// The stable error code of a lookup failure. The GitHub Action and the
    /// GitLab template read it to set their dedup lookup outputs.
    pub(super) const LOOKUP_CODE: &'static str = "FALLOW_CI_DEDUP_LOOKUP_FAILED";

    pub(super) fn message(&self) -> &str {
        match self {
            Self::Setup(message) => message,
            Self::Lookup(error) => error.message(),
        }
    }

    pub(super) fn code(&self) -> Option<&'static str> {
        matches!(self, Self::Lookup(_)).then_some(Self::LOOKUP_CODE)
    }

    pub(super) fn exit_code(&self) -> crate::exit_codes::ErrorExitCode {
        match self {
            Self::Setup(_) => crate::exit_codes::INVALID_INPUT,
            Self::Lookup(error) => error.exit_code(),
        }
    }
}

/// Load existing provider review state (comments + threads/discussions) for the
/// reconcile plan, dispatching to the GitHub or GitLab loader.
pub(super) fn load_provider_state(
    provider: CiProvider,
    target: Option<&str>,
    opts: ReconcileOptions<'_>,
) -> Result<ProviderState, ProviderStateError> {
    match provider {
        CiProvider::Github => load_github_state(target, opts),
        CiProvider::Gitlab => load_gitlab_state(target, opts),
    }
}

fn load_github_state(
    target: Option<&str>,
    opts: ReconcileOptions<'_>,
) -> Result<ProviderState, ProviderStateError> {
    let bot_login_var = std::env::var("FALLOW_BOT_LOGIN");
    let bot_login = BotLogin::from_var(&bot_login_var);
    let pr = require_target("GitHub pull request", target).map_err(ProviderStateError::Setup)?;
    let repo = opts
        .repo
        .map(str::to_owned)
        .or_else(|| std::env::var("GH_REPO").ok())
        .or_else(|| std::env::var("GITHUB_REPOSITORY").ok())
        .ok_or_else(|| {
            ProviderStateError::Setup(
                "GitHub reconciliation requires --repo, GH_REPO, or GITHUB_REPOSITORY".to_owned(),
            )
        })?;
    let token = github_token().map_err(ProviderStateError::Setup)?;
    let api = github_api_url(opts.api_url);
    let agent =
        try_api_agent_for_url(&api).map_err(|err| ProviderStateError::Setup(err.to_string()))?;
    let connection = GithubConnection {
        agent: &agent,
        repo: &repo,
        pr,
        token: &token,
        api: &api,
    };
    fetch_github_state(&connection, opts.review_id, bot_login).map_err(ProviderStateError::Lookup)
}

fn fetch_github_state(
    connection: &GithubConnection<'_>,
    review_id: Option<&ReviewId>,
    bot_login: BotLogin<'_>,
) -> Result<ProviderState, ProviderRequestError> {
    let GithubConnection {
        agent,
        repo,
        pr,
        token,
        api,
    } = *connection;
    let mut state = ProviderState::default();
    let mut review_comments = Vec::new();

    for page in 1..=100 {
        let url = format!(
            "{api}/repos/{repo}/pulls/{pr}/comments?per_page=100&page={page}&sort=created&direction=asc"
        );
        let value = github_get_json(agent, &url, token)?;
        let comments = value
            .as_array()
            .ok_or_else(|| "GitHub review comments response was not an array".to_owned())?;
        if comments.is_empty() {
            break;
        }
        review_comments.extend(comments.iter().cloned());
        if comments.len() < 100 {
            break;
        }
        if page == 100 {
            return Err(
                "GitHub review comments pagination exceeded 100 pages; refusing partial provider state"
                    .to_owned()
                    .into(),
            );
        }
    }

    // Root comments establish lifecycle identity. Replies are processed only
    // after every page is loaded so their markers can be tied to a root even
    // if provider ordering or pagination places the reply first.
    for (position, comment) in review_comments.iter().enumerate() {
        record_github_review_root(&mut state, comment, review_id, position, bot_login)?;
    }
    for (position, comment) in review_comments.iter().enumerate() {
        record_github_resolution_marker(&mut state, comment, review_id, position, bot_login)?;
    }

    load_github_review_threads(&mut state, *connection, review_id)?;
    finalize_github_state(&mut state);
    Ok(state)
}

fn load_gitlab_state(
    target: Option<&str>,
    opts: ReconcileOptions<'_>,
) -> Result<ProviderState, ProviderStateError> {
    let bot_login_var = std::env::var("FALLOW_BOT_LOGIN");
    let bot_login = BotLogin::from_var(&bot_login_var);
    let mr = require_target("GitLab merge request", target).map_err(ProviderStateError::Setup)?;
    let project_id = opts
        .project_id
        .map(str::to_owned)
        .or_else(|| std::env::var("CI_PROJECT_ID").ok())
        .ok_or_else(|| {
            ProviderStateError::Setup(
                "GitLab reconciliation requires --project-id or CI_PROJECT_ID".to_owned(),
            )
        })?;
    let token = std::env::var("GITLAB_TOKEN").map_err(|_| {
        ProviderStateError::Setup("GitLab reconciliation requires GITLAB_TOKEN".to_owned())
    })?;
    let api = gitlab_api_url(opts.api_url);
    let agent =
        try_api_agent_for_url(&api).map_err(|err| ProviderStateError::Setup(err.to_string()))?;
    fetch_gitlab_state(
        &agent,
        &api,
        &project_id,
        mr,
        &token,
        opts.review_id,
        bot_login,
    )
    .map_err(ProviderStateError::Lookup)
}

#[expect(
    clippy::too_many_arguments,
    reason = "the GitLab lookup takes the resolved connection values one by one"
)]
fn fetch_gitlab_state(
    agent: &ureq::Agent,
    api: &str,
    project_id: &str,
    mr: &str,
    token: &str,
    review_id: Option<&ReviewId>,
    bot_login: BotLogin<'_>,
) -> Result<ProviderState, ProviderRequestError> {
    let mut state = ProviderState::default();
    let mut all_discussions = Vec::new();

    for page in 1..=100 {
        let url = format!(
            "{api}/projects/{}/merge_requests/{mr}/discussions?per_page={GITLAB_PER_PAGE}&page={page}",
            url_encode_path_segment(project_id)
        );
        let (value, next_page) = gitlab_get_page(agent, &url, token)?;
        let discussions = value
            .as_array()
            .ok_or_else(|| "GitLab discussions response was not an array".to_owned())?;
        all_discussions.extend(discussions.iter().cloned());
        if !gitlab_has_more_pages(next_page, discussions.len()) {
            break;
        }
        if page == 100 {
            return Err(
                "GitLab discussions pagination exceeded 100 pages; refusing partial provider state"
                    .to_owned()
                    .into(),
            );
        }
    }
    let authenticated_user = if needs_gitlab_authenticated_user(&all_discussions, bot_login) {
        Some(load_gitlab_authenticated_user(agent, api, token)?)
    } else {
        None
    };
    for discussion in &all_discussions {
        collect_gitlab_discussion_fingerprints(
            &mut state,
            discussion,
            review_id,
            authenticated_user.as_ref(),
            bot_login,
        )?;
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::{github_api_url_from, github_graphql_url_from, gitlab_api_url_from};

    #[test]
    fn the_github_address_is_the_option_then_the_runner_then_the_public_one() {
        let env = |value: Option<&str>| {
            let owned = value.map(str::to_owned);
            move |name: &str| {
                assert_eq!(name, "GITHUB_API_URL");
                owned.clone()
            }
        };

        assert_eq!(
            github_api_url_from(
                Some("https://override.example/api/v3/"),
                env(Some("https://runner.example/api/v3")),
            ),
            "https://override.example/api/v3"
        );
        assert_eq!(
            github_api_url_from(None, env(Some("https://runner.example/api/v3/"))),
            "https://runner.example/api/v3"
        );
        assert_eq!(
            github_api_url_from(None, env(Some(" "))),
            "https://api.github.com"
        );
        assert_eq!(
            github_api_url_from(None, env(None)),
            "https://api.github.com"
        );
    }

    #[test]
    fn gitlab_api_url_trims_and_falls_back_on_blank_env() {
        let env = |value: Option<&str>| {
            let owned = value.map(str::to_owned);
            move |name: &str| {
                assert_eq!(name, "CI_API_V4_URL");
                owned.clone()
            }
        };
        assert_eq!(
            gitlab_api_url_from(Some(" https://gitlab.example/api/v4/ "), env(None)),
            "https://gitlab.example/api/v4"
        );
        assert_eq!(
            gitlab_api_url_from(None, env(Some(" https://gl.internal/api/v4/ "))),
            "https://gl.internal/api/v4"
        );
        assert_eq!(
            gitlab_api_url_from(None, env(Some("   "))),
            "https://gitlab.com/api/v4"
        );
    }

    #[test]
    fn github_graphql_url_enforces_same_origin_and_supports_ghes() {
        assert_eq!(
            github_graphql_url_from(
                "https://ghe.example/api/v3",
                Some("https://ghe.example/api/v3/"),
                Some("https://ghe.example:443/api/graphql"),
            )
            .unwrap(),
            "https://ghe.example:443/api/graphql"
        );
        assert_eq!(
            github_graphql_url_from("https://ghe.example/api/v3", None, None).unwrap(),
            "https://ghe.example/api/graphql"
        );
        assert_eq!(
            github_graphql_url_from("https://api.github.com", None, None).unwrap(),
            "https://api.github.com/graphql"
        );
        assert!(
            github_graphql_url_from(
                "https://api.github.com",
                Some("https://api.github.com"),
                Some("https://evil.example/graphql"),
            )
            .is_err()
        );
        assert!(
            github_graphql_url_from(
                "https://api.github.com",
                Some("https://api.github.com"),
                Some("https://api.github.com:8443/graphql"),
            )
            .is_err()
        );
        assert!(
            github_graphql_url_from(
                "https://api.github.com",
                Some("https://api.github.com"),
                Some("http://api.github.com/graphql"),
            )
            .is_err()
        );
        assert!(github_graphql_url_from("http://api.github.com", None, None).is_err());
    }
}
