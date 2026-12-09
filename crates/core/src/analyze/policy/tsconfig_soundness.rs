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

use super::{CompiledRule, PolicyViolation, gdp, wire_severity};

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
/// producer rule whose scope covers a TypeScript file under that config.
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
    let mut weak: BTreeMap<PathBuf, (Vec<&'static str>, BTreeSet<usize>)> = BTreeMap::new();
    for (tsconfig, indexes) in rules_by_config(input) {
        for (checked, options) in weak_configs(&tsconfig, &input.config.root) {
            weak.entry(checked)
                .or_insert_with(|| (options, BTreeSet::new()))
                .1
                .extend(indexes.iter().copied());
        }
    }
    for (checked, (options, indexes)) in weak {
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

/// The proof producer rules that cover a TypeScript file under each
/// nearest `tsconfig.json`.
fn rules_by_config(input: &SoundnessInput<'_>) -> BTreeMap<PathBuf, BTreeSet<usize>> {
    let mut nearest = NearestConfigs::new(&input.config.root);
    let mut by_config: BTreeMap<PathBuf, BTreeSet<usize>> = BTreeMap::new();
    for node in input.graph.modules() {
        let covering = covering_rules(input, node);
        if covering.is_empty() {
            continue;
        }
        if let Some(tsconfig) = node.path.parent().and_then(|dir| nearest.of(dir)) {
            by_config.entry(tsconfig).or_default().extend(covering);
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
                message: Some(format!(
                    "`{option}` is off for this config, so proof and brand types are not \
                     sound. Set `strict` or `{option}` to true."
                )),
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

/// The configs that `tsconfig` stands for, each with the soundness options
/// that it turns off. A solution-style config (`files: []` with
/// `references`) stands for the configs inside the project root that it
/// references. A config that does not parse, or whose `extends` chain does
/// not resolve, is skipped: a missing parent can set `strict`.
fn weak_configs(tsconfig: &Path, root: &Path) -> Vec<(PathBuf, Vec<&'static str>)> {
    let references = solution_references(tsconfig, root);
    let checked: Vec<PathBuf> = if references.is_empty() {
        vec![tsconfig.to_path_buf()]
    } else {
        references
    };
    checked
        .into_iter()
        .filter_map(|config| {
            let merged = MergedTsconfig::read(&config)?;
            if !merged.is_complete() {
                return None;
            }
            let flag = |name: &str| {
                merged
                    .compiler_option(name)
                    .and_then(|value| value.value().as_bool())
            };
            let strict = flag("strict") == Some(true);
            let off: Vec<&'static str> = SOUNDNESS_OPTIONS
                .into_iter()
                .filter(|option| !flag(option).unwrap_or(strict))
                .collect();
            (!off.is_empty()).then_some((config, off))
        })
        .collect()
}

/// The referenced configs of a solution-style config, or an empty list for
/// any other config.
fn solution_references(tsconfig: &Path, root: &Path) -> Vec<PathBuf> {
    let Some(value): Option<serde_json::Value> = fallow_types::read_guard::read_to_string_bounded(
        tsconfig,
        fallow_types::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()
    .and_then(|source| {
        fallow_config::jsonc::parse_to_value(source.trim_start_matches('\u{FEFF}')).ok()
    }) else {
        return Vec::new();
    };
    let is_solution = value
        .get("files")
        .and_then(serde_json::Value::as_array)
        .is_some_and(Vec::is_empty);
    let Some(dir) = tsconfig.parent().filter(|_| is_solution) else {
        return Vec::new();
    };
    value
        .get("references")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|reference| reference.get("path")?.as_str())
        .map(|path| {
            let target = normalize(&dir.join(path));
            if target
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                target
            } else {
                target.join(TSCONFIG)
            }
        })
        .filter(|target| target.starts_with(root) && target.is_file())
        .collect()
}

/// `path` with each `.` and `..` folded away, without a read of the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    normalized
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
