//! Install-time rendering of the gate script.

use std::path::Path;

use super::HOOK_SCRIPT_MARKER;

/// Template content of `.claude/hooks/fallow-gate.sh`. Contains the
/// `@@FALLOW_INSTALLER_VERSION@@` placeholder; use [`render_event_script`] to
/// obtain the install-ready bytes.
pub const FALLOW_GATE_SCRIPT: &str = include_str!("setup_hooks/fallow-gate.sh");

/// Marker substituted at install time by [`render_event_script`]. Follows the
/// autotools `@@NAME@@` convention: grep-friendly, bash-safe, unambiguously
/// "already rendered" when read in an installed script.
const INSTALLER_VERSION_PLACEHOLDER: &str = "@@FALLOW_INSTALLER_VERSION@@";

/// Render the gate script with install-time substitutions applied. Stamps the
/// fallow version that installed the hook into a header comment for
/// forensics; the enforced `FALLOW_GATE_MIN_VERSION` default stays hand-bumped
/// by maintainers when a correctness-affecting filtering fix lands, and is
/// intentionally NOT substituted here.
#[must_use]
#[cfg(test)]
pub fn rendered_gate_script() -> String {
    render_gate_script(false, None, false)
}

/// True when `script` is a gate script that fallow wrote.
pub fn is_generated_gate_script(script: &str) -> bool {
    script.contains(HOOK_SCRIPT_MARKER)
}

/// True when `script` is a gate script that fallow rendered for the user
/// scope.
pub fn is_user_scope_gate_script(script: &str) -> bool {
    script.lines().any(|line| line == "GATE_SCOPE='user'")
}

/// Marker for the install scope (`project` or `user`) in the gate script.
const GATE_SCOPE_PLACEHOLDER: &str = "@@FALLOW_GATE_SCOPE@@";
/// Marker for the absolute fallow path that a user-scope gate runs first.
const GATE_BIN_PLACEHOLDER: &str = "@@FALLOW_GATE_BIN@@";
/// Marker for the strict mode value that the install writes.
const GATE_STRICT_PLACEHOLDER: &str = "@@FALLOW_GATE_STRICT@@";
/// Header comment that records which fallow version wrote the gate.
const INSTALLER_VERSION_LINE: &str = "# Installer version: ";
/// Normalized line for a user-scope gate that records its fallow path.
const GATE_BIN_LINE: &str = "GATE_FALLOW_BIN=";
/// The line of a gate script that `--strict` wrote.
const GATE_STRICT_ON_LINE: &str = "GATE_STRICT='1'";
/// The line of a gate script that `--no-strict` or the default wrote.
const GATE_STRICT_OFF_LINE: &str = "GATE_STRICT=''";

/// True when `script` is a gate script with strict mode on.
pub fn is_strict_gate_script(script: &str) -> bool {
    script.lines().any(|line| line == GATE_STRICT_ON_LINE)
}

/// Expected install scope of a gate script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateScope {
    Project,
    User,
}

