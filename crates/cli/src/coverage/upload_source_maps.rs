//! `fallow coverage upload-source-maps` - upload build source maps to Fallow Cloud.
//!
//! This is a CI-side helper for bundled runtime coverage. The beacon reports
//! coverage against deployed bundle paths; source maps uploaded here let the
//! cloud resolver map those positions back to original source files.

use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use crate::report::colorize::Colorize as _;
use globset::{Glob, GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::api::{
    NETWORK_EXIT_CODE, ResponseBodyReader, SendCompactJson, parse_error_envelope,
    response_message_suffix, sanitize_network_error, try_api_agent_with_timeout,
};
use crate::api_retry::{
    AttemptFailure, Replay, RetryPolicy, UploadRetry, body_error_delivery, retry_after_header,
    retry_upload, status_delivery, transport_error_delivery,
};
use crate::coverage::generated_line_starts;
use crate::coverage::source_map_sources::{
    UnresolvedMap, find_unresolved_map, warn_unresolved_maps,
};
use crate::coverage::upload_common::{
    self, strip_url_userinfo, take_last_two_segments, to_posix_string, url_encode_path_segment,
};
use crate::exit_codes::exit_invalid_input;
use crate::report::format_bytes;

const LOG_PREFIX: &str = "fallow coverage upload-source-maps";
const DEFAULT_ENDPOINT: &str = "https://api.fallow.cloud";
const CONNECT_TIMEOUT_SECS: u64 = 5;
const TOTAL_TIMEOUT_SECS: u64 = 60;
const WARN_MAP_BYTES: u64 = 10 * 1024 * 1024;
const MAX_MAP_BYTES: u64 = 100 * 1024 * 1024;

/// Exit code when at least one source map was not uploaded. The CLI reference
/// documents this meaning for `coverage upload-source-maps`.
pub const UPLOAD_INCOMPLETE_EXIT_CODE: u8 = fallow_output::exit_code::EXIT_GATE_FAILED;

#[derive(Debug, Clone)]
pub struct UploadSourceMapsArgs {
    pub dir: PathBuf,
    pub include: String,
    pub exclude: Vec<String>,
    pub repo: Option<String>,
    pub git_sha: Option<String>,
    /// Bind the upload to the Vercel deployment verified by the cloud.
    pub vercel_deployment_id: Option<String>,
    pub endpoint: Option<String>,
    pub strip_path: bool,
    pub dry_run: bool,
    pub concurrency: usize,
    pub fail_fast: bool,
}

#[derive(Clone, Copy)]
struct UploadAuth<'a> {
    api_key: &'a str,
    deployment_id: Option<&'a str>,
}

#[derive(Debug)]
enum UploadSourceMapsError {
    Validation(String),
    Network(String),
    Partial(Vec<MapOutcome>),
}

impl UploadSourceMapsError {
    fn into_exit(self) -> ExitCode {
        match self {
            Self::Validation(message) => {
                eprintln!("{LOG_PREFIX}: {}: {message}", "error".red().bold());
                exit_invalid_input()
            }
            Self::Network(message) => {
                eprintln!("{LOG_PREFIX}: {}: {message}", "error".red().bold());
                ExitCode::from(NETWORK_EXIT_CODE)
            }
            Self::Partial(outcomes) => {
                print_failure_summary(&outcomes);
                ExitCode::from(UPLOAD_INCOMPLETE_EXIT_CODE)
            }
        }
    }
}

pub fn run(args: &UploadSourceMapsArgs, root: &Path) -> ExitCode {
    match run_inner(args, root) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => err.into_exit(),
    }
}

fn run_inner(args: &UploadSourceMapsArgs, root: &Path) -> Result<(), UploadSourceMapsError> {
    let deployment_id =
        super::vercel_upload::resolve_deployment_id(args.vercel_deployment_id.as_deref())
            .map_err(UploadSourceMapsError::Validation)?;
    let build_dir = resolve_build_dir(root, &args.dir);
    if !build_dir.is_dir() {
        return Err(UploadSourceMapsError::Validation(format!(
            "directory not found: {}",
            build_dir.display()
        )));
    }

    let include = compile_glob_set(std::slice::from_ref(&args.include), "--include")?;
    let exclude = compile_glob_set(&args.exclude, "--exclude")?;
    let repo = resolve_repo_name(args.repo.as_deref(), root)?;
    let git_sha = resolve_git_sha(args.git_sha.as_deref(), root)?;
    let maps = collect_source_maps(root, &build_dir, &include, &exclude, args.strip_path)?;

    if maps.is_empty() {
        return Err(UploadSourceMapsError::Validation(format!(
            "no .map files found in {} (did the build step run?)",
            build_dir.display()
        )));
    }

    if args.dry_run {
        print_dry_run(&repo, &git_sha, args.endpoint.as_deref(), &maps);
        check_maps_for_dry_run(root, &maps);
        println!("{LOG_PREFIX}: dry run, no uploads performed");
        return Ok(());
    }

    let api_key = resolve_api_key()?;
    let auth = UploadAuth {
        api_key: &api_key,
        deployment_id: deployment_id.as_deref(),
    };
    upload_maps(args, root, &repo, &git_sha, auth, &maps)
}

/// Warns, without failing, when maps point at sources that are not in the
/// repository. A build may upload from a stage without the original sources,
/// so a missing file is a strong signal but not proof of a broken map.
fn warn_unresolved_sources(repo_root: &Path, ready: &[PreparedSourceMap], total: usize) {
    let unresolved: Vec<UnresolvedMap> = ready
        .iter()
        .filter_map(|prepared| unresolved_map(repo_root, prepared))
        .collect();
    warn_unresolved_maps(LOG_PREFIX, &unresolved, total);
}

fn unresolved_map(repo_root: &Path, prepared: &PreparedSourceMap) -> Option<UnresolvedMap> {
    let map_path = prepared.candidate.map_path.as_deref()?;
    find_unresolved_map(repo_root, map_path, &prepared.source_map)
}

/// Runs the same per-map checks as an upload, one map at a time, so a dry run
/// never holds every parsed map in memory and still reports maps that an
/// upload would reject.
fn check_maps_for_dry_run(repo_root: &Path, maps: &[SourceMapCandidate]) {
    let mut unresolved = Vec::new();
    let mut failed = Vec::new();
    for candidate in maps {
        warn_large_source_map(candidate);
        match prepare_source_map(candidate) {
            MapOutcome::Ready(prepared) => unresolved.extend(unresolved_map(repo_root, &prepared)),
            outcome @ MapOutcome::Failed { .. } => failed.push(outcome),
            MapOutcome::Success => {}
        }
    }
    warn_unresolved_maps(LOG_PREFIX, &unresolved, maps.len());
    for outcome in &failed {
        if let MapOutcome::Failed {
            file_name, reason, ..
        } = outcome
        {
            eprintln!("  {} {file_name} ({reason})", "x".red());
        }
    }
    if !failed.is_empty() {
        eprintln!(
            "{LOG_PREFIX}: {} of {} maps would fail to upload",
            failed.len(),
            maps.len()
        );
    }
}

fn resolve_build_dir(root: &Path, dir: &Path) -> PathBuf {
    if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        root.join(dir)
    }
}

fn compile_glob_set(patterns: &[String], flag: &str) -> Result<GlobSet, UploadSourceMapsError> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = Glob::new(pattern).map_err(|err| {
            UploadSourceMapsError::Validation(format!("invalid {flag} '{pattern}': {err}"))
        })?;
        builder.add(glob);
        if let Some(without_prefix) = pattern.strip_prefix("**/") {
            builder.add(Glob::new(without_prefix).map_err(|err| {
                UploadSourceMapsError::Validation(format!("invalid {flag} '{pattern}': {err}"))
            })?);
        }
    }
    builder.build().map_err(|err| {
        UploadSourceMapsError::Validation(format!("failed to compile {flag}: {err}"))
    })
}

fn resolve_repo_name(explicit: Option<&str>, root: &Path) -> Result<String, UploadSourceMapsError> {
    if let Some(repo) = explicit {
        return validate_repo_name(repo.trim()).map(str::to_owned);
    }
    if let Some(repo) = package_json_repository_name(root) {
        return validate_repo_name(&repo).map(str::to_owned);
    }
    if let Some(repo) = git_origin_repo_name(root) {
        return validate_repo_name(&repo).map(str::to_owned);
    }
    Err(UploadSourceMapsError::Validation(
        "unable to determine repo name; pass --repo".to_owned(),
    ))
}

