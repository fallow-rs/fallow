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
/// Marker for the local-only mode value that the install writes.
const GATE_LOCAL_ONLY_PLACEHOLDER: &str = "@@FALLOW_GATE_LOCAL_ONLY@@";
/// Header comment that records which fallow version wrote the gate.
const INSTALLER_VERSION_LINE: &str = "# Installer version: ";
/// Normalized line for a user-scope gate that records its fallow path.
const GATE_BIN_LINE: &str = "GATE_FALLOW_BIN=";
/// The line of a gate script that `--strict` wrote.
const GATE_STRICT_ON_LINE: &str = "GATE_STRICT='1'";
/// The line of a gate script that `--no-strict` or the default wrote.
const GATE_STRICT_OFF_LINE: &str = "GATE_STRICT=''";
/// The line of a gate script that `--local-only` wrote.
const GATE_LOCAL_ONLY_ON_LINE: &str = "GATE_LOCAL_ONLY='1'";
/// The line of a gate script that `--no-local-only` or the default wrote.
const GATE_LOCAL_ONLY_OFF_LINE: &str = "GATE_LOCAL_ONLY=''";

/// True when `script` is a gate script with strict mode on.
pub fn is_strict_gate_script(script: &str) -> bool {
    script.lines().any(|line| line == GATE_STRICT_ON_LINE)
}

/// True when `script` is a gate script with local-only mode on.
pub fn is_local_only_gate_script(script: &str) -> bool {
    script.lines().any(|line| line == GATE_LOCAL_ONLY_ON_LINE)
}

/// Expected install scope of a gate script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateScope {
    Project,
    User,
}

/// Normalized SHA-256 digests of the untouched gate scripts of the releases
/// before v3.49.0. These releases wrote one script for both install scopes,
/// and had no gate for `shell_event`.
const KNOWN_UNSCOPED_GATE_SHA256: &[&str] = &[
    // v2.46.0 to v2.48.0
    "96c07d34dc4e86fd8b4273d1556a3d53921dbbd95f1a767355f106322ceade3d",
    // v2.48.1 to v2.93.0
    "d8f36cdcdef62b1091831b487d5761d9e4e4e6c69d41d80dd5cdaf224b01b01f",
    // v2.94.0 to v3.12.0
    "c05acb68e24fdab8732cb4dd5a5cbf1393e1de05cc4632a88d64933795816032",
    // v3.13.0 to v3.21.0
    "61ac304d7c2bbd941cd499bde19993d84297629590df2486cb78c700cdb602ab",
    // v3.22.0 to v3.31.0
    "cad0d889dc47ce6d323f43121eeb4b6896f16e9437cdb42d69171f8b4ec3e229",
    // v3.32.0
    "15ab529b17c8c2c9b1feb2aec896855de22107b213c8e7d52c39e483362c1dda",
    // v3.33.0 to v3.33.1
    "186e1e4550c93c7edf77af3116813c80b9dfe8dc075a8d90d8c33fb4fb3cfae3",
    // v3.34.0 to v3.35.0
    "923522f41197bd76f829a7b2c4adf2298d0d1b9087caf0038038a66184cd4249",
    // v3.36.0 to v3.37.0
    "7a5cb2f9889402cab6730c88dda4bd7c07c0dd3a90d2f0cac7a78c360ab28152",
    // v3.38.0 to v3.39.0
    "f294c7561680268eea0019c5482bc300fd4a2dcc0044e22ce4b4655daff52872",
    // v3.40.0 to v3.42.0
    "b778e9378535c165afaf3f1b7de8ceee4f800c88dc05fda5f93f74e94f06a42f",
    // v3.43.0 to v3.43.2
    "167952cdcc2923f2bf11b68b710172f40c9a2ef0d3205f9198569cfced225858",
    // v3.44.0
    "fd3790200e1a198277e85631a5ec8084cfe3af96239e363ed6321156fed011fb",
    // v3.45.0 to v3.48.0
    "c8d23573457b56049a4796a55784657aad3f538fee2b7cd006cf9cca833af960",
];

