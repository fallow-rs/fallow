//! Dependency deltas for the decision surface: what a changed `package.json`
//! adds or moves across a major version, read from the base and head manifest
//! text, projected onto [`DependencyAnchor`]s. Pure over its inputs; the CLI
//! reads base text through git and the typed runtime through the base
//! worktree, and both hand the pairs to [`dependency_anchors_from_manifests`]
//! so the two routes cannot drift.
//!
//! Firing precision mirrors the public-API rule R1: a manifest yields at most
//! one "added" candidate set and one "major bump" candidate set, never one
//! decision per package. Minor and patch bumps are not candidates; a range
//! that does not start with a numeric version (a workspace, catalog, file,
//! git, or tag specifier) is skipped rather than guessed at.

use std::path::Path;

use crate::module_graph::{PackageImporters, relative_key_path};
use fallow_config::WorkspaceInfo;
use fallow_output::ReviewDeltas;
use fallow_types::discover::FileId;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use crate::programmatic::decision_surface::{
    DependencyAnchor, DependencyChangeKind, DependencyEntry, dependency_delta_key,
};

/// The `package.json` sections a dependency entry can live in, in the
/// precedence order a duplicate name resolves to.
const DEPENDENCY_SECTIONS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
];

/// One dependency entry that changed between base and head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyChange {
    /// The package name.
    pub name: String,
    /// The manifest section the entry lives in at head.
    pub section: String,
    /// The base range, `None` when the entry is new.
    pub from: Option<String>,
    /// The head range.
    pub to: String,
    /// 1-based line of the entry in the head manifest, `0` when not found.
    pub line: u32,
}

/// The dependency changes in one manifest, split by candidate kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManifestDependencyDeltas {
    /// Third-party entries absent at base.
    pub added: Vec<DependencyChange>,
    /// Internal workspace entries (`workspace:` protocol or a discovered
    /// workspace package name) absent at base.
    pub workspace_added: Vec<DependencyChange>,
    /// Entries whose range moved across a major version (or a `0.x` minor).
    pub major_bumped: Vec<DependencyChange>,
}

/// A changed manifest with its base and head text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestPair {
    /// Root-relative, forward-slashed path of the manifest.
    pub manifest: String,
    /// The base text; `None` when the manifest did not exist at base.
    pub base: Option<String>,
    /// The head text.
    pub head: String,
}

/// Whether `rel_path` is a `package.json` manifest fallow should diff.
#[must_use]
pub fn is_manifest_path(rel_path: &str) -> bool {
    let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    name == "package.json" && !rel_path.contains("node_modules/")
}

/// Whether a dependency entry refers to an internal workspace package rather
/// than a third-party registry package. Matches the `workspace:` protocol
/// (pnpm, yarn, bun) and any package name present in `workspace_names`.
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet for workspace name lookups"
)]
pub fn is_workspace_dependency(
    name: &str,
    range: &str,
    workspace_names: Option<&FxHashSet<String>>,
) -> bool {
    range.trim().starts_with("workspace:")
        || workspace_names.is_some_and(|names| names.contains(name))
}

/// The discovered workspaces of a project, keyed for manifest delta
/// classification.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceLookup {
    names: FxHashSet<String>,
    manifests: FxHashMap<String, String>,
}

impl WorkspaceLookup {
    /// Index `workspaces` by package name and by root-relative manifest path.
    /// The repository root manifest is not a workspace package.
    #[must_use]
    pub fn new(workspaces: &[WorkspaceInfo], root: &Path) -> Self {
        let mut lookup = Self::default();
        for ws in workspaces.iter().filter(|ws| !ws.name.is_empty()) {
            lookup.names.insert(ws.name.clone());
            let rel = relative_key_path(&ws.root.join("package.json"), root);
            if rel != "package.json" {
                lookup.manifests.insert(rel, ws.name.clone());
            }
        }
        lookup
    }

