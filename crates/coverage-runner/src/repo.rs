use fallow_connect::cloud::cloud_client::CloudError;
use fallow_engine::git_env::git_command as git_command_in;
use std::path::Path;

pub fn resolve_repo(explicit: Option<&str>, root: &Path) -> Result<String, CloudError> {
    if let Some(value) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        return checked_repo(value, "--repo");
    }
    if let Ok(value) = std::env::var("FALLOW_REPO") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return checked_repo(trimmed, "FALLOW_REPO");
        }
    }
    if let Some(from_remote) = git_origin_project_id(root) {
        return Ok(from_remote);
    }
    Err(CloudError::Validation(
        "Could not infer repository for cloud runtime coverage.\n\nPass it explicitly:\n\n  fallow coverage analyze --cloud --repo owner/repo\n\nor set:\n\n  FALLOW_REPO=owner/repo".to_owned(),
    ))
}

/// Refuse a repository that is only dots. The value becomes one URL path
/// segment, and `.` and `..` are not percent-encoded, so they would address
/// a different route. The same rule guards commit SHAs.
fn checked_repo(repo: &str, source: &str) -> Result<String, CloudError> {
    if repo.chars().all(|c| c == '.') {
        return Err(CloudError::Validation(format!(
            "{source} must name a repository such as owner/repo (not only dots), got {repo}"
        )));
    }
    Ok(repo.to_owned())
}

fn git_origin_project_id(root: &Path) -> Option<String> {
    let output = git_command_in(root)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_git_remote_to_project_id(String::from_utf8_lossy(&output.stdout).trim())
}

pub fn parse_git_remote_to_project_id(url: &str) -> Option<String> {
    let url = strip_url_userinfo(url.trim());
    let stripped_suffix = url.trim_end_matches(".git");
    if let Some((_, path)) = stripped_suffix.split_once(':')
        && let Some(project_id) = take_last_two_segments(path)
    {
        return Some(project_id);
    }
    if let Some(path_part) = stripped_suffix.split("://").nth(1)
        && let Some((_, tail)) = path_part.split_once('/')
        && let Some(project_id) = take_last_two_segments(tail)
    {
        return Some(project_id);
    }
    None
}

/// Drop the `user[:password]@` part of a URL or an scp-like git remote
/// (`user@host:path`). Only the authority part is checked, so an `@` in the
/// path stays.
pub fn strip_url_userinfo(url: &str) -> String {
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, url),
    };
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let rest = rest[..authority_end]
        .rfind('@')
        .map_or(rest, |at| &rest[at + 1..]);
    match scheme {
        Some(scheme) => format!("{scheme}://{rest}"),
        None => rest.to_owned(),
    }
}

pub fn take_last_two_segments(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = path
        .trim_end_matches('/')
        .split('/')
        .filter(|segment| !segment.trim().is_empty())
        .collect();
    if parts.len() < 2 {
        return None;
    }
    let repo = parts.pop()?.trim();
    let owner = parts.pop()?.trim();
    (!owner.is_empty() && !repo.is_empty()).then(|| format!("{owner}/{repo}"))
}
