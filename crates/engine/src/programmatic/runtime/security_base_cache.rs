//! The on-disk cache of the base-side snapshot of `fallow security`.
//!
//! The cache lives in `.fallow/cache/security-base-v<N>/`. A save checks the
//! path for a symlink that leaves the cache base before any write, so a cloned
//! repository cannot redirect the write outside the project.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use fallow_io::path_guard::CacheTarget;
use fallow_types::audit_cache::InstalledContextRecord;
use xxhash_rust::xxh3::xxh3_64;

use super::{
    PreparedSecurity, ProgrammaticError, SECURITY_BASE_SNAPSHOT_CACHE_VERSION, SecurityKeySnapshot,
    input_error,
};

const MAX_SECURITY_BASE_SNAPSHOT_CACHE_SIZE: u64 = 8 * 1024 * 1024;

struct SecurityBaseSnapshotCacheKey {
    hash: u64,
    base_sha: String,
}

/// The base snapshot from the cache, or the result of `compute`, which the
/// cache then keeps with the installed files that the run read.
pub fn cached_or_computed_base(
    opts: &PreparedSecurity<'_>,
    config: &fallow_config::ResolvedConfig,
    base_sha: &str,
    compute: impl FnOnce() -> Result<SecurityKeySnapshot, ProgrammaticError>,
) -> Result<SecurityKeySnapshot, ProgrammaticError> {
    let Some(key) = security_base_snapshot_cache_key(opts, config, base_sha)? else {
        return compute();
    };
    if let Some(snapshot) = load_cached_security_base_snapshot(config, &key) {
        return Ok(snapshot);
    }
    let recording = crate::installed_reads::InstalledReadRecording::start();
    let snapshot = compute()?;
    if let Some(installed) = crate::installed_reads::recording_context_record(&recording) {
        save_cached_security_base_snapshot(config, &key, &snapshot, installed);
    }
    Ok(snapshot)
}

/// The cache key of the base run. `None` when the run uses no cache, or when
/// the fingerprint does not cover each file that the base view shares with the
/// checkout.
fn security_base_snapshot_cache_key(
    opts: &PreparedSecurity<'_>,
    config: &fallow_config::ResolvedConfig,
    base_sha: &str,
) -> Result<Option<SecurityBaseSnapshotCacheKey>, ProgrammaticError> {
    if config.no_cache() {
        return Ok(None);
    }
    let materialized_context = crate::repo_refs::audit_materialized_context_fingerprint(
        opts.root(),
        &config.workspace_patterns,
    );
    if materialized_context
        .ignored_outputs
        .iter()
        .any(|package| package.incomplete)
    {
        return Ok(None);
    }
    let payload = serde_json::json!({
        "cache_version": SECURITY_BASE_SNAPSHOT_CACHE_VERSION,
        "cli_version": env!("CARGO_PKG_VERSION"),
        "base_sha": base_sha,
        "materialized_context": materialized_context,
        "config_hash": format!("{:016x}", config.cache_config_hash),
        "detection_config_digest": config.detection_config_digest,
        "security_rules": config.rules.security,
        "selected_rules": format!("{:?}", opts.options.selection.selected()),
        "workspace": opts.options.analysis.workspace,
        "changed_workspaces": opts.options.analysis.changed_workspaces,
    });
    let bytes = serde_json::to_vec(&payload)
        .map_err(|err| input_error(format!("failed to build security gate cache key: {err}")))?;
    Ok(Some(SecurityBaseSnapshotCacheKey {
        hash: xxh3_64(&bytes),
        base_sha: base_sha.to_owned(),
    }))
}

#[derive(bitcode::Encode, bitcode::Decode)]
struct CachedSecurityKeySnapshot {
    version: u32,
    cli_version: String,
    key_hash: u64,
    base_sha: String,
    reachable: Vec<String>,
    /// The installed files that the base run used. The snapshot is valid only
    /// while each record holds.
    installed: InstalledContextRecord,
}

fn security_base_snapshot_cache_dir(config: &fallow_config::ResolvedConfig) -> PathBuf {
    config.cache_dir.join("cache").join(format!(
        "security-base-v{SECURITY_BASE_SNAPSHOT_CACHE_VERSION}"
    ))
}

fn snapshot_file_name(key: &SecurityBaseSnapshotCacheKey) -> String {
    format!("{:016x}.bin", key.hash)
}

fn security_base_snapshot_cache_file(
    config: &fallow_config::ResolvedConfig,
    key: &SecurityBaseSnapshotCacheKey,
) -> PathBuf {
    security_base_snapshot_cache_dir(config).join(snapshot_file_name(key))
}

/// Refuse a symlink that leaves the cache base on the way to `file`, then
/// create the directory of `target` with its `.gitignore`.
fn ensure_security_base_snapshot_cache_dir(
    target: CacheTarget<'_>,
    file: &Path,
) -> std::io::Result<()> {
    target.check(file)?;
    target.write_gitignore()
}

fn load_cached_security_base_snapshot(
    config: &fallow_config::ResolvedConfig,
    key: &SecurityBaseSnapshotCacheKey,
) -> Option<SecurityKeySnapshot> {
    if config.no_cache() {
        return None;
    }
    let dir = security_base_snapshot_cache_dir(config);
    let data = config
        .cache_target()
        .with_dir(&dir)
        .read_file(
            &snapshot_file_name(key),
            MAX_SECURITY_BASE_SNAPSHOT_CACHE_SIZE,
        )
        .ok()?;
    let cached: CachedSecurityKeySnapshot = bitcode::decode(&data).ok()?;
    if cached.version != SECURITY_BASE_SNAPSHOT_CACHE_VERSION
        || cached.cli_version != env!("CARGO_PKG_VERSION")
        || cached.key_hash != key.hash
        || cached.base_sha != key.base_sha
        || !crate::installed_reads::installed_context_is_current(&cached.installed)
    {
        return None;
    }
    Some(SecurityKeySnapshot {
        reachable: cached.reachable.into_iter().collect(),
    })
}