    /// The workspace names that classify the entries of `manifest`. Only the
    /// root manifest and workspace manifests get them: a package outside the
    /// workspace list that depends on a workspace name is not an internal
    /// edge.
    #[must_use]
    pub fn names_for(&self, manifest: &str) -> Option<&FxHashSet<String>> {
        (manifest == "package.json" || self.manifests.contains_key(manifest)).then_some(&self.names)
    }

    fn package_name(&self, manifest: &str) -> Option<&String> {
        self.manifests.get(manifest)
    }
}

/// Diff the dependency sections of a manifest between `base` and `head` text.
/// Malformed JSON on either side reads as empty: an unreadable base makes every
/// head entry new, an unreadable head yields nothing.
#[must_use]
pub fn manifest_dependency_deltas(base: &str, head: &str) -> ManifestDependencyDeltas {
    manifest_dependency_deltas_with_workspaces(base, head, None)
}

/// Diff the dependency sections of a manifest between `base` and `head` text,
/// separating internal workspace dependencies (`workspace:` protocol or a name
/// in `workspace_names`) from third-party npm dependencies.
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet for workspace name lookups"
)]
pub fn manifest_dependency_deltas_with_workspaces(
    base: &str,
    head: &str,
    workspace_names: Option<&FxHashSet<String>>,
) -> ManifestDependencyDeltas {
    let base_entries = dependency_entries(base);
    let head_entries = dependency_entries(head);
    if head_entries.is_empty() {
        return ManifestDependencyDeltas::default();
    }

    let mut deltas = ManifestDependencyDeltas::default();
    let mut names: Vec<&String> = head_entries.keys().collect();
    names.sort();
    for name in names {
        let (section, to) = &head_entries[name];
        let line = entry_line(head, section, name);
        let change = |from: Option<String>| DependencyChange {
            name: name.clone(),
            section: section.clone(),
            from,
            to: to.clone(),
            line,
        };
        match base_entries.get(name) {
            None if is_workspace_dependency(name, to, workspace_names) => {
                deltas.workspace_added.push(change(None));
            }
            None => deltas.added.push(change(None)),
            Some((_, from))
                if is_workspace_dependency(name, to, workspace_names)
                    && !is_workspace_dependency(name, from, workspace_names) =>
            {
                deltas.workspace_added.push(change(Some(from.clone())));
            }
            Some((_, from)) if is_major_bump(from, to) => {
                deltas.major_bumped.push(change(Some(from.clone())));
            }
            Some(_) => {}
        }
    }
    deltas
}

/// Whether moving a range from `from` to `to` crosses a major version. Both
/// sides must start with a numeric version once the range operator is
/// stripped; anything else (workspace, catalog, file, git, tag, wildcard) is
/// not a bump fallow can classify. A `0.x` line treats a minor move as major,
/// the semver convention for pre-1.0 packages.
#[must_use]
pub fn is_major_bump(from: &str, to: &str) -> bool {
    let (Some((from_major, from_minor)), Some((to_major, to_minor))) =
        (leading_version(from), leading_version(to))
    else {
        return false;
    };
    if from_major != to_major {
        return true;
    }
    from_major == 0 && from_minor != to_minor
}

/// Project manifest pairs onto dependency anchors, one per manifest per kind,
/// in manifest order. Importer counts come from the graph's package usage; a
/// package the graph never saw counts zero.
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashMap; the importer map is always built by the engine with the fallow hasher"
)]
pub fn dependency_anchors_from_manifests(
    manifests: &[ManifestPair],
    package_importers: Option<&FxHashMap<String, PackageImporters>>,
) -> Vec<DependencyAnchor> {
    dependency_anchors_from_manifests_with_workspaces(manifests, package_importers, None)
}

