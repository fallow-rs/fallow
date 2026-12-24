//! Validate common run options before opening an analysis session.

use super::{AnalysisOptions, ProgrammaticError};
use fallow_output::{DiffIndex, MAX_DIFF_BYTES, RequestName, RequestOutcome};
use fallow_types::path_util::is_absolute_path_any_platform;
use std::path::{Path, PathBuf};

type ProgrammaticResult<T> = Result<T, ProgrammaticError>;

/// Inputs shared by the API context and the mutation planner.
pub struct AnalysisContext {
    /// Validated project directory.
    pub root: PathBuf,
    /// Worker pool for this analysis.
    pub pool: rayon::ThreadPool,
    /// Placed patch, if any.
    pub diff: Option<DiffIndex>,
    /// The text that `diff` came from, as read.
    pub diff_text: Option<String>,
    /// Disposition of the requested diff.
    pub diff_request: Option<RequestOutcome>,
    /// Whether this call skips cached results.
    pub no_cache: bool,
}

/// A patch and the text that it came from.
struct ReadDiff {
    index: DiffIndex,
    text: String,
}

impl AnalysisContext {
    /// The project directory.
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Run work on the analysis pool.
    pub fn install<R: Send>(&self, f: impl FnOnce() -> R + Send) -> R {
        self.pool.install(f)
    }
}

/// Validate the project, worker count and patch of one call.
///
/// # Errors
///
/// Returns an input error or a pool setup error.
pub fn resolve_context(options: &AnalysisOptions) -> ProgrammaticResult<AnalysisContext> {
    validate_analysis_option_shape(options)?;
    let root = resolve_analysis_root(options.root.as_deref())?;
    validate_analysis_config_path(options.config_path.as_deref())?;
    let threads = resolve_programmatic_threads(options.threads);
    let pool = crate::thread_pool::worker_pool_builder(threads)
        .build()
        .map_err(|err| {
            ProgrammaticError::new(format!("failed to build analysis thread pool: {err}"), 2)
                .with_code("FALLOW_THREAD_POOL_INIT_FAILED")
                .with_context("analysis.threads")
        })?;
    let (read, diff_request) = resolve_diff(options, &root)?;
    let (diff, diff_text) = read.map(|read| (read.index, read.text)).unzip();
    Ok(AnalysisContext {
        root,
        pool,
        diff,
        diff_text,
        diff_request,
        no_cache: options.no_cache,
    })
}

fn validate_analysis_option_shape(options: &AnalysisOptions) -> ProgrammaticResult<()> {
    match options.threads {
        Some(0) => {
            return Err(
                ProgrammaticError::new("`threads` must be greater than 0", 2)
                    .with_code("FALLOW_INVALID_THREADS")
                    .with_context("analysis.threads"),
            );
        }
        Some(n) if n > crate::thread_pool::MAX_THREADS => {
            return Err(ProgrammaticError::new(
                format!(
                    "`threads` must be at most {} (got {n})",
                    crate::thread_pool::MAX_THREADS
                ),
                2,
            )
            .with_code("FALLOW_INVALID_THREADS")
            .with_context("analysis.threads"));
        }
        _ => {}
    }
    if options.workspace.is_some() && options.changed_workspaces.is_some() {
        return Err(ProgrammaticError::new(
            "`workspace` and `changed_workspaces` are mutually exclusive",
            2,
        )
        .with_code("FALLOW_MUTUALLY_EXCLUSIVE_SCOPE")
        .with_context("analysis.workspace"));
    }
    Ok(())
}

/// Validate a named root or the current directory.
///
/// # Errors
///
/// Returns an error when the directory is missing or invalid.
pub fn resolve_analysis_root(root: Option<&Path>) -> ProgrammaticResult<PathBuf> {
    let given = root.is_some();
    let root = match root {
        Some(root) => root.to_path_buf(),
        None => std::env::current_dir().map_err(|err| {
            ProgrammaticError::new(
                format!("failed to resolve current working directory: {err}"),
                2,
            )
            .with_code("FALLOW_CWD_UNAVAILABLE")
            .with_context("analysis.root")
        })?,
    };
    let validated = if given {
        crate::validate::validate_root(&root)
    } else {
        crate::validate::validate_current_dir_root(&root)
    };
    validated.map_err(|err| {
        ProgrammaticError::new(err, 2)
            .with_code("FALLOW_INVALID_ROOT")
            .with_context("analysis.root")
    })
}