/// Normalized SHA-256 digests of untouched historical gate templates, paired
/// with their expected scope and `shell_event` flag.
const KNOWN_HISTORICAL_GATE_SHA256: &[(&str, GateScope, bool)] = &[
    // v3.59.1
    (
        "d561c3ced0d5d68ead83517aa2f08596fb6549db17a5216bfedd2b563b2ef2db",
        GateScope::Project,
        false,
    ),
    (
        "838e831eab95cf7913b998f8f1b7489a7217298d2f648500e7e9c4e3551380da",
        GateScope::User,
        false,
    ),
    // v4 (6af2602, before Grok Build)
    (
        "1df3408c573772a013c658062e188711958a5c151b5b9a86c9b2c3967698cc58",
        GateScope::Project,
        false,
    ),
    (
        "47149d975601bf0eb19d7395c5a517aff80d8ff133b4477fc2309be0a819c22d",
        GateScope::User,
        false,
    ),
    // v4 (7bdaee7, Grok Build added)
    (
        "5fdbc35f1fc0d041fdeb0ff9e0f63c28746c42f2c387f07320ff8215f437c24f",
        GateScope::Project,
        false,
    ),
    (
        "b5650358f95729b1ecf28e049f3aacff54c8290a291e3984b69b5930cdf22ba3",
        GateScope::Project,
        true,
    ),
    (
        "53677fb196554bcd8305c1dad6031fb2ccc8447178b966758690601f4533801f",
        GateScope::User,
        false,
    ),
    (
        "959792d4d35c42e3e3afa154b545cfc84473bf84ff71b61db52cc8142b623edb",
        GateScope::User,
        true,
    ),
    // v3/v4 sync (92f2751, #6958)
    (
        "930314fd1b539c562f0bd74230c03a22f5e4dacbb1d986e95b736bd925c8ac69",
        GateScope::Project,
        false,
    ),
    (
        "9d9ab3c67c81fe5589a10cb08c815f5323a6af1cb52f0b2a9284f0425c1b7450",
        GateScope::User,
        false,
    ),
    // v4 (2bd9b12, before #7124)
    (
        "a61f88832336fcd517a5ded311d494a53c5e38821f22de0fb44a34cf8f10b61c",
        GateScope::Project,
        false,
    ),
    (
        "06a14b099534ca7cd9b90de0d850022b609ed1a183a99a15648140bc0fb80842",
        GateScope::Project,
        true,
    ),
    (
        "38396a8fd32c398c30ed3c467045953d85b26f8d8288ab393db14640b9499d55",
        GateScope::User,
        false,
    ),
    (
        "6f46d99e10eb2df011d50f58a102966c0747fb92b6553144e3b12457311cd509",
        GateScope::User,
        true,
    ),
];

/// True when `script` matches the current or a known historical managed gate
/// template for `scope` and `shell_event`. Installer version, strict mode, and
/// a valid user-scope binary path may vary. Every other byte must match.
pub fn is_unmodified_gate_script(script: &str, scope: GateScope, shell_event: bool) -> bool {
    let user = scope == GateScope::User;
    let trusted = render_event_script(user, None, false, shell_event);
    if gate_matches_template(script, &trusted, user) {
        return true;
    }
    let digest = normalized_gate_sha256(script, user);
    KNOWN_HISTORICAL_GATE_SHA256
        .iter()
        .any(|&(known, known_scope, known_event)| {
            known_scope == scope && known_event == shell_event && known == digest
        })
}

