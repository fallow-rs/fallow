//! Put the value of a same-file constant or function in the config positions
//! that name it.
//!
//! A config often keeps a part of its value in a top-level constant:
//! `const UNIT = { test: { setupFiles: [...] } }` and later
//! `projects: [UNIT]`, or `setupFiles: SETUP`. A function can give the part
//! too: `presets: makePresets()`. The config walkers read literal objects,
//! arrays and strings only. This pass replaces each such identifier or call in
//! a property value, an array element or an array spread with a copy of the
//! literal value, so that every walker reads it without change.

use std::cell::RefCell;
use std::rc::Rc;

use oxc_allocator::{Allocator, CloneIn, TakeIn};
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use rustc_hash::{FxHashMap, FxHashSet};

use super::top_level_variable_declarations;
#[path = "config_parser_changed_values.rs"]
pub(super) mod changed_values;
#[path = "config_parser_literals.rs"]
pub(super) mod literals;
#[path = "config_parser_value_changes.rs"]
mod value_changes;
use literals::{Literals, unwrap_boolean_filter};

/// The maximum number of constants that one inlined value can pass through,
/// as in `const A = {...}; const B = [A]; export default { x: B }`.
const MAX_INLINE_NESTING: usize = 4;

/// Config keys whose list replaces built-in defaults or removes files.
/// A partial or conditional list (`.filter(Boolean)`, `push`/`unshift`, or a
/// function call) stays un-inlined here so plugins keep their defaults and do
/// not apply conditional excludes unconditionally.
const REPLACE_INCLUDE_KEYS: &[&str] = &["include", "testMatch", "testRegex", "spec_files"];
const EXCLUDE_KEYS: &[&str] = &["exclude", "testIgnore", "testPathIgnorePatterns", "ignore"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InlineScope {
    Default,
    /// Inside an additive object such as Vite `optimizeDeps`, where `include`
    /// and `exclude` never replace test defaults.
    AdditiveObject,
    /// Inside a test-pattern include list that replaces runner defaults.
    ReplaceInclude,
    /// Inside an exclude list where conditional branches must not apply to all runs.
    Exclude,
}

impl InlineScope {
    pub(super) fn below(self, key: &str) -> Self {
        match (self, key) {
            (_, "optimizeDeps") | (Self::AdditiveObject, _) => Self::AdditiveObject,
            (_, key) if REPLACE_INCLUDE_KEYS.contains(&key) => Self::ReplaceInclude,
            (_, key) if EXCLUDE_KEYS.contains(&key) => Self::Exclude,
            _ => Self::Default,
        }
    }

    fn is_complete_list(self) -> bool {
        matches!(self, Self::ReplaceInclude | Self::Exclude)
    }
}

/// Replace each identifier and each call in a property value or an array
/// element that [`Literals`] knows with the literal value, and replace each
/// object spread and array spread of one with its properties or elements.
///
/// The copied AST nodes stay at or below two times `source_len`, and each node
/// of the parsed source spans at least one byte, so the AST grows at most to
/// three times its parsed size.
///
/// The pass also replaces an array element `defineProject(value)` with
/// `value`, and a spread of an array literal with its elements, also when
/// the program has no known value.
fn inline_value_constants<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    source_len: usize,
) {
    let literals = Literals::of_program(allocator, program);
    let mut inliner = Inliner::new(allocator, &literals, source_len);
    inliner.visit_program(program);
    // The readers use the first export.
    let index = (0..program.body.len())
        .find(|index| super::export_forms::exported_value_mut(&mut program.body[*index]).is_some());
    if let Some(index) = index
        && let Some(name) = exported_list_name(&mut program.body[index]).map(str::to_owned)
        && let Some(list) = inliner.exported_list(program, &name)
        && let Some(value) = exported_list_mut(&mut program.body[index])
    {
        *value = list;
    }
}

/// Copies literal values into the positions that name them. Each copy charges
/// its number of AST nodes to `budget`, and a copy inside a copy adds one to
/// `nesting`. A value can hold copies from an earlier pass, so its source span
/// can be much smaller than the copy.
pub(super) struct Inliner<'a, 'v> {
    allocator: &'a Allocator,
    literals: &'v Literals<'a>,
    nesting: usize,
    /// The number of enclosing copies that come from an array spread or a call.
    list_copies: usize,
    budget: CopySize,
    /// The budget of the copies for array spreads and calls. A list that
    /// nothing uses then takes no budget from the names in the config.
    list_budget: CopySize,
    /// The size of each value or object that was copied, by address.
    /// The values do not change during a pass, so each count is computed once.
    sizes: FxHashMap<usize, CopySize>,
    /// Active property scope controlling partial-list and conditional-spread inlining.
    scope: InlineScope,
    /// Whether a list element that [`has_object_argument`] accepts stays.
    keep_calls: bool,
}

impl<'a, 'v> Inliner<'a, 'v> {
    pub(super) fn new(allocator: &'a Allocator, literals: &'v Literals<'a>, budget: usize) -> Self {
        let budget = CopySize::budget(budget);
        Self {
            allocator,
            literals,
            nesting: 0,
            list_copies: 0,
            budget,
            list_budget: budget,
            sizes: FxHashMap::default(),
            scope: InlineScope::Default,
            keep_calls: false,
        }
    }

    /// Whether the pass can replace the list element `expr`.
    fn can_replace_element(&self, expr: &Expression<'a>) -> bool {
        if self.keep_calls && has_object_argument(expr) {
            return false;
        }
        !self.scope.is_complete_list() || !self.literals.is_partial(expr)
    }

    fn charge(&mut self, size: CopySize) -> Option<()> {
        let budget = if self.list_copies > 0 {
            &mut self.list_budget
        } else {
            &mut self.budget
        };
        *budget = budget.checked_sub(size)?;
        Some(())
    }

    /// Charge the size of a value to the budget. Returns `None` when
    /// the budget is too small.
    fn charge_value(&mut self, value: &Expression<'a>) -> Option<()> {
        let key = std::ptr::from_ref(value) as usize;
        let size = *self.sizes.entry(key).or_insert_with(|| {
            let mut counter = CopySize::default();
            counter.visit_expression(value);
            counter
        });
        self.charge(size)
    }

    /// Charge the size of an object literal to the budget. Returns
    /// `None` when the budget is too small.
    fn charge_object(&mut self, object: &ObjectExpression<'a>) -> Option<()> {
        let key = std::ptr::from_ref(object) as usize;
        let size = *self.sizes.entry(key).or_insert_with(|| {
            let mut counter = CopySize::default();
            counter.visit_object_expression(object);
            counter
        });
        self.charge(size)
    }

