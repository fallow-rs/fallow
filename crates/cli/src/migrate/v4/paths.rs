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
        children: &[("prune", "prune"), ("remove", "clear")],
        note: "Use `fallow config cache prune` or `fallow config cache clear`.",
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
    decision_value_option(name)
        || matches!(
            name,
            "--help"
                | "--fail-on-issues"
                | "--allow-remote-extends"
                | "--pretty"
                | "--full-tables"
                | "--quiet"
                | "--no-package-baselines"
                | "--diff-stdin"
                | "--production"
                | "--no-production"
                | "--explain"
                | "--explain-skipped"
                | "--ci"
                | "--fail-on-findings"
                | "--report-only"
                | "--fail-on-stale-baseline"
                | "--fail-on-parse-error"
                | "--include-entry-exports"
                | "--show-cascade"
                | "--type-aware"
                | "--no-type-aware"
                | "--type-aware-run-external-code"
                | "--no-cache"
                | "--performance"
        )
}

/// Only separate values of known decision options consume the next word.
/// An attached value ends its option, including in a short cluster such as `-qrdir`.
pub fn decision_value_option(name: &str) -> bool {
    if let Some(short) = name.strip_prefix('-').filter(|s| !s.starts_with('-')) {
        return matches!(short.trim_start_matches('q'), "r" | "c" | "f" | "w" | "o");
    }
    matches!(
        name,
        "--max-decisions"
            | "--root"
            | "--config"
            | "--code-config"
            | "--format"
            | "--changed-since"
            | "--base"
            | "--diff-file"
            | "--max-file-size"
            | "--baseline-mode"
            | "--parent-run"
            | "--workspace"
            | "--changed-workspaces"
            | "--group-by"
            | "--output-file"
            | "--report-path-prefix"
            | "--annotations-path-prefix"
            | "--type-aware-project"
            | "--type-aware-require"
            | "--threads"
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

/// Return the v4 prefix length and its replacement. The replacement can
/// borrow options between a command and its view flag. Use only automatic
/// rewrite rows. Manual advice such as `setup-hooks` has no inverse.
/// Prefer the longest path. For equal paths, table order selects
/// `list --workspaces` for `project workspaces`.
pub fn reverse<'a>(words: &[&'a str]) -> Option<(usize, Vec<&'a str>)> {
    let words = words.split(|word| *word == "--").next()?;
    let mut best = None;
    for row in ROWS.iter().filter(|row| row.rewrite) {
        if row.kind == PathToFlag {
            if let Some(result) = reverse_view(row, words) {
                return Some(result);
            }
            continue;
        }
        let count = row.new.split_ascii_whitespace().count();
        if words
            .get(..count)
            .is_none_or(|prefix| !prefix.iter().copied().eq(row.new.split_ascii_whitespace()))
        {
            continue;
        }
        let mut old: Vec<_> = row.old.split_ascii_whitespace().collect();
        let mut consumed = count;
        if !row.children.is_empty()
            && let Some(&next) = words.get(count)
            && !next.starts_with('-')
        {
            let &(child, _) = row.children.iter().find(|(_, new)| *new == next)?;
            old.push(child);
            consumed += 1;
        }
        if best.as_ref().is_none_or(|(length, _)| consumed > *length) {
            best = Some((consumed, old));
        }
    }
    best
}

/// The shared table has no parser. It can skip values only for options
/// in the decision report contract. The host validates unknown options.
fn reverse_view<'a>(row: &Row, words: &[&'a str]) -> Option<(usize, Vec<&'a str>)> {
    let (command, flag) = row.new.split_once(' ')?;
    let (first, args) = words.split_first()?;
    if *first != command {
        return None;
    }
    let mut options = args.iter().enumerate();
    while let Some((index, &word)) = options.next() {
        if word == flag {
            let mut old: Vec<_> = row.old.split_ascii_whitespace().collect();
            old.extend_from_slice(&args[..index]);
            return Some((index + 2, old));
        }
        if decision_value_option(word) {
            options.next();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_paths_round_trip_through_the_shared_table() {
        for row in ROWS.iter().filter(|row| row.rewrite) {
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
    fn reverse_accepts_only_shared_cache_children() {
        assert!(reverse(&["config", "cache", "status"]).is_none());
        assert_eq!(
            reverse(&["config", "cache", "clear"]),
            Some((3, vec!["audit-cache", "remove"]))
        );
        assert_eq!(
            reverse(&["config", "cache", "prune"]),
            Some((3, vec!["audit-cache", "prune"]))
        );
    }

    #[test]
    fn reverse_uses_the_hooks_command_for_both_target_positions() {
        for tail in [
            "install --target agent --dry-run",
            "install --agent claude --target agent",
        ] {
            let line = format!("setup hooks {tail}");
            let words: Vec<_> = line.split_whitespace().collect();
            let (count, mut old) = reverse(&words).unwrap();
            old.extend_from_slice(&words[count..]);
            assert_eq!(old.join(" "), format!("hooks {tail}"));
        }
    }

    #[test]
    fn reverse_finds_the_decision_flag_outside_option_values() {
        for (line, expected) in [
            (
                "audit --decisions --max-decisions 5",
                "decision-surface --max-decisions 5",
            ),
            (
                "audit --max-decisions 5 --decisions",
                "decision-surface --max-decisions 5",
            ),
            (
                "audit --format json --decisions --max-decisions 5",
                "decision-surface --format json --max-decisions 5",
            ),
            (
                "audit --root=--decisions --decisions -- list",
                "decision-surface --root=--decisions -- list",
            ),
            (
                "audit --root --decisions --decisions",
                "decision-surface --root --decisions",
            ),
        ] {
            let words: Vec<_> = line.split_whitespace().collect();
            let (count, mut old) = reverse(&words).unwrap_or_else(|| panic!("{line}"));
            old.extend_from_slice(&words[count..]);
            assert_eq!(old.join(" "), expected);
        }
        for line in [
            "audit -- --decisions",
            "audit --format --decisions",
            "audit -qr --decisions",
            "audit --root=--decisions",
            "audit --max-decisions --decisions",
        ] {
            assert!(
                reverse(&line.split_whitespace().collect::<Vec<_>>()).is_none(),
                "{line}"
            );
        }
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
