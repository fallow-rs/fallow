//! Shared server-only module predicate for the Next.js RSC detectors.
//!
//! A module is SERVER-ONLY when it carries a `"use server"` directive, imports
//! the `server-only` poison package (or another known server-only package), or
//! imports a named server-only Next.js API from `next/headers`. The predicate
//! is deliberately conservative (false-negative-preferring): a generic "DB
//! client" or any package-name guess is NOT here, because there is no clean
//! syntactic sink for it.
//!
//! The import-based half ([`imports_server_only_code`]) is shared between the
//! `security` client/server-leak detector and the `mixed_client_server_barrel`
//! detector so the server-only definition (the [`SERVER_ONLY_PACKAGES`] list
//! and `next/headers` named-import handling) never drifts. The `"use server"`
//! directive is NOT a server-only marker for the security detector: a
//! `"use server"` module imported from a `"use client"` file is the sanctioned
//! Server Action pattern (the bundler replaces the import with an action
//! reference; the body never enters the client bundle), so only
//! [`is_server_only_module`] (used by the barrel detector) includes it.

use fallow_types::extract::{ImportInfo, ImportedName, ModuleInfo, ReExportInfo};

use crate::resolve::ResolvedImport;

/// The React Server Components / Server Actions directive marking a module as
/// server-only.
const USE_SERVER: &str = "use server";

/// The canonical "poison" package: importing it makes a module fail the build
/// if it is ever bundled for the client. Its presence is a strong server-only
/// signal.
const SERVER_ONLY_POISON_PACKAGE: &str = "server-only";

/// Server-only package specifiers that mark a module as a server-only sink no
/// matter which name is imported. Deliberately conservative and narrow: a
/// generic "DB client" or any package-name guess is NOT here. The `node:` and
/// bare forms BOTH count, per the import-shape rule, so both are listed
/// explicitly. `next/headers` is handled separately ([`NEXT_HEADERS_SOURCE`] +
/// [`NEXT_HEADERS_SERVER_NAMES`]) because the sink is the specific server-only
/// named API, not the module path.
const SERVER_ONLY_PACKAGES: &[&str] = &[
    SERVER_ONLY_POISON_PACKAGE,
    "next/server",
    "node:fs",
    "fs",
    "node:fs/promises",
    "fs/promises",
    "node:child_process",
    "child_process",
];

/// The `next/headers` module specifier, gated on a named server-only import.
const NEXT_HEADERS_SOURCE: &str = "next/headers";

/// Server-only NAMED imports from `next/headers`. Importing any of these (named
/// or namespace member) is reaching server-only runtime APIs Next.js refuses to
/// run on the client. A bare side-effect `import "next/headers"` (no name) is
/// NOT flagged: without a named server-only binding it is just a module load,
/// the conservative no-false-positive choice.
const NEXT_HEADERS_SERVER_NAMES: &[&str] = &["cookies", "headers", "draftMode"];

/// Whether a single module qualifies as a server-only sink. Conservative: a
/// `"use server"` directive, an import of a known server-only package, or a
/// named server-only API from `next/headers`. The package check matches the
/// import specifier directly, so `node:fs` and bare `fs` both count.
///
/// Includes the directive check, so it is the right predicate for the barrel
/// detector; the security client/server-leak detector uses
/// [`imports_server_only_code`] instead (a `"use server"` import from a client
/// is the sanctioned Server Action boundary, not a leak).
#[must_use]
pub fn is_server_only_module(module: &ModuleInfo) -> bool {
    module.directives.iter().any(|d| d == USE_SERVER) || imports_server_only_code(module)
}

/// Whether a module LOADS server-only code through a static import or a
/// re-export: the `server-only` poison package, a Node server runtime module,
/// `next/server`, or a named server-only API from `next/headers`. It does not
/// see an `import()`: the analysis releases `ModuleInfo::dynamic_imports`
/// before this predicate runs, and the security scan reads the resolved
/// `import()` edges through [`server_only_loads`] instead. Deliberately
/// excludes the `"use server"` directive: a Server Action module is MEANT to be
/// imported by client components, so the directive alone is not a server-only
/// signal for the client/server-leak rule. The
/// predicate is module-level and does not inspect export shape. The security
/// BFS stops at an all-action `"use server"` module
/// (`ModuleInfo::is_server_action_module`), so this predicate only reaches a
/// `"use server"` module that has a non-action value export.
#[must_use]
pub fn imports_server_only_code(module: &ModuleInfo) -> bool {
    server_only_loads(module, &[]).next().is_some()
}

/// The `import_span` start that the module graph gives to the edge of every
/// re-export (`export { x } from './y'`).
pub const RE_EXPORT_EDGE_SPAN_START: u32 = 0;

/// One place where a module loads a server-only module: a static import, a
/// re-export, or an `import()` expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerOnlyLoad<'a> {
    /// The module specifier as the code writes it, such as `node:fs`.
    pub specifier: &'a str,
    /// The `import_span` start that the graph gives to the edge of the load:
    /// the specifier span start of an import, 0 for a re-export, and the
    /// expression start of an `import()`. A route split and the `next/dynamic`
    /// client-only set record the loads that they skip by this offset. An
    /// external target such as `node:fs` has no graph edge, but the offset
    /// still identifies the load.
    pub edge_span_start: u32,
    /// The byte offset that a finding points at.
    pub site_start: u32,
}