    /// Replace `expr` with a copy of the value it names, then inline inside it.
    /// This is for a whole value position, such as a `return` argument.
    pub(super) fn inline_value(&mut self, expr: &mut Expression<'a>) {
        let Some(value) = self.copy_for(expr) else {
            self.visit_expression(expr);
            return;
        };
        *expr = value;
        self.nesting += 1;
        self.visit_expression(expr);
        self.nesting -= 1;
    }

    /// The list that the exported name `name` holds, through other names. A
    /// list that a statement extends has the added elements. `None` when a
    /// write or an unknown call can change the list.
    fn exported_list(&mut self, program: &Program<'a>, name: &str) -> Option<Expression<'a>> {
        let mut name = name.to_owned();
        for _ in 0..MAX_INLINE_NESTING {
            if self.literals.is_combined_list(&name) {
                let mut list = self.copy_of(self.literals.value_of(&name)?)?;
                self.nesting += 1;
                self.keep_calls = true;
                self.visit_expression(&mut list);
                self.keep_calls = false;
                self.nesting -= 1;
                return Some(list);
            }
            if !holds_one_stable_object(program, &name, false) {
                return None;
            }
            let init = super::find_variable_init(program, &name)?.get_inner_expression();
            match init {
                Expression::Identifier(id) => name = id.name.to_string(),
                // The pass already changed the elements of the declaration.
                Expression::ArrayExpression(_) => {
                    self.charge(copy_size(init))?;
                    return Some(init.clone_in(self.allocator));
                }
                _ => return None,
            }
        }
        None
    }

    /// A copy of the literal that `expr` names, when the nesting and size
    /// limits allow one more copy.
    fn copy_for(&mut self, expr: &Expression<'a>) -> Option<Expression<'a>> {
        let value = self.literals.resolve(expr)?;
        let from_call = usize::from(matches!(expr, Expression::CallExpression(_)));
        self.list_copies += from_call;
        let copy = self.copy_of(value);
        self.list_copies -= from_call;
        copy
    }

    /// A copy of a value for a list that is `copies` copies deep.
    fn copy_for_list(
        &mut self,
        value: &'v Expression<'a>,
        copies: usize,
    ) -> Option<Expression<'a>> {
        self.nesting += copies;
        self.list_copies += 1;
        let copy = self.copy_of(value);
        self.list_copies -= 1;
        self.nesting -= copies;
        copy
    }

    fn copy_of(&mut self, value: &'v Expression<'a>) -> Option<Expression<'a>> {
        if self.nesting >= MAX_INLINE_NESTING {
            return None;
        }
        self.charge_value(value)?;
        Some(value.clone_in(self.allocator))
    }

    /// The object literal that a spread argument names: a constant, a call, or a
    /// static member chain such as `common.resolve` with such a root. The node
    /// count of the object is charged to the budget.
    fn spread_source(&mut self, argument: &Expression<'a>) -> Option<&'v ObjectExpression<'a>> {
        if self.nesting >= MAX_INLINE_NESTING {
            return None;
        }
        let object = static_object(self.literals, argument, MAX_INLINE_NESTING)?;
        self.charge_object(object)?;
        Some(object)
    }

    /// Replace each spread of a known object literal with copies of its
    /// properties. Returns, for each resulting property, whether it is a copy.
    /// Returns `None` when no spread resolves, and leaves `obj` unchanged.
    fn splice_spreads(&mut self, obj: &mut ObjectExpression<'a>) -> Option<Vec<bool>> {
        let sources: Vec<_> =
            obj.properties
                .iter()
                .map(|prop| match prop {
                    ObjectPropertyKind::SpreadProperty(spread) => self
                        .spread_source(&spread.argument)
                        .map(|object| (object, self.literals.can_be_undefined(&spread.argument))),
                    ObjectPropertyKind::ObjectProperty(_)
                    | ObjectPropertyKind::MethodProperty(_) => None,
                })
                .collect();
        if sources.iter().all(Option::is_none) {
            return None;
        }
        let old = std::mem::replace(
            &mut obj.properties,
            oxc_allocator::Vec::new_in(&self.allocator),
        );
        let mut copied = Vec::with_capacity(old.len());
        // The static keys before the present property.
        let mut keys: FxHashSet<String> = FxHashSet::default();
        for (prop, source) in old.into_iter().zip(sources) {
            let Some((source, can_be_undefined)) = source else {
                keys.extend(static_key(&prop).map(str::to_string));
                obj.properties.push(prop);
                copied.push(false);
                continue;
            };
            let start = obj.properties.len();
            for source_prop in &source.properties {
                // Some run of the config keeps the earlier value.
                if can_be_undefined && static_key(source_prop).is_some_and(|key| keys.contains(key))
                {
                    continue;
                }
                obj.properties.push(source_prop.clone_in(self.allocator));
                copied.push(true);
            }
            let added = obj.properties[start..].iter().filter_map(static_key);
            keys.extend(added.map(str::to_string));
        }
        drop_overridden_properties(obj, &mut copied);
        Some(copied)
    }

