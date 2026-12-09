//! The `tsconfig.json` options that proof and brand types need.
//!
//! A proof or brand type is a phantom type: the compiler keeps two kinds
//! apart only when `strictNullChecks` and `strictFunctionTypes` are on.
//! Without `strictNullChecks`, `null` and `undefined` pass as any proof.
//! Without `strictFunctionTypes`, a callback parameter is checked
//! bivariantly, so a function that takes one proof accepts another. A proof
//! producer rule therefore reports each config that governs a file of the
//! rule and turns either option off.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fallow_config::{MergedTsconfig, ResolvedConfig};
use rustc_hash::FxHashMap;

use crate::discover::FileId;
use crate::graph::ModuleGraph;

use super::{CompiledRule, PolicyViolation, gdp, tsconfig_leaves, wire_severity};

const TSCONFIG: &str = "tsconfig.json";
const DENO_CONFIGS: [&str; 2] = ["deno.json", "deno.jsonc"];
const TYPESCRIPT_EXTENSIONS: [&str; 4] = ["ts", "tsx", "mts", "cts"];

/// The options that keep proof types sound. Each defaults to the value of
/// `strict`.
const SOUNDNESS_OPTIONS: [&str; 2] = ["strictNullChecks", "strictFunctionTypes"];

pub(super) struct SoundnessInput<'a> {
    pub(super) graph: &'a ModuleGraph,
    pub(super) config: &'a ResolvedConfig,
    pub(super) rules: &'a [CompiledRule<'a>],
    pub(super) zones_by_file: &'a FxHashMap<FileId, Option<&'a str>>,
}

/// Report each option that a config turns off, once per config and proof
/// producer rule whose scope covers a TypeScript file that the config
/// compiles.
pub(super) fn collect_tsconfig_violations(
    input: &SoundnessInput<'_>,
    violations: &mut Vec<PolicyViolation>,
) {
    if !input
        .rules
        .iter()
        .any(|rule| rule.rule.kind.is_proof_producer())
    {
        return;
    }
    let root = &input.config.root;
    let mut by_checked: BTreeMap<PathBuf, BTreeSet<usize>> = BTreeMap::new();
    for (tsconfig, files) in files_by_config(input) {
        let leaves = tsconfig_leaves::solution_leaves(&tsconfig, root);
        if leaves.is_empty() {
            by_checked
                .entry(tsconfig)
                .or_default()
                .extend(files.into_iter().flat_map(|(_, rules)| rules));
            continue;
        }
        for leaf in leaves {
            let Some(owner) = MergedTsconfig::read(&leaf)
                .as_ref()
                .and_then(tsconfig_leaves::ConfigFiles::new)
            else {
                continue;
            };
            let rules: BTreeSet<usize> = files
                .iter()
                .filter(|(file, _)| owner.compiles(file))
                .flat_map(|(_, rules)| rules.iter().copied())
                .collect();
            if !rules.is_empty() {
                by_checked.entry(leaf).or_default().extend(rules);
            }
        }
    }
    for (checked, indexes) in by_checked {
        let Some(options) = weak_options(&checked, root) else {
            continue;
        };
        push_config_violations(
            input.config,
            input.rules,
            &checked,
            &options,
            &indexes,
            violations,
        );
    }
}

/// Each TypeScript file in the scope of a proof producer rule, with those
/// rules, grouped by the nearest `tsconfig.json`.
fn files_by_config(input: &SoundnessInput<'_>) -> BTreeMap<PathBuf, Vec<(PathBuf, Vec<usize>)>> {
    let mut nearest = NearestConfigs::new(&input.config.root);
    let mut by_config: BTreeMap<PathBuf, Vec<(PathBuf, Vec<usize>)>> = BTreeMap::new();
    for node in input.graph.modules() {
        let covering = covering_rules(input, node);
        if covering.is_empty() {
            continue;
        }
        if let Some(tsconfig) = node.path.parent().and_then(|dir| nearest.of(dir)) {
            by_config
                .entry(tsconfig)
                .or_default()
                .push((node.path.clone(), covering));
        }
    }
    by_config
}

