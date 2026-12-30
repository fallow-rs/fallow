//! Per-declaration syntactic contract extractors (functions, variables, types,
//! interfaces, enums, classes, and namespaces).

use fallow_output::ContractIncompleteReason;
use oxc_ast::ast::{
    ArrowFunctionExpression, BindingPattern, Class, ClassElement, Expression, FormalParameter,
    FormalParameters, Function, MethodDefinition, MethodDefinitionKind, MethodDefinitionType,
    PropertyDefinition, PropertyDefinitionType, PropertyKey, TSAccessibility, TSEnumDeclaration,
    TSInterfaceDeclaration, TSTypeAliasDeclaration, VariableDeclaration, VariableDeclarationKind,
    VariableDeclarator,
};
use oxc_span::{GetSpan, Span};
use rustc_hash::FxHashSet;

use super::extract::{ExportContract, ExtractCtx};
use super::normalize::{
    SignatureRefs, collect_body_ident_refs, collect_expr_ident_refs, collect_ts_type_name,
    collect_type_refs, collect_type_refs_from_index_sig, collect_type_refs_from_signature,
    collect_type_refs_from_type_params, has_this_property_assignment, record_type_name,
};

impl<'a> ExtractCtx<'a> {
    pub(super) fn extract_function(
        &self,
        export_name: &str,
        func: &Function<'a>,
        line_span: Span,
    ) -> ExportContract {
        let mut own_generics = FxHashSet::default();
        let mut refs = SignatureRefs::default();
        let tp_str = self.format_type_params(
            func.type_parameters.as_deref(),
            &mut own_generics,
            &mut refs,
        );

        let mut inferred_bodies = Vec::new();
        let params_str = self.format_formal_params(
            &func.params,
            &own_generics,
            &mut refs,
            &mut inferred_bodies,
            false,
        );

        let ret_str = if let Some(ret) = &func.return_type {
            collect_type_refs(&ret.type_annotation, &own_generics, &mut refs);
            format!(": {}", self.norm(ret.type_annotation.span()))
        } else {
            if let Some(body) = &func.body {
                inferred_bodies.push((
                    ContractIncompleteReason::InferredReturnType,
                    self.tokens_hash(body.span),
                ));
                collect_body_ident_refs(body, &mut refs.values);
            }
            String::new()
        };

        let async_prefix = if func.r#async { "async " } else { "" };
        let star = if func.generator { "*" } else { "" };
        let fn_name = func.id.as_ref().map_or(export_name, |id| id.name.as_str());
        let signature =
            format!("{async_prefix}function{star} {fn_name}{tp_str}({params_str}){ret_str}");

        ExportContract {
            name: export_name.to_string(),
            line: self.line_of(line_span),
            signature,
            inferred_bodies,
            refs,
            is_re_export: false,
        }
    }

    pub(super) fn extract_arrow(
        &self,
        export_name: &str,
        arrow: &ArrowFunctionExpression<'a>,
        line_span: Span,
        prefix: &str,
    ) -> ExportContract {
        let mut own_generics = FxHashSet::default();
        let mut refs = SignatureRefs::default();
        let tp_str = self.format_type_params(
            arrow.type_parameters.as_deref(),
            &mut own_generics,
            &mut refs,
        );

        let mut inferred_bodies = Vec::new();
        let params_str = self.format_formal_params(
            &arrow.params,
            &own_generics,
            &mut refs,
            &mut inferred_bodies,
            false,
        );

        let ret_str = if let Some(ret) = &arrow.return_type {
            collect_type_refs(&ret.type_annotation, &own_generics, &mut refs);
            format!(" => {}", self.norm(ret.type_annotation.span()))
        } else {
            inferred_bodies.push((
                ContractIncompleteReason::InferredReturnType,
                self.tokens_hash(arrow.body.span()),
            ));
            collect_arrow_body_ident_refs(&arrow.body, &mut refs.values);
            String::new()
        };

        let async_prefix = if arrow.r#async { "async " } else { "" };
        let signature = format!("{prefix} {async_prefix}{tp_str}({params_str}){ret_str}");

        ExportContract {
            name: export_name.to_string(),
            line: self.line_of(line_span),
            signature,
            inferred_bodies,
            refs,
            is_re_export: false,
        }
    }

