use super::{ComponentProp, FxHashMap, FxHashSet};
use oxc_ast::ast::{Argument, CallExpression, Expression, Program};
use oxc_ast_visit::Visit;

fallow_types::flag_set! {
    /// Flags for [`DefinePropsHarvest`].
    pub struct PropFlags {
        /// `defineProps` had a type-reference type argument (names unharvestable).
        HAS_UNHARVESTABLE_PROPS,
        /// The `defineProps` return is rest-destructured (`const { ...rest } = ...`).
        HAS_PROPS_ATTRS_FALLTHROUGH,
        /// `defineExpose(...)` was called.
        HAS_DEFINE_EXPOSE,
        /// `defineModel(...)` was called.
        HAS_DEFINE_MODEL,
    }
}

/// Vue `defineModel(...)` prop names harvested from `<script setup>`.
#[derive(Debug, Default)]
pub struct DefineModelHarvest {
    /// Prop and modifier names owned by statically known `defineModel(...)` calls.
    pub prop_names: FxHashSet<String>,
    /// A `defineModel(...)` call had a dynamic or unparseable model name, so
    /// component-contract analysis must bail out conservatively.
    pub has_dynamic: bool,
}

impl DefineModelHarvest {
    /// Record unnamed `defineModel()` / `defineModel({ ... })` names.
    fn insert_unnamed(&mut self) {
        self.prop_names.insert("modelValue".to_string());
        self.prop_names.insert("modelModifiers".to_string());
    }

    /// Record named `defineModel('<name>')` names in raw and camelCase forms.
    fn insert_named(&mut self, name: &str) {
        self.prop_names.insert(name.to_string());
        self.prop_names.insert(format!("{name}Modifiers"));
        if name == "modelValue" {
            self.prop_names.insert("modelModifiers".to_string());
        }
        if name.contains('-') {
            let camel = kebab_to_camel(name);
            self.prop_names.insert(format!("{camel}Modifiers"));
            self.prop_names.insert(camel);
        }
    }

    /// Merge another script block's `defineModel` harvest into this one.
    pub(crate) fn merge(&mut self, other: Self) {
        self.prop_names.extend(other.prop_names);
        self.has_dynamic |= other.has_dynamic;
    }

    /// Whether `prop_name` overlaps a statically known `defineModel` prop or
    /// modifiers prop (in either exact or camelCase form).
    pub(crate) fn overlaps_prop(&self, prop_name: &str) -> bool {
        if self.prop_names.contains(prop_name) {
            return true;
        }
        prop_name.contains('-') && self.prop_names.contains(&kebab_to_camel(prop_name))
    }
}

/// Result of harvesting `defineProps` from a `<script setup>` program.
#[derive(Debug, Default)]
pub struct DefinePropsHarvest {
    /// Declared props with their span and `used_in_script` flag. The
    /// `used_in_template` flag is left `false` here and set in `apply_template_usage`.
    pub props: Vec<ComponentProp>,
    /// Vue prop, model and exposure declarations.
    pub flags: PropFlags,
    /// Statically known and dynamic `defineModel(...)` names in `<script setup>`.
    pub define_model: DefineModelHarvest,
    /// The `defineProps` return binding name (`const props = defineProps(...)`),
    /// used by the template scanner to credit `props.<name>` member accesses in
    /// the template. `None` for the destructure form.
    pub props_return_binding: Option<String>,
    /// Prop fields whose declared type is an array of a non-builtin class,
    /// keyed by prop field name -> element class name (`items` -> `Util` for
    /// `defineProps<{ items: Util[] }>()`). Consumed in `sfc.rs` to record
    /// `props.<field>` -> element class into the visitor's
    /// `array_binding_element_types` map so a Vue `v-for="(util) of props.items"`
    /// types the loop item to the element class (issue #1711). Only the inline
    /// TS literal form is harvested; only non-builtin array element types are
    /// recorded (over-credit only, never a false positive).
    pub props_array_element_types: FxHashMap<String, String>,
}

/// Walk `<script setup>` calls to record `defineExpose` and `defineModel`.
pub(super) fn visit_setup_macros(program: &Program<'_>, harvest: &mut DefinePropsHarvest) {
    let mut visitor = SetupMacroVisitor { harvest };
    visitor.visit_program(program);
}

struct SetupMacroVisitor<'h> {
    harvest: &'h mut DefinePropsHarvest,
}

impl<'a> Visit<'a> for SetupMacroVisitor<'_> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::Identifier(ident) = &call.callee {
            match ident.name.as_str() {
                "defineExpose" => {
                    self.harvest.flags = self.harvest.flags.with(PropFlags::HAS_DEFINE_EXPOSE);
                }
                "defineModel" => {
                    self.harvest.flags = self.harvest.flags.with(PropFlags::HAS_DEFINE_MODEL);
                    record_define_model_call(call, &mut self.harvest.define_model);
                }
                _ => {}
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, call);
    }
}

