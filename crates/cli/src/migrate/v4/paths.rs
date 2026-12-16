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
        ("config", Some(name)) => {
            name == "help"
                || ROWS
                    .iter()
                    .any(|entry| entry.new.strip_prefix("config ") == Some(name))
        }
        _ => false,
    }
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