    pub(super) fn extract_var_decl(
        &self,
        var_decl: &VariableDeclaration<'a>,
    ) -> Vec<ExportContract> {
        let kw = match var_decl.kind {
            VariableDeclarationKind::Const => "const",
            VariableDeclarationKind::Let => "let",
            VariableDeclarationKind::Var => "var",
            VariableDeclarationKind::Using => "using",
            VariableDeclarationKind::AwaitUsing => "await using",
        };
        let mut out = Vec::new();
        for decl in &var_decl.declarations {
            self.extract_declarator(kw, decl, var_decl.span, &mut out);
        }
        out
    }

    fn extract_declarator(
        &self,
        kw: &str,
        decl: &VariableDeclarator<'a>,
        stmt_span: Span,
        out: &mut Vec<ExportContract>,
    ) {
        let line = self.line_of(stmt_span);
        if let BindingPattern::BindingIdentifier(id) = &decl.id {
            out.push(self.extract_ident_declarator(kw, id.name.as_str(), decl, stmt_span, line));
            return;
        }
        let mut names = Vec::new();
        collect_binding_identifiers(&decl.id, &mut names);
        let init_hash = decl.init.as_ref().map(|init| self.tokens_hash(init.span()));
        let mut refs = SignatureRefs::default();
        if let Some(init) = &decl.init {
            collect_expr_ident_refs(init, &mut refs.values);
        }
        let pat_hash = self.tokens_hash(decl.id.span());
        for name in names {
            let mut inferred = Vec::new();
            if let Some(h) = init_hash {
                inferred.push((ContractIncompleteReason::InferredType, h ^ pat_hash));
            }
            out.push(ExportContract {
                name: name.clone(),
                line,
                signature: format!("{kw} {name}"),
                inferred_bodies: inferred,
                refs: refs.clone(),
                is_re_export: false,
            });
        }
    }

    fn extract_ident_declarator(
        &self,
        kw: &str,
        name: &str,
        decl: &VariableDeclarator<'a>,
        stmt_span: Span,
        line: u32,
    ) -> ExportContract {
        let own_generics = FxHashSet::default();
        let mut refs = SignatureRefs::default();
        if let Some(ta) = &decl.type_annotation {
            collect_type_refs(&ta.type_annotation, &own_generics, &mut refs);
            let ty = self.norm(ta.type_annotation.span());
            return ExportContract {
                name: name.to_string(),
                line,
                signature: format!("{kw} {name}: {ty}"),
                inferred_bodies: Vec::new(),
                refs,
                is_re_export: false,
            };
        }
        if let Some(init) = &decl.init {
            match init.without_parentheses() {
                Expression::ArrowFunctionExpression(arrow) => {
                    return self.extract_arrow(name, arrow, stmt_span, &format!("{kw} {name}:"));
                }
                Expression::FunctionExpression(func) => {
                    let mut c = self.extract_function(name, func, stmt_span);
                    c.signature = format!("{kw} {name}: {}", c.signature);
                    return c;
                }
                _ => {
                    collect_expr_ident_refs(init, &mut refs.values);
                    return ExportContract {
                        name: name.to_string(),
                        line,
                        signature: format!("{kw} {name}"),
                        inferred_bodies: vec![(
                            ContractIncompleteReason::InferredType,
                            self.tokens_hash(init.span()),
                        )],
                        refs,
                        is_re_export: false,
                    };
                }
            }
        }
        ExportContract {
            name: name.to_string(),
            line,
            signature: format!("{kw} {name}"),
            inferred_bodies: Vec::new(),
            refs,
            is_re_export: false,
        }
    }

