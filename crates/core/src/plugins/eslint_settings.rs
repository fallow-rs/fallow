//! Extraction of `settings` package references across legacy and flat ESLint configs.
//!
//! Flat configs export an array of config objects, often wrapped in helper calls
//! such as `defineConfig([...])` or `tseslint.config(...)`. Legacy configs can
//! also declare `settings` inside `overrides` items. This module walks every
//! reachable exported config object and extracts resolver and parser packages
//! referenced by `eslint-plugin-import` and `eslint-plugin-import-x` settings.

use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, ArrowFunctionBody, BindingPattern,
    CallExpression, Declaration, ExportDefaultDeclarationKind, Expression, FormalParameters,
    FunctionBody, ImportDeclarationSpecifier, LogicalOperator, ObjectExpression,
    ObjectPropertyKind, Program, Statement,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::config_parser;
use super::super::config_parser_array_pushes::collect_added_entries;
use super::is_path_like_extends;

/// The keys whose value holds more config objects.
const NESTED_CONFIG_KEYS: &[&str] = &["overrides", "extends"];

/// Maximum number of config objects collected from one ESLint config file.
const MAX_CONFIG_OBJECTS: usize = 64;

/// Maximum AST recursion depth when walking exported config expressions.
const MAX_WALK_DEPTH: u8 = 16;

/// Maximum top-level variable or helper-function hops followed per walk path.
const MAX_BINDING_HOPS: u8 = 16;

/// Overall step cap so DAG fan-outs finish in linear time.
const MAX_WALK_STEPS: usize = 2_048;

/// Maximum recursion depth when unpacking a single `settings` value expression.
const MAX_SETTING_VALUE_DEPTH: u8 = 8;

/// Extract deduplicated resolver and parser package dependencies from `settings`
/// across every reachable config object in an ESLint config AST.
pub(super) fn extract_settings_dependencies(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
) -> Vec<String> {
    ast.read(|program| {
        let mut collector = ConfigObjectCollector::new(program, &["settings"]);
        collector.collect_exported();

        let mut deps = Vec::new();
        let mut seen = FxHashSet::default();
        for obj in collector.objects {
            collect_object_settings_deps(obj, &mut deps, &mut seen);
        }
        if collector.uses_import_typescript_preset
            && seen.insert(IMPORT_TYPESCRIPT_RESOLVER.to_string())
        {
            deps.push(IMPORT_TYPESCRIPT_RESOLVER.to_string());
        }
        Some(deps)
    })
    .unwrap_or_default()
}

const IMPORT_TYPESCRIPT_RESOLVER: &str = "eslint-import-resolver-typescript";

/// The plugin whose `typescript` preset sets the TypeScript resolver. The preset
/// of the same name in `eslint-plugin-import` sets the Node resolver.
const IMPORT_X_PLUGIN: &str = "eslint-plugin-import-x";

/// Every config object that the export of an ESLint config can reach. From a
/// spread before a property of `replaced_keys`, only `overrides` and `extends`
/// are followed, because the property replaces what the spread sets for it.
pub(super) fn exported_config_objects<'a>(
    program: &'a Program<'a>,
    replaced_keys: &'static [&'static str],
) -> Vec<&'a ObjectExpression<'a>> {
    let mut collector = ConfigObjectCollector::new(program, replaced_keys);
    collector.collect_exported();
    collector.objects
}

/// Resolve an ESLint import resolver name to a package dependency.
///
/// - `"typescript"` -> `Some("eslint-import-resolver-typescript")`
/// - `"node"` -> `None` (`eslint-plugin-import` depends on it, and
///   `eslint-plugin-import-x` has its own node resolver)
/// - `"eslint-import-resolver-typescript"` -> `Some("eslint-import-resolver-typescript")`
/// - `"@scope/custom-resolver/dist"` -> `Some("@scope/custom-resolver")`
/// - `"./local-resolver.js"` -> `None` (local path)
pub(super) fn resolve_eslint_resolver_name(name: &str) -> Option<String> {
    if name.is_empty()
        || name == "node"
        || is_path_like_extends(name)
        || is_windows_absolute_path(name)
    {
        return None;
    }
    if name.starts_with("eslint-import-resolver-") || name.starts_with('@') {
        Some(crate::resolve::extract_package_name(name))
    } else {
        Some(format!(
            "eslint-import-resolver-{}",
            crate::resolve::extract_package_name(name)
        ))
    }
}

