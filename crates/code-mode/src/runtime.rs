//! JavaScript runtime discovery, version floor enforcement, and command flags
//! for the code-config worker.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use fallow_process::HostPaths;
use fallow_process::js_runtime::{JsRuntime, RuntimeKind, discover_runtime};
use serde::{Deserialize, Serialize};

/// Search order across supported runtimes: first runtime meeting its floor wins.
const RUNTIME_ORDER: [RuntimeKind; 3] = [RuntimeKind::Node, RuntimeKind::Bun, RuntimeKind::Deno];

/// Minimum supported `(major, minor)` version for each runtime kind.
#[must_use]
pub const fn runtime_floor(kind: RuntimeKind) -> (u32, u32) {
    match kind {
        RuntimeKind::Node => (22, 6),
        RuntimeKind::Bun => (1, 1),
        RuntimeKind::Deno => (2, 0),
    }
}

/// Parses the leading `major.minor` pair from a `--version` line such as
/// `v24.3.0`, `1.4.2`, or `deno 2.9.9 (stable, release)`.
#[must_use]
pub fn parse_major_minor(version_line: &str) -> Option<(u32, u32)> {
    let token = version_line.split_whitespace().find(|part| {
        part.trim_start_matches('v')
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
    })?;
    let trimmed = token.trim_start_matches('v');
    let mut parts = trimmed.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor_str = parts.next()?.split(|c: char| !c.is_ascii_digit()).next()?;
    let minor = minor_str.parse::<u32>().ok()?;
    Some((major, minor))
}

/// True when `version` is at or above the floor for `kind`.
#[must_use]
pub fn meets_floor(kind: RuntimeKind, version: (u32, u32)) -> bool {
    version >= runtime_floor(kind)
}

/// Outcome of locating a runtime capable of running the code-config worker.
pub enum RuntimeLookup {
    Found {
        runtime: JsRuntime,
        parsed_version: (u32, u32),
    },
    TooOld {
        kind: RuntimeKind,
        found_version: String,
        floor: (u32, u32),
    },
    NotFound,
}

/// Finds the first runtime in `[Node, Bun, Deno]` that exists on `PATH` and
/// meets its minimum version floor.
pub fn find_supported_runtime() -> RuntimeLookup {
    let mut too_old: Option<(RuntimeKind, String, (u32, u32))> = None;

    for kind in RUNTIME_ORDER {
        let Ok(runtime) = discover_runtime(None, &[kind]) else {
            continue;
        };
        if let Some(parsed) = parse_major_minor(&runtime.version) {
            if meets_floor(kind, parsed) {
                return RuntimeLookup::Found {
                    runtime,
                    parsed_version: parsed,
                };
            }
            if too_old.is_none() {
                too_old = Some((kind, runtime.version, runtime_floor(kind)));
            }
        }
    }

    match too_old {
        Some((kind, found_version, floor)) => RuntimeLookup::TooOld {
            kind,
            found_version,
            floor,
        },
        None => RuntimeLookup::NotFound,
    }
}

#[derive(Serialize, Deserialize)]
struct CachedRuntimeProbe {
    search_path: String,
    kind: String,
    exe_path: PathBuf,
    size: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
    version: String,
    major: u32,
    minor: u32,
}

fn exe_fingerprint(path: &Path) -> Option<(u64, u64, u32)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), modified.as_secs(), modified.subsec_nanos()))
}

fn kind_from_str(name: &str) -> Option<RuntimeKind> {
    match name {
        "node" => Some(RuntimeKind::Node),
        "bun" => Some(RuntimeKind::Bun),
        "deno" => Some(RuntimeKind::Deno),
        _ => None,
    }
}

