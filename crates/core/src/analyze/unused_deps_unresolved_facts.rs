//! The imports without a target: the `unresolved-import` findings, and the
//! facts that `fallow fix` reads.

use std::path::Path;

use rustc_hash::FxHashSet;

use fallow_config::ResolvedConfig;
use fallow_types::discover::FileId;
use fallow_types::extract::{ImportInfo, ImportedName};

use super::super::gitignored_targets::GitignoredTargets;
use super::super::predicates::is_builtin_module;
use super::unresolved_filters::{
    UnresolvedImportFilters, spec_is_ignored, spec_is_provided, unresolved_import_suppressed,
};
use super::{LineOffsetsMap, byte_offset_to_line_col, compile_provided_dependency_rules};
use crate::plugins::{CheckedAliasPrefix, ProvidedDependencyRule};
use crate::resolve::{
    ResolveResult, ResolvedModule, ResolvedSourceEdge, has_url_scheme, is_bare_specifier,
};
use crate::results::{UnresolvedImport, UnresolvedImportFact, UnresolvedRead};
use crate::suppress::SuppressionContext;

/// The inputs of [`find_unresolved_imports`].
#[derive(Clone, Copy)]
pub struct UnresolvedImportInput<'a> {
    pub resolved_modules: &'a [ResolvedModule],
    pub config: &'a ResolvedConfig,
    pub suppressions: &'a SuppressionContext<'a>,
    pub virtual_prefixes: &'a [&'a str],
    pub generated_patterns: &'a [&'a str],
    pub generated_type_prefixes: &'a [&'a str],
    pub checked_alias_prefixes: &'a [CheckedAliasPrefix],
    pub provided_dependencies: &'a [ProvidedDependencyRule],
    pub line_offsets_by_file: &'a LineOffsetsMap<'a>,
    /// The packages that the manifests of the project declare.
    pub declared_deps: &'a FxHashSet<String>,
    /// False when the `unresolved-import` rule is off. The detector then
    /// returns no finding and marks no suppression as used.
    pub report: bool,
}

/// The findings of the `unresolved-import` rule, and the facts behind them.
#[derive(Default)]
pub struct UnresolvedImports {
    pub findings: Vec<UnresolvedImport>,
    pub facts: Vec<UnresolvedImportFact>,
}

/// Resolve the anchor `(line, col)` plus the specifier column for an edge.
///
/// The finding anchors on the source specifier (the string the user must
/// edit) when the extractor recorded its span. A multi-line statement
/// extracts one edge per binding line, so anchoring on the declaration span
/// would point at an arbitrary binding instead of the specifier. When the
/// specifier sits on the declaration line, the declaration column is kept so
/// single-line reporting is unchanged.
fn unresolved_import_location(
    edge: &ResolvedSourceEdge<'_>,
    file_id: FileId,
    line_offsets_by_file: &LineOffsetsMap<'_>,
) -> (u32, u32, u32) {
    let (line, col) = byte_offset_to_line_col(line_offsets_by_file, file_id, edge.span().start);

    let source_span = edge.source_span();
    if source_span.end > source_span.start {
        let (specifier_line, specifier_col) =
            byte_offset_to_line_col(line_offsets_by_file, file_id, source_span.start);
        if specifier_line == line {
            (line, col, specifier_col)
        } else {
            (specifier_line, specifier_col, specifier_col)
        }
    } else {
        (line, col, col)
    }
}

/// What an edge of `module` reads from its target.
fn reads(edge: &ResolvedSourceEdge<'_>, module: &ResolvedModule) -> Vec<UnresolvedRead> {
    let read = match edge {
        ResolvedSourceEdge::Import(import) => match import.info.imported_name() {
            ImportedName::Named(name) => import_read(module, &import.info, name),
            ImportedName::Default => import_read(module, &import.info, "default"),
            ImportedName::Namespace => {
                return namespace_reads(module, &import.info);
            }
            ImportedName::SideEffect => UnresolvedRead::SideEffect,
        },
        ResolvedSourceEdge::ReExport(re_export) => match (
            re_export.info.imported_name.as_str(),
            re_export.info.exported_name.as_str(),
        ) {
            ("*", "*") => UnresolvedRead::Star,
            ("*", _) => UnresolvedRead::Namespace,
            (name, _) if edge.is_type_only() => UnresolvedRead::Member(name.to_owned()),
            (name, _) if is_javascript(&module.path) => UnresolvedRead::Value(name.to_owned()),
            (name, _) => UnresolvedRead::Name(name.to_owned()),
        },
    };
    vec![read]
}