/// Check that a named config exists.
///
/// # Errors
///
/// Returns an input error for a missing config.
pub fn validate_analysis_config_path(config_path: Option<&Path>) -> ProgrammaticResult<()> {
    if let Some(config_path) = config_path
        && !config_path.exists()
    {
        return Err(ProgrammaticError::new(
            format!("config file does not exist: {}", config_path.display()),
            2,
        )
        .with_code("FALLOW_INVALID_CONFIG_PATH")
        .with_context("analysis.configPath"));
    }
    Ok(())
}

fn resolve_programmatic_threads(requested: Option<usize>) -> usize {
    resolve_programmatic_threads_with_host(requested, crate::resolved_run::available_threads())
}

fn resolve_programmatic_threads_with_host(
    requested: Option<usize>,
    host_parallelism: usize,
) -> usize {
    crate::thread_pool::resolve_worker_threads_with_host(requested, host_parallelism)
}

/// Resolve the call's diff from its two sources, which fail differently.
///
/// An explicit `diff_file` is the caller's own argument, so a bad file is a
/// `FALLOW_INVALID_DIFF_FILE` error. An ambient `FALLOW_DIFF_FILE` comes from
/// the environment the caller inherited, so a bad file stands down: no diff,
/// full scope, and a `not-applied` outcome with the CLI's reason token and
/// sentence. A readable patch from either source stands down when its paths
/// cannot be placed. An explicit source remains authoritative in that case.
fn resolve_diff(
    options: &AnalysisOptions,
    root: &Path,
) -> ProgrammaticResult<(Option<ReadDiff>, Option<RequestOutcome>)> {
    if let Some(path) = options.diff_file.as_deref() {
        let ReadDiff { index, text } = load_explicit_diff_file(path, root)?;
        let label = format!("diffFile {}", path.display());
        return Ok(
            match crate::diff_source::place_diff(
                index,
                root,
                &crate::diff_source::diff_base_candidates(root),
                &label,
            ) {
                Ok(index) => {
                    let request = diff_applied(label, &index);
                    (Some(ReadDiff { index, text }), Some(request))
                }
                Err(stand_down) => {
                    let (reason, message) = stand_down.into_parts();
                    let request = RequestOutcome::not_applied(
                        RequestName::DiffFilter,
                        label,
                        reason,
                        message,
                    );
                    (None, Some(request))
                }
            },
        );
    }
    let Some(path) = options.ambient_diff_file.as_deref() else {
        return Ok((None, None));
    };
    Ok(load_ambient_diff_file(path, root))
}

/// Load and place an ambient diff the way the CLI loads `$FALLOW_DIFF_FILE`,
/// with the same label, so both routes publish the same outcome object.
fn load_ambient_diff_file(path: &Path, root: &Path) -> (Option<ReadDiff>, Option<RequestOutcome>) {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let label = format!("$FALLOW_DIFF_FILE {}", abs.display());
    let placed = crate::diff_source::read_diff_file(&abs, &label).and_then(|text| {
        crate::diff_source::place_diff(
            crate::diff_source::parse_diff(&text, &label)?,
            root,
            &crate::diff_source::diff_base_candidates(root),
            &label,
        )
        .map(|index| ReadDiff { index, text })
    });
    match placed {
        Ok(diff) => {
            let request = diff_applied(label, &diff.index);
            (Some(diff), Some(request))
        }
        Err(stand_down) => {
            let (reason, message) = stand_down.into_parts();
            let request =
                RequestOutcome::not_applied(RequestName::DiffFilter, label, reason, message);
            (None, Some(request))
        }
    }
}

/// An applied diff filter, sized like the CLI's (see
/// [`DiffIndex::filter_scope_size`]).
fn diff_applied(label: String, index: &DiffIndex) -> RequestOutcome {
    RequestOutcome::applied_with_scope_size(
        RequestName::DiffFilter,
        label,
        index.filter_scope_size() as u64,
    )
}

