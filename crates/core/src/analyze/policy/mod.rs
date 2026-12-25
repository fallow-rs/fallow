mod banned_deps;
pub(in crate::analyze) use banned_deps::load_root_catalogs;
mod gdp;
mod proof_forging;
mod prover_leaks;
mod tsconfig_leaves;
mod tsconfig_soundness;

use std::path::Path;

use rustc_hash::FxHashMap;
use rustc_hash::FxHashSet;

use fallow_config::{
    ConfigGlobs, EffectKind, ResolvedConfig, RulePackRule, RulePackRuleKind, RulePackSymbol,
    Severity,
};
use fallow_types::extract::{
    CalleeUse, ImportLoadKind, ImportedName, ModuleInfo, SemanticFact, SinkShape,
};
use fallow_types::output::FindingAction;
use fallow_types::output_dead_code::PolicyViolationFinding;
use fallow_types::results::{PolicyRuleKind, PolicyViolation, PolicyViolationSeverity};
use fallow_types::security_sinks::node_binding_module;

use crate::discover::FileId;
use crate::graph::ModuleGraph;
use crate::resolve::ResolvedModule;
use crate::suppress::SuppressionContext;

use super::boundary_calls::{canonical_callee_path, display_callee, first_matching_pattern};
use super::security::CalleePattern;
use super::{LineOffsetsMap, byte_offset_to_line_col};

/// One rule-pack rule with its matchers compiled for evaluation.
struct CompiledRule<'a> {
    pack: &'a str,
    rule: &'a RulePackRule,
    /// Parsed callee patterns (`banned-call` rules only).
    callee_patterns: Vec<CalleePattern>,
    effects: FxHashSet<EffectKind>,
    zones: FxHashSet<String>,
    files: ConfigGlobs,
    exclude: ConfigGlobs,
    allowed_files: ConfigGlobs,
    /// The path from the directory of the config to the analysis root.
    below_base: &'a Path,
}

impl CompiledRule<'_> {
    /// The analyzed file of the project module that `symbol` names.
    fn module_file(
        &self,
        symbol: &RulePackSymbol,
        files_by_path: &FxHashMap<String, FileId>,
    ) -> Option<FileId> {
        let module = symbol.normalized_module()?;
        let relative = Path::new(&module).strip_prefix(self.below_base).ok()?;
        files_by_path.get(relative.to_str()?).copied()
    }

    /// Whether this rule applies to a project-root-relative file path.
    fn applies_to(&self, relative: &str, zone: Option<&str>) -> bool {
        compiled_scope_applies(&self.files, &self.exclude, &self.zones, relative, zone)
    }

    /// Per-rule severity overriding the file's effective master severity.
    fn effective_severity(&self, master: Severity) -> Severity {
        self.rule.severity.unwrap_or(master)
    }

    /// Whether any callee pattern matches the written callee path, the path
    /// with leading `globalThis.` prefixes stripped, or its import-resolved
    /// canonical form (shared with `boundaries.calls.forbidden`).
    fn matches_callee(&self, module: &ModuleInfo, callee_use: &CalleeUse) -> bool {
        first_matching_pattern(
            &self.callee_patterns,
            fallow_security::WrittenCallee::of_callee_use(callee_use),
            module,
        )
        .is_some()
    }
}

fn compiled_scope_applies(
    files: &ConfigGlobs,
    exclude: &ConfigGlobs,
    zones: &FxHashSet<String>,
    relative: &str,
    zone: Option<&str>,
) -> bool {
    (files.is_empty() || files.is_match(relative))
        && !exclude.is_match(relative)
        && (zones.is_empty() || zone.is_some_and(|zone| zones.contains(zone)))
}

/// Shared graph, extraction, configuration, and source context for policy analysis.
#[derive(Clone, Copy)]
pub(super) struct PolicyAnalysisInput<'a> {
    pub(super) graph: &'a ModuleGraph,
    pub(super) modules: &'a [ModuleInfo],
    pub(super) resolved_modules: &'a [ResolvedModule],
    pub(super) config: &'a ResolvedConfig,
    pub(super) workspaces: &'a [fallow_config::WorkspaceInfo],
    pub(super) pkg: Option<&'a fallow_config::PackageJson>,
    pub(super) declared_deps: &'a FxHashSet<String>,
    pub(super) suppressions: &'a SuppressionContext<'a>,
    pub(super) line_offsets_by_file: &'a LineOffsetsMap<'a>,
}

