//! File-level syntactic contract extraction through `fallow_extract::parse_bounded_or_default`,
//! including `.vue`, `.svelte`, and `.astro` script blocks.

use std::collections::BTreeMap;
use std::path::Path;

use fallow_output::ContractIncompleteReason;
use fallow_types::extract::{byte_offset_to_line_col, compute_line_offsets};
use oxc_ast::ast::{
    Comment, Declaration, ExportDefaultDeclaration, ExportDefaultDeclarationKind,
    ImportDeclarationSpecifier, Statement,
};
use oxc_span::{GetSpan, SourceType, Span};
use rustc_hash::FxHashMap;

use super::normalize::{
    SignatureRefs, full_source_span, normalize_ts_span, program_has_cjs_exports, span_tokens_hash,
};

/// Extracted syntactic contract of one exported symbol in a single file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExportContract {
    pub(super) name: String,
    pub(super) line: u32,
    pub(super) signature: String,
    /// Hash of comment-stripped tokens for each unannotated body or initializer.
    pub(super) inferred_bodies: Vec<(ContractIncompleteReason, u64)>,
    /// Type, value, and inline `import()` references in this export's signature
    /// or inferred body.
    pub(super) refs: SignatureRefs,
    pub(super) is_re_export: bool,
}

/// Extracted local type/interface/enum/class declaration for indirect-change
/// tracking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LocalTypeDecl {
    pub(super) signature: String,
    pub(super) refs: SignatureRefs,
}

/// All syntactic contracts extracted from one source file.
#[derive(Debug, Clone, Default)]
pub(super) struct FileContracts {
    pub(super) exports: BTreeMap<String, ExportContract>,
    pub(super) local_types: FxHashMap<String, LocalTypeDecl>,
    /// Comment-stripped token hash of each top-level value declaration
    /// (functions, variables) for `typeof`, `ReturnType<typeof>`, enum consts,
    /// and local helper inference.
    pub(super) local_value_hashes: FxHashMap<String, u64>,
    pub(super) has_cjs_exports: bool,
    pub(super) is_sfc_or_astro: bool,
    pub(super) full_file_tokens_hash: u64,
    /// Unmodeled export forms that default to `incomplete`.
    pub(super) unmodeled_exports: Vec<(String, u32, String)>,
}

/// True when `path` is a JS/TS/Vue/Svelte/Astro source file.
pub(super) fn is_contract_source(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some(
            "js" | "jsx"
                | "ts"
                | "tsx"
                | "mjs"
                | "mts"
                | "cjs"
                | "cts"
                | "vue"
                | "svelte"
                | "astro"
        )
    )
}

/// Extract all exported contracts and local declarations from `source`.
pub(super) fn extract_file_contracts(
    path: &Path,
    source: &str,
) -> Result<FileContracts, ContractIncompleteReason> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    if matches!(ext, "vue" | "svelte") {
        return extract_sfc_contracts(source);
    }
    if ext == "astro" {
        return extract_astro_contracts(source);
    }
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts());
    extract_script_contracts(source, source_type, false)
}

fn extract_sfc_contracts(source: &str) -> Result<FileContracts, ContractIncompleteReason> {
    let raw_hash = xxhash_rust::xxh3::xxh3_64(source.as_bytes());
    let Some((script, source_type)) = fallow_extract::sfc_merged_script_source(source) else {
        return Ok(FileContracts {
            is_sfc_or_astro: true,
            full_file_tokens_hash: raw_hash,
            ..FileContracts::default()
        });
    };
    let mut contracts = extract_script_contracts(&script, source_type, true)?;
    contracts.full_file_tokens_hash = raw_hash;
    Ok(contracts)
}

fn extract_astro_contracts(source: &str) -> Result<FileContracts, ContractIncompleteReason> {
    let raw_hash = xxhash_rust::xxh3::xxh3_64(source.as_bytes());
    let Some(frontmatter) = fallow_extract::extract_astro_frontmatter(source) else {
        return Ok(FileContracts {
            is_sfc_or_astro: true,
            full_file_tokens_hash: raw_hash,
            ..FileContracts::default()
        });
    };
    let mut contracts = extract_script_contracts(&frontmatter.body, SourceType::ts(), true)?;
    contracts.full_file_tokens_hash = raw_hash;
    Ok(contracts)
}