/// Record prop and modifier names for a `defineModel(...)` call.
///
/// Vue supports:
/// - `defineModel()` / `defineModel({ ... })` -> `modelValue` and `modelModifiers`
/// - `defineModel('title')` / `defineModel('title', { ... })` -> `title` and `titleModifiers`
///
/// Dynamic names, spread arguments, empty strings, or unrecognized first arguments
/// mark `has_dynamic` so component-contract analysis bails out conservatively.
fn record_define_model_call(call: &CallExpression<'_>, models: &mut DefineModelHarvest) {
    if call
        .arguments
        .iter()
        .any(|arg| matches!(arg, Argument::SpreadElement(_)))
    {
        models.has_dynamic = true;
        return;
    }
    match call.arguments.as_slice() {
        [] => models.insert_unnamed(),
        [first] => match first.as_expression().map(unwrap_ts_expression) {
            Some(Expression::ObjectExpression(_)) => models.insert_unnamed(),
            Some(expr) => match static_non_empty_string(expr) {
                Some(name) => models.insert_named(name),
                None => models.has_dynamic = true,
            },
            None => models.has_dynamic = true,
        },
        [first, _options] => match first.as_expression().map(unwrap_ts_expression) {
            Some(expr) => match static_non_empty_string(expr) {
                Some(name) => models.insert_named(name),
                None => models.has_dynamic = true,
            },
            None => models.has_dynamic = true,
        },
        _ => models.has_dynamic = true,
    }
}

fn unwrap_ts_expression<'a>(mut expr: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        expr = expr.without_parentheses();
        match expr {
            Expression::TSAsExpression(inner) => expr = &inner.expression,
            Expression::TSNonNullExpression(inner) => expr = &inner.expression,
            Expression::TSSatisfiesExpression(inner) => expr = &inner.expression,
            Expression::TSTypeAssertion(inner) => expr = &inner.expression,
            _ => return expr,
        }
    }
}

fn static_non_empty_string<'a>(expr: &'a Expression<'a>) -> Option<&'a str> {
    let value = match expr {
        Expression::StringLiteral(lit) => lit.value.as_str(),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            tpl.quasis.first().and_then(|q| {
                q.value
                    .cooked
                    .as_ref()
                    .and_then(|cooked| cooked.as_str())
                    .or_else(|| Some(q.value.raw.as_str()))
            })
        }
        _ => None,
    }?;
    (!value.is_empty()).then_some(value)
}

fn kebab_to_camel(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper_next = false;
    for ch in name.chars() {
        if ch == '-' {
            upper_next = true;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sfc_props::harvest_define_props;
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    fn harvest(code: &str) -> DefinePropsHarvest {
        let allocator = Allocator::default();
        let ret = Parser::new(&allocator, code, SourceType::ts()).parse();
        assert!(
            ret.diagnostics.is_empty(),
            "parse failed: {:?}",
            ret.diagnostics
        );
        harvest_define_props(&ret.program)
    }

    #[test]
    fn define_model_tracks_unnamed_named_and_kebab_prop_names() {
        let unnamed = harvest("const v = defineModel<string>({ required: true });");
        assert!(unnamed.flags.contains(PropFlags::HAS_DEFINE_MODEL));
        assert!(!unnamed.define_model.has_dynamic);
        assert!(unnamed.define_model.overlaps_prop("modelValue"));
        assert!(unnamed.define_model.overlaps_prop("modelModifiers"));
        assert!(!unnamed.define_model.overlaps_prop("detail"));

        let named = harvest(
            "const [title, mods] = defineModel<string>('first-name', { default: '' }); const v = defineModel(`count`);",
        );
        assert!(named.flags.contains(PropFlags::HAS_DEFINE_MODEL));
        assert!(!named.define_model.has_dynamic);
        assert!(named.define_model.overlaps_prop("first-name"));
        assert!(named.define_model.overlaps_prop("firstName"));
        assert!(named.define_model.overlaps_prop("first-nameModifiers"));
        assert!(named.define_model.overlaps_prop("firstNameModifiers"));
        assert!(named.define_model.overlaps_prop("count"));
        assert!(named.define_model.overlaps_prop("countModifiers"));
        assert!(!named.define_model.overlaps_prop("detail"));
    }

    #[test]
    fn define_model_marks_dynamic_or_invalid_names_conservative() {
        for code in [
            "const name = 'title'; const v = defineModel(name);",
            "const opts = { required: true }; const v = defineModel(opts);",
            "const v = defineModel('');",
            "const v = defineModel(...args);",
            "const v = defineModel(cond ? 'a' : 'b');",
            "const v = defineModel(`prefix_${x}`);",
        ] {
            let result = harvest(code);
            assert!(
                result.flags.contains(PropFlags::HAS_DEFINE_MODEL),
                "{code} must set HAS_DEFINE_MODEL"
            );
            assert!(
                result.define_model.has_dynamic,
                "{code} must set define_model.has_dynamic"
            );
        }
    }
}