/// Detect banned calls, imports, catalogue-derived effects, and proof producer
/// ownership declared by the configured rule packs (`rulePacks`), reporting one
/// `policy-violation` finding per match.
///
/// Severity model: each file's master severity is
/// `resolve_rules_for_path(...).policy_violation` (so per-file `overrides`
/// apply); a rule-level `severity` overrides that master per finding. Master
/// `off` is a kill switch for the file (per-rule severity cannot resurrect
/// it); rule-level `off` disables only that rule. Emitted findings therefore
/// carry only `error` or `warn`.
///
/// Banned-call matching mirrors `boundaries.calls.forbidden`: the written
/// callee path, the path with leading `globalThis.` prefixes stripped, and an
/// import-resolved canonical path are tried, so `Math.random` covers
/// `globalThis.Math.random()` and `child_process.*` covers named, namespace,
/// and default imports from `child_process` / `node:child_process`. One finding
/// is reported per call or
/// `new` site, so a suppression comment covers only the site on its next line.
/// Banned-effect matching also reports one finding per site, and reads calls
/// only. Banned-import matching is segment-aware on the RAW specifier over
/// static imports, re-exports, literal `require()` / `import x = require()`
/// calls, and non-speculative literal dynamic `import()` expressions. A rule
/// with `allowNames` reports each site that does not bind a listed name, with
/// the binding in `matched`; non-destructured `require()` and dynamic `import()`
/// forms map to `*`.
///
/// Multi-rule matching is intentionally asymmetric: for `banned-call` the
/// first applicable rule in config order wins per callee (mirroring the
/// boundary forbidden-call behavior). `banned-effect` follows the same first
/// applicable rule policy over catalogue-derived effects. Every
/// `banned-import` rule that matches a specifier emits its own finding, because
/// each rule carries its own message and severity. Proof-producer rules likewise
/// report independently at every admitted factory call, including unreachable
/// analyzed modules, and follow only unambiguous ESM symbol provenance.
pub(super) fn find_policy_violations(input: PolicyAnalysisInput<'_>) -> Vec<PolicyViolation> {
    let PolicyAnalysisInput {
        graph,
        modules,
        resolved_modules,
        config,
        workspaces: _,
        pkg: _,
        declared_deps,
        suppressions,
        line_offsets_by_file,
    } = input;
    if config.rule_packs.is_empty() && config.banned_dependencies.is_empty() {
        return Vec::new();
    }

    let mut violations = Vec::new();
    banned_deps::collect_banned_dependencies(input, &mut violations);

    let below_base = config.path_below_config_base();
    let rules = compile_rules(config, &below_base);
    if rules.is_empty() {
        return violations;
    }

    let modules_by_id: FxHashMap<FileId, &ModuleInfo> =
        modules.iter().map(|m| (m.file_id, m)).collect();

    // Track how many files each `files`-scoped rule applied to so a rule
    // whose globs match nothing warns instead of silently reporting zero
    // findings forever (mirrors the boundary zero-zone warn).
    let mut scoped_file_counts: Vec<usize> = vec![0; rules.len()];
    let mut zones_by_file: FxHashMap<FileId, Option<&str>> = FxHashMap::default();

    let mut producers = producer_state(&rules, graph, config, modules, resolved_modules);
    let mut kind_sites = Vec::new();
    for node in graph.modules() {
        let zone = *zones_by_file.entry(node.file_id).or_insert_with(|| {
            node.path.strip_prefix(&config.root).ok().and_then(|path| {
                let relative = path.to_string_lossy().replace('\\', "/");
                config.boundaries.classify_zone(&relative)
            })
        });
        collect_node_policy_violations(
            &mut PolicyNodeInput {
                node,
                config,
                rules: &rules,
                zone,
                modules_by_id: &modules_by_id,
                declared_deps,
                suppressions,
                line_offsets_by_file,
                scoped_file_counts: &mut scoped_file_counts,
                violations: &mut violations,
            },
            &mut ProducerScan {
                origins: &mut producers.origins,
                targets: &producers.targets,
                kind_sites: &mut kind_sites,
                prover_leaks: &producers.prover_leaks,
                type_origins: &mut producers.type_origins,
                proof_types: &producers.proof_types,
                files_by_path: &producers.files_by_path,
            },
        );
    }
    gdp::collect_duplicate_kind_violations(&rules, kind_sites, suppressions, &mut violations);
    tsconfig_soundness::collect_tsconfig_violations(
        &tsconfig_soundness::SoundnessInput {
            graph,
            config,
            rules: &rules,
            zones_by_file: &zones_by_file,
        },
        &mut violations,
    );

    warn_unmatched_rule_files(config, graph, &rules, &scoped_file_counts);
    warn_package_relative_exceptions(config, graph, &rules);

    violations
}