pub(super) fn resolve_eslint_parser_setting_name(name: &str) -> Option<String> {
    if name.is_empty() || is_path_like_extends(name) || is_windows_absolute_path(name) {
        return None;
    }
    Some(crate::resolve::extract_package_name(name))
}

fn is_windows_absolute_path(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

#[derive(Clone, Copy)]
enum SettingValueKind {
    Resolver,
    Parser,
}

#[derive(Default)]
struct SettingsSlot<'a> {
    values: Vec<&'a Expression<'a>>,
    statically_truthy: bool,
}

impl<'a> SettingsSlot<'a> {
    fn set(&mut self, expr: &'a Expression<'a>, unconditional: bool) {
        if unconditional {
            self.values.clear();
            self.statically_truthy = is_statically_truthy_setting(expr);
        }
        self.values.push(expr);
    }
}

#[derive(Default)]
struct ImportSettings<'a> {
    resolver: SettingsSlot<'a>,
    x_resolver_next: SettingsSlot<'a>,
    x_resolver_legacy: SettingsSlot<'a>,
    x_resolver: SettingsSlot<'a>,
    parsers: SettingsSlot<'a>,
    x_parsers: SettingsSlot<'a>,
}

impl<'a> ImportSettings<'a> {
    fn slot_mut(&mut self, key: &str) -> Option<&mut SettingsSlot<'a>> {
        match key {
            "import/resolver" => Some(&mut self.resolver),
            "import-x/resolver-next" => Some(&mut self.x_resolver_next),
            "import-x/resolver-legacy" => Some(&mut self.x_resolver_legacy),
            "import-x/resolver" => Some(&mut self.x_resolver),
            "import/parsers" => Some(&mut self.parsers),
            "import-x/parsers" => Some(&mut self.x_parsers),
            _ => None,
        }
    }
}

fn collect_object_settings_deps(
    obj: &ObjectExpression<'_>,
    deps: &mut Vec<String>,
    seen: &mut FxHashSet<String>,
) {
    let Some(settings) = config_parser::property_object(obj, "settings") else {
        return;
    };

    let mut extracted = ImportSettings::default();
    visit_properties(
        settings,
        MAX_SETTING_VALUE_DEPTH,
        true,
        &mut |key, value, unconditional| {
            if let Some(slot) = extracted.slot_mut(key) {
                slot.set(value, unconditional);
            }
        },
    );

    // `eslint-plugin-import` reads `import/resolver`.
    push_slot_deps(
        &extracted.resolver,
        SettingValueKind::Resolver,
        resolve_eslint_resolver_name,
        deps,
        seen,
    );

    // `eslint-plugin-import-x` selects `resolver-next`, else `resolver-legacy`,
    // else `resolver`. Shadowed fallback keys stay unread when a higher-priority
    // setting is statically truthy in the same `settings` object.
    if !extracted.x_resolver_next.statically_truthy {
        push_slot_deps(
            &extracted.x_resolver_legacy,
            SettingValueKind::Resolver,
            resolve_eslint_resolver_name,
            deps,
            seen,
        );
        if !extracted.x_resolver_legacy.statically_truthy {
            push_slot_deps(
                &extracted.x_resolver,
                SettingValueKind::Resolver,
                resolve_eslint_resolver_name,
                deps,
                seen,
            );
        }
    }

    push_slot_deps(
        &extracted.parsers,
        SettingValueKind::Parser,
        resolve_eslint_parser_setting_name,
        deps,
        seen,
    );
    push_slot_deps(
        &extracted.x_parsers,
        SettingValueKind::Parser,
        resolve_eslint_parser_setting_name,
        deps,
        seen,
    );
}

fn push_slot_deps(
    slot: &SettingsSlot<'_>,
    kind: SettingValueKind,
    resolve: fn(&str) -> Option<String>,
    deps: &mut Vec<String>,
    seen: &mut FxHashSet<String>,
) {
    let mut raw = Vec::new();
    for expr in &slot.values {
        collect_setting_value_names(expr, MAX_SETTING_VALUE_DEPTH, kind, &mut raw);
    }
    for name in raw {
        if let Some(pkg) = resolve(&name)
            && seen.insert(pkg.clone())
        {
            deps.push(pkg);
        }
    }
}