fn extract_script_contracts(
    source: &str,
    source_type: SourceType,
    is_sfc_or_astro: bool,
) -> Result<FileContracts, ContractIncompleteReason> {
    let parsed: Option<Result<FileContracts, ContractIncompleteReason>> =
        fallow_extract::parse_bounded_or_default(source, source_type, |ret| {
            if ret.fatal_error || ret.diagnostics.has_errors() {
                return Some(Err(ContractIncompleteReason::ParseError));
            }
            Some(Ok(extract_from_program(
                source,
                &ret.program,
                is_sfc_or_astro,
            )))
        });
    parsed.unwrap_or(Err(ContractIncompleteReason::ParseError))
}

fn extract_from_program(
    source: &str,
    program: &oxc_ast::ast::Program<'_>,
    is_sfc_or_astro: bool,
) -> FileContracts {
    let offsets = compute_line_offsets(source);
    let mut ctx = ExtractCtx {
        source,
        offsets: &offsets,
        comments: &program.comments,
        local_decls: FxHashMap::default(),
        local_overloads: FxHashMap::default(),
        local_types: FxHashMap::default(),
        local_value_hashes: FxHashMap::default(),
        import_sources: FxHashMap::default(),
        exports: BTreeMap::new(),
        export_overloads: FxHashMap::default(),
        unmodeled_exports: Vec::new(),
    };

    for stmt in &program.body {
        ctx.collect_top_level(stmt);
    }
    for stmt in &program.body {
        ctx.collect_exports(stmt);
    }
    ctx.finalize_overloads();

    FileContracts {
        exports: ctx.exports,
        local_types: ctx.local_types,
        local_value_hashes: ctx.local_value_hashes,
        has_cjs_exports: program_has_cjs_exports(program),
        is_sfc_or_astro,
        full_file_tokens_hash: span_tokens_hash(
            source,
            full_source_span(source),
            &program.comments,
        ),
        unmodeled_exports: ctx.unmodeled_exports,
    }
}

pub(super) struct ExtractCtx<'a> {
    pub(super) source: &'a str,
    pub(super) offsets: &'a [u32],
    pub(super) comments: &'a [Comment],
    local_decls: FxHashMap<String, ExportContract>,
    local_overloads: FxHashMap<String, Vec<ExportContract>>,
    local_types: FxHashMap<String, LocalTypeDecl>,
    local_value_hashes: FxHashMap<String, u64>,
    import_sources: FxHashMap<String, (String, String)>,
    exports: BTreeMap<String, ExportContract>,
    export_overloads: FxHashMap<String, Vec<ExportContract>>,
    unmodeled_exports: Vec<(String, u32, String)>,
}

impl<'a> ExtractCtx<'a> {
    pub(super) fn line_of(&self, span: Span) -> u32 {
        byte_offset_to_line_col(self.offsets, span.start).0
    }

    pub(super) fn norm(&self, span: Span) -> String {
        normalize_ts_span(self.source, span, self.comments)
    }

    pub(super) fn tokens_hash(&self, span: Span) -> u64 {
        span_tokens_hash(self.source, span, self.comments)
    }

    fn record_local_type(&mut self, name: String, signature: String, refs: SignatureRefs) {
        if let Some(existing) = self.local_types.get_mut(&name) {
            existing.signature.push_str("; ");
            existing.signature.push_str(&signature);
            existing.refs.extend(refs);
        } else {
            self.local_types
                .insert(name, LocalTypeDecl { signature, refs });
        }
    }

    fn record_local_decl(&mut self, contract: ExportContract) {
        if let Some(existing) = self.local_decls.get_mut(&contract.name) {
            existing.signature.push_str("; ");
            existing.signature.push_str(&contract.signature);
            existing.inferred_bodies.extend(contract.inferred_bodies);
            existing.refs.extend(contract.refs);
        } else {
            self.local_decls.insert(contract.name.clone(), contract);
        }
    }