fn save_cached_security_base_snapshot(
    config: &fallow_config::ResolvedConfig,
    key: &SecurityBaseSnapshotCacheKey,
    snapshot: &SecurityKeySnapshot,
    installed: InstalledContextRecord,
) {
    if config.no_cache() {
        return;
    }
    let dir = security_base_snapshot_cache_dir(config);
    let file = security_base_snapshot_cache_file(config, key);
    let target = config.cache_target().with_dir(&dir);
    if let Err(error) = ensure_security_base_snapshot_cache_dir(target, &file) {
        tracing::debug!("Skipped the security base snapshot cache save: {error}");
        return;
    }
    let mut reachable = snapshot.reachable.iter().cloned().collect::<Vec<_>>();
    reachable.sort_unstable();
    let data = bitcode::encode(&CachedSecurityKeySnapshot {
        version: SECURITY_BASE_SNAPSHOT_CACHE_VERSION,
        cli_version: env!("CARGO_PKG_VERSION").to_owned(),
        key_hash: key.hash,
        base_sha: key.base_sha.clone(),
        reachable,
        installed,
    });
    let Ok(mut tmp) = tempfile::NamedTempFile::new_in(&dir) else {
        return;
    };
    if tmp.write_all(&data).is_err() {
        return;
    }
    let _ = tmp.persist(file);
}

#[cfg(all(test, unix, not(miri)))]
mod tests {
    use super::*;

    #[test]
    fn a_v3_snapshot_is_a_miss_then_the_rebuilt_cache_hits() {
        let dir = tempfile::tempdir().unwrap();
        let config = fallow_config::FallowConfig::default().resolve(
            dir.path().to_owned(),
            fallow_config::OutputFormat::Human,
            1,
            false,
            true,
            None,
        );
        let key = SecurityBaseSnapshotCacheKey {
            hash: 1,
            base_sha: "abc".to_owned(),
        };
        let file = security_base_snapshot_cache_file(&config, &key);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let old = (
            2u8,
            env!("CARGO_PKG_VERSION"),
            key.hash,
            key.base_sha.as_str(),
            vec!["old.ts"],
        );
        std::fs::write(&file, bitcode::encode(&old)).unwrap();
        assert!(load_cached_security_base_snapshot(&config, &key).is_none());
        let stale = CachedSecurityKeySnapshot {
            version: 2,
            cli_version: env!("CARGO_PKG_VERSION").to_owned(),
            key_hash: key.hash,
            base_sha: key.base_sha.clone(),
            reachable: vec!["old.ts".to_owned()],
            installed: InstalledContextRecord::default(),
        };
        std::fs::write(file, bitcode::encode(&stale)).unwrap();
        assert!(load_cached_security_base_snapshot(&config, &key).is_none());
        let snapshot = SecurityKeySnapshot {
            reachable: std::iter::once("new.ts".to_owned()).collect(),
        };
        save_cached_security_base_snapshot(
            &config,
            &key,
            &snapshot,
            InstalledContextRecord::default(),
        );
        assert_eq!(
            load_cached_security_base_snapshot(&config, &key)
                .unwrap()
                .reachable,
            snapshot.reachable
        );
    }

    #[test]
    fn a_linked_cache_dir_gets_no_snapshot() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).expect("root");
        std::fs::create_dir_all(&outside).expect("outside");
        std::os::unix::fs::symlink(&outside, root.join(".fallow")).expect("link");
        let config = fallow_config::FallowConfig::default().resolve(
            root,
            fallow_config::OutputFormat::Human,
            1,
            false,
            true,
            None,
        );
        let key = SecurityBaseSnapshotCacheKey {
            hash: 1,
            base_sha: "abc".to_owned(),
        };
        let snapshot = SecurityKeySnapshot {
            reachable: std::iter::once("src/a.ts".to_owned()).collect(),
        };
        save_cached_security_base_snapshot(
            &config,
            &key,
            &snapshot,
            InstalledContextRecord::default(),
        );
        assert_eq!(std::fs::read_dir(&outside).expect("outside").count(), 0);
    }

    #[test]
    fn a_snapshot_link_out_of_the_cache_dir_is_not_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let resolve = |root: PathBuf| {
            fallow_config::FallowConfig::default().resolve(
                root,
                fallow_config::OutputFormat::Human,
                1,
                false,
                true,
                None,
            )
        };
        let root = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).expect("root");
        std::fs::create_dir_all(&outside).expect("outside");
        let key = SecurityBaseSnapshotCacheKey {
            hash: 1,
            base_sha: "abc".to_owned(),
        };
        let snapshot = SecurityKeySnapshot {
            reachable: std::iter::once("src/a.ts".to_owned()).collect(),
        };
        let outside_config = resolve(outside);
        save_cached_security_base_snapshot(
            &outside_config,
            &key,
            &snapshot,
            InstalledContextRecord::default(),
        );
        assert!(load_cached_security_base_snapshot(&outside_config, &key).is_some());

        let config = resolve(root);
        std::fs::create_dir_all(security_base_snapshot_cache_dir(&config)).expect("cache dir");
        std::os::unix::fs::symlink(
            security_base_snapshot_cache_file(&outside_config, &key),
            security_base_snapshot_cache_file(&config, &key),
        )
        .expect("link");
        assert!(load_cached_security_base_snapshot(&config, &key).is_none());
    }
}
