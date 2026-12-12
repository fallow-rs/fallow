//! Import provenance of catalogue rows.
//!
//! A row with an `import_provenance` matches a callee only when the module
//! imports that source. The security detectors, the policy effect lookup and
//! the mutation plan all use the one predicate in this module, so a callee
//! name such as `get` never counts as `https.get` in a module that does not
//! import `node:https`.

use fallow_types::extract::{CalleeUse, ImportedName, ModuleInfo, SinkSite};

use crate::Matcher;

/// The module bindings that can prove an import provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProvenanceBindings {
    /// ES `import` declarations only.
    Imports,
    /// ES `import` declarations and CommonJS `require()` calls.
    ///
    /// `ModuleInfo::release_resolution_payload` drains `require_calls`, so a
    /// caller that reads a released module sees ES imports only.
    ImportsAndRequires,
    /// [`Self::ImportsAndRequires`], and also a leading identifier that no ES
    /// import and no export of the module binds.
    ///
    /// A released module keeps no `require()` facts, so such an identifier
    /// can be a CommonJS binding of the source. A caller that must not miss
    /// a sink, such as the side-effect prune of the mutation plan, uses this
    /// mode. An identifier that an ES import of another source or a local
    /// export binds does not satisfy the row.
    ReleasedModule,
}

/// A callee path as written at a call site, and whether its leading
/// identifier resolves to a declared binding that is not an import.
///
/// A plain `&str` converts to a callee whose leading identifier the caller
/// did not resolve. The provenance check then compares names only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrittenCallee<'a> {
    path: &'a str,
    root_local: bool,
}

impl<'a> WrittenCallee<'a> {
    /// The callee of a sink site, with the scope fact of the extractor (see
    /// [`SinkSite::callee_root_local`]).
    #[must_use]
    pub fn of_sink(site: &'a SinkSite) -> Self {
        Self {
            path: &site.callee_path,
            root_local: site.callee_root_local,
        }
    }

    /// A callee use of the callee rules, with the scope fact of the
    /// extractor (see [`CalleeUse::root_local`]).
    #[must_use]
    pub fn of_callee_use(callee: &'a CalleeUse) -> Self {
        Self {
            path: &callee.callee_path,
            root_local: callee.root_local,
        }
    }

    /// The callee path as written.
    #[must_use]
    pub const fn path(self) -> &'a str {
        self.path
    }

    /// Whether the leading identifier resolves to a declared binding that is
    /// not an import.
    #[must_use]
    pub const fn root_local(self) -> bool {
        self.root_local
    }

    /// The leading identifier of the path, and the rest from the first `.`.
    fn split_leading(self) -> (&'a str, &'a str) {
        self.path
            .find('.')
            .map_or((self.path, ""), |dot| self.path.split_at(dot))
    }
}

impl<'a> From<&'a str> for WrittenCallee<'a> {
    fn from(path: &'a str) -> Self {
        Self {
            path,
            root_local: false,
        }
    }
}

/// Rows that must bind the provenance import to the leading identifier of the
/// callee path. A module that only imports the source is not sufficient for
/// these rows (the `child_process.fork()` precedent).
const BINDING_TRACE_ROWS: [&str; 11] = [
    "command-injection",
    "permissive-cors",
    "react-router-open-redirect",
    "remix-open-redirect",
    "electron-unsafe-webpreferences",
    "insecure-temp-file",
    "jwt-alg-none",
    "jwt-verify-missing-algorithms",
    "tls-validation-disabled",
    "mysql-multiple-statements",
    "world-writable-permission",
];

impl Matcher {
    /// Whether the row requires the provenance import's local binding to be
    /// the leading identifier of the callee path.
    #[must_use]
    pub fn requires_binding_trace(&self) -> bool {
        BINDING_TRACE_ROWS.contains(&self.id.as_str())
            || (self.id == "weak-crypto" && self.is_literal_aware())
    }