    fn collect_top_level(&mut self, stmt: &Statement<'a>) {
        match stmt {
            Statement::ImportDeclaration(imp) => {
                let Some(from) = imp.source.value.as_str() else {
                    return;
                };
                if let Some(specs) = &imp.specifiers {
                    for spec in specs {
                        match spec {
                            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                self.import_sources.insert(
                                    s.local.name.to_string(),
                                    (from.to_string(), s.imported.name().to_string()),
                                );
                            }
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                self.import_sources.insert(
                                    s.local.name.to_string(),
                                    (from.to_string(), "default".to_string()),
                                );
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                self.import_sources.insert(
                                    s.local.name.to_string(),
                                    (from.to_string(), "*".to_string()),
                                );
                            }
                        }
                    }
                }
            }
            Statement::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    let name = id.name.to_string();
                    self.local_value_hashes
                        .insert(name.clone(), self.tokens_hash(func.span));
                    let contract = self.extract_function(&name, func, func.span);
                    if func.body.is_none() {
                        self.local_overloads.entry(name).or_default().push(contract);
                    } else {
                        self.record_local_decl(contract);
                    }
                }
            }
            Statement::VariableDeclaration(var_decl) => {
                let hash = self.tokens_hash(var_decl.span);
                for contract in self.extract_var_decl(var_decl) {
                    self.local_value_hashes.insert(contract.name.clone(), hash);
                    self.record_local_decl(contract);
                }
            }
            Statement::TSTypeAliasDeclaration(ta) => {
                let c = self.extract_type_alias(ta);
                self.record_local_type(c.name.clone(), c.signature.clone(), c.refs.clone());
                self.record_local_decl(c);
            }
            Statement::TSInterfaceDeclaration(iface) => {
                let c = self.extract_interface(iface);
                self.record_local_type(c.name.clone(), c.signature.clone(), c.refs.clone());
                self.record_local_decl(c);
            }
            Statement::ClassDeclaration(cls) => {
                if let Some(id) = &cls.id {
                    let name = id.name.to_string();
                    let c = self.extract_class(&name, cls, cls.span);
                    self.record_local_type(name, c.signature.clone(), c.refs.clone());
                    self.record_local_decl(c);
                }
            }
            Statement::TSEnumDeclaration(en) => {
                let c = self.extract_enum(en);
                self.record_local_type(c.name.clone(), c.signature.clone(), c.refs.clone());
                self.record_local_decl(c);
            }
            Statement::TSNamespaceDeclaration(ns) => {
                let name = ns.id.name.to_string();
                let sig = self.norm(ns.span);
                self.record_local_type(name, sig, SignatureRefs::default());
            }
            Statement::ExportDeclaration(export_decl) => {
                self.record_local_type_from_decl(&export_decl.declaration);
            }
            _ => {}
        }
    }

    fn record_local_type_from_decl(&mut self, decl: &Declaration<'a>) {
        match decl {
            Declaration::TSTypeAliasDeclaration(ta) => {
                let c = self.extract_type_alias(ta);
                self.record_local_type(c.name, c.signature, c.refs);
            }
            Declaration::TSInterfaceDeclaration(iface) => {
                let c = self.extract_interface(iface);
                self.record_local_type(c.name, c.signature, c.refs);
            }
            Declaration::ClassDeclaration(cls) => {
                if let Some(id) = &cls.id {
                    let name = id.name.to_string();
                    let c = self.extract_class(&name, cls, cls.span);
                    self.record_local_type(name, c.signature, c.refs);
                }
            }
            Declaration::TSEnumDeclaration(en) => {
                let c = self.extract_enum(en);
                self.record_local_type(c.name, c.signature, c.refs);
            }
            Declaration::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    self.local_value_hashes
                        .insert(id.name.to_string(), self.tokens_hash(func.span));
                }
            }
            Declaration::VariableDeclaration(var_decl) => {
                let hash = self.tokens_hash(var_decl.span);
                for c in self.extract_var_decl(var_decl) {
                    self.local_value_hashes.insert(c.name, hash);
                }
            }
            _ => {}
        }
    }

    fn collect_exports(&mut self, stmt: &Statement<'a>) {
        match stmt {
            Statement::ExportDeclaration(export_decl) => {
                self.collect_exported_decl(&export_decl.declaration, export_decl.span);
            }
            Statement::ExportFromDeclaration(export_decl) => {
                self.collect_export_from(export_decl);
            }
            Statement::ExportAllDeclaration(export_all) => {
                self.collect_export_all(export_all);
            }
            Statement::ExportNamedDeclaration(export_decl) => {
                self.collect_export_named(export_decl);
            }
            Statement::ExportDefaultDeclaration(default_decl) => {
                self.collect_export_default(default_decl);
            }
            Statement::TSExportAssignment(assign) => {
                let mut refs = SignatureRefs::default();
                super::normalize::collect_expr_ident_refs(&assign.expression, &mut refs.values);
                self.insert_export(ExportContract {
                    name: "export=".to_string(),
                    line: self.line_of(assign.span),
                    signature: self.norm(assign.span),
                    inferred_bodies: vec![(
                        ContractIncompleteReason::InferredType,
                        self.tokens_hash(assign.span),
                    )],
                    refs,
                    is_re_export: false,
                });
            }
            _ => {}
        }
    }

    fn collect_export_from(&mut self, export_decl: &oxc_ast::ast::ExportFromDeclaration<'a>) {
        let from = export_decl.source.value.as_str().unwrap_or("");
        let type_kw = if export_decl.export_kind.is_type() {
            "type "
        } else {
            ""
        };
        for spec in &export_decl.specifiers {
            let exported = spec.exported.name().to_string();
            let local = spec.local.name().to_string();
            let spec_type = if spec.export_kind.is_type() && type_kw.is_empty() {
                "type "
            } else {
                ""
            };
            let sig = if local == exported {
                format!("export {type_kw}{{ {spec_type}{local} }} from \"{from}\"")
            } else {
                format!("export {type_kw}{{ {spec_type}{local} as {exported} }} from \"{from}\"")
            };
            self.insert_export(ExportContract {
                name: exported,
                line: self.line_of(spec.span),
                signature: sig,
                inferred_bodies: Vec::new(),
                refs: SignatureRefs::default(),
                is_re_export: true,
            });
        }
    }

    fn collect_export_all(&mut self, export_all: &oxc_ast::ast::ExportAllDeclaration<'a>) {
        let from = export_all.source.value.as_str().unwrap_or("");
        let type_kw = if export_all.export_kind.is_type() {
            "type "
        } else {
            ""
        };
        let (name, sig) = if let Some(exported) = &export_all.exported {
            let ns = exported.name().to_string();
            (
                ns.clone(),
                format!("export {type_kw}* as {ns} from \"{from}\""),
            )
        } else {
            (
                format!("*:{type_kw}{from}"),
                format!("export {type_kw}* from \"{from}\""),
            )
        };
        self.insert_export(ExportContract {
            name,
            line: self.line_of(export_all.span),
            signature: sig,
            inferred_bodies: Vec::new(),
            refs: SignatureRefs::default(),
            is_re_export: true,
        });
    }

    fn collect_export_named(&mut self, export_decl: &oxc_ast::ast::ExportNamedDeclaration<'a>) {
        let type_kw = if export_decl.export_kind.is_type() {
            "type "
        } else {
            ""
        };
        for spec in &export_decl.specifiers {
            let local = spec.local.name().to_string();
            let exported = spec.exported.name().to_string();
            if let Some(overloads) = self.local_overloads.get(&local).cloned() {
                for mut ov in overloads {
                    ov.name.clone_from(&exported);
                    self.export_overloads
                        .entry(exported.clone())
                        .or_default()
                        .push(ov);
                }
                continue;
            }
            if let Some(mut contract) = self.local_decls.get(&local).cloned() {
                contract.name = exported;
                self.insert_export(contract);
                continue;
            }
            if let Some((from, orig)) = self.import_sources.get(&local) {
                let sig = format!("export {type_kw}{{ {orig} as {exported} }} from \"{from}\"");
                self.insert_export(ExportContract {
                    name: exported,
                    line: self.line_of(spec.span),
                    signature: sig,
                    inferred_bodies: Vec::new(),
                    refs: SignatureRefs::default(),
                    is_re_export: true,
                });
                continue;
            }
            self.insert_export(ExportContract {
                name: exported,
                line: self.line_of(spec.span),
                signature: format!("export {type_kw}{{ {local} }}"),
                inferred_bodies: Vec::new(),
                refs: SignatureRefs::default(),
                is_re_export: false,
            });
        }
    }

    fn collect_export_default(&mut self, default_decl: &ExportDefaultDeclaration<'a>) {
        let line = self.line_of(default_decl.span);
        let contract = match &default_decl.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                let c = self.extract_function("default", func, default_decl.span);
                if func.body.is_none() {
                    self.export_overloads
                        .entry("default".to_string())
                        .or_default()
                        .push(c);
                    return;
                }
                c
            }
            ExportDefaultDeclarationKind::ClassDeclaration(cls) => {
                self.extract_class("default", cls, default_decl.span)
            }
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface) => {
                let mut c = self.extract_interface(iface);
                c.name = "default".to_string();
                c
            }
            ExportDefaultDeclarationKind::Identifier(id) => {
                let local = id.name.as_str();
                if let Some(overloads) = self.local_overloads.get(local).cloned() {
                    for mut ov in overloads {
                        ov.name = "default".to_string();
                        self.export_overloads
                            .entry("default".to_string())
                            .or_default()
                            .push(ov);
                    }
                    return;
                }
                if let Some(mut c) = self.local_decls.get(local).cloned() {
                    c.name = "default".to_string();
                    c
                } else {
                    let mut refs = SignatureRefs::default();
                    refs.values.insert(local.to_string());
                    ExportContract {
                        name: "default".to_string(),
                        line,
                        signature: format!("export default {local}"),
                        inferred_bodies: vec![(
                            ContractIncompleteReason::InferredType,
                            self.tokens_hash(default_decl.span),
                        )],
                        refs,
                        is_re_export: false,
                    }
                }
            }
            ExportDefaultDeclarationKind::ArrowFunctionExpression(arrow) => {
                self.extract_arrow("default", arrow, default_decl.span, "export default")
            }
            ExportDefaultDeclarationKind::FunctionExpression(func) => {
                self.extract_function("default", func, default_decl.span)
            }
            other => {
                let mut refs = SignatureRefs::default();
                if let Some(expr) = other.as_expression() {
                    super::normalize::collect_expr_ident_refs(expr, &mut refs.values);
                }
                ExportContract {
                    name: "default".to_string(),
                    line,
                    signature: "export default".to_string(),
                    inferred_bodies: vec![(
                        ContractIncompleteReason::InferredType,
                        self.tokens_hash(other.span()),
                    )],
                    refs,
                    is_re_export: false,
                }
            }
        };
        self.insert_export(contract);
    }

    fn collect_exported_decl(&mut self, decl: &Declaration<'a>, export_span: Span) {
        match decl {
            Declaration::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    let name = id.name.to_string();
                    let contract = self.extract_function(&name, func, export_span);
                    if func.body.is_none() {
                        self.export_overloads
                            .entry(name)
                            .or_default()
                            .push(contract);
                    } else {
                        self.insert_export(contract);
                    }
                }
            }
            Declaration::VariableDeclaration(var_decl) => {
                for contract in self.extract_var_decl(var_decl) {
                    self.insert_export(contract);
                }
            }
            Declaration::TSTypeAliasDeclaration(ta) => {
                self.insert_export(self.extract_type_alias(ta));
            }
            Declaration::TSInterfaceDeclaration(iface) => {
                self.insert_export(self.extract_interface(iface));
            }
            Declaration::ClassDeclaration(cls) => {
                if let Some(id) = &cls.id {
                    let name = id.name.to_string();
                    self.insert_export(self.extract_class(&name, cls, export_span));
                }
            }
            Declaration::TSEnumDeclaration(en) => {
                self.insert_export(self.extract_enum(en));
            }
            Declaration::TSNamespaceDeclaration(ns) => {
                let name = ns.id.name.to_string();
                let sig = self.norm(ns.span);
                self.insert_export(ExportContract {
                    name,
                    line: self.line_of(ns.span),
                    signature: sig,
                    inferred_bodies: Vec::new(),
                    refs: SignatureRefs::default(),
                    is_re_export: false,
                });
            }
            Declaration::TSImportEqualsDeclaration(imp_eq) => {
                let name = imp_eq.id.name.to_string();
                let sig = self.norm(imp_eq.span);
                self.insert_export(ExportContract {
                    name,
                    line: self.line_of(imp_eq.span),
                    signature: sig,
                    inferred_bodies: Vec::new(),
                    refs: SignatureRefs::default(),
                    is_re_export: false,
                });
            }
            other => {
                self.unmodeled_exports.push((
                    "*".to_string(),
                    self.line_of(other.span()),
                    "unmodeled exported declaration".to_string(),
                ));
            }
        }
    }

    fn insert_export(&mut self, contract: ExportContract) {
        if let Some(existing) = self.exports.get_mut(&contract.name) {
            existing.signature.push_str("; ");
            existing.signature.push_str(&contract.signature);
            existing.inferred_bodies.extend(contract.inferred_bodies);
            existing.refs.extend(contract.refs);
        } else {
            self.exports.insert(contract.name.clone(), contract);
        }
    }

    fn finalize_overloads(&mut self) {
        let overloads = std::mem::take(&mut self.export_overloads);
        for (name, list) in overloads {
            let line = list.first().map_or(1, |c| c.line);
            let mut signature = list
                .iter()
                .map(|c| c.signature.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            let mut refs = SignatureRefs::default();
            for c in &list {
                refs.extend(c.refs.clone());
            }
            // Keep any merged non-function declaration (e.g. interface or namespace)
            // while replacing the implementation signature.
            if let Some(existing) = self.exports.get(&name) {
                let extra: Vec<&str> = existing
                    .signature
                    .split("; ")
                    .filter(|part| {
                        !part.starts_with("function ")
                            && !part.starts_with("function* ")
                            && !part.starts_with("async function")
                    })
                    .collect();
                if !extra.is_empty() {
                    signature.push_str("; ");
                    signature.push_str(&extra.join("; "));
                }
                refs.extend(existing.refs.clone());
            }
            self.exports.insert(
                name.clone(),
                ExportContract {
                    name,
                    line,
                    signature,
                    inferred_bodies: Vec::new(),
                    refs,
                    is_re_export: false,
                },
            );
        }
    }
}
