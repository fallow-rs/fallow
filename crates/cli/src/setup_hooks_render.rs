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

/// True when `script` matches the managed gate template for its scope and event.
/// Installer version, strict mode, and a valid user-scope binary path may vary.
/// Every other byte must match, including LF line endings.
pub fn is_unmodified_gate_script(script: &str, shell_event: bool) -> bool {
    let user = is_user_scope_gate_script(script);
    let trusted = render_event_script(user, None, false, shell_event);
    gate_matches_template(script, &trusted, user)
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