/// Visit each production-excluded source file whose `policy-violation`
/// severity is not `off`, yielding `(abs_path, root_relative_slash_path, zone)`.
fn visit_production_excluded_policy_files(
    config: &ResolvedConfig,
    mut visit: impl FnMut(&std::path::Path, &str, Option<&str>),
) {
    if !config.production() {
        return;
    }
    config.production_excluded_files.for_each(|path| {
        if config.resolve_rules_for_path(path).policy_violation == Severity::Off {
            return;
        }
        let Ok(relative) = path.strip_prefix(&config.root) else {
            return;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        let zone = config.boundaries.classify_zone(&relative);
        visit(path, &relative, zone);
    });
}

/// Warn for each `files`-scoped rule that matched zero analyzed files, unless
/// production mode dropped a matching source file (issue #6608). Production
/// mode drops excluded files before parsing, so excluded-file matches check
/// discovery and rule scopes rather than reachability; default runs still
/// enforce reachability.
fn warn_unmatched_rule_files(
    config: &ResolvedConfig,
    graph: &ModuleGraph,
    rules: &[CompiledRule<'_>],
    scoped_file_counts: &[usize],
) {
    let unmatched: Vec<usize> = rules
        .iter()
        .enumerate()
        .filter(|(index, rule)| !rule.rule.files.is_empty() && scoped_file_counts[*index] == 0)
        .map(|(index, _)| index)
        .collect();
    if unmatched.is_empty() {
        return;
    }
    let mut production_matched = vec![false; unmatched.len()];
    visit_production_excluded_policy_files(config, |_path, relative, zone| {
        for (matched, &rule_index) in production_matched.iter_mut().zip(&unmatched) {
            if !*matched
                && let Some(rule) = rules.get(rule_index)
                && rule.applies_to(relative, zone)
            {
                *matched = true;
            }
        }
    });
    let still_unmatched: Vec<usize> = unmatched
        .iter()
        .zip(&production_matched)
        .filter(|(_, matched)| !**matched)
        .map(|(index, _)| *index)
        .collect();
    let package_relative = package_relative_rules(config, graph, rules, &still_unmatched);
    for (matched, &rule_index) in production_matched.into_iter().zip(&unmatched) {
        let Some(rule) = rules.get(rule_index) else {
            continue;
        };
        if matched {
            tracing::debug!(
                "rule pack '{}': rule '{}' matched 0 analyzed files because production mode \
                 excludes its files",
                rule.pack,
                rule.rule.id
            );
            continue;
        }
        if !rule.below_base.as_os_str().is_empty() {
            if package_relative.contains(&rule_index) {
                let package = rule.below_base.to_string_lossy().replace('\\', "/");
                tracing::warn!(
                    "rule pack '{}': rule '{}' has `files` globs that match only relative to \
                     '{package}'. Fallow reads them relative to the directory of the config \
                     file, so the rule enforces nothing. Start the globs with '{package}/'",
                    rule.pack,
                    rule.rule.id
                );
                continue;
            }
            // The rule can scope the files of another package.
            tracing::debug!(
                "rule pack '{}': rule '{}' matched no file below the analysis root",
                rule.pack,
                rule.rule.id
            );
            continue;
        }
        tracing::warn!(
            "rule pack '{}': rule '{}' has `files` globs that matched no analyzed file; the \
             rule currently enforces nothing",
            rule.pack,
            rule.rule.id
        );
    }
}

/// Whether any analyzed module below the analysis root matches `globs`.
fn matches_analyzed_file(
    config: &ResolvedConfig,
    graph: &ModuleGraph,
    globs: &ConfigGlobs,
) -> bool {
    graph.modules().iter().any(|node| {
        node.path
            .strip_prefix(&config.root)
            .is_ok_and(|relative| globs.is_match(relative))
    })
}

/// The keys of `candidates` whose globs match an analyzed file below the
/// analysis root and match no source file relative to the config directory.
fn package_relative_globs<K>(
    config: &ResolvedConfig,
    graph: &ModuleGraph,
    candidates: Vec<(K, ConfigGlobs)>,
) -> Vec<K> {
    let mut candidates: Vec<(K, ConfigGlobs)> = candidates
        .into_iter()
        .filter(|(_, globs)| matches_analyzed_file(config, graph, globs))
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let base = config.config_base();
    let walker = fallow_config::source_walk_builder(base, |entry| {
        entry.depth() == 0
            || (entry.file_name() != "node_modules"
                && crate::discover::is_allowed_hidden_with_scopes(entry, &[]))
    })
    .build();
    for entry in walker.flatten() {
        let is_source = crate::discover::has_source_extension(entry.path())
            && entry.file_type().is_some_and(|kind| {
                if kind.is_symlink() {
                    dunce::canonicalize(entry.path())
                        .is_ok_and(|target| target.starts_with(base) && target.is_file())
                } else {
                    !kind.is_dir()
                }
            });
        if !is_source {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(base) else {
            continue;
        };
        candidates.retain(|(_, globs)| !globs.is_match(relative));
        if candidates.is_empty() {
            break;
        }
    }
    candidates.into_iter().map(|(key, _)| key).collect()
}

/// The rules of `unmatched` whose `files` globs match files of the package only
/// without the package path. Globs that match a source file below the config
/// directory are correct for the files there.
fn package_relative_rules(
    config: &ResolvedConfig,
    graph: &ModuleGraph,
    rules: &[CompiledRule<'_>],
    unmatched: &[usize],
) -> FxHashSet<usize> {
    let candidates: Vec<(usize, ConfigGlobs)> = unmatched
        .iter()
        .filter_map(|&index| {
            let rule = rules.get(index)?;
            if rule.below_base.as_os_str().is_empty() {
                return None;
            }
            let globs = ConfigGlobs::compile(Path::new(""), &rule.rule.files);
            Some((index, globs))
        })
        .collect();
    package_relative_globs(config, graph, candidates)
        .into_iter()
        .collect()
}

/// Warn for each `exclude` or `allowedFiles` glob that matches analyzed files
/// only relative to the package and not relative to the config directory.
fn warn_package_relative_exceptions(
    config: &ResolvedConfig,
    graph: &ModuleGraph,
    rules: &[CompiledRule<'_>],
) {
    let mut candidates: Vec<((usize, &str, &str), ConfigGlobs)> = Vec::new();
    for (rule_index, rule) in rules.iter().enumerate() {
        if rule.below_base.as_os_str().is_empty() {
            continue;
        }
        for (field, globs) in [
            ("exclude", &rule.rule.exclude),
            ("allowedFiles", &rule.rule.allowed_files),
        ] {
            for glob in globs {
                let scoped = ConfigGlobs::compile(rule.below_base, std::slice::from_ref(glob));
                if matches_analyzed_file(config, graph, &scoped) {
                    continue;
                }
                let local = ConfigGlobs::compile(Path::new(""), std::slice::from_ref(glob));
                candidates.push(((rule_index, field, glob.as_str()), local));
            }
        }
    }
    if candidates.is_empty() {
        return;
    }
    let matched = package_relative_globs(config, graph, candidates);
    let mut by_rule_field: Vec<((usize, &str), Vec<&str>)> = Vec::new();
    for (rule_index, field, glob) in matched {
        if let Some(last) = by_rule_field
            .last_mut()
            .filter(|(key, _)| *key == (rule_index, field))
        {
            last.1.push(glob);
        } else {
            by_rule_field.push(((rule_index, field), vec![glob]));
        }
    }
    for ((rule_index, field), globs) in by_rule_field {
        let Some(rule) = rules.get(rule_index) else {
            continue;
        };
        let package = rule.below_base.to_string_lossy().replace('\\', "/");
        let globs = globs.join(", ");
        tracing::warn!(
            "rule pack '{}': rule '{}' has `{field}` globs that match only relative to \
             '{package}': {globs}. Fallow reads them relative to the directory of the \
             config file, so they have no effect. Start the globs with '{package}/'",
            rule.pack,
            rule.rule.id
        );
    }
}

/// The proof producer state that the per-file scan reads.
struct ProducerState<'a> {
    origins: gdp::ProofOrigins<'a>,
    /// Origins that also follow type-only edges, for proof type references.
    type_origins: gdp::ProofOrigins<'a>,
    targets: gdp::ProducerTargets,
    prover_leaks: prover_leaks::ProverLeaks,
    proof_types: proof_forging::ProofTypes,
    files_by_path: FxHashMap<String, FileId>,
}

/// Resolve the factories, provers and proof types of the proof producer
/// rules. Without such a rule, the state is empty and reads no module.
fn producer_state<'a>(
    rules: &[CompiledRule<'_>],
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    modules: &[ModuleInfo],
    resolved_modules: &'a [ResolvedModule],
) -> ProducerState<'a> {
    let producer_rules_enabled = rules.iter().any(|rule| rule.rule.kind.is_proof_producer());
    let forging_rules_enabled = rules.iter().any(|rule| rule.rule.checks_proof_forging());
    let modules_if = |enabled: bool| if enabled { resolved_modules } else { &[] };
    let mut origins =
        gdp::ProofOrigins::new(modules_if(producer_rules_enabled), gdp::EdgeKinds::Values);
    let files_by_path = if producer_rules_enabled {
        relative_paths(graph, config)
    } else {
        FxHashMap::default()
    };
    let targets = gdp::resolve_producer_targets(rules, &mut origins, &files_by_path);
    let mut type_origins = gdp::ProofOrigins::new(
        modules_if(forging_rules_enabled),
        gdp::EdgeKinds::ValuesAndTypes,
    );
    let proof_types =
        proof_forging::collect_proof_types(rules, &mut type_origins, modules, &files_by_path);
    let paths_by_id: FxHashMap<FileId, String> = files_by_path
        .iter()
        .map(|(path, file_id)| (*file_id, path.clone()))
        .collect();
    let prover_leaks =
        prover_leaks::collect_provers(rules, &targets, &mut origins, modules, &paths_by_id);
    ProducerState {
        origins,
        type_origins,
        targets,
        prover_leaks,
        proof_types,
        files_by_path,
    }
}

/// The project-root-relative path of each module, with `/` separators.
fn relative_paths(graph: &ModuleGraph, config: &ResolvedConfig) -> FxHashMap<String, FileId> {
    graph
        .modules()
        .iter()
        .filter_map(|node| {
            let relative = node.path.strip_prefix(&config.root).ok()?;
            Some((relative.to_string_lossy().replace('\\', "/"), node.file_id))
        })
        .collect()
}

/// Inputs threaded into the per-node policy scan: the node, the compiled rules,
/// the module lookup, the shared analysis context, and the mutable accumulators.
struct PolicyNodeInput<'a> {
    node: &'a crate::graph::ModuleNode,
    config: &'a ResolvedConfig,
    rules: &'a [CompiledRule<'a>],
    zone: Option<&'a str>,
    modules_by_id: &'a FxHashMap<FileId, &'a ModuleInfo>,
    declared_deps: &'a FxHashSet<String>,
    suppressions: &'a SuppressionContext<'a>,
    line_offsets_by_file: &'a LineOffsetsMap<'a>,
    scoped_file_counts: &'a mut [usize],
    violations: &'a mut Vec<PolicyViolation>,
}

/// Proof producer state shared across the per-node scan.
struct ProducerScan<'s, 'a> {
    origins: &'s mut gdp::ProofOrigins<'a>,
    targets: &'s gdp::ProducerTargets,
    kind_sites: &'s mut Vec<gdp::KindSite>,
    prover_leaks: &'s prover_leaks::ProverLeaks,
    /// Origins that also follow type-only edges, for proof type references.
    type_origins: &'s mut gdp::ProofOrigins<'a>,
    proof_types: &'s proof_forging::ProofTypes,
    files_by_path: &'s FxHashMap<String, FileId>,
}

/// Evaluate applicable rules for one analyzed module, bumping scope counts and
/// appending findings. Only proof-producer rules apply to unreachable modules;
/// off-master and out-of-scope nodes remain skipped.
fn collect_node_policy_violations(
    input: &mut PolicyNodeInput<'_>,
    producers: &mut ProducerScan<'_, '_>,
) {
    let node = input.node;
    let Some(scope) = scoped_policy_rules(
        node,
        input.config,
        input.rules,
        input.zone,
        input.scoped_file_counts,
    ) else {
        return;
    };

    let Some(module) = input.modules_by_id.get(&node.file_id) else {
        return;
    };

    gdp::collect_producer_violations(
        &mut PolicyCollectionInput {
            in_scope: &scope.in_scope,
            module,
            node,
            master: scope.master,
            declared_deps: input.declared_deps,
            suppressions: input.suppressions,
            line_offsets_by_file: input.line_offsets_by_file,
            violations: input.violations,
        },
        producers.origins,
        producers.targets,
        producers.kind_sites,
        &input.config.root,
    );
    if (!producers.prover_leaks.is_empty() || !producers.proof_types.is_empty())
        && let Ok(relative) = node.path.strip_prefix(&input.config.root)
    {
        let relative = relative.to_string_lossy().replace('\\', "/");
        let mut collection = PolicyCollectionInput {
            in_scope: &scope.in_scope,
            module,
            node,
            master: scope.master,
            declared_deps: input.declared_deps,
            suppressions: input.suppressions,
            line_offsets_by_file: input.line_offsets_by_file,
            violations: input.violations,
        };
        prover_leaks::collect_prover_leak_violations(
            &mut collection,
            producers.origins,
            producers.prover_leaks,
            &relative,
        );
        proof_forging::collect_forging_violations(
            &mut collection,
            producers.type_origins,
            producers.proof_types,
            producers.files_by_path,
            &relative,
        );
    }
    collect_banned_imports(&mut PolicyCollectionInput {
        in_scope: &scope.in_scope,
        module,
        node,
        master: scope.master,
        declared_deps: input.declared_deps,
        suppressions: input.suppressions,
        line_offsets_by_file: input.line_offsets_by_file,
        violations: input.violations,
    });
    collect_banned_exports(&mut PolicyCollectionInput {
        in_scope: &scope.in_scope,
        module,
        node,
        master: scope.master,
        declared_deps: input.declared_deps,
        suppressions: input.suppressions,
        line_offsets_by_file: input.line_offsets_by_file,
        violations: input.violations,
    });
    collect_banned_effects(&mut PolicyCollectionInput {
        in_scope: &scope.in_scope,
        module,
        node,
        master: scope.master,
        declared_deps: input.declared_deps,
        suppressions: input.suppressions,
        line_offsets_by_file: input.line_offsets_by_file,
        violations: input.violations,
    });
    collect_banned_calls(&mut PolicyCollectionInput {
        in_scope: &scope.in_scope,
        module,
        node,
        master: scope.master,
        declared_deps: input.declared_deps,
        suppressions: input.suppressions,
        line_offsets_by_file: input.line_offsets_by_file,
        violations: input.violations,
    });
}

struct ScopedPolicyRules<'a> {
    master: Severity,
    in_scope: Vec<(usize, &'a CompiledRule<'a>)>,
}

