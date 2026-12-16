//! Command paths shared by the migration and the CLI diagnostics.
use Kind::{FlagToPath, Path, PathToFlag, Removed};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Path,
    FlagToPath,
    PathToFlag,
    Removed,
}

pub struct Row {
    pub old: &'static str,
    pub new: &'static str,
    pub kind: Kind,
    pub rewrite: bool,
    pub children: &'static [(&'static str, &'static str)],
    pub note: &'static str,
}

const fn row(old: &'static str, new: &'static str, kind: Kind, rewrite: bool) -> Row {
    Row {
        old,
        new,
        kind,
        rewrite,
        children: &[],
        note: "",
    }
}

pub const ROWS: &[Row] = &[
    row("dupes", "duplication", Removed, true),
    row("check", "dead-code", Removed, true),
    row("review", "audit --brief", Removed, true),
    Row {
        note: "Or use `fallow setup agent install`. To remove hooks, use `fallow setup hooks uninstall --target agent`.",
        ..row(
            "setup-hooks",
            "setup hooks install --target agent",
            Removed,
            false,
        )
    },
    row("config-schema", "schema config", Removed, true),
    row("plugin-schema", "schema plugin", Removed, true),
    row("rule-pack-schema", "schema rule-pack", Removed, true),
    row("trace-error", "trace error", Removed, true),
    Row {
        children: &[
            ("status", "status"),
            ("prune", "prune"),
            ("remove", "clear"),
        ],
        note: "Use `fallow config cache status`, `fallow config cache prune` or `fallow config cache clear`.",
        ..row("audit-cache", "config cache", Removed, true)
    },
    row("hooks", "setup hooks", Path, true),
    row("agent", "setup agent", Path, true),
    row("ci-template", "setup ci-template", Path, true),
    row("recommend", "setup recommend", Path, true),
    row("type-aware", "setup type-aware", Path, true),
    row("plugin-check", "config plugins", Path, true),
    row("rule-pack", "config rule-pack", Path, true),
    row("baselines", "config baselines", Path, true),
    row("config", "config show", Path, true),
    row("list --boundaries", "project boundaries", FlagToPath, true),
    row("list --workspaces", "project workspaces", FlagToPath, true),
    row("list", "project info", Path, true),
    row("workspaces", "project workspaces", Path, true),
    row("suppressions", "project suppressions", Path, true),
    row("impact", "project impact", Path, true),
    row("decision-surface", "audit --decisions", PathToFlag, true),
];

pub fn lookup(name: &str) -> Option<&'static Row> {
    ROWS.iter().find(|row| row.old == name)
}

pub fn section(arg: &str) -> Option<&'static Row> {
    ROWS.iter().find(|row| {
        row.kind == FlagToPath && row.old.split_once(' ').is_some_and(|(_, flag)| flag == arg)
    })
}

pub fn info_option(arg: &str) -> bool {
    matches!(
        arg,
        "--entry-points"
            | "--files"
            | "--plugins"
            | "--entry-weight"
            | "--affected-tests"
            | "--committed-only"
    )
}

/// A list can request several views. Each view needs its own invocation.
pub fn views(row: &'static Row, args: &[&str]) -> Vec<&'static Row> {
    if row.old != "list" {
        return vec![row];
    }
    let mut views = Vec::new();
    for arg in args {
        if let Some(view) = section(arg)
            && !views.iter().any(|r: &&Row| r.old == view.old)
        {
            views.push(view);
        }
    }
    if views.is_empty() || args.iter().any(|arg| info_option(arg)) {
        views.push(row);
    }
    views
}

pub fn keep_argument(view: &Row, arg: &str) -> bool {
    match view.kind {
        FlagToPath => section(arg).is_none() && !info_option(arg),
        _ => view.old != "list" || section(arg).is_none(),
    }
}

/// Installed gate scripts keep their protocol path. A config child already
/// selects a v4 operation.
pub fn preserved(row: &Row, child: Option<&str>) -> bool {
    match (row.old, child) {
        ("hooks", Some("gate-runtime")) => true,
        ("config", Some(name)) => !name.starts_with('-'),
        _ => false,
    }
}

/// The decision report accepts only its own limit and the global options
/// of the standalone command. Both migration hosts use this set.
pub fn decision_option(name: &str) -> bool {
    if let Some(short) = name.strip_prefix('-').filter(|s| !s.starts_with('-')) {
        let flags = short.trim_start_matches('q');
        return !short.is_empty()
            && (flags.is_empty() || flags == "h" || flags.starts_with(['r', 'c', 'f', 'w', 'o']));
    }
    matches!(
        name,
        "--help"
            | "--max-decisions"
            | "--fail-on-issues"
            | "--root"
            | "--config"
            | "--allow-remote-extends"
            | "--format"
            | "--pretty"
            | "--full-tables"
            | "--quiet"
            | "--changed-since"
            | "--base"
            | "--no-package-baselines"
            | "--diff-file"
            | "--diff-stdin"
            | "--max-file-size"
            | "--baseline-mode"
            | "--parent-run"
            | "--production"
            | "--no-production"
            | "--workspace"
            | "--changed-workspaces"
            | "--group-by"
            | "--explain"
            | "--explain-skipped"
            | "--summary"
            | "--ci"
            | "--fail-on-findings"
            | "--report-only"
            | "--output-file"
            | "--report-path-prefix"
            | "--annotations-path-prefix"
            | "--fail-on-stale-baseline"
            | "--fail-on-parse-error"
            | "--include-entry-exports"
            | "--show-cascade"
            | "--type-aware"
            | "--no-type-aware"
            | "--type-aware-project"
            | "--type-aware-require"
            | "--no-cache"
            | "--threads"
            | "--performance"
    )
}

impl Row {
    pub fn child(&self, name: &str) -> Option<&'static str> {
        self.children
            .iter()
            .find_map(|&(old, new)| (old == name).then_some(new))
    }

    pub fn advice(&self, target: &str) -> String {
        format!("Use {target}. {}", self.note).trim_end().to_owned()
    }
}