    /// Append the elements of the array that a spread holds to `out`, each with
    /// the number of copies that it comes from. Returns the part of `argument`
    /// that has no known array, which must stay a spread.
    ///
    /// A spread of `test ? [a] : [b]` gives `a, b`, and `test && [a]` gives
    /// `a`: the walkers cannot know the test, and a config reaches each branch
    /// in some run.
    fn splice_spread(
        &mut self,
        mut argument: Expression<'a>,
        copies: usize,
        out: &mut Vec<(ArrayExpressionElement<'a>, usize)>,
    ) -> Option<Expression<'a>> {
        match self.scope {
            InlineScope::Exclude => {
                if self.literals.is_partial(&argument)
                    || matches!(
                        argument.get_inner_expression(),
                        Expression::ConditionalExpression(_) | Expression::LogicalExpression(_)
                    )
                {
                    return Some(argument);
                }
            }
            InlineScope::ReplaceInclude => {
                if self.literals.is_partial(&argument) {
                    return Some(argument);
                }
            }
            InlineScope::Default | InlineScope::AdditiveObject => {
                unwrap_boolean_filter(self.allocator, &mut argument);
            }
        }
        match argument.get_inner_expression_mut() {
            Expression::ArrayExpression(array) => {
                let elements = std::mem::replace(
                    &mut array.elements,
                    oxc_allocator::Vec::new_in(&self.allocator),
                );
                for element in elements {
                    self.splice_element(element, copies, out);
                }
                None
            }
            Expression::ConditionalExpression(conditional) => {
                let consequent = conditional.consequent.take_in(&self.allocator);
                let alternate = conditional.alternate.take_in(&self.allocator);
                match (
                    self.splice_spread(consequent, copies, out),
                    self.splice_spread(alternate, copies, out),
                ) {
                    (Some(consequent), Some(alternate)) => {
                        conditional.consequent = consequent;
                        conditional.alternate = alternate;
                        Some(argument)
                    }
                    (rest, None) | (None, rest) => rest,
                }
            }
            Expression::LogicalExpression(logical) => {
                let right = logical.right.take_in(&self.allocator);
                if logical.operator == LogicalOperator::And {
                    return self.splice_spread(right, copies, out);
                }
                let left = logical.left.take_in(&self.allocator);
                match (
                    self.splice_spread(left, copies, out),
                    self.splice_spread(right, copies, out),
                ) {
                    (Some(left), Some(right)) => {
                        logical.left = left;
                        logical.right = right;
                        Some(argument)
                    }
                    (rest, None) | (None, rest) => rest,
                }
            }
            name => {
                let array = self.literals.resolve_array(name);
                match array.and_then(|array| self.copy_for_list(array, copies)) {
                    Some(copy) => self.splice_spread(copy, copies + 1, out),
                    None => Some(argument),
                }
            }
        }
    }

    fn splice_element(
        &mut self,
        mut element: ArrayExpressionElement<'a>,
        copies: usize,
        out: &mut Vec<(ArrayExpressionElement<'a>, usize)>,
    ) {
        if let ArrayExpressionElement::SpreadElement(spread) = &mut element {
            let argument = spread.argument.take_in(&self.allocator);
            let Some(rest) = self.splice_spread(argument, copies, out) else {
                return;
            };
            spread.argument = rest;
        } else if let Some(values) = element
            .as_expression()
            .filter(|expr| self.can_replace_element(expr))
            .and_then(|expr| self.literals.alternatives(expr))
            && let Some(Expression::ArrayExpression(values)) = self.copy_for_list(values, copies)
        {
            for value in values.unbox().elements {
                if let ArrayExpressionElement::SpreadElement(value) = value {
                    let value = ArrayExpressionElement::from(value.unbox().argument);
                    self.splice_element(value, copies + 1, out);
                }
            }
            return;
        }
        out.push((element, copies));
    }
}

/// The value that holds an exported list: the export, or the first argument of
/// an exported helper such as `defineWorkspace(projects)`.
fn exported_list_mut<'p, 'a>(statement: &'p mut Statement<'a>) -> Option<&'p mut Expression<'a>> {
    let value = super::export_forms::exported_value_mut(statement)?.get_inner_expression_mut();
    match value {
        Expression::CallExpression(call) => {
            let is_helper = matches!(&call.callee,
                Expression::Identifier(id) if id.name.starts_with("define"));
            call.arguments
                .first_mut()
                .filter(|_| is_helper)?
                .as_expression_mut()
        }
        value => Some(value),
    }
}

fn exported_list_name<'p>(statement: &'p mut Statement<'_>) -> Option<&'p str> {
    match exported_list_mut(statement)?.get_inner_expression() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// Whether `expr` is a call with an object argument. The readers that follow a
/// call also read its arguments.
fn has_object_argument(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::CallExpression(call)
    if call.arguments.iter().filter_map(Argument::as_expression).any(|argument| {
        matches!(argument.get_inner_expression(), Expression::ObjectExpression(_))
    }))
}

/// The most bytes of names and literals that the copies of one pass can have.
/// A copy of a literal can also copy its text, so one long string in many
/// copies needs a limit of its own.
const MAX_COPIED_TEXT: usize = 4 * 1024 * 1024;

/// The size of a copy of a value, or what is left for more copies.
#[derive(Clone, Copy, Default)]
pub(super) struct CopySize {
    /// The number of AST nodes.
    nodes: usize,
    /// The number of bytes of the names and literals.
    text: usize,
}

impl CopySize {
    pub(super) const fn budget(nodes: usize) -> Self {
        Self {
            nodes,
            text: MAX_COPIED_TEXT,
        }
    }

    pub(super) const fn is_used_up(self) -> bool {
        self.nodes == 0
    }

    pub(super) fn checked_sub(self, size: Self) -> Option<Self> {
        Some(Self {
            nodes: self.nodes.checked_sub(size.nodes)?,
            text: self.text.checked_sub(size.text)?,
        })
    }
}

/// The size of a copy of `value`.
pub(super) fn copy_size(value: &Expression<'_>) -> CopySize {
    let mut size = CopySize::default();
    size.visit_expression(value);
    size
}

impl<'a> Visit<'a> for CopySize {
    fn enter_node(&mut self, kind: oxc_ast::AstKind<'a>) {
        use oxc_ast::AstKind;
        use oxc_span::GetSpan;
        self.nodes += 1;
        if matches!(
            kind,
            AstKind::StringLiteral(_)
                | AstKind::TemplateElement(_)
                | AstKind::RegExpLiteral(_)
                | AstKind::BigIntLiteral(_)
                | AstKind::JSXText(_)
                | AstKind::IdentifierName(_)
                | AstKind::IdentifierReference(_)
                | AstKind::BindingIdentifier(_)
        ) {
            self.text += kind.span().size() as usize;
        }
    }
}

/// The object literal that `expr` names through `literals`: an identifier, a
/// call, or a static member chain whose root resolves. A member takes the last
/// property with that key, and declines when a spread or a computed key follows
/// it, because that one can override the key.
fn static_object<'v, 'a>(
    literals: &'v Literals<'a>,
    expr: &Expression<'a>,
    hops: usize,
) -> Option<&'v ObjectExpression<'a>> {
    match static_value(literals, expr, hops)?.get_inner_expression() {
        Expression::ObjectExpression(object) => Some(object),
        _ => None,
    }
}

fn static_value<'v, 'a>(
    literals: &'v Literals<'a>,
    expr: &Expression<'a>,
    hops: usize,
) -> Option<&'v Expression<'a>> {
    let hops = hops.checked_sub(1)?;
    match expr.get_inner_expression() {
        name @ (Expression::Identifier(_) | Expression::CallExpression(_)) => {
            literals.resolve(name)
        }
        Expression::StaticMemberExpression(member) => {
            let object = static_object(literals, &member.object, hops)?;
            let value = last_static_property(object, member.property.name.as_str())?;
            match value.get_inner_expression() {
                Expression::Identifier(_) | Expression::CallExpression(_) => {
                    static_value(literals, value, hops)
                }
                _ => Some(value),
            }
        }
        _ => None,
    }
}

/// The value of the last plain property `key` of `object`, when no spread or
/// computed key follows it.
fn last_static_property<'v, 'a>(
    object: &'v ObjectExpression<'a>,
    key: &str,
) -> Option<&'v Expression<'a>> {
    let index = object
        .properties
        .iter()
        .rposition(|prop| static_key(prop) == Some(key))?;
    let overridable = object.properties[index + 1..]
        .iter()
        .any(|prop| match prop {
            ObjectPropertyKind::SpreadProperty(_) => true,
            ObjectPropertyKind::ObjectProperty(prop) => prop.key.is_computed(),
            ObjectPropertyKind::MethodProperty(prop) => prop.key.is_computed(),
        });
    if overridable {
        return None;
    }
    match &object.properties[index] {
        ObjectPropertyKind::ObjectProperty(prop) => Some(&prop.value),
        ObjectPropertyKind::MethodProperty(_) | ObjectPropertyKind::SpreadProperty(_) => None,
    }
}

/// The key of a plain `key: value` property that is not computed.
fn static_key<'p>(prop: &'p ObjectPropertyKind<'_>) -> Option<&'p str> {
    let ObjectPropertyKind::ObjectProperty(prop) = prop else {
        return None;
    };
    match &prop.key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        PropertyKey::StaticStringLiteral(literal) => literal.value.as_str(),
        _ => None,
    }
}

