//! Exported provers of proof producer rules (`noExportedProvers`).
//!
//! A prover is the value that a factory call of a rule returns and that a
//! top-level `const` keeps: `const Admin = defineProof("Admin")`. Code that
//! holds a prover mints proofs without the check, so the rule reports each
//! export of a prover, and each re-export outside `allowedFiles` that
//! forwards one, also through `export *` and barrel chains.

use fallow_types::extract::{ImportBindingReferenceKind, ModuleInfo};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::FileId;

use super::gdp::{self, Origin, ProducerTargets, ProofOrigins, SiteMatch};
use super::{
    CompiledRule, PolicyCollectionInput, PolicyViolation, byte_offset_to_line_col, wire_severity,
};

/// The most passes that collect the exported names of provers. Each pass
/// follows one more level of renaming re-exports.
const MAX_NAME_PASSES: usize = 16;

/// One prover: the top-level binding that keeps a factory call result.
struct Prover {
    name: String,
    file: String,
}

/// The provers of every rule that reports exported provers.
pub(super) struct ProverLeaks {
    /// Prover origins by compiled rule index.
    by_rule: FxHashMap<usize, FxHashMap<Origin, Prover>>,
    /// Every exported name that can forward a prover. A star re-export is
    /// probed with these names, because it does not name what it forwards.
    names: Vec<String>,
}

impl ProverLeaks {
    pub(super) fn is_empty(&self) -> bool {
        self.by_rule.is_empty()
    }
}

/// Find the provers of each rule that reports exported provers.
pub(super) fn collect_provers(
    rules: &[CompiledRule<'_>],
    targets: &ProducerTargets,
    origins: &mut ProofOrigins<'_>,
    modules: &[ModuleInfo],
    paths_by_id: &FxHashMap<FileId, String>,
) -> ProverLeaks {
    let checked: Vec<usize> = rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule.rule.checks_exported_provers())
        .map(|(index, _)| index)
        .collect();
    let mut by_rule: FxHashMap<usize, FxHashMap<Origin, Prover>> = FxHashMap::default();
    if checked.is_empty() {
        return ProverLeaks {
            by_rule,
            names: Vec::new(),
        };
    }
    for module in modules {
        let file_id = module.file_id;
        for reference in module.import_binding_references.iter() {
            let (ImportBindingReferenceKind::InitializerCall, Some(name), None) = (
                reference.kind,
                reference.declared_name.as_deref(),
                reference.through.as_deref(),
            ) else {
                continue;
            };
            let Some(site) = module
                .imported_call_sites
                .iter()
                .find(|site| site.span_start == reference.span_start)
            else {
                continue;
            };
            let origin = origins.site_origin(file_id, site);
            for &index in &checked {
                let Some(rule_targets) = targets.by_rule.get(&index) else {
                    continue;
                };
                if matches!(
                    gdp::admitted_site(&rules[index], rule_targets, &origin, site),
                    SiteMatch::Factory(_)
                ) {
                    by_rule.entry(index).or_default().insert(
                        Origin::Local(file_id, vec![name.to_owned()]),
                        Prover {
                            name: name.to_owned(),
                            file: paths_by_id.get(&file_id).cloned().unwrap_or_default(),
                        },
                    );
                }
            }
        }
    }
    let mut leaks = ProverLeaks {
        by_rule,
        names: Vec::new(),
    };
    leaks.names = exported_prover_names(&leaks, origins);
    leaks
}

fn is_prover(leaks: &ProverLeaks, origin: &Origin) -> bool {
    leaks
        .by_rule
        .values()
        .any(|provers| provers.contains_key(origin))
}

/// The exported names that can carry a prover: the names of direct exports
/// of a prover, plus the names that renaming re-exports give them.
fn exported_prover_names(leaks: &ProverLeaks, origins: &mut ProofOrigins<'_>) -> Vec<String> {
    let modules = origins.sorted_modules();
    let mut names: FxHashSet<String> = FxHashSet::default();
    for module in &modules {
        for export in module.exports.iter().filter(|export| !export.is_type_only) {
            let exported = export.name.to_string();
            let local = export
                .local_name
                .clone()
                .unwrap_or_else(|| exported.clone());
            if is_prover(leaks, &Origin::Local(module.file_id, vec![local])) {
                names.insert(exported);
            }
        }
    }
    for _ in 0..MAX_NAME_PASSES {
        let mut added = false;
        for module in &modules {
            for re_export in &module.re_exports {
                let info = &re_export.info;
                if info.is_type_only
                    || info.imported_name == "*"
                    || names.contains(&info.exported_name)
                    || !names.contains(&info.imported_name)
                {
                    continue;
                }
                let origin = origins.target_origin(
                    &info.source,
                    &re_export.target,
                    std::slice::from_ref(&info.imported_name),
                    0,
                );
                if is_prover(leaks, &origin) {
                    names.insert(info.exported_name.clone());
                    added = true;
                }
            }
        }
        if !added {
            break;
        }
    }
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort_unstable();
    names
}