    pub(super) fn extract_type_alias(&self, ta: &TSTypeAliasDeclaration<'a>) -> ExportContract {
        let name = ta.id.name.to_string();
        let mut own_generics = FxHashSet::default();
        let mut refs = SignatureRefs::default();
        let tp_str =
            self.format_type_params(ta.type_parameters.as_deref(), &mut own_generics, &mut refs);
        collect_type_refs(&ta.type_annotation, &own_generics, &mut refs);
        let rhs = self.norm(ta.type_annotation.span());
        ExportContract {
            name: name.clone(),
            line: self.line_of(ta.span),
            signature: format!("type {name}{tp_str} = {rhs}"),
            inferred_bodies: Vec::new(),
            refs,
            is_re_export: false,
        }
    }

    pub(super) fn extract_interface(&self, iface: &TSInterfaceDeclaration<'a>) -> ExportContract {
        let name = iface.id.name.to_string();
        let mut own_generics = FxHashSet::default();
        let mut refs = SignatureRefs::default();
        let tp_str = self.format_type_params(
            iface.type_parameters.as_deref(),
            &mut own_generics,
            &mut refs,
        );
        let extends_str = if iface.extends.is_empty() {
            String::new()
        } else {
            let list: Vec<String> = iface
                .extends
                .iter()
                .map(|ext| {
                    collect_ts_type_name(&ext.type_name, &own_generics, &mut refs);
                    if let Some(args) = &ext.type_arguments {
                        for arg in &args.params {
                            collect_type_refs(arg, &own_generics, &mut refs);
                        }
                    }
                    self.norm(ext.span)
                })
                .collect();
            format!(" extends {}", list.join(", "))
        };
        for member in &iface.body.body {
            collect_type_refs_from_signature(member, &own_generics, &mut refs);
        }
        let body = self.norm(iface.body.span);
        ExportContract {
            name: name.clone(),
            line: self.line_of(iface.span),
            signature: format!("interface {name}{tp_str}{extends_str} {body}"),
            inferred_bodies: Vec::new(),
            refs,
            is_re_export: false,
        }
    }

    pub(super) fn extract_enum(&self, en: &TSEnumDeclaration<'a>) -> ExportContract {
        let name = en.id.name.to_string();
        let const_prefix = if en.r#const { "const " } else { "" };
        let mut refs = SignatureRefs::default();
        let members: Vec<String> = en
            .body
            .members
            .iter()
            .map(|m| {
                if let Some(init) = &m.initializer {
                    collect_expr_ident_refs(init, &mut refs.values);
                }
                self.norm(m.span)
            })
            .collect();
        ExportContract {
            name: name.clone(),
            line: self.line_of(en.span),
            signature: format!("{const_prefix}enum {name} {{ {} }}", members.join(", ")),
            inferred_bodies: Vec::new(),
            refs,
            is_re_export: false,
        }
    }

    pub(super) fn extract_class(
        &self,
        export_name: &str,
        cls: &Class<'a>,
        line_span: Span,
    ) -> ExportContract {
        let mut own_generics = FxHashSet::default();
        let mut refs = SignatureRefs::default();
        let header = self.format_class_header(export_name, cls, &mut own_generics, &mut refs);

        let mut members = Vec::new();
        let mut inferred_bodies = Vec::new();
        for elem in &cls.body.body {
            match elem {
                ClassElement::MethodDefinition(method) => {
                    if let Some(sig) = self.format_class_method(
                        method,
                        &own_generics,
                        &mut refs,
                        &mut inferred_bodies,
                    ) {
                        members.push(sig);
                    }
                }
                ClassElement::PropertyDefinition(prop) => {
                    if let Some(sig) = self.format_class_property(
                        prop,
                        &own_generics,
                        &mut refs,
                        &mut inferred_bodies,
                    ) {
                        members.push(sig);
                    }
                }
                ClassElement::AccessorProperty(prop) => {
                    if !is_private_member(prop.accessibility, &prop.key) {
                        members.push(self.format_class_accessor(
                            prop,
                            &own_generics,
                            &mut refs,
                            &mut inferred_bodies,
                        ));
                    }
                }
                ClassElement::TSIndexSignature(idx) => {
                    collect_type_refs_from_index_sig(idx, &own_generics, &mut refs);
                    members.push(self.norm(idx.span));
                }
                ClassElement::StaticBlock(_) => {}
            }
        }

        let body = if members.is_empty() {
            "{}".to_string()
        } else {
            format!("{{ {} }}", members.join("; "))
        };
        ExportContract {
            name: export_name.to_string(),
            line: self.line_of(line_span),
            signature: format!("{header} {body}"),
            inferred_bodies,
            refs,
            is_re_export: false,
        }
    }