/// Read and parse an explicit patch. The caller still places its paths.
fn load_explicit_diff_file(path: &Path, root: &Path) -> ProgrammaticResult<ReadDiff> {
    if path == Path::new("-") {
        return Err(ProgrammaticError::new(
            "`diff_file` does not support stdin; pass a file path",
            2,
        )
        .with_code("FALLOW_INVALID_DIFF_FILE")
        .with_context("analysis.diffFile"));
    }
    let abs = if is_absolute_path_any_platform(path) {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let meta = std::fs::metadata(&abs).map_err(|err| {
        ProgrammaticError::new(
            format!(
                "diff file does not exist or cannot be read: {} ({err})",
                abs.display()
            ),
            2,
        )
        .with_code("FALLOW_INVALID_DIFF_FILE")
        .with_context("analysis.diffFile")
    })?;
    if !meta.is_file() {
        return Err(ProgrammaticError::new(
            format!("diff path is not a file: {}", abs.display()),
            2,
        )
        .with_code("FALLOW_INVALID_DIFF_FILE")
        .with_context("analysis.diffFile"));
    }
    if meta.len() > MAX_DIFF_BYTES {
        return Err(ProgrammaticError::new(
            format!(
                "diff file is {} bytes, above the {MAX_DIFF_BYTES} byte limit: {}",
                meta.len(),
                abs.display()
            ),
            2,
        )
        .with_code("FALLOW_INVALID_DIFF_FILE")
        .with_context("analysis.diffFile"));
    }
    let text = std::fs::read_to_string(&abs).map_err(|err| {
        ProgrammaticError::new(
            format!("failed to read diff file {}: {err}", abs.display()),
            2,
        )
        .with_code("FALLOW_INVALID_DIFF_FILE")
        .with_context("analysis.diffFile")
    })?;
    let index = DiffIndex::from_unified_diff(&text);
    if index.is_unreadable() {
        return Err(ProgrammaticError::new(
            format!(
                "diff file is not a complete unified diff: {}",
                abs.display()
            ),
            2,
        )
        .with_code("FALLOW_INVALID_DIFF_FILE")
        .with_help("regenerate the file with plain `git diff`")
        .with_context("analysis.diffFile"));
    }
    Ok(ReadDiff { index, text })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread_pool::MAX_THREADS;

    #[test]
    fn resolve_context_rejects_zero_threads_before_allocating_pool() {
        let options = AnalysisOptions {
            threads: Some(0),
            ..AnalysisOptions::default()
        };
        let err = resolve_context(&options)
            .err()
            .expect("zero threads must be rejected");
        assert_eq!(err.code.as_deref(), Some("FALLOW_INVALID_THREADS"));
        assert_eq!(err.context.as_deref(), Some("analysis.threads"));
        assert_eq!(err.exit_code, 2);
    }

    #[test]
    fn resolve_context_rejects_threads_above_ceiling_before_allocating_pool() {
        let options = AnalysisOptions {
            threads: Some(MAX_THREADS + 1),
            ..AnalysisOptions::default()
        };
        let err = resolve_context(&options)
            .err()
            .expect("257 threads must be rejected");
        assert_eq!(err.code.as_deref(), Some("FALLOW_INVALID_THREADS"));
        assert_eq!(err.context.as_deref(), Some("analysis.threads"));
        assert_eq!(err.exit_code, 2);
        assert!(err.message.contains("256"), "{}", err.message);
        assert!(err.message.contains("257"), "{}", err.message);
    }

    #[test]
    fn default_programmatic_threads_bounds_simulated_300_core_host() {
        assert_eq!(
            resolve_programmatic_threads_with_host(None, 300),
            MAX_THREADS
        );
        assert_eq!(resolve_programmatic_threads_with_host(None, 0), 1);
        assert_eq!(resolve_programmatic_threads_with_host(None, 8), 8);
        assert_eq!(resolve_programmatic_threads_with_host(Some(4), 300), 4);
    }
}
