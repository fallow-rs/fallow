//! JavaScript runtime discovery for companion and worker processes: `node`,
//! `bun`, or `deno` from `PATH`, or an explicit runtime name or path.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::{BoundedOutput, HostPaths, output_with_timeout, without_bun_node_dirs};

/// Time limit for `<runtime> --version` probes (matches the type-aware Node probe).
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);

/// The kind of a JavaScript runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeKind {
    Node,
    Bun,
    Deno,
}

impl RuntimeKind {
    /// Executable base name for this runtime kind.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Bun => "bun",
            Self::Deno => "deno",
        }
    }

    /// Infer the runtime kind from an executable file name.
    fn from_executable(path: &Path) -> Self {
        let name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if name.starts_with("bun") {
            Self::Bun
        } else if name.starts_with("deno") {
            Self::Deno
        } else {
            Self::Node
        }
    }
}

/// A discovered JavaScript runtime executable and its version line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsRuntime {
    pub kind: RuntimeKind,
    pub path: PathBuf,
    pub version: String,
}

/// The Windows file extensions that start a program.
const WINDOWS_EXECUTABLE_EXTENSIONS: [&str; 2] = ["exe", "cmd"];

fn executable_names(base: &str) -> Vec<OsString> {
    if cfg!(windows) {
        WINDOWS_EXECUTABLE_EXTENSIONS
            .iter()
            .map(|extension| OsString::from(format!("{base}.{extension}")))
            .collect()
    } else {
        vec![OsString::from(base)]
    }
}

/// Finds the first of `kinds`, in that order, in the absolute directories of
/// `search_path`.
///
/// Relative `PATH` entries are ignored so a repository file cannot shadow an
/// installed runtime. Lookups for [`RuntimeKind::Node`] also skip `bun-node-*`
/// shim directories where `node` points to Bun.
#[must_use]
pub fn find_kinds_on_path(
    search_path: &OsStr,
    kinds: &[RuntimeKind],
) -> Option<(RuntimeKind, PathBuf)> {
    kinds.iter().find_map(|&kind| {
        find_on_path(
            search_path,
            &executable_names(kind.name()),
            kind == RuntimeKind::Node,
        )
        .map(|path| (kind, path))
    })
}

/// Finds the first program of `names` in the absolute directories of
/// `search_path`, directory by directory.
fn find_on_path(search_path: &OsStr, names: &[OsString], skip_bun_node: bool) -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = std::env::split_paths(search_path)
        .filter(|directory| directory.is_absolute())
        .collect();
    let dirs = if skip_bun_node {
        without_bun_node_dirs(dirs)
    } else {
        dirs
    };
    dirs.into_iter().find_map(|directory| {
        names
            .iter()
            .map(|name| directory.join(name))
            .find(|candidate| is_program(candidate))
    })
}