fn scoped_policy_rules<'a>(
    node: &crate::graph::ModuleNode,
    config: &ResolvedConfig,
    rules: &'a [CompiledRule<'a>],
    zone: Option<&str>,
    scoped_file_counts: &mut [usize],
) -> Option<ScopedPolicyRules<'a>> {
    let Ok(relative) = node.path.strip_prefix(&config.root) else {
        return None;
    };
    let relative = relative.to_string_lossy().replace('\\', "/");

    let master = config.resolve_rules_for_path(&node.path).policy_violation;
    if master == Severity::Off {
        return None;
    }

    let in_scope: Vec<(usize, &CompiledRule<'_>)> = rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| {
            (node.is_reachable() || node.is_entry_point() || rule.rule.kind.is_proof_producer())
                && rule.applies_to(&relative, zone)
        })
        .collect();
    if in_scope.is_empty() {
        return None;
    }
    for (index, _) in &in_scope {
        scoped_file_counts[*index] += 1;
    }

    Some(ScopedPolicyRules { master, in_scope })
}

/// Compile every loaded pack rule. Rules pinned to `severity: "off"` are
/// dropped here: they are disabled regardless of the master severity.
fn compile_rules<'a>(config: &'a ResolvedConfig, below_base: &'a Path) -> Vec<CompiledRule<'a>> {
    let mut rules = Vec::new();
    for pack in &config.rule_packs {
        for rule in &pack.rules {
            if rule.severity == Some(Severity::Off) {
                continue;
            }
            // Patterns and globs are validated at config load; a parse
            // failure here only drops that single pattern (defensive).
            let callee_patterns = rule
                .callees
                .iter()
                .filter_map(|raw| CalleePattern::parse(raw))
                .collect();
            let effects = rule.effects.iter().copied().collect();
            let zones = rule.zones.iter().cloned().collect();
            rules.push(CompiledRule {
                pack: pack.name.as_str(),
                rule,
                callee_patterns,
                effects,
                zones,
                files: ConfigGlobs::compile(below_base, &rule.files),
                exclude: ConfigGlobs::compile(below_base, &rule.exclude),
                allowed_files: ConfigGlobs::compile(below_base, &rule.allowed_files),
                below_base,
            });
        }
    }
    rules
}