/// The proof producer rules whose scope covers `node`, when it is a
/// TypeScript file whose `policy-violation` severity is not `off`.
fn covering_rules(input: &SoundnessInput<'_>, node: &crate::graph::ModuleNode) -> Vec<usize> {
    let is_typescript = node
        .path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| TYPESCRIPT_EXTENSIONS.contains(&extension));
    let Some(relative) = node
        .path
        .strip_prefix(&input.config.root)
        .ok()
        .filter(|_| is_typescript)
    else {
        return Vec::new();
    };
    if input
        .config
        .resolve_rules_for_path(&node.path)
        .policy_violation
        == fallow_config::Severity::Off
    {
        return Vec::new();
    }
    let relative = relative.to_string_lossy().replace('\\', "/");
    let zone = input.zones_by_file.get(&node.file_id).copied().flatten();
    input
        .rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule.rule.kind.is_proof_producer() && rule.applies_to(&relative, zone))
        .map(|(index, _)| index)
        .collect()
}

fn push_config_violations(
    config: &ResolvedConfig,
    rules: &[CompiledRule<'_>],
    checked: &Path,
    options: &[&'static str],
    indexes: &BTreeSet<usize>,
    violations: &mut Vec<PolicyViolation>,
) {
    let master = config.resolve_rules_for_path(checked).policy_violation;
    let source = fallow_types::read_guard::read_to_string_bounded(
        checked,
        fallow_types::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok();
    for &index in indexes {
        let rule = &rules[index];
        let Some(severity) = wire_severity(rule.effective_severity(master)) else {
            continue;
        };
        for option in options {
            let (line, col) = option_line_col(source.as_deref(), option);
            violations.push(PolicyViolation {
                path: checked.to_path_buf(),
                line,
                col,
                pack: rule.pack.to_owned(),
                rule_id: rule.rule.id.clone(),
                kind: gdp::output_kind(rule.rule.kind),
                matched: format!("compilerOptions.{option} off"),
                severity,
                message: rule.rule.message.clone().or_else(|| {
                    Some(format!(
                        "`{option}` is off for this config, so proof and brand types are not \
                         sound. Set `strict` or `{option}` to true."
                    ))
                }),
            });
        }
    }
}

/// The 1-based line and 0-based column of the first written key that
/// decides `option`: the option itself, then `strict`, then `extends`.
/// `(1, 0)` when the config names none of them.
fn option_line_col(source: Option<&str>, option: &str) -> (u32, u32) {
    let Some(source) = source else {
        return (1, 0);
    };
    for key in [option, "strict", "extends"] {
        let quoted = format!("\"{key}\"");
        for (index, text) in source.lines().enumerate() {
            if let Some(col) = text.find(&quoted) {
                return (
                    u32::try_from(index + 1).unwrap_or(u32::MAX),
                    u32::try_from(col).unwrap_or(0),
                );
            }
        }
    }
    (1, 0)
}

/// The soundness options that `config` turns off, or `None` when it turns
/// none off. A config that does not parse, or whose `extends` chain does
/// not resolve, counts as sound: a missing parent can set `strict`.
fn weak_options(config: &Path, root: &Path) -> Option<Vec<&'static str>> {
    let merged = MergedTsconfig::read(config).filter(MergedTsconfig::is_complete)?;
    let flag = |name: &str| {
        merged
            .compiler_option(name)
            .and_then(|value| value.value().as_bool())
    };
    let strict = flag("strict")
        .unwrap_or_else(|| tsconfig_leaves::unset_strict_is_on(merged.config_dir(), root));
    let off: Vec<&'static str> = SOUNDNESS_OPTIONS
        .into_iter()
        .filter(|option| !flag(option).unwrap_or(strict))
        .collect();
    (!off.is_empty()).then_some(off)
}

/// The nearest `tsconfig.json` of each folder, up to the project root. A
/// Deno config ends the search, because Deno does not read `tsconfig.json`.
struct NearestConfigs<'r> {
    root: &'r Path,
    by_dir: FxHashMap<PathBuf, Option<PathBuf>>,
}

impl<'r> NearestConfigs<'r> {
    fn new(root: &'r Path) -> Self {
        Self {
            root,
            by_dir: FxHashMap::default(),
        }
    }

    fn of(&mut self, dir: &Path) -> Option<PathBuf> {
        if let Some(found) = self.by_dir.get(dir) {
            return found.clone();
        }
        let found = if !dir.starts_with(self.root)
            || DENO_CONFIGS.iter().any(|name| dir.join(name).is_file())
        {
            None
        } else if dir.join(TSCONFIG).is_file() {
            Some(dir.join(TSCONFIG))
        } else if dir == self.root {
            None
        } else {
            dir.parent().and_then(|parent| self.of(parent))
        };
        self.by_dir.insert(dir.to_path_buf(), found.clone());
        found
    }
}