    fn format_class_header(
        &self,
        export_name: &str,
        cls: &Class<'a>,
        own_generics: &mut FxHashSet<&'a str>,
        refs: &mut SignatureRefs,
    ) -> String {
        let tp_str = self.format_type_params(cls.type_parameters.as_deref(), own_generics, refs);
        let extends_str = if let Some(heritage) = &cls.heritage {
            if let Expression::Identifier(id) = &heritage.expression {
                record_type_name(id.name.as_str(), own_generics, refs);
            }
            let super_tp = heritage.type_arguments.as_ref().map_or_default(|args| {
                for arg in &args.params {
                    collect_type_refs(arg, own_generics, refs);
                }
                self.norm(args.span)
            });
            format!(
                " extends {}{super_tp}",
                self.norm(heritage.expression.span())
            )
        } else {
            String::new()
        };
        let impl_str = if cls.implements.is_empty() {
            String::new()
        } else {
            let list: Vec<String> = cls
                .implements
                .iter()
                .map(|imp| {
                    collect_ts_type_name(&imp.expression, own_generics, refs);
                    if let Some(args) = &imp.type_arguments {
                        for arg in &args.params {
                            collect_type_refs(arg, own_generics, refs);
                        }
                    }
                    self.norm(imp.span)
                })
                .collect();
            format!(" implements {}", list.join(", "))
        };
        let abstract_prefix = if cls.r#abstract { "abstract " } else { "" };
        let cls_name = cls.id.as_ref().map_or(export_name, |id| id.name.as_str());
        format!("{abstract_prefix}class {cls_name}{tp_str}{extends_str}{impl_str}")
    }