/// Emit one finding per `banned-import` rule match over the module's static
/// imports, re-exports, literal `require()` calls, and non-speculative
/// dynamic `import()` expressions.
struct PolicyCollectionInput<'a> {
    in_scope: &'a [(usize, &'a CompiledRule<'a>)],
    module: &'a ModuleInfo,
    node: &'a crate::graph::ModuleNode,
    master: Severity,
    declared_deps: &'a FxHashSet<String>,
    suppressions: &'a SuppressionContext<'a>,
    line_offsets_by_file: &'a LineOffsetsMap<'a>,
    violations: &'a mut Vec<PolicyViolation>,
}

/// Source form of a runtime import site yielded by [`visit_runtime_import_sites`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum RuntimeImportKind {
    Require,
    DynamicImport,
}

/// Visit literal `require()`, `import x = require()`, and non-speculative
/// dynamic `import()` sites in `module`, yielding `(kind, source,
/// destructured_names, is_type_only, span_start)`.
fn visit_runtime_import_sites<'a>(
    module: &'a ModuleInfo,
    mut visit: impl FnMut(RuntimeImportKind, &'a str, &'a [String], bool, u32),
) {
    for req in &module.require_calls {
        visit(
            RuntimeImportKind::Require,
            &req.source,
            &req.destructured_names,
            req.is_type_only,
            req.span.start,
        );
    }
    for dynamic in &module.dynamic_imports {
        if !dynamic.is_speculative {
            visit(
                RuntimeImportKind::DynamicImport,
                &dynamic.source,
                &dynamic.destructured_names,
                false,
                dynamic.span.start,
            );
        }
    }
}

/// Byte offsets of `dynamic_imports` entries that represent non-`import()`
/// runtime references (`new URL(..., import.meta.url)`, `child_process.fork()`,
/// `pino` transport targets, `node:module register()`, or path references).
fn non_import_dynamic_spans(module: &ModuleInfo) -> FxHashSet<u32> {
    if module.dynamic_imports.is_empty() || module.semantic_facts.is_empty() {
        return FxHashSet::default();
    }
    module
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            SemanticFact::ImportLoadKindOverride(override_fact)
                if matches!(
                    override_fact.kind,
                    ImportLoadKind::OutOfThread | ImportLoadKind::PathReference
                ) =>
            {
                Some(override_fact.span_start)
            }
            _ => None,
        })
        .collect()
}

fn collect_banned_imports(input: &mut PolicyCollectionInput<'_>) {
    let ctx = BannedImportCtx {
        node: input.node,
        suppressions: input.suppressions,
        line_offsets_by_file: input.line_offsets_by_file,
    };
    let mut non_import_spans: Option<FxHashSet<u32>> = None;
    for (_, rule) in input.in_scope {
        if rule.rule.kind != RulePackRuleKind::BannedImport {
            continue;
        }
        let Some(severity) = wire_severity(rule.effective_severity(input.master)) else {
            continue;
        };
        let sites = input
            .module
            .imports
            .iter()
            .map(|import| {
                (
                    import.source.as_str(),
                    import_binding(import.imported_name()),
                    import.is_type_only,
                    import.span.start,
                )
            })
            .chain(input.module.re_exports.iter().map(|re_export| {
                (
                    re_export.source.as_str(),
                    re_export_binding(&re_export.imported_name),
                    re_export.is_type_only,
                    re_export.span.start,
                )
            }));
        for (source, binding, is_type_only, span_start) in sites {
            push_banned_import_if_matched(
                &ctx,
                rule,
                severity,
                &BannedImportSite {
                    source,
                    binding,
                    is_type_only,
                    span_start,
                },
                input.violations,
            );
        }
        let non_import_spans =
            non_import_spans.get_or_insert_with(|| non_import_dynamic_spans(input.module));
        let mut seen_runtime_sites: FxHashSet<(&str, Option<&str>, u32)> = FxHashSet::default();
        visit_runtime_import_sites(
            input.module,
            |kind, source, destructured_names, is_type_only, span_start| {
                if kind == RuntimeImportKind::DynamicImport
                    && non_import_spans.contains(&span_start)
                {
                    return;
                }
                push_runtime_banned_import_sites(
                    &ctx,
                    rule,
                    severity,
                    source,
                    destructured_names,
                    is_type_only,
                    span_start,
                    &mut seen_runtime_sites,
                    input.violations,
                );
            },
        );
    }
}

/// Evaluate one literal `require()` or dynamic `import()` site for a
/// `banned-import` rule. When `allowNames` is set and the site records static
/// destructured or member names, each name is checked individually; otherwise
/// the site is evaluated once as `*`. Deduplicates by `(source, binding,
/// span_start)` so shared local loader functions report one finding per site.
#[expect(
    clippy::too_many_arguments,
    reason = "borrows emission context, rule, site fields, and dedup set without allocating a carrier"
)]
fn push_runtime_banned_import_sites<'a>(
    ctx: &BannedImportCtx<'_>,
    rule: &CompiledRule<'_>,
    severity: PolicyViolationSeverity,
    source: &'a str,
    destructured_names: &'a [String],
    is_type_only: bool,
    span_start: u32,
    seen_runtime_sites: &mut FxHashSet<(&'a str, Option<&'a str>, u32)>,
    violations: &mut Vec<PolicyViolation>,
) {
    if rule.rule.ignore_type_only && is_type_only {
        return;
    }
    if (!rule.rule.allow_names.is_empty() || !rule.rule.deny_names.is_empty())
        && !destructured_names.is_empty()
    {
        for name in destructured_names {
            if !seen_runtime_sites.insert((source, Some(name.as_str()), span_start)) {
                continue;
            }
            push_banned_import_if_matched(
                ctx,
                rule,
                severity,
                &BannedImportSite {
                    source,
                    binding: ImportBinding::Name(name.as_str()),
                    is_type_only,
                    span_start,
                },
                violations,
            );
        }
    } else if seen_runtime_sites.insert((source, None, span_start)) {
        push_banned_import_if_matched(
            ctx,
            rule,
            severity,
            &BannedImportSite {
                source,
                binding: ImportBinding::Star,
                is_type_only,
                span_start,
            },
            violations,
        );
    }
}

/// A single import / re-export specifier site evaluated by `banned-import`.
struct BannedImportSite<'a> {
    source: &'a str,
    binding: ImportBinding<'a>,
    is_type_only: bool,
    span_start: u32,
}

