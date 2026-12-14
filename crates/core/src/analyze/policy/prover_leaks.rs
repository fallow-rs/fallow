//! Exported provers of proof producer rules (`noExportedProvers`).
//!
//! A prover is the value that a factory call of a rule returns and that a
//! top-level `const` declarator or a default export keeps:
//! `const Admin = defineProof("Admin")` or
//! `export default defineProof("Admin")`. The factory can be imported or
//! declared in the same module. Code can assign a `let` binding again, so a
//! `let` binding is not a prover. Code
//! that holds a prover mints proofs without the check, so the rule reports
//! each export of a prover, and each re-export outside `allowedFiles` that
//! forwards one, also through `export *`, `export * as ns` and barrel
//! chains.
//!
//! The forward pass starts at each export of a prover and follows the
//! re-export edges that point at the exporting module. The pass keeps an
//! edge only when the origin of the new export path in the re-exporting
//! module is the prover itself. A local export that shadows a star export,
//! two star exports that conflict, and `default` through `export *` all
//! fail that check, as they do at runtime.

use fallow_types::extract::{ImportedCallSite, ModuleInfo};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::FileId;
use crate::resolve::ResolvedReExport;

use super::gdp::{self, Origin, ProducerTargets, ProofOrigins, SiteMatch};
use super::{
    CompiledRule, PolicyCollectionInput, PolicyViolation, byte_offset_to_line_col, wire_severity,
};

/// The longest export path that the forward pass follows. Each
/// `export * as ns` adds one segment, so a cycle of namespace re-exports
/// stops here.
const MAX_PATH_SEGMENTS: usize = 4;

/// The most re-export edges that the forward pass keeps. Several namespace
/// re-exports in a cycle multiply the export paths at each segment, so an
/// untrusted project can make the path count grow fast below
/// [`MAX_PATH_SEGMENTS`]. The pass stops at this budget and logs a warning.
const MAX_FORWARD_STEPS: usize = 100_000;

/// One prover: the top-level binding or the default export that keeps a
/// factory call result.
struct Prover {
    name: String,
    file: String,
}

/// A re-export that forwards a prover under `path`, for example
/// `["Admin"]` or `["api", "Admin"]`.
struct Forward {
    origin: Origin,
    path: Vec<String>,
    span_start: u32,
}

/// The provers of every rule that reports exported provers, and the
/// re-exports that forward them.
pub(super) struct ProverLeaks {
    /// Prover origins by compiled rule index.
    by_rule: FxHashMap<usize, FxHashMap<Origin, Prover>>,
    /// The re-exports that forward a prover, by the file that holds them.
    forwards: FxHashMap<FileId, Vec<Forward>>,
}

impl ProverLeaks {
    pub(super) fn is_empty(&self) -> bool {
        self.by_rule.is_empty()
    }
}

/// Find the provers of each rule that reports exported provers, and the
/// re-exports that forward them.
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
    if !checked.is_empty() {
        let scan = ProverScan {
            rules,
            targets,
            checked: &checked,
            paths_by_id,
        };
        for module in modules {
            collect_module_provers(&scan, origins, module, &mut by_rule);
        }
    }
    let forwards = if by_rule.is_empty() {
        FxHashMap::default()
    } else {
        forward_provers(&by_rule, origins)
    };
    ProverLeaks { by_rule, forwards }
}

struct ProverScan<'s> {
    rules: &'s [CompiledRule<'s>],
    targets: &'s ProducerTargets,
    checked: &'s [usize],
    paths_by_id: &'s FxHashMap<FileId, String>,
}

fn collect_module_provers(
    scan: &ProverScan<'_>,
    origins: &mut ProofOrigins<'_>,
    module: &ModuleInfo,
    by_rule: &mut FxHashMap<usize, FxHashMap<Origin, Prover>>,
) {
    let Some(facts) = module.proof_facts.as_deref() else {
        return;
    };
    let file_id = module.file_id;
    let held: Vec<(&str, u32)> = facts
        .call_declarators
        .iter()
        .filter(|declarator| declarator.is_const)
        .map(|declarator| (&*declarator.name, declarator.call_span_start))
        .chain(facts.default_export_call.map(|start| ("default", start)))
        .collect();
    if held.is_empty() {
        return;
    }
    let local_sites: FxHashMap<u32, (ImportedCallSite, Origin)> =
        if scan.targets.declares_factory(file_id) {
            gdp::local_factory_sites(module, file_id)
                .into_iter()
                .map(|(site, origin)| (site.span_start, (site, origin)))
                .collect()
        } else {
            FxHashMap::default()
        };
    let imported: FxHashMap<u32, &ImportedCallSite> = module
        .imported_call_sites
        .iter()
        .map(|site| (site.span_start, site))
        .collect();
    for (name, start) in held {
        let (site, origin) = if let Some(site) = imported.get(&start) {
            (*site, origins.site_origin(file_id, site))
        } else if let Some((site, origin)) = local_sites.get(&start) {
            (site, origin.clone())
        } else {
            continue;
        };
        for &index in scan.checked {
            let Some(rule_targets) = scan.targets.by_rule.get(&index) else {
                continue;
            };
            if matches!(
                gdp::admitted_site(&scan.rules[index], rule_targets, &origin, site),
                SiteMatch::Factory(_)
            ) {
                by_rule.entry(index).or_default().insert(
                    Origin::Local(file_id, vec![name.to_owned()]),
                    Prover {
                        name: name.to_owned(),
                        file: scan.paths_by_id.get(&file_id).cloned().unwrap_or_default(),
                    },
                );
            }
        }
    }
}