    fn format_class_method(
        &self,
        method: &MethodDefinition<'a>,
        own_generics: &FxHashSet<&'a str>,
        refs: &mut SignatureRefs,
        inferred_bodies: &mut Vec<(ContractIncompleteReason, u64)>,
    ) -> Option<String> {
        let is_ctor = method.kind == MethodDefinitionKind::Constructor;
        if !is_ctor && is_private_member(method.accessibility, &method.key) {
            return None;
        }
        let mut m_generics = own_generics.clone();
        let m_tp = self.format_type_params(
            method.value.type_parameters.as_deref(),
            &mut m_generics,
            refs,
        );
        let params = self.format_formal_params(
            &method.value.params,
            &m_generics,
            refs,
            inferred_bodies,
            is_ctor,
        );
        let ret = if let Some(r) = &method.value.return_type {
            collect_type_refs(&r.type_annotation, &m_generics, refs);
            format!(": {}", self.norm(r.type_annotation.span()))
        } else {
            if let Some(body) = &method.value.body {
                if !matches!(
                    method.kind,
                    MethodDefinitionKind::Constructor | MethodDefinitionKind::Set
                ) {
                    inferred_bodies.push((
                        ContractIncompleteReason::InferredReturnType,
                        self.tokens_hash(body.span),
                    ));
                    collect_body_ident_refs(body, &mut refs.values);
                } else if is_ctor && has_this_property_assignment(body) {
                    inferred_bodies.push((
                        ContractIncompleteReason::InferredType,
                        self.tokens_hash(body.span),
                    ));
                }
            }
            String::new()
        };
        let mut parts = Vec::new();
        match method.accessibility {
            Some(TSAccessibility::Private) => parts.push("private"),
            Some(TSAccessibility::Protected) => parts.push("protected"),
            _ => {}
        }
        if method.r#static {
            parts.push("static");
        }
        if method.r#type == MethodDefinitionType::TSAbstractMethodDefinition {
            parts.push("abstract");
        }
        if method.value.r#async {
            parts.push("async");
        }
        match method.kind {
            MethodDefinitionKind::Get => parts.push("get"),
            MethodDefinitionKind::Set => parts.push("set"),
            _ => {}
        }
        let key = self.norm(method.key.span());
        let opt = if method.optional { "?" } else { "" };
        let prefix = if parts.is_empty() {
            String::new()
        } else {
            format!("{} ", parts.join(" "))
        };
        Some(format!("{prefix}{key}{opt}{m_tp}({params}){ret}"))
    }

    fn format_class_property(
        &self,
        prop: &PropertyDefinition<'a>,
        own_generics: &FxHashSet<&'a str>,
        refs: &mut SignatureRefs,
        inferred_bodies: &mut Vec<(ContractIncompleteReason, u64)>,
    ) -> Option<String> {
        if is_private_member(prop.accessibility, &prop.key) {
            return None;
        }
        let mut parts = Vec::new();
        if prop.accessibility == Some(TSAccessibility::Protected) {
            parts.push("protected");
        }
        if prop.r#static {
            parts.push("static");
        }
        if prop.r#type == PropertyDefinitionType::TSAbstractPropertyDefinition {
            parts.push("abstract");
        }
        if prop.readonly {
            parts.push("readonly");
        }
        let key = self.norm(prop.key.span());
        let opt = if prop.optional { "?" } else { "" };
        let ty = if let Some(ta) = &prop.type_annotation {
            collect_type_refs(&ta.type_annotation, own_generics, refs);
            format!(": {}", self.norm(ta.type_annotation.span()))
        } else {
            if let Some(val) = &prop.value {
                inferred_bodies.push((
                    ContractIncompleteReason::InferredType,
                    self.tokens_hash(val.span()),
                ));
                collect_expr_ident_refs(val, &mut refs.values);
            }
            String::new()
        };
        let prefix = if parts.is_empty() {
            String::new()
        } else {
            format!("{} ", parts.join(" "))
        };
        Some(format!("{prefix}{key}{opt}{ty}"))
    }

    fn format_class_accessor(
        &self,
        prop: &oxc_ast::ast::AccessorProperty<'a>,
        own_generics: &FxHashSet<&'a str>,
        refs: &mut SignatureRefs,
        inferred_bodies: &mut Vec<(ContractIncompleteReason, u64)>,
    ) -> String {
        let key = self.norm(prop.key.span());
        let ty = if let Some(ta) = &prop.type_annotation {
            collect_type_refs(&ta.type_annotation, own_generics, refs);
            format!(": {}", self.norm(ta.type_annotation.span()))
        } else {
            if let Some(val) = &prop.value {
                inferred_bodies.push((
                    ContractIncompleteReason::InferredType,
                    self.tokens_hash(val.span()),
                ));
                collect_expr_ident_refs(val, &mut refs.values);
            }
            String::new()
        };
        let mut prefix = String::new();
        if prop.accessibility == Some(TSAccessibility::Protected) {
            prefix.push_str("protected ");
        }
        if prop.r#static {
            prefix.push_str("static ");
        }
        format!("{prefix}accessor {key}{ty}")
    }

    fn format_type_params(
        &self,
        tp: Option<&oxc_ast::ast::TSTypeParameterDeclaration<'a>>,
        own_generics: &mut FxHashSet<&'a str>,
        refs: &mut SignatureRefs,
    ) -> String {
        let Some(tp) = tp else {
            return String::new();
        };
        for p in &tp.params {
            own_generics.insert(p.name.name.as_str());
        }
        collect_type_refs_from_type_params(tp, own_generics, refs);
        self.norm(tp.span)
    }

    fn format_formal_params(
        &self,
        params: &FormalParameters<'a>,
        own_generics: &FxHashSet<&str>,
        refs: &mut SignatureRefs,
        inferred_bodies: &mut Vec<(ContractIncompleteReason, u64)>,
        is_constructor: bool,
    ) -> String {
        let mut parts: Vec<String> = params
            .items
            .iter()
            .map(|p| {
                self.format_formal_param(p, own_generics, refs, inferred_bodies, is_constructor)
            })
            .collect();
        if let Some(rest) = &params.rest {
            let pat = self.norm(rest.rest.argument.span());
            let ty = if let Some(ta) = &rest.type_annotation {
                collect_type_refs(&ta.type_annotation, own_generics, refs);
                format!(": {}", self.norm(ta.type_annotation.span()))
            } else {
                String::new()
            };
            parts.push(format!("...{pat}{ty}"));
        }
        parts.join(", ")
    }

    fn format_formal_param(
        &self,
        param: &FormalParameter<'a>,
        own_generics: &FxHashSet<&str>,
        refs: &mut SignatureRefs,
        inferred_bodies: &mut Vec<(ContractIncompleteReason, u64)>,
        is_constructor: bool,
    ) -> String {
        let mut prefix = String::new();
        if is_constructor {
            match param.accessibility {
                Some(TSAccessibility::Public) => prefix.push_str("public "),
                Some(TSAccessibility::Protected) => prefix.push_str("protected "),
                Some(TSAccessibility::Private) => prefix.push_str("private "),
                // `override` alone declares a public property.
                None if param.r#override && !param.readonly => prefix.push_str("public "),
                None => {}
            }
            if param.readonly {
                prefix.push_str("readonly ");
            }
        }
        let optional = param.optional || param.initializer.is_some();
        let opt_mark = if optional { "?" } else { "" };
        let pat_str = self.norm(param.pattern.span());
        let ty_str = if let Some(ta) = &param.type_annotation {
            collect_type_refs(&ta.type_annotation, own_generics, refs);
            format!(": {}", self.norm(ta.type_annotation.span()))
        } else {
            if let Some(init) = &param.initializer {
                inferred_bodies.push((
                    ContractIncompleteReason::InferredType,
                    self.tokens_hash(init.span()),
                ));
                collect_expr_ident_refs(init, &mut refs.values);
            }
            String::new()
        };
        format!("{prefix}{pat_str}{opt_mark}{ty_str}")
    }
}