/// What one import or re-export site binds, as `allowNames` sees it.
#[derive(Clone, Copy)]
enum ImportBinding<'a> {
    /// A source-side name. A default import is the name `default`.
    Name(&'a str),
    /// A namespace import or a star re-export.
    Star,
    /// An import that binds nothing.
    SideEffect,
}

const fn import_binding(imported_name: ImportedName<&str>) -> ImportBinding<'_> {
    match imported_name {
        ImportedName::Named(name) => ImportBinding::Name(name),
        ImportedName::Default => ImportBinding::Name("default"),
        ImportedName::Namespace => ImportBinding::Star,
        ImportedName::SideEffect => ImportBinding::SideEffect,
    }
}

fn re_export_binding(imported_name: &str) -> ImportBinding<'_> {
    if imported_name == "*" {
        ImportBinding::Star
    } else {
        ImportBinding::Name(imported_name)
    }
}

/// The `matched` value of a site whose specifier matches `rule`, or `None` when
/// `allowNames` allows the site or `denyNames` excludes it.
fn banned_import_matched(rule: &RulePackRule, site: &BannedImportSite<'_>) -> Option<String> {
    if !rule.allow_names.is_empty() {
        let binding = match site.binding {
            ImportBinding::Name(name) if rule.allow_names.iter().any(|allowed| allowed == name) => {
                return None;
            }
            ImportBinding::Name(name) => name,
            ImportBinding::Star => "*",
            ImportBinding::SideEffect => "side-effect",
        };
        return Some(format!("{}: {binding}", site.source));
    }
    if !rule.deny_names.is_empty() {
        let binding = match site.binding {
            ImportBinding::Name(name) if rule.deny_names.iter().any(|denied| denied == name) => {
                name
            }
            ImportBinding::Name(_) | ImportBinding::SideEffect => return None,
            ImportBinding::Star => "*",
        };
        return Some(format!("{}: {binding}", site.source));
    }
    Some(site.source.to_owned())
}

/// Wrap a raw violation with its actions. A finding of a rule with `allowNames`
/// or `denyNames` gets a note that explains the list. A `banned-dependency`
/// finding populates `suggested_target` from its configured `replacement`.
pub(super) fn policy_finding(
    violation: PolicyViolation,
    config: &ResolvedConfig,
) -> PolicyViolationFinding {
    if violation.kind == PolicyRuleKind::BannedDependency {
        let suggested_target = config
            .banned_dependencies
            .replacement_for(&violation.rule_id)
            .map(str::to_owned);
        return PolicyViolationFinding::with_actions_and_target(violation, suggested_target);
    }
    let matching_rule = config
        .rule_packs
        .iter()
        .filter(|pack| pack.name == violation.pack)
        .flat_map(|pack| &pack.rules)
        .find(|rule| rule.id == violation.rule_id);
    let note = matching_rule.and_then(|rule| {
        if !rule.allow_names.is_empty() {
            Some(format!(
                "Rule `{}/{}` allows only listed names from this specifier. A namespace import, a star re-export and a side-effect import always report, because fallow cannot prove that they stay in the list. Import a listed name by name.",
                violation.pack, violation.rule_id,
            ))
        } else if !rule.deny_names.is_empty() {
            Some(format!(
                "Rule `{}/{}` bans listed names from this specifier. A namespace import or a star re-export always reports, because fallow cannot prove that it excludes the listed names.",
                violation.pack, violation.rule_id,
            ))
        } else {
            None
        }
    });
    let mut finding = PolicyViolationFinding::with_actions(violation);
    if let Some(note) = note
        && let Some(FindingAction::Fix(fix)) = finding.actions.first_mut()
    {
        fix.note = Some(note);
    }
    finding
}

/// Raw finding emitted by a code-config custom rule before `fallow-core`
/// applies file globs, severity overrides, inline suppressions, and
/// stale-suppression accounting.
#[derive(Debug, Clone)]
pub struct RawCustomPolicyFinding {
    /// Rule namespace (maps to `PolicyViolation.pack`).
    pub namespace: String,
    /// Rule identifier (maps to `PolicyViolation.rule_id`).
    pub rule_id: String,
    /// Project-root-relative path using forward slashes.
    pub path: std::path::PathBuf,
    /// 1-based line number.
    pub line: u32,
    /// 0-based column offset.
    pub col: u32,
    /// Optional matched text (defaults to `<namespace>/<rule_id>`).
    pub matched: Option<String>,
    /// Optional author remediation message.
    pub message: Option<String>,
}

/// Resolve raw findings emitted by code-config `customRules`, applying file
/// scope globs, path overrides, per-rule severity, and inline policy
/// suppressions so stale-suppression accounting sees every consumed marker.
pub(super) fn resolve_custom_policy_findings(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    suppressions: &SuppressionContext<'_>,
    raw_findings: &[RawCustomPolicyFinding],
) -> Vec<PolicyViolationFinding> {
    if raw_findings.is_empty() {
        return Vec::new();
    }
    let Some(code) = &config.code else {
        return Vec::new();
    };
    if code.manifest.rules.is_empty() {
        return Vec::new();
    }

    let below_base = config.path_below_config_base();
    let rule_scopes: FxHashMap<
        (&str, &str),
        (&fallow_config::CodeRuleMeta, ConfigGlobs, ConfigGlobs),
    > = code
        .manifest
        .rules
        .iter()
        .map(|meta| {
            (
                (meta.namespace.as_str(), meta.id.as_str()),
                (
                    meta,
                    ConfigGlobs::compile(&below_base, &meta.files),
                    ConfigGlobs::compile(&below_base, &meta.exclude),
                ),
            )
        })
        .collect();
    let files_by_rel = relative_paths(graph, config);

    let mut findings = Vec::new();
    for raw in raw_findings {
        let Some((meta, files_glob, exclude_glob)) =
            rule_scopes.get(&(raw.namespace.as_str(), raw.rule_id.as_str()))
        else {
            continue;
        };
        let rel_str = raw
            .path
            .strip_prefix(&config.root)
            .unwrap_or(&raw.path)
            .to_string_lossy()
            .replace('\\', "/");
        let rel_str = rel_str.strip_prefix("./").unwrap_or(&rel_str);
        if (!files_glob.is_empty() && !files_glob.is_match(rel_str))
            || exclude_glob.is_match(rel_str)
        {
            continue;
        }
        let abs_path = config.root.join(rel_str);
        let master = config.resolve_rules_for_path(&abs_path).policy_violation;
        if master == Severity::Off {
            continue;
        }
        let severity = match meta.severity.unwrap_or(master) {
            Severity::Off => continue,
            Severity::Error => PolicyViolationSeverity::Error,
            Severity::Warn => PolicyViolationSeverity::Warn,
        };
        let line = raw.line.max(1);
        if let Some(&file_id) = files_by_rel.get(rel_str)
            && suppressions.is_policy_suppressed(file_id, line, &raw.namespace, &raw.rule_id)
        {
            continue;
        }
        let matched = raw
            .matched
            .clone()
            .unwrap_or_else(|| format!("{}/{}", raw.namespace, raw.rule_id));
        findings.push(PolicyViolationFinding::with_actions(PolicyViolation {
            path: abs_path,
            line,
            col: raw.col,
            pack: raw.namespace.clone(),
            rule_id: raw.rule_id.clone(),
            kind: PolicyRuleKind::Custom,
            matched,
            severity,
            message: raw.message.clone(),
        }));
    }
    findings
}