/// The exported name of `export` and the local binding that it reads.
fn export_names(export: &fallow_types::extract::ExportInfo) -> (String, String) {
    let exported = export.name.to_string();
    let local = export.local_name().unwrap_or(&exported).to_owned();
    (exported, local)
}

/// Follow every export of a prover along the re-export edges that point at
/// the exporting module, and keep each edge whose new export path still
/// resolves to the prover.
fn forward_provers(
    by_rule: &FxHashMap<usize, FxHashMap<Origin, Prover>>,
    origins: &mut ProofOrigins<'_>,
) -> FxHashMap<FileId, Vec<Forward>> {
    let modules = origins.sorted_modules();
    let importers = re_export_importers(&modules);
    let mut work = prover_exports(&modules, by_rule);
    let mut seen: FxHashSet<(FileId, Vec<String>)> = work
        .iter()
        .map(|(file, path, _)| (*file, path.clone()))
        .collect();
    let mut forwards: FxHashMap<FileId, Vec<Forward>> = FxHashMap::default();
    let mut steps = 0usize;
    'walk: while let Some((file, path, origin)) = work.pop() {
        for &(barrel, re_export) in importers.get(&file).into_iter().flatten() {
            let Some(next) = forwarded_path(re_export, &path) else {
                continue;
            };
            if next.len() > MAX_PATH_SEGMENTS
                || seen.contains(&(barrel, next.clone()))
                || origins.module_export_origin(barrel, &next) != origin
            {
                continue;
            }
            steps += 1;
            if steps > MAX_FORWARD_STEPS {
                tracing::warn!(
                    "proof producer rules: the re-exports of provers exceed {MAX_FORWARD_STEPS} \
                     forwarding steps; fallow reports only the re-exports that it reached"
                );
                break 'walk;
            }
            seen.insert((barrel, next.clone()));
            forwards.entry(barrel).or_default().push(Forward {
                origin: origin.clone(),
                path: next.clone(),
                span_start: re_export.info.span.start,
            });
            work.push((barrel, next, origin.clone()));
        }
    }
    for list in forwards.values_mut() {
        list.sort_by(|a, b| (a.span_start, &a.path).cmp(&(b.span_start, &b.path)));
    }
    forwards
}

/// The value re-exports that point at each module, with the module that
/// holds each one.
fn re_export_importers<'m>(
    modules: &[&'m crate::resolve::ResolvedModule],
) -> FxHashMap<FileId, Vec<(FileId, &'m ResolvedReExport)>> {
    let mut importers: FxHashMap<FileId, Vec<(FileId, &ResolvedReExport)>> = FxHashMap::default();
    for module in modules {
        for re_export in module
            .re_exports
            .iter()
            .filter(|re_export| !re_export.info.is_type_only)
        {
            if let Some(target) = re_export.target.internal_file_id() {
                importers
                    .entry(target)
                    .or_default()
                    .push((module.file_id, re_export));
            }
        }
    }
    importers
}

/// Each value export of a prover, as the module, the exported name and the
/// prover origin.
fn prover_exports(
    modules: &[&crate::resolve::ResolvedModule],
    by_rule: &FxHashMap<usize, FxHashMap<Origin, Prover>>,
) -> Vec<(FileId, Vec<String>, Origin)> {
    let mut exports = Vec::new();
    for module in modules {
        for export in module
            .exports
            .iter()
            .filter(|export| !export.is_type_only())
        {
            let (exported, local) = export_names(export);
            let origin = Origin::Local(module.file_id, vec![local]);
            if by_rule
                .values()
                .any(|provers| provers.contains_key(&origin))
            {
                exports.push((module.file_id, vec![exported], origin));
            }
        }
    }
    exports
}

/// The export path in the re-exporting module of a value that the target
/// module exports under `path`, or `None` when the re-export does not
/// forward it.
fn forwarded_path(re_export: &ResolvedReExport, path: &[String]) -> Option<Vec<String>> {
    let info = &re_export.info;
    let (first, rest) = path.split_first()?;
    if gdp::is_whole_module_reexport(info) {
        if info.exported_name == "*" {
            // `export *` never forwards the default export.
            return (first != "default").then(|| path.to_vec());
        }
        return Some(
            std::iter::once(info.exported_name.clone())
                .chain(path.iter().cloned())
                .collect(),
        );
    }
    (info.imported_name == *first).then(|| {
        std::iter::once(info.exported_name.clone())
            .chain(rest.iter().cloned())
            .collect()
    })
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
    origins: &ProofOrigins<'_>,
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
    origins: &ProofOrigins<'_>,
    leaks: &ProverLeaks,
    provers: &FxHashMap<Origin, Prover>,
    rule: &CompiledRule<'_>,
    relative: &str,
) -> Vec<Leak> {
    let file_id = input.node.file_id;
    let mut found = Vec::new();
    if let Some(module) = origins.module(file_id) {
        for export in module
            .exports
            .iter()
            .filter(|export| !export.is_type_only())
        {
            let (exported, local) = export_names(export);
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
    }
    if rule
        .allowed_files
        .iter()
        .any(|matcher| matcher.is_match(relative))
    {
        return found;
    }
    let allowed = rule.rule.allowed_files.join(", ");
    for forward in leaks.forwards.get(&file_id).into_iter().flatten() {
        let Some(prover) = provers.get(&forward.origin) else {
            continue;
        };
        found.push(Leak {
            span_start: forward.span_start,
            matched: format!("re-exported prover {}", forward.path.join(".")),
            message: format!(
                "This re-export makes the prover `{}` of {} available outside the allowed \
                 producer files: {allowed}. Export the proof type and the check function.",
                prover.name, prover.file
            ),
        });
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
