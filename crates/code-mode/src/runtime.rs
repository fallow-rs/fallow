//! JavaScript runtime discovery, version floor enforcement, and command flags
//! for the code-config worker.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use fallow_process::js_runtime::{JsRuntime, RuntimeKind, find_kinds_on_path};
use fallow_process::{BoundedOutput, HostPaths, output_with_timeout};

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

fn probe_version(command: &mut Command) -> Option<String> {
    let output = output_with_timeout(command.arg("--version"), Duration::from_secs(20)).ok()?;
    let BoundedOutput::Exited(output) = output else {
        return None;
    };
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// A version manager can select a runtime by directory or environment.
/// Probe each executable under the same conditions as the worker.
pub fn find_supported_runtime(configure: impl Fn(&mut Command)) -> RuntimeLookup {
    let mut too_old: Option<(RuntimeKind, String, (u32, u32))> = None;
    let search_path = HostPaths::from_env().search_path.unwrap_or_default();

    for kind in RUNTIME_ORDER {
        let Some((_, path)) = find_kinds_on_path(&search_path, &[kind]) else {
            continue;
        };
        let mut command = Command::new(&path);
        configure(&mut command);
        let Some(version) = probe_version(&mut command) else {
            continue;
        };
        if let Some(parsed) = parse_major_minor(&version) {
            if meets_floor(kind, parsed) {
                return RuntimeLookup::Found {
                    runtime: JsRuntime {
                        kind,
                        path,
                        version,
                    },
                    parsed_version: parsed,
                };
            }
            if too_old.is_none() {
                too_old = Some((kind, version, runtime_floor(kind)));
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
    fn worker_arguments_match_each_runtime() {
        let cases: &[(RuntimeKind, (u32, u32), &[&str])] = &[
            (
                RuntimeKind::Node,
                (22, 6),
                &[
                    "--experimental-strip-types",
                    "--disable-warning=ExperimentalWarning",
                    "worker.mjs",
                ],
            ),
            (RuntimeKind::Node, (22, 18), &["worker.mjs"]),
            (RuntimeKind::Bun, (1, 1), &["run", "worker.mjs"]),
            (
                RuntimeKind::Deno,
                (2, 0),
                &[
                    "run",
                    "--allow-read",
                    "--allow-env",
                    "--allow-sys",
                    "--no-prompt",
                    "worker.mjs",
                ],
            ),
        ];
        for &(kind, version, expected) in cases {
            let runtime = JsRuntime {
                kind,
                path: kind.name().into(),
                version: format!("{}.{}", version.0, version.1),
            };
            let command = build_worker_command(&runtime, version, Path::new("worker.mjs"));
            assert_eq!(command.get_program(), kind.name());
            assert_eq!(command.get_args().collect::<Vec<_>>(), expected, "{kind:?}");
        }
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