/// Whether `path` is a file that can start. On Unix, as in a shell `PATH`
/// lookup, a file without an execute bit does not count.
fn is_program(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Whether `path` is a bare command name such as `node`: one component and
/// no path separator, also no trailing one. A shell looks up such a name on
/// `PATH`.
fn is_bare_name(path: &Path) -> bool {
    path.file_name() == Some(path.as_os_str())
}

/// The file names to look up on `PATH` for the bare name `name`, in order.
/// On Windows, each name also matches its `.exe` and `.cmd` files, before
/// the literal name, unless it already ends in such an extension.
fn bare_name_candidates(name: &OsStr, windows: bool) -> Vec<OsString> {
    if !windows {
        return vec![name.to_owned()];
    }
    let executable = Path::new(name).extension().is_some_and(|extension| {
        WINDOWS_EXECUTABLE_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    });
    if executable {
        return vec![name.to_owned()];
    }
    let mut names: Vec<OsString> = WINDOWS_EXECUTABLE_EXTENSIONS
        .iter()
        .map(|extension| {
            let mut candidate = name.to_owned();
            candidate.push(".");
            candidate.push(extension);
            candidate
        })
        .collect();
    names.push(name.to_owned());
    names
}

/// Runs `<runtime> --version` with a bounded timeout and returns the first
/// non-empty stdout line.
fn version_of(path: &Path) -> Result<String, String> {
    let mut command = Command::new(path);
    command.arg("--version");
    let output = match output_with_timeout(&mut command, VERSION_TIMEOUT)
        .map_err(|error| format!("cannot run {} --version: {error}", path.display()))?
    {
        BoundedOutput::Exited(output) => output,
        BoundedOutput::TimedOut(_) => {
            return Err(format!(
                "{} --version timed out after {} s",
                path.display(),
                VERSION_TIMEOUT.as_secs()
            ));
        }
    };
    if !output.status.success() {
        return Err(format!(
            "{} --version failed: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let version = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned();
    if version.is_empty() {
        return Err(format!("{} --version printed nothing", path.display()));
    }
    Ok(version)
}

/// Resolves the runtime: `explicit` when given, otherwise the first of
/// `kinds` from `PATH`. A bare explicit name such as `node` is a `PATH`
/// lookup, as in a shell. An explicit path with a separator is a file path.
/// An explicit runtime of a kind outside `kinds` is an error, because the
/// caller cannot start on it.
///
/// # Errors
///
/// Returns an error when no runtime is found, the explicit runtime has the
/// wrong kind, or the runtime does not report a version within the timeout.
pub fn discover_runtime(
    explicit: Option<&Path>,
    kinds: &[RuntimeKind],
) -> Result<JsRuntime, String> {
    let cwd = std::env::current_dir()
        .map_err(|error| format!("cannot read the working directory: {error}"))?;
    let search_path = HostPaths::from_env().search_path.unwrap_or_default();
    discover_runtime_in(explicit, kinds, &cwd, &search_path)
}

/// The names of `kinds`, as `` `node` or `bun` ``.
fn kind_names(kinds: &[RuntimeKind]) -> String {
    kinds
        .iter()
        .map(|kind| format!("`{}`", kind.name()))
        .collect::<Vec<_>>()
        .join(" or ")
}

/// Whether `path` names the plain `node` executable (`node`, `node.exe`, or `node.cmd`).
fn is_plain_node_name(path: &Path) -> bool {
    let Some(name) = path.to_str() else {
        return false;
    };
    name == "node"
        || (cfg!(windows)
            && (name.eq_ignore_ascii_case("node")
                || name.eq_ignore_ascii_case("node.exe")
                || name.eq_ignore_ascii_case("node.cmd")))
}

/// [`discover_runtime`] with a relative explicit path resolved against
/// `cwd` and a bare explicit name looked up on `search_path`. The child
/// starts in the project root, so the stored path must not depend on the
/// working directory.
fn discover_runtime_in(
    explicit: Option<&Path>,
    kinds: &[RuntimeKind],
    cwd: &Path,
    search_path: &OsStr,
) -> Result<JsRuntime, String> {
    let (kind, path) = if let Some(path) = explicit {
        if path.as_os_str().is_empty() {
            return Err(
                "the runtime value is empty; pass a name such as node or a path".to_owned(),
            );
        }
        let path = if is_bare_name(path) {
            let skip_bun_node = is_plain_node_name(path);
            find_on_path(
                search_path,
                &bare_name_candidates(path.as_os_str(), cfg!(windows)),
                skip_bun_node,
            )
            .ok_or_else(|| {
                format!(
                    "no `{}` executable on PATH; pass a path such as ./{0} for a file in the working directory",
                    path.display()
                )
            })?
        } else {
            cwd.join(path)
        };
        if !path.is_file() {
            return Err(format!("the runtime {} is not a file", path.display()));
        }
        let kind = RuntimeKind::from_executable(&path);
        if !kinds.contains(&kind) {
            return Err(format!(
                "the runtime {} is `{}`, and the runner needs {}",
                path.display(),
                kind.name(),
                kind_names(kinds)
            ));
        }
        (kind, path)
    } else {
        find_kinds_on_path(search_path, kinds)
            .ok_or_else(|| format!("no {} executable on PATH", kind_names(kinds)))?
    };
    let version = version_of(&path)?;
    Ok(JsRuntime {
        kind,
        path,
        version,
    })
}

#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests unwrap and expect to keep assertions short"
)]
#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const BOTH: &[RuntimeKind] = &[RuntimeKind::Node, RuntimeKind::Bun];
    const ALL: &[RuntimeKind] = &[RuntimeKind::Node, RuntimeKind::Bun, RuntimeKind::Deno];

    fn write_stub_executable(path: &Path, script: &str) {
        let staging = path.with_extension("tmp");
        std::fs::write(&staging, script).expect("write stub");
        let mut perms = std::fs::metadata(&staging).expect("meta").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&staging, perms).expect("chmod");
        std::fs::rename(&staging, path).expect("rename stub");
    }

    fn fake_runtime(dir: &Path, name: &str, version: &str) -> PathBuf {
        let path = dir.join(name);
        write_stub_executable(&path, &format!("#!/bin/sh\nprintf '%s\\n' '{version}'\n"));
        path
    }

    #[test]
    fn node_wins_over_bun_and_deno_in_any_path_order() {
        let first = tempfile::tempdir().expect("dir");
        let second = tempfile::tempdir().expect("dir");
        let third = tempfile::tempdir().expect("dir");
        let deno = fake_runtime(first.path(), "deno", "deno 2.9.9");
        let bun = fake_runtime(second.path(), "bun", "1.4.2");
        let node = fake_runtime(third.path(), "node", "v24.20.0");
        let search =
            std::env::join_paths([first.path(), second.path(), third.path()]).expect("join");
        assert_eq!(
            find_kinds_on_path(&search, ALL),
            Some((RuntimeKind::Node, node))
        );
        let bun_and_deno = std::env::join_paths([first.path(), second.path()]).expect("join");
        assert_eq!(
            find_kinds_on_path(&bun_and_deno, ALL),
            Some((RuntimeKind::Bun, bun))
        );
        let only_deno = std::env::join_paths([first.path()]).expect("join");
        assert_eq!(
            find_kinds_on_path(&only_deno, ALL),
            Some((RuntimeKind::Deno, deno))
        );
        let relative = std::env::join_paths(["relative/dir"]).expect("join");
        assert_eq!(find_kinds_on_path(&relative, ALL), None);
    }

    #[test]
    fn node_lookup_skips_bun_node_shim_directories() {
        let root = tempfile::tempdir().expect("dir");
        let bun_shim = root.path().join("bun-node-12345");
        let real_bin = root.path().join("real-bin");
        std::fs::create_dir(&bun_shim).expect("mkdir");
        std::fs::create_dir(&real_bin).expect("mkdir");
        fake_runtime(&bun_shim, "node", "v24.0.0-bun");
        let real_node = fake_runtime(&real_bin, "node", "v24.20.0");
        let search = std::env::join_paths([&bun_shim, &real_bin]).expect("join");
        assert_eq!(
            find_kinds_on_path(&search, &[RuntimeKind::Node]),
            Some((RuntimeKind::Node, real_node))
        );
    }

    #[test]
    fn explicit_versioned_node_name_is_not_skipped_beside_a_bun_node_shim() {
        let root = tempfile::tempdir().expect("dir");
        let dir = root.path().join("bun-node-12345");
        std::fs::create_dir(&dir).expect("mkdir");
        fake_runtime(&dir, "node", "v24.0.0-bun");
        let node24 = fake_runtime(&dir, "node24", "v24.20.0");
        let search = std::env::join_paths([&dir]).expect("join");
        let runtime = discover_runtime_in(Some(Path::new("node24")), BOTH, root.path(), &search)
            .expect("versioned node name must still resolve");
        assert_eq!(runtime.path, node24);
        assert_eq!(runtime.kind, RuntimeKind::Node);
        assert_eq!(runtime.version, "v24.20.0");
    }

    #[test]
    fn a_relative_explicit_runtime_resolves_against_the_working_directory() {
        let cwd = tempfile::tempdir().expect("dir");
        std::fs::create_dir(cwd.path().join("bin")).expect("mkdir");
        let node = fake_runtime(&cwd.path().join("bin"), "node", "v24.20.0");
        let runtime = discover_runtime_in(
            Some(Path::new("bin/node")),
            BOTH,
            cwd.path(),
            OsStr::new(""),
        )
        .expect("runtime");
        assert!(runtime.path.is_absolute(), "{}", runtime.path.display());
        assert_eq!(runtime.path, node);
        assert_eq!(runtime.version, "v24.20.0");
        let output = Command::new(&runtime.path)
            .current_dir("/")
            .output()
            .expect("the stored path starts from another directory");
        assert!(output.status.success());
    }

    #[test]
    fn a_bare_explicit_runtime_name_resolves_on_path() {
        let cwd = tempfile::tempdir().expect("dir");
        let bin = tempfile::tempdir().expect("dir");
        let node = fake_runtime(bin.path(), "node", "v24.20.0");
        let bun = fake_runtime(bin.path(), "bun", "1.4.2");
        let deno = fake_runtime(bin.path(), "deno", "deno 2.9.9");
        let search = std::env::join_paths([bin.path()]).expect("join");
        let runtime = discover_runtime_in(Some(Path::new("node")), ALL, cwd.path(), &search)
            .expect("a bare name is a PATH lookup");
        assert_eq!(runtime.path, node);
        assert_eq!(runtime.kind, RuntimeKind::Node);
        assert_eq!(
            discover_runtime_in(Some(Path::new("bun")), ALL, cwd.path(), &search)
                .expect("runtime")
                .path,
            bun
        );
        assert_eq!(
            discover_runtime_in(Some(Path::new("deno")), ALL, cwd.path(), &search)
                .expect("runtime")
                .path,
            deno
        );

        fake_runtime(cwd.path(), "node", "v0.0.0-local");
        let runtime = discover_runtime_in(Some(Path::new("node")), BOTH, cwd.path(), &search)
            .expect("runtime");
        assert_eq!(runtime.path, node);
        let local = discover_runtime_in(Some(Path::new("./node")), BOTH, cwd.path(), &search)
            .expect("a path with a separator stays relative");
        assert_eq!(local.version, "v0.0.0-local");

        let empty = std::env::join_paths([cwd.path().join("none")]).expect("join");
        let error = discover_runtime_in(Some(Path::new("node")), BOTH, cwd.path(), &empty)
            .expect_err("no node on PATH");
        assert!(error.contains("no `node` executable on PATH"), "{error}");
    }

    #[test]
    fn a_path_lookup_skips_a_file_without_the_execute_bit() {
        let plain = tempfile::tempdir().expect("dir");
        let bin = tempfile::tempdir().expect("dir");
        std::fs::write(plain.path().join("node"), "not a program\n").expect("write");
        let node = fake_runtime(bin.path(), "node", "v24.20.0");
        let search = std::env::join_paths([plain.path(), bin.path()]).expect("join");
        assert_eq!(
            find_kinds_on_path(&search, BOTH),
            Some((RuntimeKind::Node, node.clone()))
        );
        let runtime = discover_runtime_in(Some(Path::new("node")), BOTH, plain.path(), &search)
            .expect("the executable later on PATH wins");
        assert_eq!(runtime.path, node);
    }

    #[test]
    fn an_empty_explicit_runtime_is_a_clear_error() {
        let cwd = tempfile::tempdir().expect("dir");
        let error = discover_runtime_in(Some(Path::new("")), BOTH, cwd.path(), OsStr::new(""))
            .expect_err("an empty runtime is invalid");
        assert_eq!(
            error,
            "the runtime value is empty; pass a name such as node or a path"
        );
    }

    #[test]
    fn only_a_name_without_any_separator_is_bare() {
        for bare in ["node", "node24.1", "bun-canary", "deno", "~"] {
            assert!(is_bare_name(Path::new(bare)), "{bare}");
        }
        for path in [
            "node/",
            "node/.",
            "./node",
            "bin/node",
            "/usr/bin/node",
            ".",
            "..",
            "",
        ] {
            assert!(!is_bare_name(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn windows_bare_names_try_program_extensions_first() {
        let names = |name: &str| {
            bare_name_candidates(OsStr::new(name), true)
                .into_iter()
                .map(|candidate| candidate.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("node"), ["node.exe", "node.cmd", "node"]);
        assert_eq!(
            names("node24.1"),
            ["node24.1.exe", "node24.1.cmd", "node24.1"]
        );
        assert_eq!(names("node.EXE"), ["node.EXE"]);
        assert_eq!(names("bun.cmd"), ["bun.cmd"]);
        assert_eq!(
            bare_name_candidates(OsStr::new("node"), false),
            [OsString::from("node")]
        );
    }

    #[test]
    fn a_non_utf8_bare_name_keeps_its_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let name = OsStr::from_bytes(b"node\xff");
        assert_eq!(bare_name_candidates(name, false), [name.to_owned()]);
    }

    #[test]
    fn an_explicit_runtime_reports_its_kind_and_version() {
        let dir = tempfile::tempdir().expect("dir");
        let bun = fake_runtime(dir.path(), "bun-canary", "1.4.2");
        let runtime = discover_runtime(Some(&bun), ALL).expect("runtime");
        assert_eq!(runtime.kind, RuntimeKind::Bun);
        assert_eq!(runtime.version, "1.4.2");
        let deno = fake_runtime(dir.path(), "deno", "deno 2.9.9 (stable)");
        let runtime = discover_runtime(Some(&deno), ALL).expect("runtime");
        assert_eq!(runtime.kind, RuntimeKind::Deno);
        assert_eq!(runtime.version, "deno 2.9.9 (stable)");
        let node = fake_runtime(dir.path(), "node24", "v24.20.0");
        assert_eq!(
            discover_runtime(Some(&node), ALL).expect("runtime").kind,
            RuntimeKind::Node
        );
        let missing = dir.path().join("nope");
        assert!(
            discover_runtime(Some(&missing), ALL)
                .unwrap_err()
                .contains("not a file")
        );
    }

    #[test]
    fn a_runner_that_needs_one_runtime_finds_only_that_runtime() {
        let first = tempfile::tempdir().expect("dir");
        let second = tempfile::tempdir().expect("dir");
        let node = fake_runtime(first.path(), "node", "v24.20.0");
        let bun = fake_runtime(second.path(), "bun", "1.4.2");
        let search = std::env::join_paths([first.path(), second.path()]).expect("join");
        assert_eq!(
            find_kinds_on_path(&search, &[RuntimeKind::Bun]),
            Some((RuntimeKind::Bun, bun.clone()))
        );
        assert_eq!(
            find_kinds_on_path(&search, &[RuntimeKind::Node]),
            Some((RuntimeKind::Node, node.clone()))
        );
        let only_node = std::env::join_paths([first.path()]).expect("join");
        assert_eq!(find_kinds_on_path(&only_node, &[RuntimeKind::Bun]), None);

        let error = discover_runtime_in(Some(&node), &[RuntimeKind::Bun], first.path(), &search)
            .expect_err("bun test cannot start on node");
        assert!(error.contains("needs `bun`"), "{error}");
        assert_eq!(
            discover_runtime_in(Some(&bun), &[RuntimeKind::Bun], first.path(), &search)
                .expect("runtime")
                .kind,
            RuntimeKind::Bun
        );
    }
}