/// Remove each plain property that a later plain property with the same key
/// overrides. JavaScript keeps the last value of a key, but the config readers
/// take the first match. A property that only a later unresolved spread can
/// override stays.
fn drop_overridden_properties(obj: &mut ObjectExpression<'_>, copied: &mut Vec<bool>) {
    let mut later_keys = FxHashSet::default();
    let keep: Vec<bool> = obj
        .properties
        .iter()
        .rev()
        .map(|prop| static_key(prop).is_none_or(|key| later_keys.insert(key.to_string())))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if keep.iter().all(|kept| *kept) {
        return;
    }
    let mut keep_iter = keep.iter();
    obj.properties
        .retain(|_| *keep_iter.next().unwrap_or(&true));
    let mut keep_iter = keep.iter();
    copied.retain(|_| *keep_iter.next().unwrap_or(&true));
}

impl<'a> VisitMut<'a> for Inliner<'a, '_> {
    fn visit_object_expression(&mut self, obj: &mut ObjectExpression<'a>) {
        let saved_scope = self.scope;
        let keep_calls = std::mem::take(&mut self.keep_calls);
        if self.scope.is_complete_list() {
            self.scope = InlineScope::Default;
        }
        let Some(copied) = self.splice_spreads(obj) else {
            walk_mut::walk_object_expression(self, obj);
            self.scope = saved_scope;
            self.keep_calls = keep_calls;
            return;
        };
        for (prop, is_copy) in obj.properties.iter_mut().zip(copied) {
            if is_copy {
                self.nesting += 1;
                self.visit_object_property_kind(prop);
                self.nesting -= 1;
            } else {
                self.visit_object_property_kind(prop);
            }
        }
        self.scope = saved_scope;
        self.keep_calls = keep_calls;
    }

    fn visit_assignment_expression(&mut self, assign: &mut AssignmentExpression<'a>) {
        let saved_scope = self.scope;
        if let Some(member) = assign
            .left
            .as_simple_assignment_target()
            .and_then(SimpleAssignmentTarget::as_member_expression)
        {
            self.scope = scope_for_member_chain(member);
        }
        walk_mut::walk_assignment_expression(self, assign);
        self.scope = saved_scope;
    }

    fn visit_object_property(&mut self, prop: &mut ObjectProperty<'a>) {
        let key_name = prop.key.static_name();
        let key_str = key_name.as_ref().and_then(|name| name.as_str());
        let saved_scope = self.scope;
        self.scope = key_str.map_or(InlineScope::Default, |key| self.scope.below(key));
        if self.scope.is_complete_list() {
            if !self.literals.is_partial(&prop.value)
                && let Some(value) = self.copy_for(&prop.value)
            {
                prop.value = value;
                prop.shorthand = false;
                self.nesting += 1;
                walk_mut::walk_object_property(self, prop);
                self.nesting -= 1;
                self.scope = saved_scope;
                return;
            }
            walk_mut::walk_object_property(self, prop);
            self.scope = saved_scope;
            return;
        }
        unwrap_boolean_filter(self.allocator, &mut prop.value);
        if let Some(value) = self.copy_for(&prop.value) {
            prop.value = value;
            prop.shorthand = false;
            self.nesting += 1;
            walk_mut::walk_object_property(self, prop);
            self.nesting -= 1;
        } else {
            walk_mut::walk_object_property(self, prop);
        }
        self.scope = saved_scope;
    }

    fn visit_array_expression(&mut self, array: &mut ArrayExpression<'a>) {
        let has_list = array
            .elements
            .iter()
            .any(|element| match element.as_expression() {
                Some(expr) => self.literals.alternatives(expr).is_some(),
                None => element.is_spread(),
            });
        if !has_list {
            walk_mut::walk_array_expression(self, array);
            return;
        }
        let old = std::mem::replace(
            &mut array.elements,
            oxc_allocator::Vec::new_in(&self.allocator),
        );
        let mut elements = Vec::with_capacity(old.len());
        for element in old {
            self.splice_element(element, 0, &mut elements);
        }
        for (mut element, copies) in elements {
            self.nesting += copies;
            self.list_copies += copies;
            self.visit_array_expression_element(&mut element);
            self.list_copies -= copies;
            self.nesting -= copies;
            array.elements.push(element);
        }
    }

    fn visit_array_expression_element(&mut self, element: &mut ArrayExpressionElement<'a>) {
        unwrap_define_helper_call(element);
        let copy = element
            .as_expression()
            .filter(|expr| self.can_replace_element(expr))
            .and_then(|expr| self.copy_for(expr));
        let Some(value) = copy else {
            walk_mut::walk_array_expression_element(self, element);
            return;
        };
        *element = ArrayExpressionElement::from(value);
        self.nesting += 1;
        walk_mut::walk_array_expression_element(self, element);
        self.nesting -= 1;
    }
}