/// Normalized SHA-256 digests of untouched historical gate templates, paired
/// with their expected scope and `shell_event` flag.
const KNOWN_HISTORICAL_GATE_SHA256: &[(&str, GateScope, bool)] = &[
    // v3.49.0
    (
        "05f380727f9dd6bd39692fa91d1af3f9b15c1dc9fae916214c2429272ef8684e",
        GateScope::Project,
        false,
    ),
    (
        "f5934a2a6cc17023ce3d6d4f580c593160cf1e2179b567751abc43e5d593b8b7",
        GateScope::User,
        false,
    ),
    // v3.50.0 to v3.51.0
    (
        "56b653850ba048db11ec4a6211a0dd0e81b80f14a3446c7f2bbea9e86c852fdc",
        GateScope::Project,
        false,
    ),
    (
        "14639d27f6aa3b1df01c19e38d1068fa360938beeccf0facbf70748f66c9f288",
        GateScope::User,
        false,
    ),
    // v3.52.0
    (
        "00b8ec15114153883865f2481bda9e2467ce06eb017298fbdb5091520c238a47",
        GateScope::Project,
        false,
    ),
    (
        "1ed8544bc78fb6e1cc094cb8435d13c78dbc1c083175e0d2a73f7c737572181a",
        GateScope::User,
        false,
    ),
    // v3.53.0
    (
        "ac35040090c4b681acd0ce2176e164039bfa8f7ca3e54d57f9b70387d80c57e8",
        GateScope::Project,
        false,
    ),
    (
        "e24d06fd565fddaf249fd7a000c3512482d27154d0f2f61c3de94a9f4987ed0d",
        GateScope::User,
        false,
    ),
    // v3.54.0 to v3.59.1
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
    // v4.0.0 to v4.0.1
    (
        "daed0d8ea525c0e10bb56d2f55e6878bdced62b9e842810b1621326a4b7e2696",
        GateScope::Project,
        false,
    ),
    (
        "77e0b573812628ce8fbe6d562848afc10db0d66b39909734dca832770d798cf1",
        GateScope::Project,
        true,
    ),
    (
        "fb3819d31f442077f1083b50b73e03a8e38a7af279de5cb09143eba1d6f966a4",
        GateScope::User,
        false,
    ),
    (
        "fe629a1c032183df9cca18abb5cbb1dfe6f14aed0b986ecaf70b922a953b4a6c",
        GateScope::User,
        true,
    ),
    // v4.1.0
    (
        "9189659ba76c936f39086c5e82a61642e3ef331612d8b324887e8597fc263d37",
        GateScope::Project,
        false,
    ),
    (
        "4c7dc504d3427a7da7e814f5255cfda16c77a9e961ed6b07e147b85b0acd1cf5",
        GateScope::Project,
        true,
    ),
    (
        "eb8358d6d0b7ac0d91cdfdee045ad3c413f7946217e9c0c159d462387f3998f4",
        GateScope::User,
        false,
    ),
    (
        "4528054062dcba64306582419d7b29e35fa1cc9b46a1f7acd24ef23ce99f07a2",
        GateScope::User,
        true,
    ),
    // v4.2.0
    (
        "b21a6e809c494a2fd53695d9069a7dab8e7251a7a4f4c399ef565bef9c0764e0",
        GateScope::Project,
        false,
    ),
    (
        "48e075c9827d913ebd8cdecd8c3045c2d397eecd3bd463586ef63381e6d543b4",
        GateScope::Project,
        true,
    ),
    (
        "a633ee36dc54a5ea1d19e0d543acc650fa788d60fb005bf280a07dc44fb94941",
        GateScope::User,
        false,
    ),
    (
        "738504cafbe01452751097ffa201c5785c1ce383f3dfd2f1f62a61ce1b6a36ef",
        GateScope::User,
        true,
    ),
];

/// True when `script` matches the current or a known historical managed gate
/// template for `scope` and `shell_event`. Installer version, strict mode, and
/// a valid user-scope binary path may vary. Every other byte must match.
pub fn is_unmodified_gate_script(script: &str, scope: GateScope, shell_event: bool) -> bool {
    let user = scope == GateScope::User;
    let trusted = render_event_script(scope, None, false, false, shell_event);
    if gate_matches_template(script, &trusted, user) {
        return true;
    }
    let digest = normalized_gate_sha256(script, user);
    if !shell_event && KNOWN_UNSCOPED_GATE_SHA256.contains(&digest.as_str()) {
        return true;
    }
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
        } else if line == GATE_LOCAL_ONLY_ON_LINE || line == GATE_LOCAL_ONLY_OFF_LINE {
            GATE_LOCAL_ONLY_OFF_LINE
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
    let scope = if user {
        GateScope::User
    } else {
        GateScope::Project
    };
    render_event_script(scope, fallow_bin, strict, false, false)
}

#[must_use]
#[cfg(test)]
pub fn render_local_only_gate_script(strict: bool, local_only: bool) -> String {
    render_event_script(GateScope::Project, None, strict, local_only, false)
}

pub fn render_event_script(
    scope: GateScope,
    fallow_bin: Option<&str>,
    strict: bool,
    local_only: bool,
    shell_event: bool,
) -> String {
    let user = scope == GateScope::User;
    let bin = if user {
        fallow_bin
            .filter(|bin| is_recordable_path(bin))
            .unwrap_or("")
    } else {
        ""
    };
    let effective_local_only = !user && local_only;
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
        .replace(
            GATE_LOCAL_ONLY_PLACEHOLDER,
            if effective_local_only { "1" } else { "" },
        )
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