fn normalized_gate_sha256(script: &str, user: bool) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;

    let mut hasher = Sha256::new();
    for (idx, line) in normalized_gate_lines(script, user).enumerate() {
        if idx > 0 {
            hasher.update(b"\n");
        }
        hasher.update(line.as_bytes());
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn gate_matches_template(installed: &str, trusted: &str, user: bool) -> bool {
    normalized_gate_lines(installed, user).eq(normalized_gate_lines(trusted, user))
}

fn is_installer_version_line(line: &str) -> bool {
    line.strip_prefix(INSTALLER_VERSION_LINE)
        .is_some_and(|version| {
            !version.is_empty()
                && version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
        })
}

/// True for the exact line that install writes for a user-scope gate:
/// `GATE_FALLOW_BIN='<path>'`, with an empty or absolute path (`/...` or
/// `X:/...`) and no quote or line end.
fn is_recorded_bin_line(line: &str) -> bool {
    let Some(value) = line
        .strip_prefix("GATE_FALLOW_BIN='")
        .and_then(|rest| rest.strip_suffix('\''))
    else {
        return false;
    };
    let bytes = value.as_bytes();
    let absolute = value.is_empty()
        || value.starts_with('/')
        || (bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":/");
    absolute && !value.contains(['\'', '\n', '\r'])
}

fn normalized_gate_lines(text: &str, user: bool) -> impl Iterator<Item = &str> {
    text.split('\n').map(move |line| {
        if is_installer_version_line(line) {
            INSTALLER_VERSION_LINE
        } else if user && is_recorded_bin_line(line) {
            GATE_BIN_LINE
        } else if line == GATE_STRICT_ON_LINE || line == GATE_STRICT_OFF_LINE {
            GATE_STRICT_OFF_LINE
        } else {
            line
        }
    })
}

/// Render the gate script for one install scope. A project-scope gate runs
/// only the launcher of its install root or the fallow on PATH. A user-scope
/// gate runs only `fallow_bin` (the fallow that installs it) or the fallow on
/// PATH. Neither runs a launcher from the tree that it audits. A `strict`
/// gate blocks a git write when it cannot run the audit.
#[must_use]
#[cfg(test)]
pub fn render_gate_script(user: bool, fallow_bin: Option<&str>, strict: bool) -> String {
    render_event_script(user, fallow_bin, strict, false)
}

pub fn render_event_script(
    user: bool,
    fallow_bin: Option<&str>,
    strict: bool,
    shell_event: bool,
) -> String {
    let bin = if user {
        fallow_bin
            .filter(|bin| is_recordable_path(bin))
            .unwrap_or("")
    } else {
        ""
    };
    FALLOW_GATE_SCRIPT
        .replace(INSTALLER_VERSION_PLACEHOLDER, env!("CARGO_PKG_VERSION"))
        .replace(
            GATE_SCOPE_PLACEHOLDER,
            if user { "user" } else { "project" },
        )
        .replace(
            "@@FALLOW_GATE_EVENT@@",
            if shell_event {
                "beforeShellExecution"
            } else {
                "PreToolUse"
            },
        )
        .replace(GATE_BIN_PLACEHOLDER, bin)
        .replace(GATE_STRICT_PLACEHOLDER, if strict { "1" } else { "" })
}

/// A path that fits in a single-quoted shell word on one line.
fn is_recordable_path(path: &str) -> bool {
    !path.is_empty() && !path.contains(['\'', '\n', '\r'])
}

/// The fallow that a user-scope gate records: the first `fallow` on `PATH`
/// that [`crate::setup_hooks::user_launcher::is_user_launcher`] accepts, as found, else the
/// running binary when it is a fallow CLI outside the project. `None` leaves
/// the gate with the `fallow` on `PATH` at run time.
pub(super) fn user_fallow_bin(root: &Path) -> Option<String> {
    let project = crate::setup_hooks::user_launcher::project_dirs(root);
    let found = crate::setup_hooks::user_launcher::find_user_launcher(
        "fallow",
        crate::setup_hooks::user_launcher::search_dirs(),
        &project,
    )
    .or_else(|| {
        let exe = std::env::current_exe().ok()?;
        (exe.file_stem()? == "fallow"
            && crate::setup_hooks::user_launcher::is_user_launcher(&exe, &project))
        .then_some(exe)
    })?;
    found
        .to_str()
        .filter(|path| is_recordable_path(path))
        .map(|path| gate_path_text(path, cfg!(windows)))
}

/// The text of a recorded path for the gate script. The gate splits a path
/// only on `/`, so on Windows each `\` becomes `/` (`C:/tools/fallow.exe`).
fn gate_path_text(path: &str, windows: bool) -> String {
    if windows {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

/// A POSIX shell word for `text`: single quotes, with an inner `'` written
/// as `'\''`.
pub(super) fn posix_single_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod gate_path_tests {
    use super::gate_path_text;

    #[test]
    fn a_windows_path_uses_forward_slashes_in_the_gate() {
        assert_eq!(
            gate_path_text("C:\\Users\\u\\.cargo\\bin\\fallow.exe", true),
            "C:/Users/u/.cargo/bin/fallow.exe"
        );
        assert_eq!(
            gate_path_text("/usr/local/bin/fallow", false),
            "/usr/local/bin/fallow"
        );
    }
}

#[cfg(all(test, unix))]
#[path = "setup_hooks_heredoc_tests.rs"]
mod heredoc_tests;