/// Each static import, re-export and `import()` of a module that loads
/// server-only code, in that order. A re-export or an `import()` loads the
/// module as a static import does, so the bundler puts it in the client
/// bundle too.
///
/// `dynamic_imports` are the resolved `import()` edges of the module
/// (`ResolvedModule::resolved_dynamic_imports`). The analysis releases
/// `ModuleInfo::dynamic_imports` after resolution, so the resolved edges are
/// the only record of an `import()` at this stage. Resolution drops the
/// `import()` calls that fallow adds itself for a bare specifier.
pub fn server_only_loads<'a>(
    module: &'a ModuleInfo,
    dynamic_imports: &'a [ResolvedImport],
) -> impl Iterator<Item = ServerOnlyLoad<'a>> {
    let imports = module
        .imports
        .iter()
        .filter(|import| is_server_only_import(import))
        .map(|import| ServerOnlyLoad {
            specifier: &import.source,
            edge_span_start: import.span.start,
            site_start: import.span.start,
        });
    let re_exports = module
        .re_exports
        .iter()
        .filter(|re_export| is_server_only_re_export(re_export))
        .map(|re_export| ServerOnlyLoad {
            specifier: &re_export.source,
            edge_span_start: RE_EXPORT_EDGE_SPAN_START,
            site_start: re_export.span.start,
        });
    let dynamic_imports = dynamic_imports
        .iter()
        .map(|dynamic| &dynamic.info)
        .filter(|info| is_server_only_import(info))
        .map(|info| ServerOnlyLoad {
            specifier: &info.source,
            edge_span_start: info.span.start,
            site_start: info.span.start,
        });
    imports.chain(re_exports).chain(dynamic_imports)
}

/// Whether a re-export loads server-only code. A type-only re-export loads no
/// code. For `next/headers`, only a server-only API or a star re-export
/// counts, as for an import.
fn is_server_only_re_export(re_export: &ReExportInfo) -> bool {
    if re_export.is_type_only {
        return false;
    }
    if SERVER_ONLY_PACKAGES.contains(&re_export.source.as_str()) {
        return true;
    }
    re_export.source == NEXT_HEADERS_SOURCE
        && (re_export.imported_name == "*"
            || NEXT_HEADERS_SERVER_NAMES.contains(&re_export.imported_name.as_str()))
}

/// Whether one import or one resolved `import()` loads server-only code: the
/// `server-only` poison package, a Node server runtime module, `next/server`,
/// or a named server-only API from `next/headers`. Resolution gives an
/// `import()` without a destructure a namespace binding, or a side-effect
/// binding when the code discards the value. A type-only import does not count:
/// `import type` loads no code. An inline `import { type X }` counts as
/// type-only too, although `verbatimModuleSyntax` keeps it as an empty
/// import of the module.
#[must_use]
fn is_server_only_import(import: &ImportInfo) -> bool {
    if import.is_type_only {
        return false;
    }
    // The specifier is matched directly, so both the `node:` and the bare
    // forms count.
    if SERVER_ONLY_PACKAGES.contains(&import.source.as_str()) {
        return true;
    }
    // A named (`import { cookies }`) or namespace (`import * as h`) import of
    // `next/headers`. A bare side-effect import does not match.
    import.source == NEXT_HEADERS_SOURCE && is_next_headers_server_import(&import.imported_name)
}