/// Compute the [`InlineScope`] for the target of a member assignment such as
/// `config.test.exclude = ...` or `config.optimizeDeps.include = ...`.
fn scope_for_member_chain(member: &MemberExpression<'_>) -> InlineScope {
    let mut keys = Vec::new();
    if let Some(name) = member
        .static_property_name()
        .and_then(|n| n.as_str().map(str::to_owned))
    {
        keys.push(name);
    }
    let mut current = member.object().without_parentheses().get_inner_expression();
    while let Some(inner) = match current {
        Expression::ChainExpression(chain) => chain.expression.as_member_expression(),
        other => other.as_member_expression(),
    } {
        if let Some(name) = inner
            .static_property_name()
            .and_then(|n| n.as_str().map(str::to_owned))
        {
            keys.push(name);
        }
        current = inner.object().without_parentheses().get_inner_expression();
    }
    let mut scope = InlineScope::Default;
    for key in keys.iter().rev() {
        scope = scope.below(key);
    }
    scope
}

/// Replace an array element `defineProject(value)` or `defineConfig(value)`
/// with `value`. These helpers return their only argument, so a list such as
/// `projects: [defineProject(unit)]` holds the value itself.
fn unwrap_define_helper_call(element: &mut ArrayExpressionElement<'_>) {
    let ArrayExpressionElement::CallExpression(call) = element else {
        return;
    };
    if call.arguments.len() != 1
        || call.arguments[0].is_spread()
        || !super::merge_config::is_define_config_callee(&call.callee)
    {
        return;
    }
    if let Some(argument) = call.arguments.pop() {
        *element = ArrayExpressionElement::from(argument.into_expression());
    }
}

/// Whether one top-level `const` or `let` is the only binding of `name` in the
/// program, and no expression writes to it or to one of its members. A
/// mutating method call, an `Object.assign` call and an alias such as
/// `const { resolve } = name` count as a write unless `allow_mutating_calls`
/// is set.
pub(super) fn holds_one_stable_object(
    program: &Program<'_>,
    name: &str,
    allow_mutating_calls: bool,
) -> bool {
    !stable_bindings(program, [name], allow_mutating_calls, true).is_empty()
}

/// The subset of `names` that [`holds_one_stable_object`] accepts, from one
/// walk of the program. With `require_top_level` unset, the caller checks
/// where the one binding of each name is.
fn stable_bindings<'n>(
    program: &Program<'_>,
    names: impl IntoIterator<Item = &'n str>,
    allow_mutating_calls: bool,
    require_top_level: bool,
) -> FxHashSet<&'n str> {
    binding_counts(program, names, require_top_level)
        .into_iter()
        .filter(|(_, count)| count.is_stable(allow_mutating_calls))
        .map(|(name, _)| name)
        .collect()
}

/// The [`NameCount`] of each name, with the changes through aliases and
/// through calls to local functions added as mutating calls.
pub(super) fn binding_counts<'n>(
    program: &Program<'_>,
    names: impl IntoIterator<Item = &'n str>,
    require_top_level: bool,
) -> FxHashMap<&'n str, NameCount> {
    let mut usage = NameUsage::new(
        names
            .into_iter()
            .filter(|name| !require_top_level || declares_top_level_const_or_let(program, name)),
    );
    if usage.counts.is_empty() {
        return FxHashMap::default();
    }
    usage.visit_program(program);
    for name in changed_names(program).iter() {
        usage.count_mutation(name);
    }
    usage.counts
}

/// The identity of one parsed program: its address, its source text and its
/// number of statements.
pub(super) type ProgramKey = (usize, usize, usize, usize);

thread_local! {
    /// The changed names of the last program that [`changed_names`] read.
    /// [`inline_program`] clears it each time the program changes.
    static CHANGED_NAMES: RefCell<Option<(ProgramKey, Rc<FxHashSet<String>>)>> =
        const { RefCell::new(None) };
    /// The changed key chains of the last program that [`changed_chains`] read.
    static CHANGED_CHAINS: RefCell<Option<(ProgramKey, Option<Rc<value_changes::ChangedChains>>)>> =
        const { RefCell::new(None) };
}

pub(super) fn program_key(program: &Program<'_>) -> ProgramKey {
    (
        std::ptr::from_ref(program) as usize,
        program.source_text.as_ptr() as usize,
        program.source_text.len(),
        program.body.len(),
    )
}

/// The names that the program changes through an alias or a local call,
/// computed once for each state of the program. A config parse asks for each
/// stable binding, so one analysis serves all of them.
fn changed_names(program: &Program<'_>) -> Rc<FxHashSet<String>> {
    let key = program_key(program);
    if let Some(names) = CHANGED_NAMES.with_borrow(|cached| {
        cached
            .as_ref()
            .filter(|(cached_key, _)| *cached_key == key)
            .map(|(_, names)| Rc::clone(names))
    }) {
        return names;
    }
    let names = Rc::new(value_changes::changed_names(program));
    CHANGED_NAMES.set(Some((key, Rc::clone(&names))));
    names
}

/// The key chains that the program changes, computed once for each state of the
/// program. Returns `None` when the alias analysis hits its step or edge limit.
fn changed_chains(program: &Program<'_>) -> Option<Rc<value_changes::ChangedChains>> {
    let key = program_key(program);
    if let Some(chains) = CHANGED_CHAINS.with_borrow(|cached| {
        cached
            .as_ref()
            .filter(|(cached_key, _)| *cached_key == key)
            .map(|(_, chains)| chains.as_ref().map(Rc::clone))
    }) {
        return chains;
    }
    let chains = value_changes::changed_chains(program).map(Rc::new);
    CHANGED_CHAINS.set(Some((key, chains.as_ref().map(Rc::clone))));
    chains
}

/// Drop the facts that are cached for one program. The cache keys include arena
/// addresses, so call this before the arena is freed.
pub(super) fn clear_program_caches() {
    CHANGED_NAMES.set(None);
    CHANGED_CHAINS.set(None);
    super::path_values::clear_dirname_constants();
}

/// Each pass changes the program and invalidates the cached facts.
pub(super) fn inline_program<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    source_len: usize,
) {
    super::export_forms::normalize_config_exports(allocator, program);
    clear_program_caches();
    inline_value_constants(allocator, program, source_len);
    clear_program_caches();
    super::local_inline::inline_callback_locals(allocator, program, source_len);
    clear_program_caches();
}