/// Per-module emission context shared across every `banned-import` site check.
struct BannedImportCtx<'a> {
    node: &'a crate::graph::ModuleNode,
    suppressions: &'a SuppressionContext<'a>,
    line_offsets_by_file: &'a LineOffsetsMap<'a>,
}

/// Push a `banned-import` violation when `site`'s specifier matches the rule and
/// is neither type-only-skipped nor suppressed.
fn push_banned_import_if_matched(
    ctx: &BannedImportCtx<'_>,
    rule: &CompiledRule<'_>,
    severity: PolicyViolationSeverity,
    site: &BannedImportSite<'_>,
    violations: &mut Vec<PolicyViolation>,
) {
    if rule.rule.ignore_type_only && site.is_type_only {
        return;
    }
    if !rule
        .rule
        .specifiers
        .iter()
        .any(|specifier| specifier_matches(site.source, specifier, rule.rule.match_subpaths))
    {
        return;
    }
    let Some(matched) = banned_import_matched(rule.rule, site) else {
        return;
    };
    let (line, col) =
        byte_offset_to_line_col(ctx.line_offsets_by_file, ctx.node.file_id, site.span_start);
    if ctx
        .suppressions
        .is_policy_suppressed(ctx.node.file_id, line, rule.pack, &rule.rule.id)
    {
        return;
    }
    violations.push(PolicyViolation {
        path: ctx.node.path.clone(),
        line,
        col,
        pack: rule.pack.to_owned(),
        rule_id: rule.rule.id.clone(),
        kind: PolicyRuleKind::BannedImport,
        matched,
        severity,
        message: rule.rule.message.clone(),
    });
}

/// Emit one finding per `banned-export` rule match over the module's direct
/// exports. Re-exports are intentionally handled by `banned-import`.
fn collect_banned_exports(input: &mut PolicyCollectionInput<'_>) {
    for (_, rule) in input.in_scope {
        if rule.rule.kind != RulePackRuleKind::BannedExport {
            continue;
        }
        let Some(severity) = wire_severity(rule.effective_severity(input.master)) else {
            continue;
        };
        for export in input.module.exports.iter() {
            if rule.rule.ignore_type_only && export.is_type_only() {
                continue;
            }
            if !rule
                .rule
                .exports
                .iter()
                .any(|pattern| export_pattern_matches(&export.name, pattern))
            {
                continue;
            }
            let (line, col) = byte_offset_to_line_col(
                input.line_offsets_by_file,
                input.node.file_id,
                export.span.start,
            );
            if input.suppressions.is_policy_suppressed(
                input.node.file_id,
                line,
                rule.pack,
                &rule.rule.id,
            ) {
                continue;
            }
            input.violations.push(PolicyViolation {
                path: input.node.path.clone(),
                line,
                col,
                pack: rule.pack.to_owned(),
                rule_id: rule.rule.id.clone(),
                kind: PolicyRuleKind::BannedExport,
                matched: export.name.to_string(),
                severity,
                message: rule.rule.message.clone(),
            });
        }
    }
}

fn collect_banned_effects(input: &mut PolicyCollectionInput<'_>) {
    for callee_use in input.module.callee_uses.iter().filter(|use_| !use_.is_new) {
        // The effect depends on the call site only, so all rules share one lookup.
        let mut callee_effect: Option<Option<EffectKind>> = None;
        let matched = input.in_scope.iter().find_map(|(_, rule)| {
            if rule.rule.kind != RulePackRuleKind::BannedEffect {
                return None;
            }
            let severity = wire_severity(rule.effective_severity(input.master))?;
            let effect = (*callee_effect.get_or_insert_with(|| {
                effect_for_callee(
                    input.module,
                    fallow_security::WrittenCallee::of_callee_use(callee_use),
                    input.declared_deps,
                )
            }))?;
            rule.effects
                .contains(&effect)
                .then_some((rule, severity, effect))
        });
        let Some((rule, severity, effect)) = matched else {
            continue;
        };
        let matched = format!("{}: {}", effect.as_str(), callee_use.callee_path);
        push_callee_site_violations(
            input,
            callee_use,
            rule,
            severity,
            PolicyRuleKind::BannedEffect,
            &matched,
        );
    }
}

/// Push one finding per site of `callee_use` that no suppression comment covers.
fn push_callee_site_violations(
    input: &mut PolicyCollectionInput<'_>,
    callee_use: &CalleeUse,
    rule: &CompiledRule<'_>,
    severity: PolicyViolationSeverity,
    kind: PolicyRuleKind,
    matched: &str,
) {
    for &span_start in &callee_use.span_starts {
        let (line, col) =
            byte_offset_to_line_col(input.line_offsets_by_file, input.node.file_id, span_start);
        if input.suppressions.is_policy_suppressed(
            input.node.file_id,
            line,
            rule.pack,
            &rule.rule.id,
        ) {
            continue;
        }
        input.violations.push(PolicyViolation {
            path: input.node.path.clone(),
            line,
            col,
            pack: rule.pack.to_owned(),
            rule_id: rule.rule.id.clone(),
            kind,
            matched: matched.to_owned(),
            severity,
            message: rule.rule.message.clone(),
        });
    }
}

/// Emit one finding per call or `new` site matched by the first applicable
/// `banned-call` rule (config order), mirroring the boundary forbidden-call
/// first-pattern-wins behavior.
fn collect_banned_calls(input: &mut PolicyCollectionInput<'_>) {
    for callee_use in &input.module.callee_uses {
        let matched = input.in_scope.iter().find_map(|(_, rule)| {
            if rule.rule.kind != RulePackRuleKind::BannedCall {
                return None;
            }
            let severity = wire_severity(rule.effective_severity(input.master))?;
            rule.matches_callee(input.module, callee_use)
                .then_some((rule, severity))
        });
        let Some((rule, severity)) = matched else {
            continue;
        };
        let matched = display_callee(callee_use);
        push_callee_site_violations(
            input,
            callee_use,
            rule,
            severity,
            PolicyRuleKind::BannedCall,
            &matched,
        );
    }
}