/// One exported or re-exported prover in the scanned file.
struct Leak {
    span_start: u32,
    matched: String,
    message: String,
}

/// Report the exports and re-exports of provers in one file.
pub(super) fn collect_prover_leak_violations(
    input: &mut PolicyCollectionInput<'_>,
    origins: &mut ProofOrigins<'_>,
    leaks: &ProverLeaks,
    relative: &str,
) {
    if leaks.is_empty() {
        return;
    }
    for (index, rule) in input.in_scope {
        let Some(provers) = leaks.by_rule.get(index) else {
            continue;
        };
        let found = file_leaks(input, origins, leaks, provers, rule, relative);
        push_leaks(input, rule, found);
    }
}

fn file_leaks(
    input: &PolicyCollectionInput<'_>,
    origins: &mut ProofOrigins<'_>,
    leaks: &ProverLeaks,
    provers: &FxHashMap<Origin, Prover>,
    rule: &CompiledRule<'_>,
    relative: &str,
) -> Vec<Leak> {
    let file_id = input.node.file_id;
    let mut found = Vec::new();
    let Some(module) = origins.module(file_id) else {
        return found;
    };
    for export in module.exports.iter().filter(|export| !export.is_type_only) {
        let exported = export.name.to_string();
        let local = export
            .local_name
            .clone()
            .unwrap_or_else(|| exported.clone());
        if let Some(prover) = provers.get(&Origin::Local(file_id, vec![local])) {
            found.push(Leak {
                span_start: export.span.start,
                matched: format!("exported prover {exported}"),
                message: format!(
                    "Do not export the prover `{}`. It creates proofs without the check. \
                     Export the proof type and the check function.",
                    prover.name
                ),
            });
        }
    }
    if rule
        .allowed_files
        .iter()
        .any(|matcher| matcher.is_match(relative))
    {
        return found;
    }
    let allowed = rule.rule.allowed_files.join(", ");
    for re_export in &module.re_exports {
        let info = &re_export.info;
        if info.is_type_only {
            continue;
        }
        let probes: &[String] = if info.imported_name == "*" {
            &leaks.names
        } else {
            std::slice::from_ref(&info.imported_name)
        };
        for name in probes {
            let origin = origins.target_origin(
                &info.source,
                &re_export.target,
                std::slice::from_ref(name),
                0,
            );
            let Some(prover) = provers.get(&origin) else {
                continue;
            };
            let exported = match (info.imported_name.as_str(), info.exported_name.as_str()) {
                ("*", "*") => name.clone(),
                ("*", namespace) => format!("{namespace}.{name}"),
                (_, exported) => exported.to_owned(),
            };
            found.push(Leak {
                span_start: info.span.start,
                matched: format!("re-exported prover {exported}"),
                message: format!(
                    "This re-export makes the prover `{}` of {} available outside the allowed \
                     producer files: {allowed}. Export the proof type and the check function.",
                    prover.name, prover.file
                ),
            });
        }
    }
    found
}

fn push_leaks(input: &mut PolicyCollectionInput<'_>, rule: &CompiledRule<'_>, found: Vec<Leak>) {
    let Some(severity) = wire_severity(rule.effective_severity(input.master)) else {
        return;
    };
    let file_id = input.node.file_id;
    for leak in found {
        let (line, col) =
            byte_offset_to_line_col(input.line_offsets_by_file, file_id, leak.span_start);
        if input
            .suppressions
            .is_policy_suppressed(file_id, line, rule.pack, &rule.rule.id)
        {
            continue;
        }
        input.violations.push(PolicyViolation {
            path: input.node.path.clone(),
            line,
            col,
            pack: rule.pack.to_owned(),
            rule_id: rule.rule.id.clone(),
            kind: gdp::output_kind(rule.rule.kind),
            matched: leak.matched,
            severity,
            message: rule.rule.message.clone().or(Some(leak.message)),
        });
    }
}
