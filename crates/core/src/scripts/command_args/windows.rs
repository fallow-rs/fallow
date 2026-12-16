//! A slash switch belongs to the command that reads it (#6734). In
//! `start /B node /D`, `/B` belongs to `start` and `/D` is a path for Node.

use super::SegmentTokens;

const START_FLAGS: &[&str] = &[
    "/WAIT",
    "/MIN",
    "/MAX",
    "/LOW",
    "/NORMAL",
    "/HIGH",
    "/REALTIME",
    "/ABOVENORMAL",
    "/BELOWNORMAL",
    "/SEPARATE",
    "/SHARED",
];

const ROBOCOPY_FLAGS: &[&str] = &[
    "/MIR", "/XD", "/XF", "/MT", "/NFL", "/NDL", "/PURGE", "/MOV", "/MOVE", "/COPY", "/COPYALL",
    "/DCOPY", "/NP", "/LOG", "/LOG+", "/TEE", "/XJ", "/XO", "/XN", "/XC", "/XX", "/CREATE",
];

pub(super) enum WindowsCommand {
    Cmd,
    Child,
    Start { title_seen: bool, value_next: bool },
    Tool(&'static [&'static str]),
    Other,
}

impl WindowsCommand {
    pub(super) fn from_binary(binary: &str) -> Self {
        let name = match binary.rsplit_once('.') {
            Some((stem, ext)) if ext.eq_ignore_ascii_case("exe") => {
                stem.rsplit(['/', '\\']).next().unwrap_or(stem)
            }
            _ => binary,
        };
        if name.eq_ignore_ascii_case("cmd") {
            Self::Cmd
        } else if name.eq_ignore_ascii_case("start") {
            Self::Start {
                title_seen: false,
                value_next: false,
            }
        } else if name.eq_ignore_ascii_case("taskkill") {
            Self::Tool(&["/IM", "/PID", "/FI"])
        } else if name.eq_ignore_ascii_case("robocopy") {
            Self::Tool(ROBOCOPY_FLAGS)
        } else if name.eq_ignore_ascii_case("xcopy") {
            Self::Tool(&["/EXCLUDE"])
        } else if one_of(name, &["copy", "move", "del", "erase", "rd"]) {
            Self::Tool(&[])
        } else {
            Self::Other
        }
    }

    /// Consume switches only up to the launched program. A file tool can
    /// take switches after its file arguments too (`xcopy src dest /S`).
    pub(super) fn take_switch(&mut self, seg: &SegmentTokens<'_>, idx: usize) -> bool {
        let token = seg.tokens[idx];
        match self {
            Self::Other => return false,
            Self::Tool(flags) => return tool_switch(token, flags),
            Self::Cmd if one_of(token, &["/C", "/K"]) => {
                *self = Self::Child;
                return true;
            }
            Self::Cmd if tool_switch(token, &[]) => return true,
            Self::Start {
                title_seen,
                value_next,
            } => {
                if std::mem::take(value_next) {
                    return false;
                }
                // A quoted title leaves the switch list open. Keep a quoted
                // path eligible for file credit like any other argument.
                let word = &seg.words[idx];
                let raw = &seg.text[word.start..word.end];
                if !*title_seen && raw.starts_with('"') {
                    *title_seen = true;
                    return false;
                }
                *value_next = one_of(token, &["/D", "/NODE", "/AFFINITY", "/MACHINE"]);
                if *value_next
                    || short_switch(token)
                    || one_of(token, START_FLAGS)
                    || attached_directory(raw)
                {
                    return true;
                }
            }
            Self::Child | Self::Cmd => {}
        }
        *self = Self::from_binary(token);
        false
    }
}

fn one_of(token: &str, names: &[&str]) -> bool {
    names.iter().any(|name| token.eq_ignore_ascii_case(name))
}

fn short_switch(token: &str) -> bool {
    matches!(token.as_bytes(), [b'/', letter] if letter.is_ascii_alphabetic())
}

fn tool_switch(token: &str, flags: &[&str]) -> bool {
    let name = token.split_once(':').map_or(token, |(name, _)| name);
    short_switch(name) || one_of(name, flags)
}

/// Require a relative or drive prefix after `/D` so `/Data/app.js` stays a path.
fn attached_directory(token: &str) -> bool {
    let Some(dir) = token
        .strip_prefix("/D")
        .or_else(|| token.strip_prefix("/d"))
    else {
        return false;
    };
    dir.starts_with("./")
        || dir.starts_with("../")
        || dir.starts_with(".\\")
        || dir.starts_with("..\\")
        || matches!(dir.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic())
}