    /// Whether the module satisfies the row's import provenance for the
    /// callee.
    ///
    /// A row without provenance is always satisfied. Otherwise the module
    /// must import a source that matches the spec (see
    /// [`import_source_matches`]). For a binding-trace row
    /// ([`Self::requires_binding_trace`]), the import must also bind the
    /// leading identifier of the callee path. A type-only import binds no
    /// value, so it proves nothing.
    ///
    /// When a local binding hides an import of the source with the name of
    /// the leading identifier, the call does not use that import, and no
    /// other import or `require()` of the module speaks for the call. Only a
    /// `require()` that binds the name can still be the local binding.
    #[must_use]
    pub fn provenance_satisfied<'a>(
        &self,
        module: &ModuleInfo,
        callee: impl Into<WrittenCallee<'a>>,
        bindings: ProvenanceBindings,
    ) -> bool {
        let Some(spec) = &self.import_provenance else {
            return true;
        };
        let callee = callee.into();
        let (leading_ident, _) = callee.split_leading();
        // A `node:` root is not an identifier. The extractor writes it only
        // for a binding that it traced to that module import, with the scope
        // of the walk.
        if leading_ident.starts_with("node:") {
            return import_source_matches(leading_ident, spec);
        }
        let binding_trace = self.requires_binding_trace();
        let mut source_imports = module
            .imports
            .iter()
            .filter(|import| !import.is_type_only && import_source_matches(&import.source, spec));
        let hides_import = callee.root_local
            && source_imports
                .clone()
                .any(|import| import.local_name == leading_ident);
        let by_import = !hides_import
            && source_imports.any(|import| !binding_trace || import.local_name == leading_ident);
        if by_import || bindings == ProvenanceBindings::Imports {
            return by_import;
        }
        let by_require = module.require_calls.iter().any(|call| {
            import_source_matches(&call.source, spec)
                && ((!binding_trace && !hides_import)
                    || call.local_name.as_deref() == Some(leading_ident)
                    || call
                        .destructured_names
                        .iter()
                        .any(|name| name == leading_ident))
        });
        // A released module keeps no `require()` facts, so a local binding
        // can still hold a `require()` result.
        by_require
            || (bindings == ProvenanceBindings::ReleasedModule
                && (callee.root_local || !binds_locally(module, leading_ident)))
    }

    /// The callee path that the row's callee patterns match.
    ///
    /// When `alias` comes from an import of the row's provenance source, the
    /// patterns match the exported name (see [`AliasedCallee`]). Otherwise
    /// they match the path as written. [`Self::provenance_satisfied`] still
    /// takes the path as written, because the binding trace compares local
    /// names.
    #[must_use]
    pub fn pattern_callee_path<'a>(
        &self,
        callee_path: &'a str,
        alias: Option<&'a AliasedCallee<'_>>,
    ) -> &'a str {
        match (alias, &self.import_provenance) {
            (Some(alias), Some(spec)) if import_source_matches(alias.source, spec) => {
                &alias.exported_path
            }
            _ => callee_path,
        }
    }
}

/// A callee path whose leading identifier a named ES import binds under
/// another local name, such as `go` in
/// `import { redirect as go } from "react-router"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasedCallee<'m> {
    source: &'m str,
    /// The callee path with the exported name in place of the alias:
    /// `go.x` becomes `redirect.x`.
    exported_path: String,
}

impl<'m> AliasedCallee<'m> {
    /// The callee path with the exported name in place of the alias.
    #[must_use]
    pub fn exported_path(&self) -> &str {
        &self.exported_path
    }

    /// Find the aliased import that binds the leading identifier of the
    /// callee. A default import (also `{ default as x }`), a namespace
    /// import, a type-only import and an import without a rename give
    /// `None`. A callee whose root resolves to a local binding also gives
    /// `None`. Look this up once per call site, then pass it to
    /// [`Matcher::pattern_callee_path`] for each row.
    #[must_use]
    pub fn find<'c>(module: &'m ModuleInfo, callee: impl Into<WrittenCallee<'c>>) -> Option<Self> {
        let callee = callee.into();
        if callee.root_local {
            return None;
        }
        let (leading_ident, rest) = callee.split_leading();
        module.imports.iter().find_map(|import| {
            if import.local_name != leading_ident || import.is_type_only {
                return None;
            }
            match &import.imported_name {
                // The extractor records `{ default as x }` as a named
                // `default`. The local name stays the only name of the
                // binding, as for a default import.
                ImportedName::Named(name) if name != leading_ident && name != "default" => {
                    Some(Self {
                        source: &import.source,
                        exported_path: format!("{name}{rest}"),
                    })
                }
                _ => None,
            }
        })
    }
}

/// Whether an ES import or an export of the module binds the identifier.
fn binds_locally(module: &ModuleInfo, ident: &str) -> bool {
    module
        .imports
        .iter()
        .any(|import| import.local_name == ident)
        || module.exports.iter().any(|export| {
            export
                .local_name
                .as_deref()
                .map_or_else(|| export.name.matches_str(ident), |local| local == ident)
        })
}

