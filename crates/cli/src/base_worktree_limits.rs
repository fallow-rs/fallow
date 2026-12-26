//! Resolution of the age threshold and the size cap of the reusable audit
//! base-snapshot caches.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::SECONDS_PER_DAY;
use super::size_cap::{
    AUDIT_CACHE_MAX_SIZE_ENV, DEFAULT_AUDIT_CACHE_MAX_SIZE_MB, ResolvedCacheMaxSize,
};

/// Default GC threshold for persistent reusable base-snapshot caches.
const DEFAULT_AUDIT_CACHE_MAX_AGE_DAYS: u32 = 30;

/// Env var that overrides `audit.cacheMaxAgeDays` from the config.
const AUDIT_CACHE_MAX_AGE_ENV: &str = "FALLOW_AUDIT_CACHE_MAX_AGE_DAYS";

pub use fallow_output::AuditCacheLimitSource as CacheLimitSource;

/// Effective GC threshold plus the precedence level that supplied it.
/// `max_age` is `None` when the winning value is `0` (age-based GC disabled).
#[derive(Debug, Clone, Copy)]
pub struct ResolvedCacheMaxAge {
    pub max_age: Option<Duration>,
    pub days: u32,
    pub source: CacheLimitSource,
}

/// Resolve the GC threshold for persistent reusable caches.
///
/// Precedence: `FALLOW_AUDIT_CACHE_MAX_AGE_DAYS` env var > `audit.cacheMaxAgeDays`
/// config field > 30-day default. `0` from either source disables the sweep
/// entirely (returns `None`). Invalid env values (non-integer) warn and fall
/// back to config / default; audits do not fail on a typo in a runner env var.
pub fn resolve_cache_max_age_with_options(
    root: &Path,
    config_path: Option<&PathBuf>,
    allow_remote_extends: bool,
) -> Option<Duration> {
    resolve_cache_limits(
        root,
        config_path,
        allow_remote_extends,
        CacheLimitFlags::default(),
    )
    .age
    .max_age
}

#[cfg(test)]
/// [`resolve_cache_max_age_with_options`] with an optional per-invocation
/// override (`fallow config cache prune --max-age-days`) that wins over every
/// other level, and the winning source reported for display.
pub fn resolve_cache_max_age_with_source(
    root: &Path,
    config_path: Option<&PathBuf>,
    allow_remote_extends: bool,
    flag_days: Option<u32>,
) -> ResolvedCacheMaxAge {
    resolve_cache_limits(
        root,
        config_path,
        allow_remote_extends,
        CacheLimitFlags {
            max_age_days: flag_days,
            max_size_mb: None,
        },
    )
    .age
}

/// Per-invocation overrides of the cache limits (`fallow config cache prune
/// --max-age-days` and `--max-size-mb`). Each one wins over every other level.
#[derive(Debug, Clone, Copy, Default)]
pub struct CacheLimitFlags {
    pub max_age_days: Option<u32>,
    pub max_size_mb: Option<u32>,
}

/// Both cache limits, resolved with one config load.
#[derive(Debug, Clone, Copy)]
pub struct ResolvedCacheLimits {
    pub age: ResolvedCacheMaxAge,
    pub size: ResolvedCacheMaxSize,
}

/// Resolve the age threshold and the size cap of the reusable caches.
///
/// Each limit has the precedence flag > env var > `audit` config key >
/// built-in default. The config file loads at most one time, and only when a
/// limit has no flag or env value.
pub fn resolve_cache_limits(
    root: &Path,
    config_path: Option<&PathBuf>,
    allow_remote_extends: bool,
    flags: CacheLimitFlags,
) -> ResolvedCacheLimits {
    resolve_cache_limits_with_env(root, config_path, allow_remote_extends, flags, |name| {
        std::env::var(name).ok()
    })
}

pub(super) fn resolve_cache_limits_with_env(
    root: &Path,
    config_path: Option<&PathBuf>,
    allow_remote_extends: bool,
    flags: CacheLimitFlags,
    env_var: impl Fn(&str) -> Option<String>,
) -> ResolvedCacheLimits {
    let config = std::cell::OnceCell::new();
    let audit_config =
        || config.get_or_init(|| load_audit_config(root, config_path, allow_remote_extends));
    let (days, age_source) = resolve_cache_limit(
        flags.max_age_days,
        AUDIT_CACHE_MAX_AGE_ENV,
        &env_var,
        || audit_config().as_ref().and_then(|c| c.cache_max_age_days),
        DEFAULT_AUDIT_CACHE_MAX_AGE_DAYS,
    );
    let (mb, size_source) = resolve_cache_limit(
        flags.max_size_mb,
        AUDIT_CACHE_MAX_SIZE_ENV,
        &env_var,
        || audit_config().as_ref().and_then(|c| c.cache_max_size_mb),
        DEFAULT_AUDIT_CACHE_MAX_SIZE_MB,
    );
    ResolvedCacheLimits {
        age: ResolvedCacheMaxAge {
            max_age: days_to_duration(days),
            days,
            source: age_source,
        },
        size: ResolvedCacheMaxSize::from_mb(mb, size_source),
    }
}

/// Pick the first value in the order flag, env var, config, default. An env
/// value that is not a `u32` warns and falls through: an audit does not fail
/// on a typo in a runner env var.
fn resolve_cache_limit(
    flag: Option<u32>,
    env_name: &str,
    env_var: &impl Fn(&str) -> Option<String>,
    config_value: impl FnOnce() -> Option<u32>,
    default: u32,
) -> (u32, CacheLimitSource) {
    if let Some(value) = flag {
        return (value, CacheLimitSource::Flag);
    }
    if let Some(raw) = env_var(env_name) {
        if let Ok(value) = raw.trim().parse::<u32>() {
            return (value, CacheLimitSource::Env);
        }
        tracing::warn!(
            value = %raw,
            "{env_name} is not a valid u32; falling back to config/default",
        );
    }
    if let Some(value) = config_value() {
        return (value, CacheLimitSource::Config);
    }
    (default, CacheLimitSource::Default)
}

pub fn days_to_duration(days: u32) -> Option<Duration> {
    if days == 0 {
        return None;
    }
    Some(Duration::from_secs(u64::from(days) * SECONDS_PER_DAY))
}

/// Load `AuditConfig` from `opts.config_path` (or auto-discover from
/// `opts.root`) for GC-threshold resolution only. Errors silently fall
/// back to `None`; the caller defaults to a 30-day window.
fn load_audit_config(
    root: &Path,
    config_path: Option<&PathBuf>,
    allow_remote_extends: bool,
) -> Option<fallow_config::AuditConfig> {
    let env = fallow_config::EnvSnapshot::capture();
    let code_trust = crate::run_inputs::resolved_cli_code_config_trust(None, &env);
    let options = fallow_engine::project_config::ConfigFileOptions::new(
        allow_remote_extends,
        code_trust,
        &env,
    );
    crate::runtime_support::loaded_config(root, config_path.map(PathBuf::as_path), options)
        .map(|config| config.audit)
}

/// Resolve both cache limits from the config of `root` and reclaim the
/// reusable caches that `fallow audit` no longer needs.
pub fn sweep_reusable_caches_for_audit(
    root: &Path,
    config_path: Option<&PathBuf>,
    allow_remote_extends: bool,
    quiet: bool,
) {
    let limits = resolve_cache_limits(
        root,
        config_path,
        allow_remote_extends,
        CacheLimitFlags::default(),
    );
    super::sweep_old_reusable_caches(root, limits.age.max_age, limits.size.max_bytes, quiet);
}