/// Project manifest pairs onto dependency anchors while recognizing both
/// `workspace:` specifiers and discovered workspace package names as internal
/// workspace dependency edges.
#[must_use]
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashMap/FxHashSet for engine lookups"
)]
pub fn dependency_anchors_from_manifests_with_workspaces(
    manifests: &[ManifestPair],
    package_importers: Option<&FxHashMap<String, PackageImporters>>,
    workspaces: Option<&WorkspaceLookup>,
) -> Vec<DependencyAnchor> {
    let mut anchors = Vec::new();
    for pair in manifests {
        let deltas = manifest_dependency_deltas_with_workspaces(
            pair.base.as_deref().unwrap_or(""),
            &pair.head,
            workspaces.and_then(|lookup| lookup.names_for(&pair.manifest)),
        );
        push_manifest_anchors(&mut anchors, &pair.manifest, &deltas, package_importers);
    }
    anchors
}

/// Project the dependency deltas of one manifest onto its anchors, one per
/// kind that has entries, in the order added, workspace added, major bump.
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashMap; the importer map is always built by the engine with the fallow hasher"
)]
pub fn push_manifest_anchors(
    anchors: &mut Vec<DependencyAnchor>,
    manifest: &str,
    deltas: &ManifestDependencyDeltas,
    package_importers: Option<&FxHashMap<String, PackageImporters>>,
) {
    for (kind, entries) in [
        (DependencyChangeKind::Added, &deltas.added),
        (
            DependencyChangeKind::WorkspaceAdded,
            &deltas.workspace_added,
        ),
        (DependencyChangeKind::MajorBump, &deltas.major_bumped),
    ] {
        if !entries.is_empty() {
            anchors.push(to_anchor(manifest, kind, entries, package_importers));
        }
    }
}

/// Return `<manifest>::<name>` keys for newly added workspace packages whose
/// `package.json` did not exist at base. Renamed manifests carry a populated
/// `base` and are not reported as new. Without a discovered workspace list
/// no manifest is reported: a new `package.json` can also be a test fixture.
#[must_use]
pub fn workspace_package_deltas_from_manifests(
    manifests: &[ManifestPair],
    workspaces: Option<&WorkspaceLookup>,
) -> Vec<String> {
    let mut keys = Vec::new();
    for pair in manifests {
        if pair.base.is_some() || pair.manifest == "package.json" {
            continue;
        }
        if let Some(name) = workspaces.and_then(|lookup| lookup.package_name(&pair.manifest)) {
            keys.push(format!("{}::{name}", pair.manifest));
        }
    }
    keys.sort();
    keys.dedup();
    keys
}

/// Mirror the dependency anchors onto the brief's `deltas` as stable keys so
/// the JSON envelope names what changed even when the cap collapses the
/// decision.
pub fn fill_dependency_delta_keys(deltas: &mut ReviewDeltas, anchors: &[DependencyAnchor]) {
    for anchor in anchors {
        for entry in &anchor.entries {
            let key = dependency_delta_key(&anchor.manifest, anchor.kind, entry);
            match anchor.kind {
                DependencyChangeKind::MajorBump => deltas.dependency_major_bumped.push(key),
                DependencyChangeKind::Added => deltas.dependency_added.push(key),
                DependencyChangeKind::WorkspaceAdded => {
                    deltas.workspace_dependency_added.push(key);
                }
            }
        }
    }
    deltas.dependency_added.sort();
    deltas.dependency_major_bumped.sort();
    deltas.workspace_dependency_added.sort();
}

/// Record newly added workspace package keys on `deltas`, sorted and deduped.
pub fn fill_workspace_package_delta_keys(deltas: &mut ReviewDeltas, keys: Vec<String>) {
    deltas.workspace_package_added.extend(keys);
    deltas.workspace_package_added.sort();
    deltas.workspace_package_added.dedup();
}