fn effect_for_callee<'c>(
    module: &ModuleInfo,
    callee: impl Into<fallow_security::WrittenCallee<'c>>,
    declared_deps: &FxHashSet<String>,
) -> Option<EffectKind> {
    let callee = callee.into();
    let callee_path = callee.path();
    let catalogue = fallow_security::catalogue();
    let alias = fallow_security::AliasedCallee::find(module, callee);
    // A row matches the alias path or the written path, so the candidates of
    // both keep the first-match order of the full catalogue.
    let written_paths: &[&str] = match &alias {
        Some(alias) => &[callee_path, alias.exported_path()],
        None => &[callee_path],
    };
    let written = catalogue
        .matchers_for_callee_paths(written_paths)
        .find(|matcher| {
            matcher_matches_callee(matcher, module, callee, alias.as_ref(), declared_deps)
        })
        .map(|matcher| matcher.effect);
    if written.is_some() {
        return written;
    }
    [
        canonical_callee_path(module, callee),
        node_binding_callee_path(module, callee),
    ]
    .into_iter()
    .flatten()
    .find_map(|path| {
        catalogue
            .matchers_for_callee_paths(&[path.as_str()])
            .find(|matcher| {
                matcher_matches_callee(matcher, module, path.as_str(), None, declared_deps)
            })
            .map(|matcher| matcher.effect)
    })
}

/// The `node:<module>.<member>` path of a callee whose leading identifier an
/// ES import or a `require()` binds to a module in
/// [`NODE_BINDING_MODULES`](fallow_types::security_sinks::NODE_BINDING_MODULES).
/// The extractor writes the same path for a sink site, and the catalogue
/// rows of those modules match only that path. A callee whose root resolves
/// to a local binding with the name of an ES import does not use the import.
/// A `require()` with that name can then bind another function of the module,
/// so the callee gets no path.
fn node_binding_callee_path(
    module: &ModuleInfo,
    callee: fallow_security::WrittenCallee<'_>,
) -> Option<String> {
    let callee_path = callee.path();
    let (head, rest) = match callee_path.split_once('.') {
        Some((head, rest)) => (head, Some(rest)),
        None => (callee_path, None),
    };
    // `fs.promises.<member>` takes the path of an `fs/promises` import, as in
    // the extractor.
    let join = |root: String, member: Option<&str>| -> Option<String> {
        let path = match (member, rest) {
            (Some(member), Some(rest)) => format!("{root}.{member}.{rest}"),
            (Some(member), None) => format!("{root}.{member}"),
            (None, Some(rest)) => format!("{root}.{rest}"),
            (None, None) => return None,
        };
        Some(match path.strip_prefix("node:fs.promises.") {
            Some(member) => format!("node:fs.{member}"),
            None => path,
        })
    };
    if let Some(import) = module
        .imports
        .iter()
        .find(|import| import.local_name() == head && !import.is_type_only)
    {
        if callee.root_local() {
            return None;
        }
        let root = node_binding_module(&import.source)?;
        return match import.imported_name() {
            ImportedName::Named(imported) => join(root, Some(imported)),
            ImportedName::Namespace | ImportedName::Default => join(root, None),
            ImportedName::SideEffect => None,
        };
    }
    // A destructured property binds its local name (`run` in
    // `const { exec: run } = require(...)`), and the path takes the key.
    module.require_calls.iter().find_map(|call| {
        if call.is_type_only {
            return None;
        }
        let member = if call.local_name.as_deref() == Some(head) {
            None
        } else {
            let (key, _) = call
                .destructured_locals
                .iter()
                .find(|(_, local)| local == head)?;
            Some(key.as_str())
        };
        join(node_binding_module(&call.source)?, member)
    })
}

fn is_call_row(matcher: &super::security::Matcher) -> bool {
    matches!(
        matcher.sink_shape,
        SinkShape::Call | SinkShape::MemberCall | SinkShape::NewExpression
    )
}

fn matcher_matches_callee<'c>(
    matcher: &super::security::Matcher,
    module: &ModuleInfo,
    callee: impl Into<fallow_security::WrittenCallee<'c>>,
    alias: Option<&fallow_security::AliasedCallee<'_>>,
    declared_deps: &FxHashSet<String>,
) -> bool {
    let callee = callee.into();
    // `banned-effect` reads calls only, so a row for another operation on the
    // same path (`el.innerHTML = x`) does not classify `el.innerHTML()`.
    // The pattern check is the cheapest, and the provenance check scans the
    // imports of the module, so the checks run in that order.
    is_call_row(matcher)
        && matcher
            .first_matching_pattern(matcher.pattern_callee_path(callee.path(), alias))
            .is_some()
        && !matcher.is_imported_callee_excluded(module, callee)
        && matcher.enabler_satisfied(declared_deps)
        && matcher.provenance_satisfied(
            module,
            callee,
            fallow_security::ProvenanceBindings::ImportsAndRequires,
        )
}

/// Segment-aware raw-specifier match: when `match_subpaths` is `true`, the
/// pattern matches exactly or at a `/` boundary, so `moment` covers
/// `moment/locale/nl` but never `moment-timezone`. When `match_subpaths` is
/// `false`, only an exact specifier match succeeds.
fn specifier_matches(raw: &str, pattern: &str, match_subpaths: bool) -> bool {
    if !match_subpaths {
        return raw == pattern;
    }
    if let Some(prefix) = pattern.strip_suffix("/*") {
        return raw
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'));
    }
    raw == pattern
        || raw
            .strip_prefix(pattern)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn export_pattern_matches(name: &fallow_types::extract::ExportName, pattern: &str) -> bool {
    pattern.strip_suffix('*').map_or_else(
        || name.matches_str(pattern),
        |prefix| name.to_string().starts_with(prefix),
    )
}

/// Map an effective config severity onto the wire enum. `Off` yields `None`
/// (the rule emits nothing).
const fn wire_severity(severity: Severity) -> Option<PolicyViolationSeverity> {
    match severity {
        Severity::Error => Some(PolicyViolationSeverity::Error),
        Severity::Warn => Some(PolicyViolationSeverity::Warn),
        Severity::Off => None,
    }
}

#[cfg(test)]
mod tests;