/// Like [`find_supported_runtime`], caching a successful probe in `cache_dir`
/// keyed by `PATH` and the executable's `(size, mtime)` so warm runs avoid
/// spawning an extra `<runtime> --version` subprocess.
pub fn find_supported_runtime_cached(cache_dir: Option<&Path>) -> RuntimeLookup {
    let search_path = HostPaths::from_env()
        .search_path
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let cache_file = cache_dir.map(|dir| dir.join("code-worker").join("runtime-cache.json"));

    if let Some(ref file) = cache_file
        && let Ok(text) = std::fs::read_to_string(file)
        && let Ok(entry) = serde_json::from_str::<CachedRuntimeProbe>(&text)
        && entry.search_path == search_path
        && let Some(kind) = kind_from_str(&entry.kind)
        && let Some((size, secs, nanos)) = exe_fingerprint(&entry.exe_path)
        && (size, secs, nanos) == (entry.size, entry.mtime_secs, entry.mtime_nanos)
        && meets_floor(kind, (entry.major, entry.minor))
    {
        return RuntimeLookup::Found {
            runtime: JsRuntime {
                kind,
                path: entry.exe_path,
                version: entry.version,
            },
            parsed_version: (entry.major, entry.minor),
        };
    }

    let lookup = find_supported_runtime();
    if let RuntimeLookup::Found {
        ref runtime,
        parsed_version: (major, minor),
    } = lookup
        && let Some(ref file) = cache_file
        && let Some((size, mtime_secs, mtime_nanos)) = exe_fingerprint(&runtime.path)
    {
        let entry = CachedRuntimeProbe {
            search_path,
            kind: runtime.kind.name().to_owned(),
            exe_path: runtime.path.clone(),
            size,
            mtime_secs,
            mtime_nanos,
            version: runtime.version.clone(),
            major,
            minor,
        };
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(&entry) {
            let _ = std::fs::write(file, json);
        }
    }
    lookup
}

/// Whether Node needs `--experimental-strip-types` (versions 22.6..22.18 and 23.0..23.6).
#[must_use]
pub const fn node_needs_strip_types_flag(version: (u32, u32)) -> bool {
    matches!(version, (22, 6..=17) | (23, 0..=5))
}

/// Builds the OS command to launch `worker_entry` under `runtime`.
pub fn build_worker_command(
    runtime: &JsRuntime,
    parsed_version: (u32, u32),
    worker_entry: &Path,
) -> Command {
    let mut command = Command::new(&runtime.path);
    match runtime.kind {
        RuntimeKind::Node => {
            if node_needs_strip_types_flag(parsed_version) {
                command.arg("--experimental-strip-types");
                command.arg("--disable-warning=ExperimentalWarning");
            }
            command.arg(worker_entry);
        }
        RuntimeKind::Bun => {
            command.arg("run").arg(worker_entry);
        }
        RuntimeKind::Deno => {
            command
                .arg("run")
                .arg("--allow-read")
                .arg("--allow-env")
                .arg("--allow-sys")
                .arg("--no-prompt")
                .arg(worker_entry);
        }
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_node_bun_and_deno_version_lines() {
        assert_eq!(parse_major_minor("v22.6.0"), Some((22, 6)));
        assert_eq!(parse_major_minor("v26.15.1"), Some((26, 15)));
        assert_eq!(parse_major_minor("1.4.3"), Some((1, 4)));
        assert_eq!(parse_major_minor("deno 2.9.9 (stable)"), Some((2, 9)));
        assert_eq!(parse_major_minor("22.18.0-nightly"), Some((22, 18)));
        assert_eq!(parse_major_minor("unknown"), None);
    }

    #[test]
    fn checks_runtime_floors_and_strip_types_flag() {
        assert!(!meets_floor(RuntimeKind::Node, (22, 5)));
        assert!(meets_floor(RuntimeKind::Node, (22, 6)));
        assert!(node_needs_strip_types_flag((22, 6)));
        assert!(node_needs_strip_types_flag((22, 17)));
        assert!(!node_needs_strip_types_flag((22, 18)));
        assert!(node_needs_strip_types_flag((23, 5)));
        assert!(!node_needs_strip_types_flag((23, 6)));
        assert!(!node_needs_strip_types_flag((24, 0)));

        assert!(!meets_floor(RuntimeKind::Bun, (1, 0)));
        assert!(meets_floor(RuntimeKind::Bun, (1, 1)));
        assert!(!meets_floor(RuntimeKind::Deno, (1, 46)));
        assert!(meets_floor(RuntimeKind::Deno, (2, 0)));
    }
}