fn package_json_repository_name(root: &Path) -> Option<String> {
    let package_json = std::fs::read_to_string(root.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&package_json).ok()?;
    let repository = value.get("repository")?;
    let url = match repository {
        serde_json::Value::String(url) => url.as_str(),
        serde_json::Value::Object(map) => map.get("url")?.as_str()?,
        _ => return None,
    };
    parse_repo_name_from_url(url)
}

fn git_origin_repo_name(root: &Path) -> Option<String> {
    let output = fallow_engine::changed_files::git_command_in(root)
        .args(["remote", "get-url", "origin"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_repo_name_from_url(String::from_utf8_lossy(&output.stdout).trim())
}

fn parse_repo_name_from_url(url: &str) -> Option<String> {
    let url = strip_url_userinfo(url.trim());
    let stripped_suffix = url
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .trim_end_matches('/');
    if !stripped_suffix.contains(':')
        && let Some(project_id) = take_last_two_segments(stripped_suffix)
    {
        return Some(project_id);
    }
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

fn validate_repo_name(repo: &str) -> Result<&str, UploadSourceMapsError> {
    if repo.is_empty() {
        return Err(UploadSourceMapsError::Validation(
            "unable to determine repo name; pass --repo".to_owned(),
        ));
    }
    if repo.contains("..") || repo.contains('\\') {
        return Err(UploadSourceMapsError::Validation(
            "repo name must not contain '..' or backslashes".to_owned(),
        ));
    }
    if repo == "." {
        return Err(UploadSourceMapsError::Validation(
            "repo name must not be '.'; pass --repo owner/repo".to_owned(),
        ));
    }
    Ok(repo)
}

fn resolve_git_sha(explicit: Option<&str>, root: &Path) -> Result<String, UploadSourceMapsError> {
    let sha = if let Some(sha) = explicit {
        sha.trim().to_owned()
    } else if let Some(sha) = env_non_empty("GITHUB_SHA")
        .or_else(|| env_non_empty("CI_COMMIT_SHA"))
        .or_else(|| env_non_empty("COMMIT_SHA"))
    {
        sha
    } else {
        fallow_engine::repo_refs::head_sha(root)
            .ok()
            .flatten()
            .ok_or_else(|| {
                UploadSourceMapsError::Validation(
                    "unable to determine git SHA; pass --git-sha or set $GITHUB_SHA".to_owned(),
                )
            })?
    };
    validate_git_sha(&sha)?;
    Ok(sha)
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn validate_git_sha(sha: &str) -> Result<(), UploadSourceMapsError> {
    if !(7..=40).contains(&sha.len()) || !sha.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(UploadSourceMapsError::Validation(
            "unable to determine git SHA; pass --git-sha or set $GITHUB_SHA".to_owned(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct SourceMapCandidate {
    path: PathBuf,
    canonical_root: PathBuf,
    resolved_path: PathBuf,
    rel_path: PathBuf,
    file_name: String,
    /// The map's path relative to the REPO ROOT (e.g.
    /// `dashboard/dist/assets/app.js.map`), posix-separated. `None` when the map
    /// is not under the repo root (an absolute `--dir` outside it) or the path
    /// fails the same safety checks as `file_name`. The cloud resolves each
    /// `sources[]` entry against this path's directory so a monorepo
    /// sub-package map's `../../src/x` resolves to `dashboard/src/x` instead of
    /// collapsing to `src/x` and losing the package prefix (issue #260). It is
    /// distinct from `file_name`, which keys the upload's storage + identity.
    map_path: Option<String>,
    bytes: u64,
}

fn collect_source_maps(
    repo_root: &Path,
    dir: &Path,
    include: &GlobSet,
    exclude: &GlobSet,
    strip_path: bool,
) -> Result<Vec<SourceMapCandidate>, UploadSourceMapsError> {
    let canonical_root = std::fs::canonicalize(dir).map_err(|err| {
        UploadSourceMapsError::Validation(format!(
            "failed to resolve selected build directory {}: {err}",
            dir.display()
        ))
    })?;
    let below_root = fallow_engine::saved_file::lies_below(repo_root, dir);
    if below_root && !fallow_types::read_guard::is_inside_root(repo_root, dir) {
        return Err(UploadSourceMapsError::Validation(format!(
            "selected build directory {} resolves outside the repository root",
            dir.display()
        )));
    }
    let mut maps = Vec::new();
    let mut input = SourceMapWalkInput {
        repo_root,
        root: dir,
        canonical_root: &canonical_root,
        include,
        exclude,
        strip_path,
        maps: &mut maps,
    };
    collect_source_maps_inner(&mut input, dir, &canonical_root)?;
    maps.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    if strip_path {
        key_colliding_file_names_by_path(&mut maps);
    }
    Ok(maps)
}

const MAX_REPORTED_COLLISIONS: usize = 5;

/// The cloud stores one map per `fileName` for a commit, so a second map with
/// the same basename would replace the first (issue #3298). Key each map in a
/// colliding group by its path in the build directory instead. Paths in one
/// directory tree are unique, and a basename contains no `/`, so the result
/// has no collisions. Maps with a unique basename keep the basename key.
fn key_colliding_file_names_by_path(maps: &mut [SourceMapCandidate]) {
    let mut counts: FxHashMap<String, usize> = FxHashMap::default();
    for map in maps.iter() {
        *counts.entry(map.file_name.clone()).or_default() += 1;
    }
    let mut renamed: Vec<String> = Vec::new();
    for map in maps.iter_mut() {
        if counts.get(&map.file_name).copied().unwrap_or(0) > 1 {
            map.file_name = to_posix_string(&map.rel_path);
            renamed.push(map.file_name.clone());
        }
    }
    if renamed.is_empty() {
        return;
    }
    let mut note = format!(
        "{LOG_PREFIX}: {} source maps share a file name with another map, so each one is \
         uploaded under its path in the build directory:",
        renamed.len()
    );
    for name in renamed.iter().take(MAX_REPORTED_COLLISIONS) {
        let _ = write!(note, "\n  {name}");
    }
    if renamed.len() > MAX_REPORTED_COLLISIONS {
        let _ = write!(
            note,
            "\n  ... and {} more",
            renamed.len() - MAX_REPORTED_COLLISIONS
        );
    }
    eprintln!("{note}");
}

struct SourceMapWalkInput<'a> {
    repo_root: &'a Path,
    root: &'a Path,
    canonical_root: &'a Path,
    include: &'a GlobSet,
    exclude: &'a GlobSet,
    strip_path: bool,
    maps: &'a mut Vec<SourceMapCandidate>,
}

fn read_dir_err(path: &Path, err: impl std::fmt::Display) -> UploadSourceMapsError {
    UploadSourceMapsError::Validation(format!("failed to read {}: {err}", path.display()))
}

#[cfg(unix)]
fn collect_source_maps_inner(
    input: &mut SourceMapWalkInput<'_>,
    dir: &Path,
    canonical_dir: &Path,
) -> Result<(), UploadSourceMapsError> {
    use rustix::fs::{Mode, OFlags, open};

    let root_fd = open(
        canonical_dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map_err(|err| read_dir_err(dir, err))?;
    collect_source_maps_fd(input, dir, canonical_dir, root_fd)
}

fn resolve_symlink_source_map(
    path: &Path,
    canonical_root: &Path,
) -> Result<Option<(PathBuf, u64)>, UploadSourceMapsError> {
    if !path.is_file() {
        return Ok(None);
    }
    let resolved_path = std::fs::canonicalize(path).map_err(|err| {
        UploadSourceMapsError::Validation(format!(
            "failed to resolve source map {}: {err}",
            path.display()
        ))
    })?;
    if !resolved_path.starts_with(canonical_root) {
        return Err(UploadSourceMapsError::Validation(format!(
            "source map {} resolves outside selected build directory",
            path.display()
        )));
    }
    let bytes = std::fs::metadata(&resolved_path).map_or(0, |metadata| metadata.len());
    Ok(Some((resolved_path, bytes)))
}

fn push_source_map_candidate(
    input: &mut SourceMapWalkInput<'_>,
    path: PathBuf,
    rel_path: PathBuf,
    resolved_path: PathBuf,
    bytes: u64,
) -> Result<(), UploadSourceMapsError> {
    let file_name = map_file_name(&rel_path, input.strip_path)?;
    let map_path = repo_relative_map_path(input.repo_root, &path);
    input.maps.push(SourceMapCandidate {
        path,
        canonical_root: input.canonical_root.to_path_buf(),
        resolved_path,
        rel_path,
        file_name,
        map_path,
        bytes,
    });
    Ok(())
}

#[cfg(unix)]
fn collect_source_maps_fd(
    input: &mut SourceMapWalkInput<'_>,
    dir: &Path,
    canonical_dir: &Path,
    dir_fd: rustix::fd::OwnedFd,
) -> Result<(), UploadSourceMapsError> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat};

    let mut entries = Dir::new(dir_fd).map_err(|err| read_dir_err(dir, err))?;
    let mut subdirs = Vec::new();
    while let Some(entry_result) = entries.next() {
        let entry = entry_result.map_err(|err| read_dir_err(dir, err))?;
        let raw_name = entry.file_name();
        if raw_name.to_bytes() == b"." || raw_name.to_bytes() == b".." {
            continue;
        }
        let name = OsStr::from_bytes(raw_name.to_bytes());
        let path = dir.join(name);
        let rel_path = path.strip_prefix(input.root).unwrap_or(&path).to_path_buf();
        if input.exclude.is_match(&rel_path) {
            continue;
        }
        let file_type = match entry.file_type() {
            FileType::Unknown => {
                let borrowed_fd = entries.fd().map_err(|err| read_dir_err(dir, err))?;
                statat(borrowed_fd, raw_name, AtFlags::SYMLINK_NOFOLLOW)
                    .map(|stat| FileType::from_raw_mode(stat.st_mode))
                    .map_err(|err| {
                        UploadSourceMapsError::Validation(format!(
                            "failed to stat {}: {err}",
                            path.display()
                        ))
                    })?
            }
            known => known,
        };
        if file_type == FileType::Directory {
            subdirs.push((raw_name.to_owned(), path, canonical_dir.join(name)));
            continue;
        }
        if !input.include.is_match(&rel_path) {
            continue;
        }
        let (resolved_path, bytes) = if file_type == FileType::RegularFile {
            let resolved_path = canonical_dir.join(name);
            let bytes = entries
                .fd()
                .ok()
                .and_then(|fd| statat(fd, raw_name, AtFlags::SYMLINK_NOFOLLOW).ok())
                .and_then(|stat| u64::try_from(stat.st_size).ok())
                .unwrap_or(0);
            (resolved_path, bytes)
        } else {
            let Some(resolved) = resolve_symlink_source_map(&path, input.canonical_root)? else {
                continue;
            };
            resolved
        };
        push_source_map_candidate(input, path, rel_path, resolved_path, bytes)?;
    }
    let borrowed_fd = entries.fd().map_err(|err| read_dir_err(dir, err))?;
    for (child_name, child_path, child_canonical) in subdirs {
        let child_fd = openat(
            borrowed_fd,
            &child_name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .map_err(|err| read_dir_err(&child_path, err))?;
        collect_source_maps_fd(input, &child_path, &child_canonical, child_fd)?;
    }
    Ok(())
}

#[cfg(not(unix))]
#[expect(
    clippy::filetype_is_file,
    reason = "regular-file fast path avoids canonicalize; symlinks take the else branch"
)]
fn collect_source_maps_inner(
    input: &mut SourceMapWalkInput<'_>,
    dir: &Path,
    canonical_dir: &Path,
) -> Result<(), UploadSourceMapsError> {
    let entries = std::fs::read_dir(dir).map_err(|err| read_dir_err(dir, err))?;
    for entry in entries {
        let entry = entry.map_err(|err| read_dir_err(dir, err))?;
        let path = entry.path();
        let file_type = entry.file_type().map_err(|err| {
            UploadSourceMapsError::Validation(format!("failed to stat {}: {err}", path.display()))
        })?;
        let rel_path = path.strip_prefix(input.root).unwrap_or(&path).to_path_buf();
        if input.exclude.is_match(&rel_path) {
            continue;
        }
        if file_type.is_dir() {
            let child_canonical = std::fs::canonicalize(&path).map_err(|err| {
                UploadSourceMapsError::Validation(format!(
                    "failed to resolve build directory {}: {err}",
                    path.display()
                ))
            })?;
            if !child_canonical.starts_with(input.canonical_root) {
                return Err(UploadSourceMapsError::Validation(format!(
                    "build subdirectory {} resolves outside selected build directory",
                    path.display()
                )));
            }
            collect_source_maps_inner(input, &path, &child_canonical)?;
            continue;
        }
        if !input.include.is_match(&rel_path) {
            continue;
        }
        // Regular files under a verified non-symlink directory already have a
        // known canonical path, so skip redundant `stat` and `canonicalize` calls.
        let (resolved_path, bytes) = if file_type.is_file() {
            let resolved_path = canonical_dir.join(entry.file_name());
            let bytes = entry.metadata().map_or(0, |metadata| metadata.len());
            (resolved_path, bytes)
        } else {
            let Some(resolved) = resolve_symlink_source_map(&path, input.canonical_root)? else {
                continue;
            };
            resolved
        };
        push_source_map_candidate(input, path, rel_path, resolved_path, bytes)?;
    }
    Ok(())
}

/// The map file's path relative to `repo_root`, posix-separated, or `None` when
/// the map is not under the repo root or the result is not a safe relative path
/// (issue #260). Only `Some` paths are sent as `mapPath`; the cloud falls back
/// to root-anchored normalization when absent, so dropping it is always safe.
fn repo_relative_map_path(repo_root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(repo_root).ok()?;
    let value = to_posix_string(rel);
    validate_file_name(&value).ok().map(|()| value)
}

fn map_file_name(rel_path: &Path, strip_path: bool) -> Result<String, UploadSourceMapsError> {
    let value = if strip_path {
        rel_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned()
    } else {
        to_posix_string(rel_path)
    };
    validate_file_name(&value)?;
    Ok(value)
}

fn validate_file_name(file_name: &str) -> Result<(), UploadSourceMapsError> {
    if file_name.is_empty()
        || file_name.len() > 255
        || file_name.starts_with('/')
        || file_name.contains('\\')
        || file_name
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(UploadSourceMapsError::Validation(format!(
            "invalid source map fileName '{file_name}'"
        )));
    }
    Ok(())
}

fn resolve_api_key() -> Result<String, UploadSourceMapsError> {
    crate::coverage::credentials::resolve_write_api_key(None)
        .map(|resolved| resolved.key)
        .ok_or_else(|| {
            UploadSourceMapsError::Validation(
                "FALLOW_API_KEY is required (a live key; the read-only key of `fallow cloud login` cannot upload)"
                    .to_owned(),
            )
        })
}

#[derive(Debug, Clone)]
struct PreparedSourceMap {
    candidate: SourceMapCandidate,
    source_map: serde_json::Value,
}

fn prepare_source_map(candidate: &SourceMapCandidate) -> MapOutcome {
    let mut outcome =
        prepare_source_map_with_open(candidate, securely_open_source_map, MAX_MAP_BYTES);
    if let MapOutcome::Ready(prepared) = &mut outcome {
        let generated = read_generated_file(candidate);
        generated_line_starts::set_line_starts(&mut prepared.source_map, generated.as_deref());
    }
    outcome
}

/// The generated script next to a map (`app.js` for `app.js.map`), read with
/// the same build-directory guard as the map. `None` when the map does not
/// name a script, the script is missing, outside the build directory, larger
/// than the field allows, or not UTF-8.
fn read_generated_file(candidate: &SourceMapCandidate) -> Option<String> {
    let map_name = candidate.path.file_name()?.to_str()?;
    let script_name = map_name.strip_suffix(".map")?;
    if ![".js", ".mjs", ".cjs"]
        .iter()
        .any(|extension| script_name.ends_with(extension))
    {
        return None;
    }
    let path = candidate.path.with_file_name(script_name);
    let resolved_path = std::fs::canonicalize(&path).ok()?;
    if !resolved_path.starts_with(&candidate.canonical_root) {
        return None;
    }
    let script = SourceMapCandidate {
        path,
        resolved_path,
        ..candidate.clone()
    };
    let file = securely_open_source_map(&script).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > generated_line_starts::MAX_GENERATED_BYTES {
        return None;
    }
    // Read one byte past the cap: a script that grew after the metadata check
    // gives no field instead of the line starts of a cut copy.
    let mut text = String::new();
    file.take(generated_line_starts::MAX_GENERATED_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= generated_line_starts::MAX_GENERATED_BYTES).then_some(text)
}

fn prepare_source_map_with_open(
    candidate: &SourceMapCandidate,
    open: impl FnOnce(&SourceMapCandidate) -> std::io::Result<std::fs::File>,
    max_bytes: u64,
) -> MapOutcome {
    if candidate.bytes > max_bytes {
        return map_too_large(candidate, candidate.bytes, max_bytes);
    }
    let resolved_path = match std::fs::canonicalize(&candidate.path) {
        Ok(path) => path,
        Err(err) => {
            return MapOutcome::failed(
                candidate,
                FailureKind::Validation,
                format!("read failed: {err}"),
            );
        }
    };
    if !resolved_path.starts_with(&candidate.canonical_root) {
        return MapOutcome::failed(
            candidate,
            FailureKind::Validation,
            "source map target is outside selected build directory; skipping".to_owned(),
        );
    }
    if resolved_path != candidate.resolved_path {
        return MapOutcome::failed(
            candidate,
            FailureKind::Validation,
            "source map target changed since collection; skipping".to_owned(),
        );
    }
    let file = match open(candidate) {
        Ok(file) => file,
        Err(err) => {
            return MapOutcome::failed(
                candidate,
                FailureKind::Validation,
                format!("secure open failed: {err}"),
            );
        }
    };
    let opened_bytes = match file.metadata() {
        Ok(metadata) if metadata.is_file() => metadata.len(),
        Ok(_) => {
            return MapOutcome::failed(
                candidate,
                FailureKind::Validation,
                "source map target is not a regular file; skipping".to_owned(),
            );
        }
        Err(err) => {
            return MapOutcome::failed(
                candidate,
                FailureKind::Validation,
                format!("read failed: {err}"),
            );
        }
    };
    if opened_bytes > max_bytes {
        return map_too_large(candidate, opened_bytes, max_bytes);
    }

    let mut content = String::new();
    if let Err(err) = file
        .take(max_bytes.saturating_add(1))
        .read_to_string(&mut content)
    {
        return MapOutcome::failed(
            candidate,
            FailureKind::Validation,
            format!("read failed: {err}"),
        );
    }
    if u64::try_from(content.len()).map_or(true, |bytes| bytes > max_bytes) {
        return map_too_large(candidate, max_bytes.saturating_add(1), max_bytes);
    }

    match serde_json::from_str::<serde_json::Value>(&content) {
        Ok(source_map) => MapOutcome::Ready(Box::new(PreparedSourceMap {
            candidate: candidate.clone(),
            source_map,
        })),
        Err(err) => MapOutcome::failed(
            candidate,
            FailureKind::Validation,
            format!("not valid JSON ({err}); skipping"),
        ),
    }
}

fn map_too_large(candidate: &SourceMapCandidate, bytes: u64, max_bytes: u64) -> MapOutcome {
    MapOutcome::failed(
        candidate,
        FailureKind::Validation,
        format!(
            "source map is too large ({}); maximum is {}",
            format_bytes(bytes),
            format_bytes(max_bytes)
        ),
    )
}

fn securely_open_source_map(candidate: &SourceMapCandidate) -> std::io::Result<std::fs::File> {
    fallow_types::read_guard::open_file_inside_resolved(
        &candidate.canonical_root,
        &candidate.resolved_path,
    )
}

fn upload_maps(
    args: &UploadSourceMapsArgs,
    repo_root: &Path,
    repo: &str,
    git_sha: &str,
    auth: UploadAuth<'_>,
    maps: &[SourceMapCandidate],
) -> Result<(), UploadSourceMapsError> {
    let (mut outcomes, ready) = prepare_source_maps_for_upload(args, maps)?;
    if ready.is_empty() {
        return Err(UploadSourceMapsError::Partial(outcomes));
    }
    warn_unresolved_sources(repo_root, &ready, maps.len());

    print_upload_source_maps_summary(args, repo, git_sha, maps);

    let agent = try_api_agent_with_timeout(CONNECT_TIMEOUT_SECS, TOTAL_TIMEOUT_SECS)
        .map_err(|err| UploadSourceMapsError::Network(err.to_string()))?;
    let mut uploaded = upload_ready_source_maps(args, repo, git_sha, auth, &agent, &ready)?;
    outcomes.append(&mut uploaded);
    finish_source_map_upload(outcomes)
}

fn prepare_source_maps_for_upload(
    args: &UploadSourceMapsArgs,
    maps: &[SourceMapCandidate],
) -> Result<(Vec<MapOutcome>, Vec<PreparedSourceMap>), UploadSourceMapsError> {
    let mut outcomes = Vec::with_capacity(maps.len());
    let mut ready = Vec::new();
    for candidate in maps {
        warn_large_source_map(candidate);
        match prepare_source_map(candidate) {
            MapOutcome::Ready(prepared) => ready.push(*prepared),
            failed => {
                outcomes.push(failed);
                if args.fail_fast {
                    return Err(UploadSourceMapsError::Partial(outcomes));
                }
            }
        }
    }
    Ok((outcomes, ready))
}

fn warn_large_source_map(candidate: &SourceMapCandidate) {
    if candidate.bytes > WARN_MAP_BYTES && candidate.bytes <= MAX_MAP_BYTES {
        eprintln!(
            "{LOG_PREFIX}: {}: {} is large ({})",
            "warning".yellow().bold(),
            candidate.rel_path.display(),
            format_bytes(candidate.bytes),
        );
    }
}

fn print_upload_source_maps_summary(
    args: &UploadSourceMapsArgs,
    repo: &str,
    git_sha: &str,
    maps: &[SourceMapCandidate],
) {
    println!("{LOG_PREFIX}: repo={repo} sha={git_sha}");
    println!(
        "{LOG_PREFIX}: found {} maps ({})",
        maps.len(),
        format_bytes(maps.iter().map(|map| map.bytes).sum())
    );
    println!(
        "{LOG_PREFIX}: uploading to {}",
        display_endpoint_url(args.endpoint.as_deref(), repo)
    );
}

fn upload_ready_source_maps(
    args: &UploadSourceMapsArgs,
    repo: &str,
    git_sha: &str,
    auth: UploadAuth<'_>,
    agent: &ureq::Agent,
    ready: &[PreparedSourceMap],
) -> Result<Vec<MapOutcome>, UploadSourceMapsError> {
    if args.fail_fast {
        return Ok(upload_ready_source_maps_fail_fast(
            args, repo, git_sha, auth, agent, ready,
        ));
    }

    let pool = fallow_engine::thread_pool::worker_pool_builder(args.concurrency.max(1))
        .build()
        .map_err(|err| {
            UploadSourceMapsError::Validation(format!("invalid --concurrency: {err}"))
        })?;
    Ok(pool.install(|| {
        ready
            .par_iter()
            .map(|map| upload_one(agent, args.endpoint.as_deref(), repo, git_sha, auth, map))
            .collect()
    }))
}

fn upload_ready_source_maps_fail_fast(
    args: &UploadSourceMapsArgs,
    repo: &str,
    git_sha: &str,
    auth: UploadAuth<'_>,
    agent: &ureq::Agent,
    ready: &[PreparedSourceMap],
) -> Vec<MapOutcome> {
    let mut uploaded = Vec::new();
    for map in ready {
        let outcome = upload_one(agent, args.endpoint.as_deref(), repo, git_sha, auth, map);
        let failed = matches!(outcome, MapOutcome::Failed { .. });
        uploaded.push(outcome);
        if failed {
            break;
        }
    }
    uploaded
}

fn finish_source_map_upload(outcomes: Vec<MapOutcome>) -> Result<(), UploadSourceMapsError> {
    let success_count = outcomes
        .iter()
        .filter(|outcome| outcome.is_success())
        .count();
    let failure_count = outcomes.len().saturating_sub(success_count);
    if failure_count > 0 {
        if success_count == 0
            && outcomes
                .iter()
                .filter_map(MapOutcome::failure_kind)
                .all(|kind| kind == FailureKind::Network)
        {
            let detail = outcomes
                .iter()
                .find_map(MapOutcome::failure_reason)
                .unwrap_or("network error");
            return Err(UploadSourceMapsError::Network(format!(
                "all source map uploads failed with network errors: {detail}"
            )));
        }
        return Err(UploadSourceMapsError::Partial(outcomes));
    }

    println!(
        "{LOG_PREFIX}: {}/{} uploaded",
        success_count,
        outcomes.len()
    );
    Ok(())
}

fn upload_one(
    agent: &ureq::Agent,
    endpoint_override: Option<&str>,
    repo: &str,
    git_sha: &str,
    auth: UploadAuth<'_>,
    map: &PreparedSourceMap,
) -> MapOutcome {
    let retry = UploadRetry {
        policy: RetryPolicy::from_env(),
        replay: Replay::Safe,
        attempt_timeout: Duration::from_secs(TOTAL_TIMEOUT_SECS),
        log_prefix: LOG_PREFIX,
        subject: Some(&map.candidate.file_name),
    };
    let url = upload_common::endpoint_url(endpoint_override, repo, "source-maps");
    let sent = retry_upload(&retry, |timeout| {
        send_source_map(agent, &url, git_sha, auth, map, timeout)
    });
    match sent {
        Ok(response) => {
            println!(
                "  {} {} ({})",
                "ok".green(),
                map.candidate.file_name,
                format_bytes(response.data.file_size),
            );
            MapOutcome::Success
        }
        Err(SourceMapFailure { kind, message }) => {
            MapOutcome::failed(&map.candidate, kind, message)
        }
    }
}

#[derive(Debug, Serialize)]
struct SourceMapRequest<'a> {
    #[serde(rename = "gitSha")]
    git_sha: &'a str,
    #[serde(rename = "fileName")]
    file_name: &'a str,
    /// The map's repo-relative path, omitted when not resolvable (#260). The
    /// cloud resolves `sources[]` against its directory for monorepo
    /// sub-packages; an older cloud ignores the field.
    #[serde(rename = "mapPath", skip_serializing_if = "Option::is_none")]
    map_path: Option<&'a str>,
    #[serde(rename = "sourceMap")]
    source_map: &'a serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct SourceMapUploadEnvelope {
    data: SourceMapUploadData,
}

#[derive(Debug, Deserialize)]
struct SourceMapUploadData {
    #[serde(rename = "fileSize")]
    file_size: u64,
}

#[derive(Debug)]
struct SourceMapFailure {
    kind: FailureKind,
    message: String,
}

fn send_source_map(
    agent: &ureq::Agent,
    url: &str,
    git_sha: &str,
    auth: UploadAuth<'_>,
    map: &PreparedSourceMap,
    timeout: Duration,
) -> Result<SourceMapUploadEnvelope, AttemptFailure<SourceMapFailure>> {
    let payload = SourceMapRequest {
        git_sha,
        file_name: &map.candidate.file_name,
        map_path: map.candidate.map_path.as_deref(),
        source_map: &map.source_map,
    };
    let mut request = agent
        .post(url)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("Authorization", &format!("Bearer {}", auth.api_key));
    if let Some(id) = auth.deployment_id {
        request = request.header(super::vercel_upload::DEPLOYMENT_ID_HEADER, id);
    }
    let mut response = request.send_compact_json(&payload).map_err(|err| {
        let message = sanitize_network_error(&format!("network error: {err}"));
        let failure = SourceMapFailure {
            kind: FailureKind::Network,
            message: message.clone(),
        };
        match transport_error_delivery(&err) {
            Some(delivery) => AttemptFailure::Transient {
                reason: message,
                delivery,
                retry_after: None,
                error: failure,
            },
            None => AttemptFailure::Permanent(failure),
        }
    })?;

    let status = response.status().as_u16();
    if matches!(status, 200 | 201) {
        return response
            .read_json::<SourceMapUploadEnvelope>()
            .map_err(|err| {
                let message = sanitize_network_error(&format!("malformed response body: {err}"));
                let failure = SourceMapFailure {
                    kind: FailureKind::Http,
                    message: message.clone(),
                };
                match body_error_delivery(&err) {
                    Some(delivery) => AttemptFailure::Transient {
                        reason: message,
                        delivery,
                        retry_after: None,
                        error: failure,
                    },
                    None => AttemptFailure::Permanent(failure),
                }
            });
    }

    let retry_after = retry_after_header(&response);
    let body = response.body_mut().read_to_string().unwrap_or_default();
    let failure = SourceMapFailure {
        kind: FailureKind::Http,
        message: classify_http_error(status, &body),
    };
    Err(match status_delivery(status) {
        Some(delivery) => AttemptFailure::Transient {
            reason: format!("HTTP {status}"),
            delivery,
            retry_after,
            error: failure,
        },
        None => AttemptFailure::Permanent(failure),
    })
}

fn display_endpoint_url(override_endpoint: Option<&str>, repo: &str) -> String {
    let base = override_endpoint.map_or_else(
        || {
            std::env::var("FALLOW_API_URL")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .map_or_else(
                    || DEFAULT_ENDPOINT.to_owned(),
                    |value| value.trim().trim_end_matches('/').to_owned(),
                )
        },
        |value| value.trim().trim_end_matches('/').to_owned(),
    );
    format!(
        "{base}/v1/coverage/{}/source-maps",
        url_encode_path_segment(repo)
    )
}

fn classify_http_error(status: u16, body: &str) -> String {
    let envelope = parse_error_envelope(body);
    match status {
        401 | 403 => "authentication failed: invalid or expired API key".to_owned(),
        429 => "rate limited; retry with fewer concurrent uploads via --concurrency".to_owned(),
        500..=599 => {
            let suffix = source_map_message_suffix(body, &envelope);
            format!("server error: {status}{suffix}")
        }
        _ => {
            let suffix = source_map_message_suffix(body, &envelope);
            format!("server rejected: HTTP {status}{suffix}")
        }
    }
}

fn source_map_message_suffix(body: &str, envelope: &crate::api::ParsedErrorEnvelope) -> String {
    response_message_suffix(body, envelope)
        .strip_prefix(':')
        .map_or_else(String::new, ToOwned::to_owned)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureKind {
    Validation,
    Network,
    Http,
}

#[derive(Debug, Clone)]
enum MapOutcome {
    Ready(Box<PreparedSourceMap>),
    Success,
    Failed {
        file_name: String,
        reason: String,
        kind: FailureKind,
    },
}

impl MapOutcome {
    fn failed(candidate: &SourceMapCandidate, kind: FailureKind, reason: String) -> Self {
        Self::Failed {
            file_name: candidate.file_name.clone(),
            reason,
            kind,
        }
    }

    const fn is_success(&self) -> bool {
        matches!(self, Self::Success)
    }

    const fn failure_kind(&self) -> Option<FailureKind> {
        match self {
            Self::Failed { kind, .. } => Some(*kind),
            Self::Ready(_) | Self::Success => None,
        }
    }

    fn failure_reason(&self) -> Option<&str> {
        match self {
            Self::Failed { reason, .. } => Some(reason),
            Self::Ready(_) | Self::Success => None,
        }
    }
}

fn print_failure_summary(outcomes: &[MapOutcome]) {
    let total = outcomes.len();
    let success_count = outcomes
        .iter()
        .filter(|outcome| outcome.is_success())
        .count();
    eprintln!("{LOG_PREFIX}: {success_count}/{total} uploaded");
    eprintln!("{LOG_PREFIX}: failed:");
    for outcome in outcomes {
        if let MapOutcome::Failed {
            file_name, reason, ..
        } = outcome
        {
            eprintln!("  {} {file_name} ({reason})", "x".red());
        }
    }
    eprintln!("{LOG_PREFIX}: re-run to retry failed uploads");
}

fn print_dry_run(
    repo: &str,
    git_sha: &str,
    endpoint_override: Option<&str>,
    maps: &[SourceMapCandidate],
) {
    let total_bytes: u64 = maps.iter().map(|map| map.bytes).sum();
    println!("{LOG_PREFIX}: repo={repo} sha={git_sha}");
    println!(
        "{LOG_PREFIX}: would upload {} maps ({}) to {}",
        maps.len(),
        format_bytes(total_bytes),
        display_endpoint_url(endpoint_override, repo)
    );
    for map in maps.iter().take(20) {
        let map_path = map.map_path.as_deref().unwrap_or("-");
        println!(
            "  - {} ({}) -> fileName={} mapPath={}",
            map.rel_path.display(),
            format_bytes(map.bytes),
            map.file_name,
            map_path
        );
    }
    if maps.len() > 20 {
        println!("  ... and {} more", maps.len() - 20);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit_codes::exit_gate_failed;
    use tempfile::tempdir;

    #[test]
    fn parses_repo_name_from_common_urls() {
        assert_eq!(
            parse_repo_name_from_url("https://github.com/acme/widgets.git"),
            Some("acme/widgets".to_owned())
        );
        assert_eq!(
            parse_repo_name_from_url("git@github.com:acme/widgets.git"),
            Some("acme/widgets".to_owned())
        );
        assert_eq!(
            parse_repo_name_from_url("ssh://git@gitlab.com/acme/team/widgets"),
            Some("team/widgets".to_owned())
        );
        assert_eq!(
            parse_repo_name_from_url("acme/widgets"),
            Some("acme/widgets".to_owned())
        );
    }

    #[test]
    fn repo_name_drops_userinfo() {
        assert_eq!(
            parse_repo_name_from_url("https://ci-user:abc123@example.com/app.git"),
            parse_repo_name_from_url("https://example.com/app.git")
        );
        assert_eq!(
            parse_repo_name_from_url("https://ci-user:abc123@github.com/acme/widgets.git"),
            Some("acme/widgets".to_owned())
        );
    }

    #[test]
    fn validates_git_sha_like_server_schema() {
        assert!(validate_git_sha("abcdef1").is_ok());
        assert!(validate_git_sha("abcdef1234567890abcdef1234567890abcdef12").is_ok());
        assert!(validate_git_sha("abc").is_err());
        assert!(validate_git_sha("xyz1234").is_err());
        assert!(validate_git_sha("abcdef1234567890abcdef1234567890abcdef123").is_err());
    }

    #[test]
    fn map_file_name_strips_path_by_default() {
        assert_eq!(
            map_file_name(Path::new("assets/bundle-a1b2.js.map"), true).unwrap(),
            "bundle-a1b2.js.map"
        );
    }

    #[test]
    fn map_file_name_keeps_relative_path_when_requested() {
        assert_eq!(
            map_file_name(Path::new("assets/bundle.js.map"), false).unwrap(),
            "assets/bundle.js.map"
        );
    }

    #[test]
    fn file_name_rejects_traversal_and_backslashes() {
        assert!(validate_file_name("../bundle.js.map").is_err());
        assert!(validate_file_name("assets/../bundle.js.map").is_err());
        assert!(validate_file_name("assets\\bundle.js.map").is_err());
    }

    #[test]
    fn collect_source_maps_applies_include_exclude_and_file_name_mode() {
        let dir = tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("assets")).expect("assets dir");
        std::fs::create_dir_all(dir.path().join("node_modules/pkg")).expect("node_modules dir");
        std::fs::write(dir.path().join("root.js.map"), "{}").expect("root map");
        std::fs::write(dir.path().join("assets/app.js.map"), "{}").expect("asset map");
        std::fs::write(dir.path().join("node_modules/pkg/vendor.js.map"), "{}")
            .expect("vendor map");

        let include = compile_glob_set(&["**/*.map".to_owned()], "--include").unwrap();
        let exclude = compile_glob_set(&["**/node_modules/**".to_owned()], "--exclude").unwrap();
        let maps = collect_source_maps(dir.path(), dir.path(), &include, &exclude, false).unwrap();

        let file_names: Vec<&str> = maps.iter().map(|map| map.file_name.as_str()).collect();
        assert_eq!(file_names, vec!["assets/app.js.map", "root.js.map"]);
    }

    #[test]
    fn collect_source_maps_keys_colliding_basenames_by_path() {
        let dir = tempdir().expect("tempdir");
        for sub in ["consumers/base", "consumers/feed"] {
            std::fs::create_dir_all(dir.path().join(sub)).expect("consumer dir");
            std::fs::write(dir.path().join(sub).join("index.js.map"), "{}").expect("map");
        }
        std::fs::write(dir.path().join("consumers/base/worker.js.map"), "{}").expect("map");
        let include = compile_glob_set(&["**/*.map".to_owned()], "--include").unwrap();
        let exclude = compile_glob_set(&[], "--exclude").unwrap();

        let maps = collect_source_maps(dir.path(), dir.path(), &include, &exclude, true).unwrap();
        let file_names: Vec<&str> = maps.iter().map(|map| map.file_name.as_str()).collect();
        assert_eq!(
            file_names,
            vec![
                "consumers/base/index.js.map",
                "worker.js.map",
                "consumers/feed/index.js.map",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn collect_source_maps_rejects_symlink_to_outside_root() {
        use std::os::unix::fs::symlink;

        let build_dir = tempdir().expect("build dir");
        let outside_dir = tempdir().expect("outside dir");
        let outside_map = outside_dir.path().join("outside.js.map");
        std::fs::write(&outside_map, r#"{"version":3,"sources":[],"mappings":""}"#)
            .expect("outside map");
        symlink(&outside_map, build_dir.path().join("app.js.map")).expect("map symlink");

        let include = compile_glob_set(&["**/*.map".to_owned()], "--include").unwrap();
        let exclude = compile_glob_set(&[], "--exclude").unwrap();
        let err = collect_source_maps(
            build_dir.path(),
            build_dir.path(),
            &include,
            &exclude,
            false,
        )
        .expect_err("outside-root symlink must be rejected");

        assert!(
            matches!(err, UploadSourceMapsError::Validation(ref message) if message.contains("outside selected build directory"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn collect_source_maps_rejects_a_build_dir_link_out_of_the_repo() {
        let repo_root = tempdir().expect("repo root");
        let outside_dir = tempdir().expect("outside dir");
        std::fs::write(outside_dir.path().join("app.js.map"), "{}").expect("outside map");
        let build_dir = repo_root.path().join("dist");
        std::os::unix::fs::symlink(outside_dir.path(), &build_dir).expect("dir symlink");

        let include = compile_glob_set(&["**/*.map".to_owned()], "--include").unwrap();
        let exclude = compile_glob_set(&[], "--exclude").unwrap();
        let err = collect_source_maps(repo_root.path(), &build_dir, &include, &exclude, false)
            .expect_err("a build dir link out of the repo must be rejected");
        assert!(
            matches!(err, UploadSourceMapsError::Validation(ref message) if message.contains("outside the repository root"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn collect_source_maps_accepts_symlink_to_target_inside_root() {
        use std::os::unix::fs::symlink;

        let build_dir = tempdir().expect("build dir");
        let target = build_dir.path().join("source-map.json");
        std::fs::write(&target, r#"{"version":3,"sources":[],"mappings":""}"#).expect("target map");
        symlink(&target, build_dir.path().join("app.js.map")).expect("map symlink");

        let include = compile_glob_set(&["**/*.map".to_owned()], "--include").unwrap();
        let exclude = compile_glob_set(&[], "--exclude").unwrap();
        let maps = collect_source_maps(
            build_dir.path(),
            build_dir.path(),
            &include,
            &exclude,
            false,
        )
        .expect("inside-root symlink must be accepted");

        assert_eq!(maps.len(), 1);
        assert_eq!(maps[0].file_name, "app.js.map");
        assert!(matches!(prepare_source_map(&maps[0]), MapOutcome::Ready(_)));
    }

    #[cfg(unix)]
    #[test]
    fn prepare_source_map_rejects_symlink_retargeted_after_collection() {
        use std::os::unix::fs::symlink;

        let build_dir = tempdir().expect("build dir");
        let original = build_dir.path().join("original.json");
        let replacement = build_dir.path().join("replacement.json");
        std::fs::write(
            &original,
            r#"{"version":3,"sources":["original"],"mappings":""}"#,
        )
        .expect("original map");
        std::fs::write(
            &replacement,
            r#"{"version":3,"sources":["replacement"],"mappings":""}"#,
        )
        .expect("replacement map");
        let link = build_dir.path().join("app.js.map");
        symlink(&original, &link).expect("original symlink");

        let include = compile_glob_set(&["**/*.map".to_owned()], "--include").unwrap();
        let exclude = compile_glob_set(&[], "--exclude").unwrap();
        let maps = collect_source_maps(
            build_dir.path(),
            build_dir.path(),
            &include,
            &exclude,
            false,
        )
        .expect("initial collection");
        std::fs::remove_file(&link).expect("remove original symlink");
        symlink(&replacement, &link).expect("replacement symlink");

        assert!(matches!(
            prepare_source_map(&maps[0]),
            MapOutcome::Failed {
                kind: FailureKind::Validation,
                ref reason,
                ..
            } if reason.contains("changed since collection")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn prepare_source_map_rejects_final_symlink_swap_during_validation_open_gap() {
        use std::os::unix::fs::symlink;

        let build_dir = tempdir().expect("build dir");
        let outside_dir = tempdir().expect("outside dir");
        let map = build_dir.path().join("app.js.map");
        let outside_map = outside_dir.path().join("outside.js.map");
        std::fs::write(&map, r#"{"version":3,"sources":["inside"],"mappings":""}"#)
            .expect("inside map");
        std::fs::write(
            &outside_map,
            r#"{"version":3,"sources":["outside"],"mappings":""}"#,
        )
        .expect("outside map");
        let candidate = candidate(48, map.clone());

        let outcome = prepare_source_map_with_open(
            &candidate,
            |candidate| {
                std::fs::remove_file(&map).expect("remove collected target");
                symlink(&outside_map, &map).expect("swap final target to outside symlink");
                securely_open_source_map(candidate)
            },
            MAX_MAP_BYTES,
        );

        assert!(matches!(
            outcome,
            MapOutcome::Failed {
                kind: FailureKind::Validation,
                ..
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn prepare_source_map_rejects_parent_symlink_swap_during_validation_open_gap() {
        use std::os::unix::fs::symlink;

        let build_dir = tempdir().expect("build dir");
        let outside_dir = tempdir().expect("outside dir");
        let assets = build_dir.path().join("assets");
        let moved_assets = build_dir.path().join("assets-collected");
        std::fs::create_dir(&assets).expect("assets dir");
        let map = assets.join("app.js.map");
        std::fs::write(&map, r#"{"version":3,"sources":["inside"],"mappings":""}"#)
            .expect("inside map");
        std::fs::write(
            outside_dir.path().join("app.js.map"),
            r#"{"version":3,"sources":["outside"],"mappings":""}"#,
        )
        .expect("outside map");
        let candidate = candidate(48, map);

        let outcome = prepare_source_map_with_open(
            &candidate,
            |candidate| {
                std::fs::rename(&assets, &moved_assets).expect("move collected parent");
                symlink(outside_dir.path(), &assets).expect("swap parent to outside symlink");
                securely_open_source_map(candidate)
            },
            MAX_MAP_BYTES,
        );

        assert!(matches!(
            outcome,
            MapOutcome::Failed {
                kind: FailureKind::Validation,
                ..
            }
        ));
    }

    #[test]
    fn prepare_source_map_enforces_limit_from_opened_file_metadata() {
        let dir = tempdir().expect("tempdir");
        let map = dir.path().join("app.js.map");
        std::fs::write(&map, r#"{"version":3,"sources":[],"mappings":""}"#).expect("map");
        let candidate = candidate(1, map);

        assert!(matches!(
            prepare_source_map_with_open(&candidate, securely_open_source_map, 10),
            MapOutcome::Failed {
                kind: FailureKind::Validation,
                ref reason,
                ..
            } if reason.contains("too large")
        ));
    }

    #[test]
    fn resolve_build_dir_joins_relative_paths() {
        let root = Path::new("/repo");
        assert_eq!(
            resolve_build_dir(root, Path::new("dist")),
            PathBuf::from("/repo/dist")
        );
        assert_eq!(
            resolve_build_dir(root, Path::new("/tmp/dist")),
            PathBuf::from("/tmp/dist")
        );
    }

    #[test]
    fn map_path_is_repo_root_relative_when_build_dir_is_a_subdirectory() {
        let repo_root = tempdir().expect("tempdir");
        let build_dir = repo_root.path().join("dashboard/dist");
        std::fs::create_dir_all(build_dir.join("assets")).expect("assets dir");
        std::fs::write(build_dir.join("assets/app-a1b2.js.map"), "{}").expect("map");

        let include = compile_glob_set(&["**/*.map".to_owned()], "--include").unwrap();
        let exclude = compile_glob_set(&["**/node_modules/**".to_owned()], "--exclude").unwrap();
        let maps =
            collect_source_maps(repo_root.path(), &build_dir, &include, &exclude, true).unwrap();

        assert_eq!(maps.len(), 1);
        assert_eq!(maps[0].file_name, "app-a1b2.js.map");
        assert_eq!(
            maps[0].map_path.as_deref(),
            Some("dashboard/dist/assets/app-a1b2.js.map")
        );
    }

    #[test]
    fn repo_relative_map_path_is_none_for_a_map_outside_the_repo_root() {
        let repo_root = tempdir().expect("repo root");
        let elsewhere = tempdir().expect("elsewhere");
        let outside = elsewhere.path().join("app.js.map");
        assert_eq!(repo_relative_map_path(repo_root.path(), &outside), None);
    }

    #[test]
    fn request_serializes_map_path_and_omits_it_when_absent() {
        let source_map = serde_json::json!({ "version": 3, "sources": [], "mappings": "" });
        let with_path = SourceMapRequest {
            git_sha: "abcdef1",
            file_name: "app.js.map",
            map_path: Some("dashboard/dist/assets/app.js.map"),
            source_map: &source_map,
        };
        let json = serde_json::to_string(&with_path).unwrap();
        assert!(json.contains(r#""mapPath":"dashboard/dist/assets/app.js.map""#));

        let without_path = SourceMapRequest {
            git_sha: "abcdef1",
            file_name: "app.js.map",
            map_path: None,
            source_map: &source_map,
        };
        let json = serde_json::to_string(&without_path).unwrap();
        assert!(!json.contains("mapPath"));
    }

    #[test]
    fn classify_http_errors_matches_spec_messages() {
        assert_eq!(
            classify_http_error(401, ""),
            "authentication failed: invalid or expired API key"
        );
        assert_eq!(
            classify_http_error(429, ""),
            "rate limited; retry with fewer concurrent uploads via --concurrency"
        );
        assert!(classify_http_error(500, "oops").starts_with("server error: 500"));
    }

    #[test]
    fn classify_http_error_preserves_malformed_response_body() {
        let message = classify_http_error(500, "<html>bad gateway</html>");
        assert!(message.contains("<html>bad gateway</html>"));
        assert!(message.contains("malformed error envelope"));
    }

    #[test]
    fn all_network_failures_are_reported_as_network_exit() {
        let candidate = candidate(10, PathBuf::from("dist/app.js.map"));
        let outcomes = [MapOutcome::failed(
            &candidate,
            FailureKind::Network,
            "network error: connection refused".to_owned(),
        )];
        let success_count = outcomes
            .iter()
            .filter(|outcome| outcome.is_success())
            .count();
        assert_eq!(success_count, 0);
        assert!(
            outcomes
                .iter()
                .filter_map(MapOutcome::failure_kind)
                .all(|kind| kind == FailureKind::Network)
        );
        assert_eq!(
            outcomes.iter().find_map(MapOutcome::failure_reason),
            Some("network error: connection refused")
        );
    }

    fn candidate(bytes: u64, path: PathBuf) -> SourceMapCandidate {
        let resolved_path = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let canonical_root = resolved_path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        SourceMapCandidate {
            rel_path: PathBuf::from("app.js.map"),
            file_name: "app.js.map".to_owned(),
            map_path: Some("app.js.map".to_owned()),
            path,
            canonical_root,
            resolved_path,
            bytes,
        }
    }

    fn dry_run_args(dir: &Path) -> UploadSourceMapsArgs {
        UploadSourceMapsArgs {
            dir: dir.to_path_buf(),
            include: "**/*.map".to_owned(),
            exclude: Vec::new(),
            repo: Some("acme/widgets".to_owned()),
            git_sha: Some("abcdef1".to_owned()),
            vercel_deployment_id: None,
            endpoint: Some("http://localhost:3000".to_owned()),
            strip_path: true,
            dry_run: true,
            concurrency: 4,
            fail_fast: false,
        }
    }

    #[test]
    fn into_exit_maps_each_variant_to_its_exit_code() {
        assert_eq!(
            UploadSourceMapsError::Validation("x".to_owned()).into_exit(),
            exit_invalid_input()
        );
        assert_eq!(
            UploadSourceMapsError::Network("x".to_owned()).into_exit(),
            ExitCode::from(NETWORK_EXIT_CODE)
        );
        let failed = MapOutcome::failed(
            &candidate(10, PathBuf::from("app.js.map")),
            FailureKind::Http,
            "server rejected".to_owned(),
        );
        assert_eq!(
            UploadSourceMapsError::Partial(vec![failed]).into_exit(),
            exit_gate_failed()
        );
    }

    #[test]
    fn run_dry_run_on_temp_build_dir_exits_zero() {
        let dir = tempdir().expect("tempdir");
        std::fs::write(dir.path().join("app.js.map"), "{}").expect("map");
        // Explicit repo + git_sha + endpoint keep the dry run env- and git-free.
        let code = run(&dry_run_args(dir.path()), dir.path());
        assert_eq!(code, ExitCode::SUCCESS);
    }

    #[test]
    fn run_reports_missing_directory_as_validation_exit_2() {
        let dir = tempdir().expect("tempdir");
        let missing = dir.path().join("does-not-exist");
        let code = run(&dry_run_args(&missing), dir.path());
        assert_eq!(code, exit_invalid_input());
    }

    #[test]
    fn run_reports_no_maps_as_validation_exit_2() {
        let dir = tempdir().expect("tempdir");
        // Directory exists but holds no .map files.
        let code = run(&dry_run_args(dir.path()), dir.path());
        assert_eq!(code, exit_invalid_input());
    }

    #[test]
    fn validate_repo_name_accepts_clean_and_rejects_unsafe() {
        assert_eq!(validate_repo_name("acme/widgets").unwrap(), "acme/widgets");
        assert!(validate_repo_name("").is_err());
        assert!(validate_repo_name("acme/../widgets").is_err());
        assert!(validate_repo_name("acme\\widgets").is_err());
        assert!(validate_repo_name(".").is_err());
    }

    #[test]
    fn resolve_repo_name_reads_package_json_repository_url() {
        let dir = tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"w","repository":{"url":"https://github.com/acme/widgets.git"}}"#,
        )
        .expect("package.json");
        assert_eq!(resolve_repo_name(None, dir.path()).unwrap(), "acme/widgets");
    }

    #[test]
    fn resolve_repo_name_reads_package_json_repository_string() {
        let dir = tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"w","repository":"git@github.com:acme/widgets.git"}"#,
        )
        .expect("package.json");

        assert_eq!(resolve_repo_name(None, dir.path()).unwrap(), "acme/widgets");
    }

    #[test]
    fn resolve_repo_name_errors_when_no_source_is_available() {
        let dir = tempdir().expect("tempdir");
        let err = resolve_repo_name(None, dir.path()).expect_err("repo should be required");

        assert!(matches!(err, UploadSourceMapsError::Validation(_)));
    }

    #[test]
    fn prepare_source_map_classifies_size_json_and_read_failures() {
        let dir = tempdir().expect("tempdir");

        // Oversize is rejected before the file is even read.
        let too_big = candidate(MAX_MAP_BYTES + 1, dir.path().join("big.js.map"));
        assert!(matches!(
            prepare_source_map(&too_big),
            MapOutcome::Failed { kind: FailureKind::Validation, ref reason, .. } if reason.contains("too large")
        ));

        // Valid JSON parses into a Ready outcome.
        let ok_path = dir.path().join("ok.js.map");
        std::fs::write(&ok_path, r#"{"version":3,"sources":[],"mappings":""}"#).expect("ok map");
        assert!(matches!(
            prepare_source_map(&candidate(40, ok_path)),
            MapOutcome::Ready(_)
        ));

        // Non-JSON content is a validation failure.
        let bad_path = dir.path().join("bad.js.map");
        std::fs::write(&bad_path, "not json at all").expect("bad map");
        assert!(matches!(
            prepare_source_map(&candidate(15, bad_path)),
            MapOutcome::Failed { kind: FailureKind::Validation, ref reason, .. } if reason.contains("not valid JSON")
        ));

        // A missing file is a read failure (also a validation failure).
        let missing = candidate(10, dir.path().join("missing.js.map"));
        assert!(matches!(
            prepare_source_map(&missing),
            MapOutcome::Failed { kind: FailureKind::Validation, ref reason, .. } if reason.contains("read failed")
        ));
    }

    #[test]
    fn display_endpoint_url_uses_override_and_trims_trailing_slash() {
        assert_eq!(
            display_endpoint_url(Some("http://localhost:3000/"), "owner/repo"),
            "http://localhost:3000/v1/coverage/owner%2Frepo/source-maps"
        );
    }

    #[test]
    fn compile_glob_set_rejects_an_invalid_pattern() {
        let err = compile_glob_set(&["a[b".to_owned()], "--include")
            .expect_err("an unterminated character class must be rejected");
        assert!(matches!(err, UploadSourceMapsError::Validation(_)));
    }

    fn prepared_map(build_dir: &Path, map_name: &str) -> serde_json::Value {
        let include = compile_glob_set(&["**/*.map".to_owned()], "--include").unwrap();
        let exclude = compile_glob_set(&[], "--exclude").unwrap();
        let maps = collect_source_maps(build_dir, build_dir, &include, &exclude, false).unwrap();
        let candidate = maps
            .iter()
            .find(|map| map.file_name == map_name)
            .expect("collected map");
        match prepare_source_map(candidate) {
            MapOutcome::Ready(prepared) => prepared.source_map,
            _ => panic!("map must be ready"),
        }
    }

    #[test]
    fn prepare_source_map_adds_line_starts_of_the_generated_file_as_last_key() {
        let build_dir = tempdir().expect("build dir");
        std::fs::write(
            build_dir.path().join("chunk.js"),
            "import{a}from'./a.js';\nconst t=`x\ny`;\nexport{t};",
        )
        .expect("chunk");
        std::fs::write(
            build_dir.path().join("chunk.js.map"),
            r#"{"version":3,"sources":["src/a.ts"],"x_fallow_line_starts":[0,1],"mappings":"AAAA"}"#,
        )
        .expect("map");

        let source_map = prepared_map(build_dir.path(), "chunk.js.map");

        let object = source_map.as_object().expect("map object");
        assert_eq!(
            object.keys().next_back().map(String::as_str),
            Some("x_fallow_line_starts")
        );
        assert_eq!(
            object["x_fallow_line_starts"],
            serde_json::json!([0, 23, 34, 38])
        );
    }

    #[test]
    fn prepare_source_map_drops_a_stale_field_without_a_generated_file() {
        let build_dir = tempdir().expect("build dir");
        std::fs::write(
            build_dir.path().join("orphan.js.map"),
            r#"{"version":3,"sources":[],"mappings":"","x_fallow_line_starts":[0,9]}"#,
        )
        .expect("map");

        let source_map = prepared_map(build_dir.path(), "orphan.js.map");

        assert!(source_map.get("x_fallow_line_starts").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn prepare_source_map_ignores_a_generated_file_that_links_outside_the_build_dir() {
        use std::os::unix::fs::symlink;

        let outside = tempdir().expect("outside dir");
        let secret = outside.path().join("secret.js");
        std::fs::write(&secret, "a\nb\nc").expect("secret");
        let build_dir = tempdir().expect("build dir");
        symlink(&secret, build_dir.path().join("app.js")).expect("script symlink");
        std::fs::write(
            build_dir.path().join("app.js.map"),
            r#"{"version":3,"sources":[],"mappings":""}"#,
        )
        .expect("map");

        let source_map = prepared_map(build_dir.path(), "app.js.map");

        assert!(source_map.get("x_fallow_line_starts").is_none());
    }

    #[test]
    fn prepare_source_map_reads_mjs_and_skips_non_scripts_and_non_utf8() {
        let build_dir = tempdir().expect("build dir");
        let empty_map = r#"{"version":3,"sources":[],"mappings":""}"#;
        std::fs::write(build_dir.path().join("worker.mjs"), "a\r\nb").expect("mjs");
        std::fs::write(build_dir.path().join("worker.mjs.map"), empty_map).expect("mjs map");
        std::fs::write(build_dir.path().join("app.css"), "a\nb").expect("css");
        std::fs::write(build_dir.path().join("app.css.map"), empty_map).expect("css map");
        std::fs::write(build_dir.path().join("latin1.js"), b"a\n\xe9").expect("latin1");
        std::fs::write(build_dir.path().join("latin1.js.map"), empty_map).expect("latin1 map");
        std::fs::create_dir(build_dir.path().join("dir.js")).expect("directory");
        std::fs::write(build_dir.path().join("dir.js.map"), empty_map).expect("dir map");

        // The carriage return stays on line 1, as in the browser offset.
        assert_eq!(
            prepared_map(build_dir.path(), "worker.mjs.map")["x_fallow_line_starts"],
            serde_json::json!([0, 3])
        );
        for map_name in ["app.css.map", "latin1.js.map", "dir.js.map"] {
            assert!(
                prepared_map(build_dir.path(), map_name)
                    .get("x_fallow_line_starts")
                    .is_none(),
                "{map_name} must not get line starts"
            );
        }
    }
}