/// Calls `visit` for each property that `obj` or a spread in it can set, in
/// source order. The flag is true when every run of the config sets it.
fn visit_properties<'a>(
    obj: &'a ObjectExpression<'a>,
    depth: u8,
    unconditional: bool,
    visit: &mut dyn FnMut(&str, &'a Expression<'a>, bool),
) {
    if depth == 0 {
        return;
    }
    for prop in &obj.properties {
        match prop {
            ObjectPropertyKind::ObjectProperty(prop) => {
                if let Some(key) = config_parser::property_key_to_string(&prop.key) {
                    visit(&key, &prop.value, unconditional);
                }
            }
            ObjectPropertyKind::MethodProperty(_) => {}
            ObjectPropertyKind::SpreadProperty(spread) => {
                visit_expression_properties(&spread.argument, depth - 1, unconditional, visit);
            }
        }
    }
}

/// [`visit_properties`] for each object literal that `expr` can give.
fn visit_expression_properties<'a>(
    expr: &'a Expression<'a>,
    depth: u8,
    unconditional: bool,
    visit: &mut dyn FnMut(&str, &'a Expression<'a>, bool),
) {
    let unconditional =
        unconditional && matches!(expr.get_inner_expression(), Expression::ObjectExpression(_));
    for obj in object_branches(expr, depth) {
        visit_properties(obj, depth - 1, unconditional, visit);
    }
}

/// The object literals that `expr` can give. A condition or a logical operator
/// can give more than one.
fn object_branches<'a>(expr: &'a Expression<'a>, depth: u8) -> Vec<&'a ObjectExpression<'a>> {
    if depth == 0 {
        return Vec::new();
    }
    match expr.get_inner_expression() {
        Expression::ObjectExpression(obj) => vec![obj],
        Expression::ConditionalExpression(cond) => {
            let mut objects = object_branches(&cond.consequent, depth - 1);
            objects.extend(object_branches(&cond.alternate, depth - 1));
            objects
        }
        Expression::LogicalExpression(logic) => {
            let mut objects = object_branches(&logic.right, depth - 1);
            if matches!(
                logic.operator,
                LogicalOperator::Or | LogicalOperator::Coalesce
            ) {
                objects.extend(object_branches(&logic.left, depth - 1));
            }
            objects
        }
        _ => Vec::new(),
    }
}

/// The values that `key` of `obj` can have. A later static property replaces
/// the values before it.
pub(super) fn property_values<'a>(
    obj: &'a ObjectExpression<'a>,
    key: &str,
) -> Vec<&'a Expression<'a>> {
    let mut slot = SettingsSlot::default();
    visit_properties(
        obj,
        MAX_SETTING_VALUE_DEPTH,
        true,
        &mut |name, value, unconditional| {
            if name == key {
                slot.set(value, unconditional);
            }
        },
    );
    slot.values
}

/// The object literals that one of `values` can give.
pub(super) fn value_objects<'a>(values: &[&'a Expression<'a>]) -> Vec<&'a ObjectExpression<'a>> {
    values
        .iter()
        .flat_map(|value| object_branches(value, MAX_SETTING_VALUE_DEPTH))
        .collect()
}

/// Each value of each object literal that `expr` can give, for a map whose
/// keys do not matter.
pub(super) fn map_values<'a>(expr: &'a Expression<'a>) -> Vec<&'a Expression<'a>> {
    let mut values = Vec::new();
    visit_expression_properties(expr, MAX_SETTING_VALUE_DEPTH, true, &mut |_, value, _| {
        values.push(value);
    });
    values
}

fn is_statically_truthy_setting(expr: &Expression<'_>) -> bool {
    match expr.get_inner_expression() {
        Expression::ObjectExpression(_) => true,
        Expression::ArrayExpression(arr) => !arr.elements.is_empty(),
        Expression::StringLiteral(s) => !s.value.is_empty(),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            t.quasis.iter().any(|q| !q.value.raw.is_empty())
        }
        Expression::BooleanLiteral(b) => b.value,
        _ => false,
    }
}

fn collect_setting_value_names(
    expr: &Expression<'_>,
    depth: u8,
    kind: SettingValueKind,
    out: &mut Vec<String>,
) {
    if depth == 0 {
        return;
    }
    let inner = expr.get_inner_expression();
    if let Some(value) = config_parser::expression_to_string(inner) {
        out.push(value);
        return;
    }
    match inner {
        Expression::ArrayExpression(arr) if matches!(kind, SettingValueKind::Resolver) => {
            collect_setting_array_names(arr, depth - 1, kind, out);
        }
        Expression::ObjectExpression(obj) => {
            collect_setting_object_names(obj, depth - 1, kind, out);
        }
        Expression::ConditionalExpression(cond) => {
            collect_setting_value_names(&cond.consequent, depth - 1, kind, out);
            collect_setting_value_names(&cond.alternate, depth - 1, kind, out);
        }
        Expression::LogicalExpression(logic) => {
            if matches!(
                logic.operator,
                LogicalOperator::Or | LogicalOperator::Coalesce
            ) {
                collect_setting_value_names(&logic.left, depth - 1, kind, out);
            }
            collect_setting_value_names(&logic.right, depth - 1, kind, out);
        }
        _ => {}
    }
}