fn to_anchor(
    manifest: &str,
    kind: DependencyChangeKind,
    entries: &[DependencyChange],
    package_importers: Option<&FxHashMap<String, PackageImporters>>,
) -> DependencyAnchor {
    // Union, not sum: a module importing two packages of the same batch is one
    // importer, and the count is both displayed and used for ranking.
    let mut importer_ids: FxHashSet<FileId> = FxHashSet::default();
    let mut out_of_diff_ids: FxHashSet<FileId> = FxHashSet::default();
    for entry in entries {
        if let Some(counts) = package_importers.and_then(|map| map.get(&entry.name)) {
            importer_ids.extend(counts.importers.iter().copied());
            out_of_diff_ids.extend(counts.out_of_diff.iter().copied());
        }
    }
    let importers = importer_ids.len() as u64;
    let out_of_diff_importers = out_of_diff_ids.len() as u64;
    DependencyAnchor {
        manifest: manifest.to_string(),
        kind,
        entries: entries
            .iter()
            .map(|entry| DependencyEntry {
                name: entry.name.clone(),
                section: entry.section.clone(),
                from: entry.from.clone(),
                to: entry.to.clone(),
            })
            .collect(),
        importers,
        out_of_diff_importers,
        line: entries
            .iter()
            .map(|entry| entry.line)
            .find(|line| *line > 0)
            .unwrap_or(0),
    }
}

/// The `(major, minor)` pair a range starts with, after stripping a leading
/// range operator. An `npm:<name>@<range>` alias is read at its range, since
/// that is how a package ships two majors of one peer side by side. `None`
/// when the range does not start with digits.
fn leading_version(range: &str) -> Option<(u64, u64)> {
    let range = range
        .trim()
        .strip_prefix("npm:")
        .and_then(|alias| alias.rsplit_once('@').map(|(_, range)| range))
        .unwrap_or(range);
    let trimmed = range
        .trim()
        .trim_start_matches(['^', '~', '=', 'v', '>', '<', ' ']);
    let core = trimmed.split([' ', '|']).next().unwrap_or(trimmed);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts
        .next()
        .and_then(|m| m.parse::<u64>().ok())
        .unwrap_or(0);
    Some((major, minor))
}

/// Every `(section, range, line)` occurrence of `name` across the dependency
/// sections of `head`, in section precedence order.
#[must_use]
pub fn manifest_dependency_sections(head: &str, name: &str) -> Vec<(String, String, u32)> {
    let Ok(Value::Object(manifest)) = serde_json::from_str::<Value>(head) else {
        return Vec::new();
    };
    let mut occurrences = Vec::new();
    for section in DEPENDENCY_SECTIONS {
        let Some(Value::Object(deps)) = manifest.get(section) else {
            continue;
        };
        if let Some(Value::String(range)) = deps.get(name) {
            let line = entry_line(head, section, name);
            occurrences.push((section.to_string(), range.clone(), line));
        }
    }
    occurrences
}

/// Every `name -> (section, range)` pair across the dependency sections. A
/// later section never overrides an earlier one, so a package listed as both
/// a peer and a runtime dependency keeps its `dependencies` range.
fn dependency_entries(text: &str) -> FxHashMap<String, (String, String)> {
    let mut entries: FxHashMap<String, (String, String)> = FxHashMap::default();
    let Ok(Value::Object(manifest)) = serde_json::from_str::<Value>(text) else {
        return entries;
    };
    for section in DEPENDENCY_SECTIONS {
        let Some(Value::Object(deps)) = manifest.get(section) else {
            continue;
        };
        for (name, range) in deps {
            if let Value::String(range) = range {
                entries
                    .entry(name.clone())
                    .or_insert_with(|| (section.to_string(), range.clone()));
            }
        }
    }
    entries
}