/// Whether an import binding from `next/headers` names a server-only API. A
/// named import of `cookies` / `headers` / `draftMode` matches; a namespace
/// import (`import * as headers from "next/headers"`) matches conservatively
/// because any member access could be a server-only API. A side-effect or
/// default import does not match.
fn is_next_headers_server_import(name: &ImportedName) -> bool {
    match name {
        ImportedName::Named(named) => NEXT_HEADERS_SERVER_NAMES.contains(&named.as_str()),
        ImportedName::Namespace => true,
        ImportedName::Default | ImportedName::SideEffect => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::FileId;
    use fallow_types::extract::{ImportInfo, ModuleInfo, VisibilityTag};

    fn empty_module() -> ModuleInfo {
        ModuleInfo::empty(FileId(0))
    }

    fn module_with_import(source: &str, imported: ImportedName) -> ModuleInfo {
        let mut module = empty_module();
        module.imports.push(ImportInfo {
            source: source.to_string(),
            imported_name: imported,
            local_name: "x".to_string(),
            is_type_only: false,
            is_type_only_star: false,
            from_style: false,
            span: oxc_span::Span::new(0, 10),
            source_span: oxc_span::Span::new(0, 10),
            statement_span: oxc_span::Span::default(),
        });
        module
    }

    #[test]
    fn use_server_directive_is_server_only() {
        let mut module = empty_module();
        module.directives.push(USE_SERVER.to_string());
        assert!(is_server_only_module(&module));
    }

    #[test]
    fn use_server_directive_alone_does_not_import_server_only_code() {
        let mut module = empty_module();
        module.directives.push(USE_SERVER.to_string());
        assert!(!imports_server_only_code(&module));
    }

    #[test]
    fn use_server_module_importing_node_fs_still_imports_server_only_code() {
        let mut module = module_with_import("node:fs", ImportedName::Named("readFile".to_string()));
        module.directives.push(USE_SERVER.to_string());
        assert!(imports_server_only_code(&module));
    }

    #[test]
    fn server_only_poison_package_is_server_only() {
        let module = module_with_import(SERVER_ONLY_POISON_PACKAGE, ImportedName::SideEffect);
        assert!(is_server_only_module(&module));
    }

    #[test]
    fn node_fs_and_bare_fs_both_count() {
        assert!(is_server_only_module(&module_with_import(
            "node:fs",
            ImportedName::Named("readFileSync".to_string()),
        )));
        assert!(is_server_only_module(&module_with_import(
            "fs",
            ImportedName::Named("readFileSync".to_string()),
        )));
    }

    #[test]
    fn next_headers_named_server_api_counts() {
        assert!(is_server_only_module(&module_with_import(
            NEXT_HEADERS_SOURCE,
            ImportedName::Named("cookies".to_string()),
        )));
    }

    #[test]
    fn next_headers_side_effect_import_does_not_count() {
        assert!(!is_server_only_module(&module_with_import(
            NEXT_HEADERS_SOURCE,
            ImportedName::SideEffect,
        )));
    }

    #[test]
    fn plain_utility_module_is_not_server_only() {
        let module = module_with_import("./format", ImportedName::Named("formatDate".to_string()));
        assert!(!is_server_only_module(&module));
    }

    #[test]
    fn type_only_import_of_a_server_only_package_is_not_server_only() {
        let mut module = module_with_import("node:fs", ImportedName::Named("Stats".to_string()));
        module.imports[0].is_type_only = true;
        assert!(!imports_server_only_code(&module));
        assert!(!is_server_only_module(&module));
    }

    #[test]
    fn type_only_import_of_next_headers_is_not_server_only() {
        for imported in [
            ImportedName::Named("cookies".to_string()),
            ImportedName::Namespace,
        ] {
            let mut module = module_with_import("next/headers", imported);
            module.imports[0].is_type_only = true;
            assert!(!imports_server_only_code(&module));
        }
    }

    fn module_with_re_export(source: &str, imported: &str, is_type_only: bool) -> ModuleInfo {
        let mut module = empty_module();
        module.re_exports.push(ReExportInfo {
            source: source.to_string(),
            imported_name: imported.to_string(),
            exported_name: imported.to_string(),
            is_type_only,
            span: oxc_span::Span::new(9, 19),
            statement_span: oxc_span::Span::new(0, 36),
            source_span: oxc_span::Span::new(27, 36),
            visibility: VisibilityTag::None,
            expected_unused_reason: None,
        });
        module
    }

    #[test]
    fn a_re_export_of_a_server_only_package_is_a_load_on_the_re_export_edge() {
        let module = module_with_re_export("node:fs", "existsSync", false);
        let loads: Vec<_> = server_only_loads(&module, &[]).collect();
        assert_eq!(
            loads,
            vec![ServerOnlyLoad {
                specifier: "node:fs",
                edge_span_start: RE_EXPORT_EDGE_SPAN_START,
                site_start: 9,
            }]
        );
        assert!(imports_server_only_code(&module));
    }

    #[test]
    fn a_type_only_re_export_is_not_a_load() {
        let module = module_with_re_export("node:fs", "Stats", true);
        assert!(!imports_server_only_code(&module));
    }

    #[test]
    fn a_next_headers_re_export_counts_only_for_a_server_api_or_a_star() {
        assert!(imports_server_only_code(&module_with_re_export(
            NEXT_HEADERS_SOURCE,
            "cookies",
            false,
        )));
        assert!(imports_server_only_code(&module_with_re_export(
            NEXT_HEADERS_SOURCE,
            "*",
            false,
        )));
        assert!(!imports_server_only_code(&module_with_re_export(
            NEXT_HEADERS_SOURCE,
            "userAgent",
            false,
        )));
    }

    #[test]
    fn a_resolved_import_call_is_a_load_on_its_own_edge() {
        let module = empty_module();
        let mut dynamic = module_with_import("node:fs", ImportedName::Namespace)
            .imports
            .remove(0);
        dynamic.span = oxc_span::Span::new(40, 57);
        let resolved = [ResolvedImport {
            info: dynamic,
            target: crate::resolve::ResolveResult::Unresolvable("node:fs".to_string()),
        }];
        let loads: Vec<_> = server_only_loads(&module, &resolved).collect();
        assert_eq!(loads.len(), 1);
        assert_eq!(loads[0].specifier, "node:fs");
        assert_eq!((loads[0].edge_span_start, loads[0].site_start), (40, 40));
    }
}