fn collect_setting_array_names(
    arr: &ArrayExpression<'_>,
    depth: u8,
    kind: SettingValueKind,
    out: &mut Vec<String>,
) {
    for element in &arr.elements {
        match element {
            ArrayExpressionElement::SpreadElement(spread) => {
                collect_setting_value_names(&spread.argument, depth, kind, out);
            }
            _ => {
                if let Some(elem_expr) = element.as_expression() {
                    collect_setting_value_names(elem_expr, depth, kind, out);
                }
            }
        }
    }
}

fn collect_setting_object_names(
    obj: &ObjectExpression<'_>,
    depth: u8,
    kind: SettingValueKind,
    out: &mut Vec<String>,
) {
    if matches!(kind, SettingValueKind::Resolver) && is_inline_resolver_object(obj) {
        return;
    }
    for prop in &obj.properties {
        match prop {
            ObjectPropertyKind::ObjectProperty(prop) => {
                if let Some(key) = config_parser::property_key_to_string(&prop.key) {
                    out.push(key);
                }
            }
            ObjectPropertyKind::MethodProperty(_) => {}
            ObjectPropertyKind::SpreadProperty(spread) => {
                collect_setting_value_names(&spread.argument, depth, kind, out);
            }
        }
    }
}

/// True when an object literal is an inline resolver descriptor rather than a
/// `{ [resolverName]: options }` map (for example `{ name, resolver }` or
/// `{ interfaceVersion: 3, resolve() {} }`).
fn is_inline_resolver_object(obj: &ObjectExpression<'_>) -> bool {
    (config_parser::find_property(obj, "name").is_some()
        && config_parser::find_property(obj, "resolver").is_some())
        || (config_parser::find_property(obj, "interfaceVersion").is_some()
            && config_parser::find_property(obj, "resolve").is_some())
}

#[derive(Clone, Copy)]
enum LocalCallee<'a> {
    Function(&'a FormalParameters<'a>, &'a FunctionBody<'a>),
    Arrow(&'a FormalParameters<'a>, &'a ArrowFunctionBody<'a>),
}

/// Collects every config `ObjectExpression` reachable from the file's export.
struct ConfigObjectCollector<'a> {
    program: &'a Program<'a>,
    objects: Vec<&'a ObjectExpression<'a>>,
    seen_objects: FxHashSet<usize>,
    inits: Option<FxHashMap<&'a str, &'a Expression<'a>>>,
    functions: Option<FxHashMap<&'a str, LocalCallee<'a>>>,
    import_bindings: ImportPluginBindings<'a>,
    uses_import_typescript_preset: bool,
    checked_added: FxHashSet<&'a str>,
    walked_vars: FxHashMap<&'a str, (u8, u8)>,
    in_progress: FxHashSet<&'a str>,
    param_scopes: Vec<FxHashMap<&'a str, &'a Expression<'a>>>,
    steps: usize,
    replaced_keys: &'static [&'static str],
}