/// Whether a top-level `const` or `let` statement declares `name`. A `var` is
/// function scoped and hoisted, so a later statement can hold its value.
fn declares_top_level_const_or_let(program: &Program<'_>, name: &str) -> bool {
    top_level_variable_declarations(program).any(|decl| {
        matches!(
            decl.kind,
            VariableDeclarationKind::Const | VariableDeclarationKind::Let
        ) && decl.declarations.iter().any(|declarator| {
            matches!(&declarator.id, BindingPattern::BindingIdentifier(id) if id.name == name)
        })
    })
}

/// What one program does with one name: the number of bindings that declare it,
/// the number of expressions that write to it or to one of its members, the
/// number of those writes that assign a new value to the name itself, and the
/// number of calls such as `name.push(...)` that change it.
#[derive(Default)]
pub(super) struct NameCount {
    bindings: usize,
    writes: usize,
    rebinds: usize,
    mutating_calls: usize,
}

impl NameCount {
    /// One binding, no writes, and no mutating calls unless they are allowed.
    pub(super) fn is_stable(&self, allow_mutating_calls: bool) -> bool {
        self.bindings == 1 && self.writes == 0 && (allow_mutating_calls || self.mutating_calls == 0)
    }

    /// One binding, no writes, and no mutating calls apart from `calls` known
    /// ones. The alias analysis counts a changed name one more time.
    fn is_changed_only_by(&self, calls: usize) -> bool {
        self.bindings == 1 && self.writes == 0 && self.mutating_calls <= calls + 1
    }

    /// No writes and no mutating calls. The name can have more than one
    /// binding, as an import and a parameter of the same name.
    pub(super) fn is_unchanged(&self) -> bool {
        self.writes == 0 && self.mutating_calls == 0
    }

    pub(super) fn bindings(&self) -> usize {
        self.bindings
    }

    fn rebinds(&self) -> usize {
        self.rebinds
    }
}

#[cfg(test)]
thread_local! {
    /// The number of identifiers that [`NameUsage`] read on this thread.
    static NAME_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count one identifier that [`NameUsage`] reads. Tests read the count to
/// check that the stable filter does work linear in the program size.
fn count_name_visit() {
    #[cfg(test)]
    NAME_VISITS.set(NAME_VISITS.get() + 1);
}

/// The number of identifiers that [`NameUsage`] read on this thread since
/// the last call. The count starts again at zero.
#[cfg(test)]
pub(super) fn take_name_visits() -> usize {
    NAME_VISITS.replace(0)
}

/// The number of steps that the alias analysis took on this thread since the
/// last call. The count starts again at zero.
#[cfg(test)]
pub(super) fn take_alias_steps() -> usize {
    value_changes::take_steps()
}

/// The most steps that one run of the alias analysis can count.
#[cfg(test)]
pub(super) const MAX_ALIAS_STEPS: usize = value_changes::MAX_TOTAL_STEPS;

/// The [`NameCount`] of each name in a set, from one walk of a program.
struct NameUsage<'n> {
    counts: FxHashMap<&'n str, NameCount>,
    write_depth: usize,
}

impl<'n> NameUsage<'n> {
    fn new(names: impl IntoIterator<Item = &'n str>) -> Self {
        Self {
            counts: names
                .into_iter()
                .map(|name| (name, NameCount::default()))
                .collect(),
            write_depth: 0,
        }
    }
}

impl NameUsage<'_> {
    fn count_mutation(&mut self, name: &str) {
        if let Some(count) = self.counts.get_mut(name) {
            count.mutating_calls += 1;
        }
    }
}