fn is_private_member(accessibility: Option<TSAccessibility>, key: &PropertyKey<'_>) -> bool {
    accessibility == Some(TSAccessibility::Private)
        || matches!(key, PropertyKey::PrivateIdentifier(_))
}

fn collect_binding_identifiers(pat: &BindingPattern<'_>, out: &mut Vec<String>) {
    match pat {
        BindingPattern::BindingIdentifier(id) => out.push(id.name.to_string()),
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                collect_binding_identifiers(&prop.value, out);
            }
            if let Some(rest) = &obj.rest {
                collect_binding_identifiers(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            for elem in arr
                .elements
                .iter()
                .filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
            {
                collect_binding_identifiers(elem, out);
            }
            if let Some(rest) = &arr.rest {
                collect_binding_identifiers(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(assign) => {
            collect_binding_identifiers(&assign.left, out);
        }
    }
}

fn collect_arrow_body_ident_refs(
    body: &oxc_ast::ast::ArrowFunctionBody<'_>,
    out: &mut std::collections::BTreeSet<String>,
) {
    if let Some(expr) = body.as_expression() {
        collect_expr_ident_refs(expr, out);
    } else if let oxc_ast::ast::ArrowFunctionBody::FunctionBody(fb) = body {
        collect_body_ident_refs(fb, out);
    }
}