impl<'a> ConfigObjectCollector<'a> {
    fn new(program: &'a Program<'a>, replaced_keys: &'static [&'static str]) -> Self {
        Self {
            program,
            objects: Vec::new(),
            seen_objects: FxHashSet::default(),
            inits: None,
            functions: None,
            import_bindings: ImportPluginBindings::collect(program),
            uses_import_typescript_preset: false,
            checked_added: FxHashSet::default(),
            walked_vars: FxHashMap::default(),
            in_progress: FxHashSet::default(),
            param_scopes: Vec::new(),
            steps: 0,
            replaced_keys,
        }
    }

    fn take_step(&mut self) -> bool {
        if self.steps >= MAX_WALK_STEPS || self.objects.len() >= MAX_CONFIG_OBJECTS {
            return false;
        }
        self.steps += 1;
        true
    }

    fn collect_exported(&mut self) {
        let mut found_export = false;
        for stmt in &self.program.body {
            match stmt {
                Statement::ExportDefaultDeclaration(decl) => {
                    found_export = true;
                    self.walk_default_export(&decl.declaration);
                }
                Statement::ExportNamedDeclaration(decl) => {
                    for spec in &decl.specifiers {
                        if spec.exported.name() == "default" {
                            found_export = true;
                            self.walk_variable(
                                spec.local.name().as_str(),
                                MAX_WALK_DEPTH,
                                MAX_BINDING_HOPS,
                            );
                        }
                    }
                }
                Statement::ExpressionStatement(expr_stmt) => {
                    if let Expression::AssignmentExpression(assign) = &expr_stmt.expression
                        && config_parser::is_module_exports_target(&assign.left)
                    {
                        found_export = true;
                        self.walk_expr(&assign.right, MAX_WALK_DEPTH, MAX_BINDING_HOPS);
                    }
                }
                _ => {}
            }
        }

        if !found_export
            && self.program.body.len() == 1
            && let Statement::ExpressionStatement(expr_stmt) = &self.program.body[0]
        {
            self.walk_expr(&expr_stmt.expression, MAX_WALK_DEPTH, MAX_BINDING_HOPS);
        }
    }

    fn walk_default_export(&mut self, declaration: &'a ExportDefaultDeclarationKind<'a>) {
        match declaration {
            ExportDefaultDeclarationKind::ObjectExpression(obj) => {
                self.push_object(obj, MAX_WALK_DEPTH, MAX_BINDING_HOPS);
            }
            ExportDefaultDeclarationKind::FunctionDeclaration(func) if !func.generator => {
                if let Some(body) = &func.body {
                    self.walk_statements(&body.statements, MAX_WALK_DEPTH, MAX_BINDING_HOPS);
                }
            }
            other => {
                if let Some(expr) = other.as_expression() {
                    self.walk_expr(expr, MAX_WALK_DEPTH, MAX_BINDING_HOPS);
                }
            }
        }
    }

    fn push_object(&mut self, obj: &'a ObjectExpression<'a>, depth: u8, hops: u8) {
        if self.objects.len() >= MAX_CONFIG_OBJECTS
            || !self.seen_objects.insert(std::ptr::from_ref(obj) as usize)
        {
            return;
        }
        self.objects.push(obj);
        if depth == 0 {
            return;
        }
        // A later static property replaces the value from earlier spreads in
        // the same object literal.
        let last_replaced_index = obj.properties.iter().rposition(|prop| {
            matches!(
                prop,
                ObjectPropertyKind::ObjectProperty(p)
                    if config_parser::property_key_to_string(&p.key)
                        .is_some_and(|key| self.replaced_keys.contains(&key.as_str()))
            )
        });
        for (idx, prop) in obj.properties.iter().enumerate() {
            match prop {
                ObjectPropertyKind::ObjectProperty(p) => {
                    if config_parser::property_key_to_string(&p.key)
                        .is_some_and(|key| NESTED_CONFIG_KEYS.contains(&key.as_str()))
                    {
                        self.walk_expr(&p.value, depth - 1, hops);
                    }
                }
                ObjectPropertyKind::SpreadProperty(spread)
                    if last_replaced_index.is_none_or(|last| idx > last) =>
                {
                    self.walk_expr(&spread.argument, depth - 1, hops);
                }
                // A later property replaces only its own key of the spread.
                ObjectPropertyKind::SpreadProperty(spread) => {
                    for replaced in value_objects(&[&spread.argument]) {
                        for key in NESTED_CONFIG_KEYS {
                            let is_replaced = obj.properties[idx..].iter().any(|later| {
                                later
                                    .key()
                                    .is_some_and(|name| name.is_specific_static_name(key))
                            });
                            if !is_replaced
                                && let Some(p) = config_parser::find_property(replaced, key)
                            {
                                self.walk_expr(&p.value, depth - 1, hops);
                            }
                        }
                    }
                }
                ObjectPropertyKind::MethodProperty(_) => {}
            }
        }
    }

    fn walk_expr(&mut self, expr: &'a Expression<'a>, depth: u8, hops: u8) {
        if depth == 0 || !self.take_step() {
            return;
        }
        match expr.get_inner_expression() {
            Expression::ObjectExpression(obj) => self.push_object(obj, depth, hops),
            Expression::ArrayExpression(arr) => self.walk_array(arr, depth - 1, hops),
            Expression::CallExpression(call) => self.walk_call(call, depth - 1, hops),
            Expression::ArrowFunctionExpression(arrow) => self.walk_arrow(arrow, depth - 1, hops),
            Expression::FunctionExpression(func) if !func.generator => {
                if let Some(body) = &func.body {
                    self.walk_statements(&body.statements, depth - 1, hops);
                }
            }
            Expression::ConditionalExpression(cond) => {
                self.walk_expr(&cond.consequent, depth - 1, hops);
                self.walk_expr(&cond.alternate, depth - 1, hops);
            }
            Expression::LogicalExpression(logic) => {
                if matches!(
                    logic.operator,
                    LogicalOperator::Or | LogicalOperator::Coalesce
                ) {
                    self.walk_expr(&logic.left, depth - 1, hops);
                }
                self.walk_expr(&logic.right, depth - 1, hops);
            }
            Expression::Identifier(id) => self.walk_variable(id.name.as_str(), depth, hops),
            Expression::StaticMemberExpression(_) | Expression::ComputedMemberExpression(_)
                if self.is_import_typescript_preset(expr) =>
            {
                self.uses_import_typescript_preset = true;
            }
            _ => {}
        }
    }

    fn is_import_typescript_preset(&self, expr: &'a Expression<'a>) -> bool {
        if self.import_bindings.plugin.is_empty() && self.import_bindings.configs.is_empty() {
            return false;
        }
        let Some((root, props)) = extract_member_chain(expr) else {
            return false;
        };
        let props: Vec<&str> = props.iter().map(String::as_str).collect();
        if self.import_bindings.configs.contains(root) && props.as_slice() == ["typescript"] {
            return true;
        }
        self.import_bindings.plugin.contains(root)
            && matches!(
                props.as_slice(),
                ["flatConfigs" | "configs", "typescript"]
                    | [
                        "importX" | "default",
                        "flatConfigs" | "configs",
                        "typescript"
                    ]
            )
    }

    fn walk_array(&mut self, arr: &'a ArrayExpression<'a>, depth: u8, hops: u8) {
        for element in &arr.elements {
            match element {
                ArrayExpressionElement::SpreadElement(spread) => {
                    self.walk_expr(&spread.argument, depth, hops);
                }
                _ => {
                    if let Some(elem_expr) = element.as_expression() {
                        self.walk_expr(elem_expr, depth, hops);
                    }
                }
            }
        }
    }

    fn walk_call(&mut self, call: &'a CallExpression<'a>, depth: u8, hops: u8) {
        match call.callee.get_inner_expression() {
            Expression::StaticMemberExpression(member) => {
                self.walk_expr(&member.object, depth, hops);
            }
            Expression::Identifier(id)
                if self.walk_local_callee(id.name.as_str(), call, depth, hops) =>
            {
                return;
            }
            _ => {}
        }
        for arg in &call.arguments {
            self.walk_argument(arg, depth, hops);
        }
    }

    fn walk_argument(&mut self, arg: &'a Argument<'a>, depth: u8, hops: u8) {
        match arg {
            Argument::SpreadElement(spread) => self.walk_expr(&spread.argument, depth, hops),
            _ => {
                if let Some(expr) = arg.as_expression() {
                    self.walk_expr(expr, depth, hops);
                }
            }
        }
    }

    fn walk_arrow(
        &mut self,
        arrow: &'a oxc_ast::ast::ArrowFunctionExpression<'a>,
        depth: u8,
        hops: u8,
    ) {
        self.walk_arrow_body(&arrow.body, depth, hops);
    }

    fn walk_arrow_body(&mut self, body: &'a ArrowFunctionBody<'a>, depth: u8, hops: u8) {
        match body {
            ArrowFunctionBody::FunctionBody(body) => {
                self.walk_statements(&body.statements, depth, hops);
            }
            body => {
                if let Some(expr) = body.as_expression() {
                    self.walk_expr(expr, depth, hops);
                }
            }
        }
    }

    fn walk_statements(&mut self, statements: &'a [Statement<'a>], depth: u8, hops: u8) {
        if depth == 0 || !self.take_step() {
            return;
        }
        for stmt in statements {
            match stmt {
                Statement::ReturnStatement(ret) => {
                    if let Some(arg) = &ret.argument {
                        self.walk_expr(arg, depth - 1, hops);
                    }
                    break;
                }
                Statement::ThrowStatement(_) => break,
                Statement::BlockStatement(block) => {
                    self.walk_statements(&block.body, depth - 1, hops);
                }
                Statement::IfStatement(if_stmt) => {
                    self.walk_statements(
                        std::slice::from_ref(&if_stmt.consequent),
                        depth - 1,
                        hops,
                    );
                    if let Some(alt) = &if_stmt.alternate {
                        self.walk_statements(std::slice::from_ref(alt), depth - 1, hops);
                    }
                }
                _ => {}
            }
        }
    }

    fn walk_variable(&mut self, name: &'a str, depth: u8, hops: u8) {
        if let Some(bound) = self.param_binding(name) {
            if hops > 0 {
                self.walk_expr(bound, depth, hops - 1);
            }
            return;
        }
        if hops == 0 || !self.in_progress.insert(name) {
            return;
        }
        if self.param_scopes.is_empty()
            && self
                .walked_vars
                .get(name)
                .is_some_and(|&(d, h)| d >= depth && h >= hops)
        {
            self.in_progress.remove(name);
            return;
        }
        if let Some(init) = self.variable_init(name) {
            self.walk_expr(init, depth, hops - 1);
        }
        if self.checked_added.insert(name) {
            let mut added = Vec::new();
            collect_added_entries(&self.program.body, name, &mut added);
            for arg in added {
                self.walk_argument(arg, depth.saturating_sub(1), hops - 1);
            }
        }
        if self.param_scopes.is_empty() {
            self.walked_vars
                .entry(name)
                .and_modify(|(d, h)| {
                    *d = (*d).max(depth);
                    *h = (*h).max(hops);
                })
                .or_insert((depth, hops));
        }
        self.in_progress.remove(name);
    }

    fn param_binding(&self, name: &str) -> Option<&'a Expression<'a>> {
        self.param_scopes
            .last()
            .and_then(|scope| scope.get(name).copied())
    }

    /// Walks a known local helper function body with simple parameter bindings.
    /// Returns `true` when `name` resolved to a local function, so the caller
    /// does not blindly walk unused arguments.
    fn walk_local_callee(
        &mut self,
        name: &'a str,
        call: &'a CallExpression<'a>,
        depth: u8,
        hops: u8,
    ) -> bool {
        let Some(callee) = self.local_callee(name) else {
            return false;
        };
        if hops == 0 || !self.in_progress.insert(name) {
            return true;
        }
        let params = match callee {
            LocalCallee::Function(params, _) | LocalCallee::Arrow(params, _) => params,
        };
        let bindings = bind_call_parameters(params, &call.arguments);
        self.param_scopes.push(bindings);
        match callee {
            LocalCallee::Function(_, body) => {
                self.walk_statements(&body.statements, depth, hops - 1);
            }
            LocalCallee::Arrow(_, body) => {
                self.walk_arrow_body(body, depth, hops - 1);
            }
        }
        self.param_scopes.pop();
        self.in_progress.remove(name);
        true
    }

    fn variable_init(&mut self, name: &str) -> Option<&'a Expression<'a>> {
        let program = self.program;
        self.inits
            .get_or_insert_with(|| {
                let mut map = FxHashMap::default();
                for decl in config_parser::top_level_variable_declarations(program) {
                    for declarator in &decl.declarations {
                        if let BindingPattern::BindingIdentifier(id) = &declarator.id
                            && let Some(init) = &declarator.init
                        {
                            map.entry(id.name.as_str()).or_insert(init);
                        }
                    }
                }
                map
            })
            .get(name)
            .copied()
    }

    fn local_callee(&mut self, name: &str) -> Option<LocalCallee<'a>> {
        let program = self.program;
        self.functions
            .get_or_insert_with(|| collect_local_callees(program))
            .get(name)
            .copied()
    }
}