impl<'a> Visit<'a> for NameUsage<'_> {
    fn visit_binding_identifier(&mut self, identifier: &BindingIdentifier<'a>) {
        count_name_visit();
        if let Some(count) = self.counts.get_mut(identifier.name.as_str()) {
            count.bindings += 1;
        }
    }

    fn visit_identifier_reference(&mut self, identifier: &IdentifierReference<'a>) {
        count_name_visit();
        if self.write_depth > 0
            && let Some(count) = self.counts.get_mut(identifier.name.as_str())
        {
            count.writes += 1;
        }
    }

    fn visit_assignment_target(&mut self, target: &AssignmentTarget<'a>) {
        self.write_depth += 1;
        walk::walk_assignment_target(self, target);
        self.write_depth -= 1;
    }

    fn visit_assignment_expression(&mut self, assign: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(target) = &assign.left
            && let Some(count) = self.counts.get_mut(target.name.as_str())
        {
            count.rebinds += 1;
        }
        walk::walk_assignment_expression(self, assign);
    }

    fn visit_update_expression(&mut self, expression: &UpdateExpression<'a>) {
        self.write_depth += 1;
        walk::walk_update_expression(self, expression);
        self.write_depth -= 1;
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(name) = mutated_receiver(call) {
            self.count_mutation(name);
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_unary_expression(&mut self, expression: &UnaryExpression<'a>) {
        if expression.operator != UnaryOperator::Delete {
            walk::walk_unary_expression(self, expression);
            return;
        }
        self.write_depth += 1;
        walk::walk_unary_expression(self, expression);
        self.write_depth -= 1;
    }
}

/// Methods that change the array, map or set they are called on.
const MUTATING_METHODS: &[&str] = &[
    "push",
    "unshift",
    "splice",
    "pop",
    "shift",
    "sort",
    "reverse",
    "fill",
    "copyWithin",
    "set",
    "add",
    "delete",
    "clear",
];

/// The root name of the value that a call changes: the receiver of a call
/// such as `name.push(...)`, `name!.push(...)` or `name.plugins.push(...)`
/// whose method changes the receiver, or the target of a call such as
/// `Object.assign(name.resolve, ...)` or `Reflect.set(name, ...)`. A change to a
/// member changes the value of the root name too.
pub(super) fn mutated_receiver<'e>(call: &'e CallExpression<'_>) -> Option<&'e str> {
    mutated_target(call).and_then(member_root)
}

/// The value that a call changes: the receiver of a mutating method, or the
/// first argument of a mutator such as `Object.assign`.
pub(super) fn mutated_target<'e, 'a>(call: &'e CallExpression<'a>) -> Option<&'e Expression<'a>> {
    let (object, method) = match call.callee.without_parentheses() {
        Expression::StaticMemberExpression(member) => {
            (&member.object, member.property.name.as_str())
        }
        Expression::ComputedMemberExpression(member) => {
            let Expression::StringLiteral(method) = member.expression.without_parentheses() else {
                return None;
            };
            (&member.object, method.value.as_str()?)
        }
        _ => return None,
    };
    if changes_first_argument(object, method) {
        return call.arguments.first().and_then(Argument::as_expression);
    }
    MUTATING_METHODS.contains(&method).then_some(object)
}

/// Static methods that change the object in their first argument.
const FIRST_ARGUMENT_MUTATORS: &[(&str, &str)] = &[
    ("Object", "assign"),
    ("Object", "defineProperty"),
    ("Object", "defineProperties"),
    ("Object", "setPrototypeOf"),
    ("Reflect", "set"),
    ("Reflect", "defineProperty"),
    ("Reflect", "deleteProperty"),
    ("Reflect", "setPrototypeOf"),
];

fn changes_first_argument(object: &Expression<'_>, method: &str) -> bool {
    let Some(owner) = global_name(object) else {
        return false;
    };
    FIRST_ARGUMENT_MUTATORS.contains(&(owner, method))
}

/// Objects that hold the globals, as in `globalThis.Object`.
const GLOBAL_OBJECTS: &[&str] = &["globalThis", "global", "window", "self"];

/// The name of a global such as `Object` in `Object` or `globalThis.Object`.
fn global_name<'e>(expr: &'e Expression<'_>) -> Option<&'e str> {
    match expr.without_parentheses() {
        Expression::Identifier(id) => Some(id.name.as_str()),
        Expression::StaticMemberExpression(member) => match member.object.without_parentheses() {
            Expression::Identifier(owner) if GLOBAL_OBJECTS.contains(&owner.name.as_str()) => {
                Some(member.property.name.as_str())
            }
            _ => None,
        },
        _ => None,
    }
}

/// The root name of an identifier or of a member chain such as
/// `name.resolve.alias`. A binding or an assignment that holds such a value
/// is an alias, and a write through the alias changes the root name.
pub(super) fn member_root<'e>(expr: &'e Expression<'_>) -> Option<&'e str> {
    let mut current = expr.without_parentheses().get_inner_expression();
    loop {
        current = match current {
            Expression::Identifier(identifier) => return Some(identifier.name.as_str()),
            Expression::StaticMemberExpression(inner) => &inner.object,
            Expression::ComputedMemberExpression(inner) => &inner.object,
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(inner) => &inner.object,
                ChainElement::ComputedMemberExpression(inner) => &inner.object,
                _ => return None,
            },
            _ => return None,
        }
        .without_parentheses()
        .get_inner_expression();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::ParsedConfigAst;

    fn ts_path() -> &'static Path {
        Path::new("config.ts")
    }

    fn js_path() -> &'static Path {
        Path::new("config.js")
    }

    #[test]
    fn conditional_spread_keeps_the_branch_that_is_not_a_literal() {
        let source = r##"
            const a = [{ find: "@", replacement: "./src" }];
            export default defineConfig({
                resolve: {
                    alias: [
                        ...(process.env.CI ? a : [{ find: "#", replacement: "./test" }]),
                        ...(process.env.CI ? [{ find: "~", replacement: "./lib" }] : a),
                    ],
                },
            });
        "##;
        let mut got =
            ParsedConfigAst::with(source, js_path(), |ast| ast.aliases(&["resolve", "alias"]));
        got.sort();
        got.dedup();
        assert_eq!(
            got,
            vec![
                ("#".to_string(), "./test".to_string()),
                ("@".to_string(), "./src".to_string()),
                ("~".to_string(), "./lib".to_string()),
            ]
        );
    }

    #[test]
    fn constant_that_a_binding_only_reads_still_resolves() {
        let path = Path::new("vitest.config.ts");
        let cases = [
            r#"const BASE = ["./a.ts"]; const first = BASE[0]; export default { setupFiles: BASE };"#,
            r#"const S = "./a.ts"; const T = S; export default { setupFiles: S };"#,
            r#"const BASE = ["./a.ts"]; const n = BASE.length; export default { setupFiles: BASE };"#,
        ];
        for source in cases {
            assert_eq!(
                crate::plugins::config_parser::ParsedConfigAst::with(source, path, |ast| ast
                    .string_or_array(&["setupFiles"])),
                vec!["./a.ts"],
                "{source}"
            );
        }
        let source = r#"const OPTS = { files: ["./a.ts"] }; const f = OPTS.files; export default { x: OPTS };"#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, path, |ast| ast
                .string_or_array(&["x", "files"])),
            vec!["./a.ts"]
        );
    }

    #[test]
    fn constant_that_an_alias_changes_does_not_resolve() {
        let path = Path::new("vitest.config.ts");
        let cases = [
            r#"const OPTS = { files: ["./a.ts"] }; const f = OPTS.files; f.push("./b.ts"); export default { x: OPTS };"#,
            r#"const OPTS = { files: ["./a.ts"] }; const f = OPTS.files || []; f.push("./b.ts"); export default { x: OPTS };"#,
            r#"const OPTS = { files: ["./a.ts"] }; const f = flag ? [] : OPTS.files; f.push("./b.ts"); export default { x: OPTS };"#,
        ];
        for source in cases {
            assert!(
                crate::plugins::config_parser::ParsedConfigAst::with(source, path, |ast| ast
                    .string_or_array(&["x", "files"]))
                .is_empty(),
                "{source}"
            );
        }
    }

    #[test]
    fn constant_whose_alias_only_gets_a_new_value_still_resolves() {
        let path = Path::new("vitest.config.ts");
        let source = r#"const OPTS = { files: ["./a.ts"] }; let f = OPTS.files; f = []; export default { x: OPTS };"#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, path, |ast| ast
                .string_or_array(&["x", "files"])),
            vec!["./a.ts"]
        );
    }

    #[test]
    fn same_file_constants_resolve_in_values_and_array_elements() {
        let source = r#"
            const SETUP = "./a.ts";
            const MORE = ["./b.ts", SETUP] as const;
            const ITEM = { files: MORE } satisfies Item;
            export default { items: [ITEM], single: SETUP };
        "#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .array_nested_string_or_array(&["items"], &["files"])),
            vec!["./b.ts", "./a.ts"]
        );
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .string(&["single"])),
            Some("./a.ts".to_string())
        );
    }

    #[test]
    fn constant_with_a_function_resolves_and_unstable_constants_do_not() {
        let source = r#"
            const WITH_FN = { files: ["./a.ts"], load: (x) => x };
            const SHADOWED = ["./b.ts"];
            function f(SHADOWED) { return SHADOWED; }
            const SELF = [SELF];
            export default { a: WITH_FN, b: SHADOWED, c: SELF };
        "#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, js_path(), |ast| ast
                .string_or_array(&["a", "files"])),
            vec!["./a.ts"]
        );
        assert!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, js_path(), |ast| ast
                .string_or_array(&["b"]))
            .is_empty()
        );
        assert!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, js_path(), |ast| ast
                .string_or_array(&["c"]))
            .is_empty()
        );
    }

    /// A mutated array is not inlined as a constant. The string reader still
    /// follows the binding: it reads the literal values and the values that
    /// `push`, `unshift` and `splice` add. A value that `splice` removes stays
    /// in the list, so a file that the config can name is never missed.
    #[test]
    fn array_that_a_method_call_mutates_gives_its_listed_and_added_values() {
        let source = r#"
            const PUSHED = ["./a.ts"];
            PUSHED.push("./b.ts");
            const ASSERTED = ["./c.ts"];
            ASSERTED!.splice(0, 1);
            const READ = ["./d.ts"];
            READ.map((file) => file);
            export default { a: PUSHED, b: ASSERTED, c: READ };
        "#;
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .string_or_array(&["a"])),
            vec!["./a.ts", "./b.ts"]
        );
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .string_or_array(&["b"])),
            vec!["./c.ts"]
        );
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, ts_path(), |ast| ast
                .string_or_array(&["c"])),
            vec!["./d.ts"]
        );
    }

    #[test]
    fn partial_lists_do_not_inline_into_complete_list_keys() {
        let source = r#"
            const inc = ["src/**/*.test.js"];
            if (process.env.SUITE) { inc.push("extra/**/*.test.js"); }
            const all = [...inc];
            const CHECKS = "checks/**/*.check.js";
            function getInclude() { return ["src/**/*.test.js"]; }
            const testIgnore = [];
            if (!process.env.NIGHTLY) { testIgnore.push("**/nightly/**"); }
            export default {
                test: {
                    include: ["src/**/*.test.js", process.env.E2E && "e2e/**/*.test.js"].filter(Boolean),
                    testMatch: all,
                    exclude: [...(process.env.Q ? inc : [])],
                    testIgnore,
                },
                vitestConditional: {
                    include: [...(process.env.Q ? inc : [])],
                    exclude: [...(process.env.CI ? ["e2e/**"] : [])],
                },
                jest: {
                    testMatch: ["src/**/*.test.js", CHECKS, path.join("x", "*.js")],
                },
                optimizeDeps: {
                    include: inc,
                },
                presets: getInclude(),
            };
        "#;
        for key in ["include", "testMatch", "exclude", "testIgnore"] {
            assert!(
                crate::plugins::config_parser::ParsedConfigAst::with(source, js_path(), |ast| ast
                    .string_array(&["test", key]))
                .is_empty(),
                "expected {key} to stay un-inlined"
            );
        }
        for key in ["include", "exclude"] {
            assert!(
                crate::plugins::config_parser::ParsedConfigAst::with(source, js_path(), |ast| ast
                    .string_array(&["vitestConditional", key]))
                .is_empty(),
                "expected vitestConditional.{key} to stay un-inlined"
            );
        }
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, js_path(), |ast| ast
                .string_array(&["jest", "testMatch"])),
            vec!["src/**/*.test.js", "checks/**/*.check.js"]
        );
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, js_path(), |ast| ast
                .string_array(&["optimizeDeps", "include"])),
            vec!["src/**/*.test.js", "extra/**/*.test.js"]
        );
        assert_eq!(
            crate::plugins::config_parser::ParsedConfigAst::with(source, js_path(), |ast| ast
                .string_array(&["presets"])),
            vec!["src/**/*.test.js"]
        );
    }

    #[test]
    fn a_spread_of_a_call_that_can_be_undefined_keeps_the_earlier_key() {
        const VALUE: &str = r#"{ setupFiles: ["over"], globalSetup: ["glob"] }"#;
        const DEFAULT_CFG: &str =
            r#"export default { test: { setupFiles: ["base"], ...over() } };"#;
        for (prelude, config, expected_setup) in [
            (
                format!("function over() {{ if (ci) {{ return {VALUE}; }} }}"),
                DEFAULT_CFG,
                "base",
            ),
            (
                format!("function over() {{ if (!ci) return; return {VALUE}; }}"),
                DEFAULT_CFG,
                "base",
            ),
            (
                format!("function over() {{ switch (ci) {{ case 1: return {VALUE}; }} }}"),
                DEFAULT_CFG,
                "base",
            ),
            (
                format!("function over() {{ try {{ return {VALUE}; }} catch {{}} }}"),
                DEFAULT_CFG,
                "base",
            ),
            (
                format!(
                    "function inner() {{ if (ci) return {VALUE}; }} function over() {{ return inner(); }}"
                ),
                DEFAULT_CFG,
                "base",
            ),
            (
                format!("function over() {{ if (ci) return {VALUE}; }} const held = over();"),
                r#"export default { test: { setupFiles: ["base"], ...held } };"#,
                "base",
            ),
            (
                format!("function over() {{ if (ci) {{ return {VALUE}; }} }}"),
                r#"export default { test: { ...over(), setupFiles: ["base"] } };"#,
                "base",
            ),
            (
                format!("function over() {{ return {VALUE}; }}"),
                DEFAULT_CFG,
                "over",
            ),
            (
                format!("const over = () => ({VALUE});"),
                DEFAULT_CFG,
                "over",
            ),
            (
                format!("function over() {{ if (ci) return {VALUE}; throw 1; }}"),
                DEFAULT_CFG,
                "over",
            ),
        ] {
            let source = format!("{prelude}\n{config}");
            assert_eq!(
                crate::plugins::config_parser::ParsedConfigAst::with(&source, js_path(), |ast| ast
                    .string_array(&["test", "setupFiles"])),
                vec![expected_setup],
                "setupFiles for: {source}"
            );
            assert_eq!(
                crate::plugins::config_parser::ParsedConfigAst::with(&source, js_path(), |ast| ast
                    .string_array(&["test", "globalSetup"])),
                vec!["glob"],
                "globalSetup for: {source}"
            );
        }
    }
}