/// The read of the export `name` by an import binding.
///
/// In a TypeScript file, a declaration in another file can supply a type, and a
/// value reference can belong to another variable or to `export { name }`. So a
/// name with a type reference is optional, and the other names can be a type or
/// a value. In a JavaScript file, each import reads a value.
fn import_read(module: &ResolvedModule, import: &ImportInfo, name: &str) -> UnresolvedRead {
    let name = name.to_owned();
    if import.is_type_only
        || is_call(import)
        || module
            .type_referenced_import_bindings
            .iter()
            .any(|local| local == import.local_name())
    {
        UnresolvedRead::Member(name)
    } else if is_javascript(&module.path) {
        UnresolvedRead::Value(name)
    } else {
        UnresolvedRead::Name(name)
    }
}

fn is_javascript(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("js" | "jsx" | "mjs" | "cjs")
    )
}

/// The members that `module` reads from a namespace binding. The list also has
/// the full namespace when the object can go to code that the list does not
/// show. The graph narrows the namespace imports with a target by the same facts.
///
/// A `require()` or `import()` binding always gives the full namespace. The
/// extractor finds the full use of such a binding only after its declaration,
/// so a function above the declaration can pass the object on without a record.
fn namespace_reads(module: &ResolvedModule, import: &ImportInfo) -> Vec<UnresolvedRead> {
    let local = import.local_name();
    let is_call = is_call(import);
    let escapes = is_call
        || local.is_empty()
        || module.whole_object_uses.iter().any(|name| name == local)
        || module
            .exports
            .iter()
            .any(|export| export.local_name() == Some(local))
        || module
            .namespace_object_aliases
            .iter()
            .any(|alias| alias.namespace_local == local);
    let mut reads: Vec<UnresolvedRead> = module
        .member_accesses
        .iter()
        .filter(|access| !local.is_empty() && access.object == local)
        // The binding can hold the promise of an `import()`.
        .filter(|access| !is_call || !is_promise_method(&access.member))
        .map(|access| UnresolvedRead::Member(access.member.clone()))
        .collect();
    if escapes || reads.is_empty() {
        reads.push(UnresolvedRead::Namespace);
    }
    reads
}

/// Whether the import is a `require()` or `import()` call. The span of a call
/// contains the source. The span of an import specifier ends before it.
fn is_call(import: &ImportInfo) -> bool {
    import.span.end > import.source_span.start
}

fn is_promise_method(name: &str) -> bool {
    matches!(name, "then" | "catch" | "finally")
}

/// Whether an alias config can map `spec` to a file. A relative path, an
/// absolute path and a URL need no alias config.
fn can_be_alias(spec: &str) -> bool {
    is_bare_specifier(spec) && !has_url_scheme(spec)
}

/// The facts of one module, without duplicates.
struct ModuleFacts<'a> {
    module: &'a ResolvedModule,
    seen: FxHashSet<(&'a str, UnresolvedRead)>,
    facts: Vec<UnresolvedImportFact>,
}

impl<'a> ModuleFacts<'a> {
    fn add(
        &mut self,
        specifier: &'a str,
        edge: &ResolvedSourceEdge<'_>,
        is_unresolved: bool,
        can_be_alias: bool,
    ) {
        for read in reads(edge, self.module) {
            if self.seen.insert((specifier, read.clone())) {
                self.facts.push(UnresolvedImportFact {
                    path: self.module.path.clone(),
                    specifier: specifier.to_owned(),
                    read,
                    is_unresolved,
                    can_be_alias,
                });
            }
        }
    }
}

/// The project data that each module needs to classify its imports.
struct Detector<'a> {
    input: &'a UnresolvedImportInput<'a>,
    filters: UnresolvedImportFilters<'a>,
    gitignored: GitignoredTargets<'a>,
}