fn bind_call_parameters<'a>(
    params: &'a FormalParameters<'a>,
    arguments: &'a [Argument<'a>],
) -> FxHashMap<&'a str, &'a Expression<'a>> {
    let mut bindings = FxHashMap::default();
    for (param, arg) in params.items.iter().zip(arguments.iter()) {
        let Some(expr) = arg.as_expression() else {
            break;
        };
        if let BindingPattern::BindingIdentifier(id) = &param.pattern {
            bindings.insert(id.name.as_str(), expr);
        }
    }
    bindings
}

fn collect_local_callees<'a>(program: &'a Program<'a>) -> FxHashMap<&'a str, LocalCallee<'a>> {
    let mut map = FxHashMap::default();
    for stmt in &program.body {
        match stmt {
            Statement::FunctionDeclaration(func) => insert_function_callee(&mut map, func),
            Statement::ExportDeclaration(export) => {
                if let Declaration::FunctionDeclaration(func) = &export.declaration {
                    insert_function_callee(&mut map, func);
                }
            }
            _ => {}
        }
    }
    for decl in config_parser::top_level_variable_declarations(program) {
        for declarator in &decl.declarations {
            if let BindingPattern::BindingIdentifier(id) = &declarator.id
                && let Some(init) = &declarator.init
            {
                match init.get_inner_expression() {
                    Expression::ArrowFunctionExpression(arrow) => {
                        map.entry(id.name.as_str())
                            .or_insert(LocalCallee::Arrow(&arrow.params, &arrow.body));
                    }
                    Expression::FunctionExpression(func) if !func.generator => {
                        if let Some(body) = &func.body {
                            map.entry(id.name.as_str())
                                .or_insert(LocalCallee::Function(&func.params, body));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    map
}

fn insert_function_callee<'a>(
    map: &mut FxHashMap<&'a str, LocalCallee<'a>>,
    func: &'a oxc_ast::ast::Function<'a>,
) {
    if !func.generator
        && let Some(id) = &func.id
        && let Some(body) = &func.body
    {
        map.entry(id.name.as_str())
            .or_insert(LocalCallee::Function(&func.params, body));
    }
}

/// The local names that a config binds to exports of `eslint-plugin-import-x`.
#[derive(Default)]
struct ImportPluginBindings<'a> {
    /// Names of the plugin object.
    plugin: FxHashSet<&'a str>,
    /// Names of its `flatConfigs` or `configs` object.
    configs: FxHashSet<&'a str>,
}

impl<'a> ImportPluginBindings<'a> {
    fn collect(program: &'a Program<'a>) -> Self {
        let mut bindings = Self::default();
        for stmt in &program.body {
            match stmt {
                Statement::ImportDeclaration(decl)
                    if !decl.import_kind.is_type()
                        && decl.source.value.as_str() == Some(IMPORT_X_PLUGIN) =>
                {
                    for specifier in decl.specifiers.iter().flatten() {
                        bindings.add_specifier(specifier);
                    }
                }
                Statement::VariableDeclaration(decl) => {
                    for declarator in &decl.declarations {
                        if declarator
                            .init
                            .as_ref()
                            .is_some_and(is_import_plugin_require)
                        {
                            bindings.add_require(&declarator.id);
                        }
                    }
                }
                _ => {}
            }
        }
        bindings
    }

    fn add_specifier(&mut self, specifier: &'a ImportDeclarationSpecifier<'a>) {
        match specifier {
            ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                self.plugin.insert(s.local.name.as_str());
            }
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                self.plugin.insert(s.local.name.as_str());
            }
            ImportDeclarationSpecifier::ImportSpecifier(s) if !s.import_kind.is_type() => {
                self.add_export(s.imported.name().as_str(), s.local.name.as_str());
            }
            ImportDeclarationSpecifier::ImportSpecifier(_) => {}
        }
    }

    fn add_require(&mut self, target: &'a BindingPattern<'a>) {
        match target {
            BindingPattern::BindingIdentifier(id) => {
                self.plugin.insert(id.name.as_str());
            }
            BindingPattern::ObjectPattern(pattern) => {
                for prop in &pattern.properties {
                    if let Some(key) = config_parser::property_key_to_string(&prop.key)
                        && let BindingPattern::BindingIdentifier(local) = &prop.value
                    {
                        self.add_export(&key, local.name.as_str());
                    }
                }
            }
            _ => {}
        }
    }

    fn add_export(&mut self, export: &str, local: &'a str) {
        match export {
            "importX" | "default" => {
                self.plugin.insert(local);
            }
            "flatConfigs" | "configs" => {
                self.configs.insert(local);
            }
            _ => {}
        }
    }
}

fn is_import_plugin_require(expr: &Expression<'_>) -> bool {
    let Expression::CallExpression(call) = expr.get_inner_expression() else {
        return false;
    };
    let Expression::Identifier(callee) = call.callee.get_inner_expression() else {
        return false;
    };
    if callee.name != "require" {
        return false;
    }
    call.arguments
        .first()
        .and_then(Argument::as_expression)
        .and_then(config_parser::expression_to_string)
        .is_some_and(|specifier| specifier == IMPORT_X_PLUGIN)
}

/// Extract `(root_identifier, [prop1, prop2, ...])` from a shallow member chain.
fn extract_member_chain<'a>(mut expr: &'a Expression<'a>) -> Option<(&'a str, Vec<String>)> {
    let mut props = Vec::new();
    for _ in 0..4 {
        match expr.get_inner_expression() {
            Expression::StaticMemberExpression(member) => {
                props.push(member.property.name.to_string());
                expr = &member.object;
            }
            Expression::ComputedMemberExpression(member) => {
                props.push(config_parser::expression_to_string(&member.expression)?);
                expr = &member.object;
            }
            Expression::Identifier(id) => {
                if props.is_empty() {
                    return None;
                }
                props.reverse();
                return Some((id.name.as_str(), props));
            }
            _ => return None,
        }
    }
    None
}