/// Return the number of v4 words to replace and the equivalent v3 words.
/// Prefer the longest match. For equal paths, table order makes
/// `list --workspaces` the canonical v3 form of `project workspaces`.
#[allow(
    dead_code,
    reason = "The v3.59 parser uses this side of the shared table"
)]
pub(crate) fn reverse(words: &[&str]) -> Option<(usize, Vec<&'static str>)> {
    let words = words.split(|word| *word == "--").next()?;
    let mut best = None;
    for row in ROWS {
        let count = row.new.split_ascii_whitespace().count();
        if words
            .get(..count)
            .is_none_or(|prefix| !prefix.iter().copied().eq(row.new.split_ascii_whitespace()))
        {
            continue;
        }
        let mut old: Vec<_> = row.old.split_ascii_whitespace().collect();
        let mut consumed = count;
        if let Some(&next) = words.get(count)
            && let Some(&(child, _)) = row.children.iter().find(|(_, new)| *new == next)
        {
            old.push(child);
            consumed += 1;
        }
        if best.as_ref().is_none_or(|(length, _)| consumed > *length) {
            best = Some((consumed, old));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_paths_round_trip_through_the_shared_table() {
        for row in ROWS {
            let old = if row.old == "workspaces" {
                "list --workspaces"
            } else {
                row.old
            };
            check_path(old, row.new, None);
            for &child in row.children {
                check_path(old, row.new, Some(child));
            }
        }
        assert!(reverse(&["rule-pack-schema"]).is_none());
        assert!(reverse(&["project", "workspaces-extra"]).is_none());
        assert!(reverse(&["hooks", "gate-runtime", "probe"]).is_none());
    }

    #[test]
    fn reverse_skips_gate_runtime_and_paths_after_the_separator() {
        assert!(reverse(&["hooks", "gate-runtime"]).is_none());
        assert!(reverse(&["--", "project", "workspaces"]).is_none());
        assert!(reverse(&["project", "--", "info"]).is_none());
        assert_eq!(
            reverse(&["config", "cache", "--", "clear"]),
            Some((2, vec!["audit-cache"]))
        );
    }

    fn check_path(old: &str, new: &str, child: Option<(&str, &str)>) {
        let mut words: Vec<_> = new.split_ascii_whitespace().collect();
        let mut expected: Vec<_> = old.split_ascii_whitespace().collect();
        if let Some((before, after)) = child {
            words.push(after);
            expected.push(before);
        }
        let count = words.len();
        words.extend(["--root", "list"]);
        let (consumed, actual) = reverse(&words).unwrap();
        assert_eq!(consumed, count, "{words:?}");
        assert_eq!(actual, expected, "{words:?}");

        let path = actual[..actual.len() - usize::from(child.is_some())].join(" ");
        let forward = lookup(&path).unwrap();
        let mut result: Vec<_> = forward.new.split_ascii_whitespace().collect();
        if child.is_some() {
            result.push(forward.child(actual.last().unwrap()).unwrap());
        }
        result.extend_from_slice(&words[consumed..]);
        assert_eq!(result, words);
    }
}