/// Find the imports that have no target.
pub fn find_unresolved_imports(input: &UnresolvedImportInput<'_>) -> UnresolvedImports {
    let compiled_provided_rules = compile_provided_dependency_rules(input.provided_dependencies);
    let mut detector = Detector {
        input,
        filters: UnresolvedImportFilters {
            config: input.config,
            virtual_prefixes: input.virtual_prefixes,
            generated_patterns: input.generated_patterns,
            generated_type_prefixes: input.generated_type_prefixes,
            checked_alias_prefixes: input.checked_alias_prefixes,
            provided_rules: &compiled_provided_rules,
        },
        gitignored: GitignoredTargets::new(&input.config.root),
    };
    let mut found = UnresolvedImports::default();
    for module in input.resolved_modules {
        detector.add_module(module, &mut found);
    }
    found
}

impl Detector<'_> {
    fn add_module(&mut self, module: &ResolvedModule, found: &mut UnresolvedImports) {
        // A multi-binding re-export statement yields one edge per binding, all
        // with the same unresolvable specifier. Report each specifier once per
        // module, anchored on the first edge in source order. The dedup key is
        // claimed before the suppression check so one suppression on the
        // anchored statement retires the whole specifier instead of moving the
        // finding to the next binding or statement.
        let mut reported_specs: FxHashSet<&str> = FxHashSet::default();
        let mut facts = ModuleFacts {
            module,
            seen: FxHashSet::default(),
            facts: Vec::new(),
        };
        for edge in module.all_resolved_source_edges() {
            let spec = match edge.target() {
                ResolveResult::Unresolvable(spec) => spec.as_str(),
                ResolveResult::NpmPackage(package) | ResolveResult::CommonJsNpmPackage(package) => {
                    if self.can_be_scoped_alias(module, &edge, package) {
                        facts.add(edge.source_specifier(), &edge, false, true);
                    }
                    continue;
                }
                _ => continue,
            };
            let is_known = reported_specs.contains(spec);
            if !is_known && spec_is_provided(spec, &module.path, edge.is_type_only(), &self.filters)
            {
                continue;
            }
            if !is_known && self.is_expected(module, spec) {
                if can_be_alias(spec) {
                    facts.add(spec, &edge, false, true);
                }
                continue;
            }
            facts.add(spec, &edge, true, can_be_alias(spec));
            if reported_specs.insert(spec) && self.input.report {
                found.findings.extend(self.finding(module, &edge, spec));
            }
        }
        found.facts.append(&mut facts.facts);
    }

    /// Whether an undeclared package can be an alias: `@app/*` has the form of
    /// a package name.
    fn can_be_scoped_alias(
        &self,
        module: &ResolvedModule,
        edge: &ResolvedSourceEdge<'_>,
        package: &str,
    ) -> bool {
        let spec = edge.source_specifier();
        !self.input.declared_deps.contains(package)
            && !is_builtin_module(spec)
            && !spec_is_provided(spec, &module.path, edge.is_type_only(), &self.filters)
    }

    /// Whether the config or a gitignore rule accepts that `spec` has no target.
    fn is_expected(&mut self, module: &ResolvedModule, spec: &str) -> bool {
        spec_is_ignored(spec, self.input.config)
            || self.gitignored.ignores_missing_target(&module.path, spec)
            || module
                .missing_export_targets
                .iter()
                .find(|target| target.specifier == *spec)
                .is_some_and(|target| self.gitignored.ignores_missing_paths(&target.paths))
    }

    /// The finding of an import, unless a comment suppresses it.
    fn finding(
        &self,
        module: &ResolvedModule,
        edge: &ResolvedSourceEdge<'_>,
        spec: &str,
    ) -> Option<UnresolvedImport> {
        let line_offsets = self.input.line_offsets_by_file;
        let (line, col, specifier_col) =
            unresolved_import_location(edge, module.file_id, line_offsets);
        let is_suppressed = unresolved_import_suppressed(
            self.input.suppressions,
            edge,
            module.file_id,
            line,
            line_offsets,
        );
        (!is_suppressed).then(|| UnresolvedImport {
            path: module.path.clone(),
            specifier: spec.to_owned(),
            line,
            col,
            specifier_col,
        })
    }
}