/// 1-based line of the `"<name>":` key inside the `"<section>":` block of
/// `text`, `0` when absent. The scan starts at the section header so a
/// package listed in two sections anchors on the section that won.
fn entry_line(text: &str, section: &str, name: &str) -> u32 {
    let is_key = |line: &str, key: &str| {
        line.trim_start()
            .strip_prefix(&format!("\"{key}\""))
            .is_some_and(|rest| rest.trim_start().starts_with(':'))
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .iter()
        .position(|line| is_key(line, section))
        .unwrap_or(0);
    lines[start..]
        .iter()
        .position(|line| is_key(line, name))
        .map_or(0, |offset| {
            u32::try_from(start + offset + 1).unwrap_or(u32::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(
        name: &str,
        section: &str,
        from: Option<&str>,
        to: &str,
        line: u32,
    ) -> DependencyChange {
        DependencyChange {
            name: name.to_string(),
            section: section.to_string(),
            from: from.map(str::to_string),
            to: to.to_string(),
            line,
        }
    }

    #[test]
    fn added_and_major_bumped_entries_are_split_and_sorted() {
        let base = r#"{ "dependencies": { "react": "^18.2.0", "zod": "^3.0.0" } }"#;
        let head = "{\n  \"dependencies\": {\n    \"react\": \"^19.0.0\",\n    \"zod\": \"^3.4.0\",\n    \"dayjs\": \"^1.11.0\"\n  }\n}\n";
        let deltas = manifest_dependency_deltas(base, head);
        assert_eq!(
            deltas.added,
            vec![change("dayjs", "dependencies", None, "^1.11.0", 5)]
        );
        assert_eq!(
            deltas.major_bumped,
            vec![change(
                "react",
                "dependencies",
                Some("^18.2.0"),
                "^19.0.0",
                3
            )]
        );
    }

    #[test]
    fn non_numeric_ranges_and_minor_bumps_are_not_candidates() {
        assert!(!is_major_bump("^1.2.0", "^1.9.0"));
        assert!(!is_major_bump("workspace:*", "workspace:^"));
        assert!(!is_major_bump("catalog:", "catalog:react19"));
        assert!(!is_major_bump("^2.0.0", "file:../local"));
        assert!(!is_major_bump("latest", "^3.0.0"));
        assert!(is_major_bump("npm:foo@1.0.0", "npm:foo@2.0.0"));
        assert!(is_major_bump(
            "npm:@scope/pkg@^1.4.0",
            "npm:@scope/pkg@^2.0.0"
        ));
        assert!(!is_major_bump("npm:foo@^1.0.0", "npm:foo@^1.9.0"));
        assert!(!is_major_bump("1.0.0-beta.2", "1.0.0"));
        assert!(is_major_bump("~1.4.0", "2.0.0"));
        assert!(is_major_bump(">=1.0.0 <2.0.0", "^3.0.0"));
        assert!(is_major_bump("1.x || 2.x", "3.0.0"));
    }

    #[test]
    fn zero_x_minor_move_counts_as_major() {
        assert!(is_major_bump("^0.3.1", "^0.4.0"));
        assert!(!is_major_bump("^0.3.1", "^0.3.9"));
    }

    #[test]
    fn dev_and_peer_sections_participate_without_overriding_runtime_ranges() {
        let base = r#"{ "devDependencies": { "vitest": "^1.0.0" } }"#;
        let head = r#"{ "dependencies": { "zod": "^3.0.0" }, "devDependencies": { "vitest": "^2.0.0", "zod": "^9.0.0" } }"#;
        let deltas = manifest_dependency_deltas(base, head);
        assert_eq!(deltas.major_bumped.len(), 1);
        assert_eq!(deltas.major_bumped[0].name, "vitest");
        assert_eq!(deltas.major_bumped[0].section, "devDependencies");
        assert_eq!(deltas.added.len(), 1);
        assert_eq!(deltas.added[0].to, "^3.0.0", "the runtime range wins");
        assert_eq!(deltas.added[0].section, "dependencies");
    }

    #[test]
    fn malformed_manifest_yields_nothing_or_all_new() {
        let all_new = manifest_dependency_deltas("{", r#"{ "dependencies": { "a": "^1.0.0" } }"#);
        assert_eq!(
            all_new.added,
            vec![change("a", "dependencies", None, "^1.0.0", 0)]
        );
        assert!(all_new.major_bumped.is_empty());
        assert_eq!(
            manifest_dependency_deltas(r#"{ "dependencies": { "a": "^1.0.0" } }"#, "{"),
            ManifestDependencyDeltas::default()
        );
    }

    #[test]
    fn batched_importers_are_a_union_not_a_sum() {
        let pairs = vec![ManifestPair {
            manifest: "package.json".to_string(),
            base: Some(
                r#"{ "dependencies": { "react": "^18.0.0", "react-dom": "^18.0.0" } }"#.to_string(),
            ),
            head: r#"{ "dependencies": { "react": "^19.0.0", "react-dom": "^19.0.0" } }"#
                .to_string(),
        }];
        let mut importers = FxHashMap::default();
        for name in ["react", "react-dom"] {
            importers.insert(
                name.to_string(),
                PackageImporters {
                    importers: vec![FileId(1), FileId(2)],
                    out_of_diff: vec![FileId(2)],
                },
            );
        }
        let anchors = dependency_anchors_from_manifests(&pairs, Some(&importers));
        assert_eq!(anchors.len(), 1);
        assert_eq!(anchors[0].entries.len(), 2);
        assert_eq!(anchors[0].importers, 2, "two modules import both packages");
        assert_eq!(anchors[0].out_of_diff_importers, 1);
    }

    #[test]
    fn entry_line_follows_the_winning_section() {
        let head = "{\n  \"devDependencies\": {\n    \"zod\": \"^9.0.0\"\n  },\n  \"dependencies\": {\n    \"zod\": \"^3.0.0\"\n  }\n}\n";
        let deltas = manifest_dependency_deltas("{}", head);
        assert_eq!(deltas.added.len(), 1);
        assert_eq!(deltas.added[0].section, "dependencies");
        assert_eq!(
            deltas.added[0].line, 6,
            "the runtime entry, not the dev one above it"
        );
    }

    #[test]
    fn manifest_paths_exclude_node_modules() {
        assert!(is_manifest_path("package.json"));
        assert!(is_manifest_path("packages/web/package.json"));
        assert!(!is_manifest_path("node_modules/react/package.json"));
        assert!(!is_manifest_path("packages/web/tsconfig.json"));
    }

    #[test]
    fn anchors_and_delta_keys_agree_with_the_candidate_key() {
        let pairs = vec![ManifestPair {
            manifest: "packages/web/package.json".to_string(),
            base: Some(r#"{ "dependencies": { "react": "^18.0.0" } }"#.to_string()),
            head: r#"{ "dependencies": { "react": "^19.0.0", "dayjs": "^1.0.0" } }"#.to_string(),
        }];
        let ids = |range: std::ops::Range<u32>| range.map(FileId).collect::<Vec<_>>();
        let mut importers = FxHashMap::default();
        importers.insert(
            "react".to_string(),
            PackageImporters {
                importers: ids(0..40),
                out_of_diff: ids(2..40),
            },
        );
        let anchors = dependency_anchors_from_manifests(&pairs, Some(&importers));
        assert_eq!(anchors.len(), 2);
        assert_eq!(anchors[0].kind, DependencyChangeKind::Added);
        assert_eq!(anchors[0].importers, 0);
        assert_eq!(anchors[1].kind, DependencyChangeKind::MajorBump);
        assert_eq!(anchors[1].importers, 40);
        assert_eq!(anchors[1].out_of_diff_importers, 38);

        let mut deltas = ReviewDeltas::default();
        fill_dependency_delta_keys(&mut deltas, &anchors);
        assert_eq!(
            deltas.dependency_added,
            vec!["packages/web/package.json::dayjs"]
        );
        assert_eq!(
            deltas.dependency_major_bumped,
            vec!["packages/web/package.json::react@^18.0.0->^19.0.0"]
        );
        let surface = crate::programmatic::decision_surface::extract_decision_surface(
            &crate::programmatic::decision_surface::DecisionInputs {
                deltas: &deltas,
                boundary_anchors: &[],
                coordination: &[],
                dependency_anchors: &anchors,
                public_api_anchor_line: 0,
                public_api_changed_anchor_line: 0,
                affected_not_shown: 0,
                routing: &fallow_output::RoutingFacts::default(),
                head_source: &|_: &str| None,
                rename_old_path: &|_: &str| None,
                internal_consumers: &|_: &str| 0,
                in_diff: &|_| false,
                cap: 4,
            },
        );
        let keys: Vec<&str> = surface
            .decisions
            .iter()
            .map(|d| d.signal_key.as_str())
            .collect();
        assert!(keys.contains(&"packages/web/package.json::react@^18.0.0->^19.0.0"));
        assert!(keys.contains(&"packages/web/package.json::dayjs"));
    }

    #[test]
    fn workspace_protocol_dependency_is_not_reported_as_third_party() {
        let pairs = vec![ManifestPair {
            manifest: "packages/app/package.json".to_string(),
            base: Some(r#"{ "name": "@acme/app", "dependencies": { "react": "^18.0.0" } }"#.to_string()),
            head: r#"{ "name": "@acme/app", "dependencies": { "react": "^18.0.0", "@acme/shared": "workspace:*" } }"#.to_string(),
        }];
        let deltas_raw =
            manifest_dependency_deltas(pairs[0].base.as_deref().unwrap_or(""), &pairs[0].head);
        assert!(
            deltas_raw.added.is_empty(),
            "workspace:* entry must not be reported as a third-party dependency, got {:?}",
            deltas_raw.added
        );
        assert_eq!(deltas_raw.workspace_added.len(), 1);
        assert_eq!(deltas_raw.workspace_added[0].name, "@acme/shared");

        let anchors = dependency_anchors_from_manifests(&pairs, None);
        assert_eq!(anchors.len(), 1);
        assert_eq!(anchors[0].kind, DependencyChangeKind::WorkspaceAdded);

        let mut deltas = ReviewDeltas::default();
        fill_dependency_delta_keys(&mut deltas, &anchors);
        assert!(deltas.dependency_added.is_empty());
        assert_eq!(
            deltas.workspace_dependency_added,
            vec!["packages/app/package.json::@acme/shared"]
        );

        let surface = crate::programmatic::decision_surface::extract_decision_surface(
            &crate::programmatic::decision_surface::DecisionInputs {
                deltas: &deltas,
                boundary_anchors: &[],
                coordination: &[],
                dependency_anchors: &anchors,
                public_api_anchor_line: 0,
                public_api_changed_anchor_line: 0,
                affected_not_shown: 0,
                routing: &fallow_output::RoutingFacts::default(),
                head_source: &|_: &str| None,
                rename_old_path: &|_: &str| None,
                internal_consumers: &|_: &str| 0,
                in_diff: &|_| false,
                cap: 4,
            },
        );
        assert_eq!(surface.decisions.len(), 1);
        assert!(
            surface.decisions[0]
                .question
                .contains("internal workspace dependency"),
            "expected internal workspace framing, got: {}",
            surface.decisions[0].question
        );
        assert!(
            !surface.decisions[0].question.contains("third-party"),
            "workspace edge must not carry third-party framing: {}",
            surface.decisions[0].question
        );
    }

    fn lookup_with_manifests(manifests: FxHashMap<String, String>) -> WorkspaceLookup {
        WorkspaceLookup {
            names: manifests.values().cloned().collect(),
            manifests,
        }
    }

    #[test]
    fn a_workspace_name_outside_the_workspace_list_is_not_an_internal_edge() {
        let mut known = FxHashMap::default();
        known.insert(
            "packages/shared/package.json".to_string(),
            "shared".to_string(),
        );
        let lookup = lookup_with_manifests(known);
        let pairs = vec![ManifestPair {
            manifest: "examples/sample/package.json".to_string(),
            base: Some(r#"{ "dependencies": {} }"#.to_string()),
            head: r#"{ "dependencies": { "shared": "^1.0.0" } }"#.to_string(),
        }];
        let anchors =
            dependency_anchors_from_manifests_with_workspaces(&pairs, None, Some(&lookup));
        assert_eq!(anchors.len(), 1);
        assert_eq!(anchors[0].kind, DependencyChangeKind::Added);

        let in_workspace = vec![ManifestPair {
            manifest: "packages/shared/package.json".to_string(),
            ..pairs[0].clone()
        }];
        let mut other = FxHashMap::default();
        other.insert(
            "packages/shared/package.json".to_string(),
            "shared".to_string(),
        );
        other.insert("packages/app/package.json".to_string(), "app".to_string());
        let anchors = dependency_anchors_from_manifests_with_workspaces(
            &in_workspace,
            None,
            Some(&lookup_with_manifests(other)),
        );
        assert_eq!(anchors[0].kind, DependencyChangeKind::WorkspaceAdded);
    }

    #[test]
    fn switching_an_entry_to_the_workspace_protocol_adds_a_workspace_edge() {
        let base = r#"{ "dependencies": { "client": "npm:external-client@^1.0.0" } }"#;
        let head = r#"{ "dependencies": { "client": "workspace:shared@*" } }"#;
        let deltas = manifest_dependency_deltas(base, head);
        assert!(deltas.added.is_empty());
        assert_eq!(deltas.workspace_added.len(), 1);
        assert_eq!(deltas.workspace_added[0].name, "client");
        assert_eq!(
            deltas.workspace_added[0].from.as_deref(),
            Some("npm:external-client@^1.0.0")
        );
    }

    #[test]
    fn discovered_workspace_package_name_separates_non_protocol_workspace_edge() {
        let mut ws_names = FxHashSet::default();
        ws_names.insert("@acme/shared".to_string());
        let base = r#"{ "name": "@acme/app", "dependencies": {} }"#;
        let head = r#"{ "name": "@acme/app", "dependencies": { "@acme/shared": "^1.0.0", "dayjs": "^1.11.0" } }"#;
        let deltas = manifest_dependency_deltas_with_workspaces(base, head, Some(&ws_names));
        assert_eq!(deltas.added.len(), 1);
        assert_eq!(deltas.added[0].name, "dayjs");
        assert_eq!(deltas.workspace_added.len(), 1);
        assert_eq!(deltas.workspace_added[0].name, "@acme/shared");
    }

    #[test]
    fn new_manifest_is_not_a_workspace_package_without_a_workspace_list() {
        let pairs = vec![ManifestPair {
            manifest: "tests/fixtures/sample/package.json".to_string(),
            base: None,
            head: r#"{ "name": "fixture-only" }"#.to_string(),
        }];
        assert!(workspace_package_deltas_from_manifests(&pairs, None).is_empty());
    }

    #[test]
    fn new_workspace_package_delta_ignores_existing_root_and_non_workspace_manifests() {
        let mut known = FxHashMap::default();
        known.insert(
            "packages/billing/package.json".to_string(),
            "@acme/billing".to_string(),
        );
        known.insert(
            "packages/existing/package.json".to_string(),
            "@acme/existing".to_string(),
        );
        let pairs = vec![
            ManifestPair {
                manifest: "package.json".to_string(),
                base: None,
                head: r#"{ "name": "root" }"#.to_string(),
            },
            ManifestPair {
                manifest: "packages/billing/package.json".to_string(),
                base: None,
                head: r#"{ "name": "@acme/billing" }"#.to_string(),
            },
            ManifestPair {
                manifest: "packages/existing/package.json".to_string(),
                base: Some(r#"{ "name": "@acme/existing" }"#.to_string()),
                head: r#"{ "name": "@acme/existing" }"#.to_string(),
            },
            ManifestPair {
                manifest: "fixtures/sample/package.json".to_string(),
                base: None,
                head: r#"{ "name": "fixture-only" }"#.to_string(),
            },
        ];
        assert_eq!(
            workspace_package_deltas_from_manifests(&pairs, Some(&lookup_with_manifests(known))),
            vec!["packages/billing/package.json::@acme/billing"]
        );
    }
}