/// Compare an import source with a provenance spec.
///
/// The `node:` prefix is optional on both sides (`node:child_process` matches
/// `child_process`), and a package subpath matches its package
/// (`mysql2/promise` matches `mysql2`).
#[must_use]
pub fn import_source_matches(source: &str, spec: &str) -> bool {
    let source = strip_node_prefix(source);
    let spec = strip_node_prefix(spec);
    source == spec
        || source
            .strip_prefix(spec)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn strip_node_prefix(value: &str) -> &str {
    value.strip_prefix("node:").unwrap_or(value)
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "the tests look up catalogue rows that the catalogue must contain"
)]
mod tests {
    use fallow_types::discover::FileId;
    use fallow_types::extract::{
        ExportInfo, ExportName, ImportInfo, ImportedName, RequireCallInfo, SinkShape, VisibilityTag,
    };
    use oxc_span::Span;

    use super::*;

    fn row(id: &str, shape: SinkShape, callee: &str) -> &'static Matcher {
        crate::catalogue()
            .matchers()
            .iter()
            .find(|matcher| {
                matcher.id == id
                    && matcher.sink_shape == shape
                    && matcher.first_matching_pattern(callee).is_some()
            })
            .expect("catalogue row exists")
    }

    fn import(source: &str, local: &str) -> ImportInfo {
        ImportInfo {
            source: source.to_owned(),
            imported_name: ImportedName::Named(local.to_owned()),
            local_name: local.to_owned(),
            is_type_only: false,
            is_type_only_star: false,
            from_style: false,
            span: Span::default(),
            source_span: Span::default(),
            statement_span: oxc_span::Span::default(),
        }
    }

    fn require(source: &str, local: Option<&str>, destructured: &[&str]) -> RequireCallInfo {
        RequireCallInfo {
            source: source.to_owned(),
            span: Span::default(),
            source_span: Span::default(),
            destructured_names: destructured.iter().map(|&name| name.to_owned()).collect(),
            destructured_locals: Vec::new(),
            local_name: local.map(str::to_owned),
            is_type_only: false,
        }
    }

    fn export(name: &str) -> ExportInfo {
        ExportInfo {
            name: ExportName::Named(name.to_owned()),
            local_name: None,
            is_type_only: false,
            is_side_effect_used: false,
            visibility: VisibilityTag::None,
            expected_unused_reason: None,
            deprecated: false,
            deprecated_reason: None,
            span: Span::default(),
            members: Vec::new(),
            super_class: None,
        }
    }

    fn module(imports: Vec<ImportInfo>, requires: Vec<RequireCallInfo>) -> ModuleInfo {
        ModuleInfo {
            imports,
            require_calls: requires,
            ..ModuleInfo::empty(FileId(0))
        }
    }

    fn aliased(source: &str, imported: &str, local: &str) -> ImportInfo {
        ImportInfo {
            imported_name: ImportedName::Named(imported.to_owned()),
            ..import(source, local)
        }
    }

    fn pattern_path(matcher: &Matcher, module: &ModuleInfo, callee_path: &str) -> String {
        let alias = AliasedCallee::find(module, callee_path);
        matcher
            .pattern_callee_path(callee_path, alias.as_ref())
            .to_owned()
    }

    #[test]
    fn an_aliased_import_from_the_source_maps_to_the_imported_name() {
        let rr = row("react-router-open-redirect", SinkShape::Call, "redirect");
        let renamed = module(vec![aliased("react-router", "redirect", "go")], Vec::new());
        assert_eq!(pattern_path(rr, &renamed, "go"), "redirect");
        assert_eq!(pattern_path(rr, &renamed, "go.x"), "redirect.x");
        assert_eq!(pattern_path(rr, &renamed, "redirect"), "redirect");
        assert!(rr.provenance_satisfied(&renamed, "go", ProvenanceBindings::Imports));
    }

    #[test]
    fn an_alias_from_another_source_keeps_the_written_path() {
        let rr = row("react-router-open-redirect", SinkShape::Call, "redirect");
        let other = module(vec![aliased("./nav", "redirect", "go")], Vec::new());
        assert_eq!(pattern_path(rr, &other, "go"), "go");
        let plain = module(vec![import("react-router", "redirect")], Vec::new());
        assert_eq!(AliasedCallee::find(&plain, "redirect"), None);
        assert_eq!(pattern_path(rr, &plain, "redirect"), "redirect");
        let path_join = row("path-traversal", SinkShape::MemberCall, "path.join");
        let unscoped = module(vec![aliased("./nav", "redirect", "go")], Vec::new());
        assert_eq!(pattern_path(path_join, &unscoped, "go"), "go");
    }

    #[test]
    fn a_default_specifier_keeps_the_written_path() {
        // `import { default as axios } from "axios"` binds the default export.
        let ssrf = row("ssrf", SinkShape::Call, "axios");
        let renamed = module(vec![aliased("axios", "default", "axios")], Vec::new());
        assert_eq!(AliasedCallee::find(&renamed, "axios"), None);
        assert_eq!(pattern_path(ssrf, &renamed, "axios"), "axios");
        assert!(ssrf.admits_callee(SinkShape::Call, &pattern_path(ssrf, &renamed, "axios")));
    }

    #[test]
    fn an_alias_with_a_pattern_name_maps_to_the_other_export() {
        let rr = row("react-router-open-redirect", SinkShape::Call, "redirect");
        let renamed = module(
            vec![aliased("react-router", "href", "redirect")],
            Vec::new(),
        );
        let path = pattern_path(rr, &renamed, "redirect");
        assert_eq!(path, "href");
        assert!(!rr.admits_callee(SinkShape::Call, &path));
    }

    #[test]
    fn a_local_get_does_not_satisfy_the_https_row() {
        let tls = row("tls-validation-disabled", SinkShape::Call, "get");
        let local = module(vec![import("./get", "get")], Vec::new());
        assert!(!tls.provenance_satisfied(&local, "get", ProvenanceBindings::ImportsAndRequires));
        let unbound = module(Vec::new(), Vec::new());
        assert!(!tls.provenance_satisfied(&unbound, "get", ProvenanceBindings::Imports));
    }

    #[test]
    fn the_https_import_must_bind_the_leading_identifier() {
        let tls = row("tls-validation-disabled", SinkShape::Call, "get");
        let named = module(vec![import("node:https", "get")], Vec::new());
        assert!(tls.provenance_satisfied(&named, "get", ProvenanceBindings::Imports));
        let other = module(vec![import("https", "request")], Vec::new());
        assert!(!tls.provenance_satisfied(&other, "get", ProvenanceBindings::Imports));
    }

    #[test]
    fn a_node_root_proves_only_its_own_module() {
        let vm = row(
            "code-injection",
            SinkShape::MemberCall,
            "node:vm.runInNewContext",
        );
        let bare = module(Vec::new(), Vec::new());
        assert!(vm.provenance_satisfied(
            &bare,
            "node:vm.runInNewContext",
            ProvenanceBindings::Imports
        ));
        assert!(!vm.provenance_satisfied(&bare, "vm.runInNewContext", ProvenanceBindings::Imports));
        assert!(!vm.provenance_satisfied(
            &bare,
            "node:fs.runInNewContext",
            ProvenanceBindings::Imports
        ));
    }

    #[test]
    fn a_row_without_binding_trace_accepts_any_import_of_the_source() {
        let fs = row("path-traversal", SinkShape::MemberCall, "fs.readFile");
        assert!(!fs.requires_binding_trace());
        let imported = module(vec![import("fs", "files")], Vec::new());
        assert!(fs.provenance_satisfied(&imported, "fs.readFile", ProvenanceBindings::Imports));
    }

    #[test]
    fn a_require_call_counts_only_when_the_caller_admits_requires() {
        let tls = row(
            "tls-validation-disabled",
            SinkShape::MemberCall,
            "https.get",
        );
        let namespace = module(Vec::new(), vec![require("https", Some("https"), &[])]);
        assert!(!tls.provenance_satisfied(&namespace, "https.get", ProvenanceBindings::Imports));
        assert!(tls.provenance_satisfied(
            &namespace,
            "https.get",
            ProvenanceBindings::ImportsAndRequires
        ));
        let destructured = module(Vec::new(), vec![require("node:https", None, &["get"])]);
        assert!(tls.provenance_satisfied(
            &destructured,
            "get",
            ProvenanceBindings::ImportsAndRequires
        ));
    }

    #[test]
    fn a_released_module_treats_an_unbound_identifier_as_a_hidden_require() {
        let tls = row(
            "tls-validation-disabled",
            SinkShape::MemberCall,
            "https.get",
        );
        let mode = ProvenanceBindings::ReleasedModule;
        let unbound = module(Vec::new(), Vec::new());
        assert!(tls.provenance_satisfied(&unbound, "https.get", mode));
        let elsewhere = module(vec![import("./client", "https")], Vec::new());
        assert!(!tls.provenance_satisfied(&elsewhere, "https.get", mode));
        let get = row("tls-validation-disabled", SinkShape::Call, "get");
        let exported = ModuleInfo {
            exports: vec![export("get")].into(),
            ..module(Vec::new(), Vec::new())
        };
        assert!(!get.provenance_satisfied(&exported, "get", mode));
        let imported = module(vec![import("node:https", "get")], Vec::new());
        assert!(get.provenance_satisfied(&imported, "get", mode));
    }

    #[test]
    fn a_local_callee_root_does_not_use_the_import_it_hides() {
        let local = |path: &'static str| WrittenCallee {
            path,
            root_local: true,
        };
        let imports = ProvenanceBindings::Imports;
        let rr = row("react-router-open-redirect", SinkShape::Call, "redirect");
        let renamed = module(vec![aliased("react-router", "redirect", "go")], Vec::new());
        assert!(rr.provenance_satisfied(&renamed, "go", imports));
        assert!(!rr.provenance_satisfied(&renamed, local("go"), imports));
        assert_eq!(AliasedCallee::find(&renamed, local("go")), None);

        // A row without binding trace does not fall back to another import
        // of the source when the call names the hidden import.
        let ssrf = row("ssrf", SinkShape::MemberCall, "http.get");
        let two = module(
            vec![
                import("node:http", "http"),
                import("node:http", "STATUS_CODES"),
            ],
            Vec::new(),
        );
        assert!(ssrf.provenance_satisfied(&two, "http.get", imports));
        assert!(!ssrf.provenance_satisfied(&two, local("http.get"), imports));
        // A local root that hides no import keeps the module evidence.
        let fs = row("path-traversal", SinkShape::MemberCall, "fs.readFile");
        let other = module(vec![import("fs", "files")], Vec::new());
        assert!(fs.provenance_satisfied(&other, local("fs.readFile"), imports));

        // A `require()` that binds the name can be the local binding.
        let tls = row(
            "tls-validation-disabled",
            SinkShape::MemberCall,
            "https.get",
        );
        let required = module(Vec::new(), vec![require("https", Some("https"), &[])]);
        let mode = ProvenanceBindings::ImportsAndRequires;
        assert!(tls.provenance_satisfied(&required, local("https.get"), mode));
        // A released module keeps no `require()` facts.
        let imported = module(vec![import("https", "https")], Vec::new());
        let released = ProvenanceBindings::ReleasedModule;
        assert!(!tls.provenance_satisfied(&imported, local("https.get"), mode));
        assert!(tls.provenance_satisfied(&imported, local("https.get"), released));

        // The extractor writes a `node:` root only for a binding that it
        // traced with the scope of the walk.
        let vm = row(
            "code-injection",
            SinkShape::MemberCall,
            "node:vm.runInNewContext",
        );
        let bare = module(Vec::new(), Vec::new());
        assert!(vm.provenance_satisfied(&bare, local("node:vm.runInNewContext"), imports));
    }

    #[test]
    fn a_type_only_import_proves_no_provenance() {
        let rr = row("react-router-open-redirect", SinkShape::Call, "redirect");
        let type_only = module(
            vec![ImportInfo {
                is_type_only: true,
                ..import("react-router", "redirect")
            }],
            Vec::new(),
        );
        let imports = ProvenanceBindings::Imports;
        assert!(!rr.provenance_satisfied(&type_only, "redirect", imports));
    }

    #[test]
    fn a_row_without_provenance_is_always_satisfied() {
        let row = crate::catalogue()
            .matchers()
            .iter()
            .find(|matcher| matcher.import_provenance.is_none())
            .expect("a row without provenance exists");
        let empty = module(Vec::new(), Vec::new());
        assert!(row.provenance_satisfied(&empty, "anything", ProvenanceBindings::Imports));
    }

    #[test]
    fn the_source_match_admits_the_node_prefix_and_package_subpaths() {
        assert!(import_source_matches("node:child_process", "child_process"));
        assert!(import_source_matches("child_process", "node:child_process"));
        assert!(import_source_matches("mysql2/promise", "mysql2"));
        assert!(!import_source_matches("mysql2-extra", "mysql2"));
    }
}
