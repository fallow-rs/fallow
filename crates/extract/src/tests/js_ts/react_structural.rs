//! React / JSX structural extraction tests (Phase 0 foundation).

use fallow_types::extract::{ComponentFunctionKind, HookUseKind};

use crate::tests::{parse_ts, parse_tsx};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn component_names(info: &crate::ModuleInfo) -> Vec<&str> {
    info.component_functions()
        .iter()
        .map(|c| c.name.as_str())
        .collect()
}

fn render_child_names(info: &crate::ModuleInfo) -> Vec<&str> {
    info.render_edges()
        .iter()
        .map(|e| e.child_component_name.as_str())
        .collect()
}

fn hook_kinds(info: &crate::ModuleInfo) -> Vec<HookUseKind> {
    info.hook_uses().iter().map(|h| h.kind).collect()
}

#[test]
fn capitalized_tag_records_render_edge() {
    let info = parse_tsx("export const App = () => <Child name=\"x\" id=\"y\" />;");
    assert_eq!(info.render_edges().len(), 1);
    let edge = &info.render_edges()[0];
    assert_eq!(edge.parent_component, "App");
    assert_eq!(edge.child_component_name, "Child");
    assert_eq!(edge.attr_names, vec!["name".to_string(), "id".to_string()]);
    assert!(!edge.has_spread);
}

#[test]
fn lowercase_host_element_is_not_a_render_edge() {
    let info = parse_tsx("export const App = () => <div className=\"a\"><span>hi</span></div>;");
    assert!(
        info.render_edges().is_empty(),
        "host elements must not be render edges, got {:?}",
        info.render_edges()
    );
}

#[test]
fn jsx_spread_is_recorded() {
    let info = parse_tsx("export const App = (props) => <Child {...props} extra=\"z\" />;");
    let edge = &info.render_edges()[0];
    assert!(edge.has_spread);
    assert_eq!(edge.attr_names, vec!["extra".to_string()]);
}

#[test]
fn bare_props_passthrough_marks_thin_wrapper_candidate() {
    let info = parse_tsx("const App = (props) => <Child {...props} />;");
    let component = &info.component_functions()[0];
    assert!(component.is_pure_passthrough);
    assert!(component.has_unharvestable_props);
    assert!(info.react_props().is_empty());
}

#[test]
fn arrow_component_is_identified() {
    let info = parse_tsx("export const App = () => <div />;");
    assert_eq!(info.component_functions().len(), 1);
    let component = &info.component_functions()[0];
    assert_eq!(component.name, "App");
    assert_eq!(component.kind, ComponentFunctionKind::Arrow);
    assert!(component.is_exported);
}

#[test]
fn function_declaration_component_is_identified() {
    let info = parse_tsx("export function App() { return <div />; }");
    let component = &info.component_functions()[0];
    assert_eq!(component.name, "App");
    assert_eq!(component.kind, ComponentFunctionKind::FnDecl);
    assert!(component.is_exported);
}

#[test]
fn non_exported_component_is_marked_not_exported() {
    let info = parse_tsx("const App = () => <div />;\nfunction render() { return App; }");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "App")
        .expect("App component");
    assert!(!component.is_exported);
}

#[test]
fn forward_ref_wrapper_is_identified() {
    let info = parse_tsx(
        "import { forwardRef } from 'react';\nexport const Input = forwardRef((props, ref) => <input ref={ref} />);",
    );
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Input")
        .expect("Input component");
    assert_eq!(component.kind, ComponentFunctionKind::ForwardRefWrapper);
}

#[test]
fn memo_wrapper_is_identified() {
    let info =
        parse_tsx("import { memo } from 'react';\nexport const Card = memo((props) => <div />);");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Card")
        .expect("Card component");
    assert_eq!(component.kind, ComponentFunctionKind::MemoWrapper);
}

#[test]
fn react_member_wrapper_is_identified() {
    let info = parse_tsx(
        "import React from 'react';\nexport const Card = React.memo((props) => <div />);",
    );
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Card")
        .expect("Card component");
    assert_eq!(component.kind, ComponentFunctionKind::MemoWrapper);
}

#[test]
fn destructured_props_are_harvested() {
    let info = parse_tsx("export const App = ({ name, count }) => <div>{name}{count}</div>;");
    let names: Vec<_> = info.react_props().iter().map(|p| p.name.as_str()).collect();
    assert!(names.contains(&"name"));
    assert!(names.contains(&"count"));
    let component = &info.component_functions()[0];
    assert!(!component.has_unharvestable_props);
}

#[test]
fn renamed_destructured_prop_records_local_alias() {
    let info = parse_tsx("export const App = ({ name: label }) => <div>{label}</div>;");
    let prop = info
        .react_props()
        .iter()
        .find(|p| p.name == "name")
        .expect("name prop");
    assert_eq!(prop.local, "label");
    // React has no template; the template-usage bit is always false.
    assert!(!prop.used_in_template);
}

#[test]
fn bare_props_identifier_abstains() {
    let info = parse_tsx("export const App = (props) => <div>{props.name}</div>;");
    assert!(info.react_props().is_empty());
    assert!(info.component_functions()[0].has_unharvestable_props);
}

#[test]
fn hooks_are_recorded_with_kinds() {
    let info = parse_tsx(
        "import { useState, useEffect } from 'react';\nexport const App = () => { const [n] = useState(0); useEffect(() => {}, [n]); return <div />; };",
    );
    let kinds: Vec<_> = info.hook_uses().iter().map(|h| h.kind).collect();
    assert!(kinds.contains(&HookUseKind::UseState));
    assert!(kinds.contains(&HookUseKind::UseEffect));
}

#[test]
fn use_effect_dep_array_arity_is_captured_only_when_literal() {
    let info = parse_tsx(
        "import { useEffect } from 'react';\nexport const App = () => { useEffect(() => {}, [a, b]); return <div />; };",
    );
    let hook = info
        .hook_uses()
        .iter()
        .find(|h| h.kind == HookUseKind::UseEffect)
        .expect("useEffect");
    assert_eq!(hook.dep_array_arity, Some(2));
}

#[test]
fn use_effect_without_dep_array_has_no_arity() {
    let info = parse_tsx(
        "import { useEffect } from 'react';\nexport const App = () => { useEffect(() => {}); return <div />; };",
    );
    let hook = info
        .hook_uses()
        .iter()
        .find(|h| h.kind == HookUseKind::UseEffect)
        .expect("useEffect");
    assert_eq!(hook.dep_array_arity, None);
}

#[test]
fn use_state_has_no_dep_arity() {
    let info = parse_tsx(
        "import { useState } from 'react';\nexport const App = () => { const [n] = useState(0); return <div>{n}</div>; };",
    );
    let hook = info
        .hook_uses()
        .iter()
        .find(|h| h.kind == HookUseKind::UseState)
        .expect("useState");
    assert_eq!(hook.dep_array_arity, None);
}

#[test]
fn non_jsx_file_is_a_no_op() {
    // A `.ts` file with no JSX must record zero React IR (perf gate + no false
    // component identification on plain TS that happens to use uppercase
    // bindings).
    let info =
        parse_ts("export const App = () => 42;\nexport function helper() { return useState; }");
    assert!(info.component_functions().is_empty());
    assert!(info.render_edges().is_empty());
    assert!(info.hook_uses().is_empty());
    assert!(info.react_props().is_empty());
}

#[test]
fn nested_render_edges_carry_correct_parent() {
    let info = parse_tsx(
        "export const Outer = () => <div><Inner /></div>;\nexport const Other = () => <Sibling />;",
    );
    let inner = info
        .render_edges()
        .iter()
        .find(|e| e.child_component_name == "Inner")
        .expect("Inner edge");
    assert_eq!(inner.parent_component, "Outer");
    let sibling = info
        .render_edges()
        .iter()
        .find(|e| e.child_component_name == "Sibling")
        .expect("Sibling edge");
    assert_eq!(sibling.parent_component, "Other");
}

#[test]
fn hook_outside_component_is_not_recorded() {
    // A `use*` call at module scope (not inside an identified component) is not a
    // component hook, so it must not be recorded.
    let info = parse_tsx("const x = useThing();\nexport const App = () => <div />;");
    assert!(
        info.hook_uses().is_empty(),
        "module-scope hook call should not be recorded as a component hook"
    );
}

#[test]
fn jsx_fragment_returning_arrow_is_a_component() {
    let info = parse_tsx("export const App = () => <><Child /></>;");
    assert_eq!(info.component_functions()[0].name, "App");
    assert!(
        info.render_edges()
            .iter()
            .any(|e| e.child_component_name == "Child")
    );
}

// ---------------------------------------------------------------------------
// Lines 523-557: classify_component_init parenthesized / TSAs / TSSatisfies
// branches, and classify_wrapper_call parenthesized-function-expression branch
// ---------------------------------------------------------------------------

#[test]
fn parenthesized_arrow_init_is_identified_as_arrow_component() {
    // The `ParenthesizedExpression` branch of `classify_component_init` recurses
    // into the inner expression; the result must still be `Arrow`.
    let info = parse_tsx("export const App = (() => <div />);");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "App")
        .expect("App should be detected through the parenthesized wrapper");
    assert_eq!(component.kind, ComponentFunctionKind::Arrow);
}

#[test]
fn ts_as_expression_init_is_identified_as_component() {
    // The `TSAsExpression` branch of `classify_component_init` strips the cast.
    let info = parse_tsx("export const App = (() => <div />) as React.FC;");
    assert!(
        component_names(&info).contains(&"App"),
        "App should be detected through TSAsExpression; got {:?}",
        component_names(&info),
    );
}

#[test]
fn ts_satisfies_expression_init_is_identified_as_component() {
    // The `TSSatisfiesExpression` branch strips the `satisfies` cast.
    let info = parse_tsx("export const App = (() => <div />) satisfies React.FC;");
    assert!(
        component_names(&info).contains(&"App"),
        "App should be detected through TSSatisfiesExpression; got {:?}",
        component_names(&info),
    );
}

#[test]
fn forward_ref_with_parenthesized_function_expression_is_classified() {
    // The `ParenthesizedExpression` branch inside `classify_wrapper_call`
    // covers `forwardRef((function(props, ref) { return <div /> }))`.
    let info = parse_tsx(
        "import { forwardRef } from 'react';\n\
         export const Input = forwardRef((function(props, ref) { return <input ref={ref} />; }));",
    );
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Input")
        .expect("Input should be detected through parenthesized function in forwardRef");
    assert_eq!(component.kind, ComponentFunctionKind::ForwardRefWrapper);
}

#[test]
fn memo_with_parenthesized_arrow_is_classified() {
    // Parenthesized arrow inside memo: `memo((props) => <div />)` where the
    // arrow is itself wrapped in parens.
    let info = parse_tsx(
        "import { memo } from 'react';\n\
         export const Card = memo(((props) => <div />));",
    );
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Card")
        .expect("Card should be detected through double-parenthesized arrow in memo");
    assert_eq!(component.kind, ComponentFunctionKind::MemoWrapper);
}

#[test]
fn function_expression_init_without_wrapper_is_identified_as_component() {
    // The `FunctionExpression` branch of `classify_component_init` (not a
    // wrapper call; uses `ComponentFunctionKind::Arrow` by convention).
    let info = parse_tsx("export const App = function() { return <div />; };");
    assert!(
        component_names(&info).contains(&"App"),
        "App defined via function expression should be detected; got {:?}",
        component_names(&info),
    );
}

#[test]
fn classify_wrapper_call_rejects_unknown_wrapper_name() {
    // A call to an unknown wrapper (`withSomething(...)`) must NOT classify as a
    // component; this keeps the component list clean.
    let info = parse_tsx("export const App = withSomething(() => <div />);");
    assert!(
        info.component_functions().is_empty(),
        "unknown wrapper must not classify as a component; got {:?}",
        info.component_functions(),
    );
}

// ---------------------------------------------------------------------------
// Lines 611-643: statement_returns_jsx branches (if, block, switch, try)
// ---------------------------------------------------------------------------

#[test]
fn function_component_with_if_returning_jsx_is_identified() {
    // `statement_returns_jsx` IfStatement branch: consequent returns JSX.
    let info = parse_tsx(
        "export function App({ ok }) {\n\
           if (ok) return <span />;\n\
           return null;\n\
         }",
    );
    assert!(
        component_names(&info).contains(&"App"),
        "App returning JSX from an if-consequent should be detected; got {:?}",
        component_names(&info),
    );
}

#[test]
fn function_component_with_else_returning_jsx_is_identified() {
    // `statement_returns_jsx` IfStatement alternate branch.
    let info = parse_tsx(
        "export function App({ ok }) {\n\
           if (!ok) return null;\n\
           else return <div />;\n\
         }",
    );
    assert!(
        component_names(&info).contains(&"App"),
        "App returning JSX from an if-alternate should be detected; got {:?}",
        component_names(&info),
    );
}

#[test]
fn function_component_with_nested_block_returning_jsx_is_identified() {
    // `statement_returns_jsx` BlockStatement branch: JSX returned inside a
    // nested block (`{ { return <div />; } }`).
    let info = parse_tsx(
        "export function App() {\n\
           {\n\
             return <div />;\n\
           }\n\
         }",
    );
    assert!(
        component_names(&info).contains(&"App"),
        "App returning JSX from a nested block should be detected; got {:?}",
        component_names(&info),
    );
}

#[test]
fn function_component_with_switch_returning_jsx_is_identified() {
    // `statement_returns_jsx` SwitchStatement branch.
    let info = parse_tsx(
        "export function App({ kind }) {\n\
           switch (kind) {\n\
             case 'a': return <span />;\n\
             default: return null;\n\
           }\n\
         }",
    );
    assert!(
        component_names(&info).contains(&"App"),
        "App returning JSX from a switch case should be detected; got {:?}",
        component_names(&info),
    );
}

#[test]
fn function_component_with_try_returning_jsx_is_identified() {
    // `statement_returns_jsx` TryStatement block branch.
    let info = parse_tsx(
        "export function App() {\n\
           try {\n\
             return <div />;\n\
           } catch (e) {\n\
             return null;\n\
           }\n\
         }",
    );
    assert!(
        component_names(&info).contains(&"App"),
        "App returning JSX from a try block should be detected; got {:?}",
        component_names(&info),
    );
}

#[test]
fn function_component_with_catch_returning_jsx_is_identified() {
    // `statement_returns_jsx` TryStatement handler branch (catch clause).
    let info = parse_tsx(
        "export function App() {\n\
           try {\n\
             return null;\n\
           } catch (e) {\n\
             return <div />;\n\
           }\n\
         }",
    );
    assert!(
        component_names(&info).contains(&"App"),
        "App returning JSX from a catch clause should be detected; got {:?}",
        component_names(&info),
    );
}

#[test]
fn function_component_with_finally_returning_jsx_is_identified() {
    // `statement_returns_jsx` TryStatement finalizer branch.
    let info = parse_tsx(
        "export function App() {\n\
           try {\n\
             doSomething();\n\
           } finally {\n\
             return <div />;\n\
           }\n\
         }",
    );
    assert!(
        component_names(&info).contains(&"App"),
        "App returning JSX from a finally clause should be detected; got {:?}",
        component_names(&info),
    );
}

// ---------------------------------------------------------------------------
// Lines 630-644: is_jsx_expression branches (conditional, logical, TSNonNull)
// ---------------------------------------------------------------------------

#[test]
fn conditional_return_that_might_be_jsx_classifies_as_component() {
    // `is_jsx_expression` ConditionalExpression branch: at least one arm is JSX.
    let info = parse_tsx("export const App = ({ ok }) => ok ? <div /> : null;");
    assert!(
        component_names(&info).contains(&"App"),
        "App with conditional JSX expression should be detected; got {:?}",
        component_names(&info),
    );
}

#[test]
fn logical_and_jsx_return_classifies_as_component() {
    // `is_jsx_expression` LogicalExpression branch: the right side is JSX.
    let info = parse_tsx("export const App = ({ ok }) => ok && <div />;");
    assert!(
        component_names(&info).contains(&"App"),
        "App with logical-and JSX expression should be detected; got {:?}",
        component_names(&info),
    );
}

#[test]
fn ts_non_null_jsx_return_classifies_as_component() {
    // `is_jsx_expression` TSNonNullExpression branch.
    let info = parse_tsx("export const App = () => (<div />)!;");
    assert!(
        component_names(&info).contains(&"App"),
        "App with non-null assertion on JSX should be detected; got {:?}",
        component_names(&info),
    );
}

// ---------------------------------------------------------------------------
// Lines 893-934: unwrap_single_passthrough_element branches
// (fragment wrapping, parenthesized, TSAs, TSSatisfies, TSNonNull)
// ---------------------------------------------------------------------------

#[test]
fn fragment_wrapping_single_child_is_pure_passthrough() {
    // `unwrap_single_passthrough_element` JSXFragment branch: a fragment
    // containing exactly one JSX element child is unwrapped.
    let info = parse_tsx("const Wrap = (props) => <><Child {...props} /></>;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    assert!(
        component.is_pure_passthrough,
        "fragment with single child spread must be detected as pure passthrough",
    );
}

#[test]
fn fragment_with_multiple_children_is_not_pure_passthrough() {
    // `single_element_child` returns None when there is more than one element
    // child; the passthrough mark must NOT fire.
    let info = parse_tsx("const Wrap = (props) => <><A {...props} /><B /></>;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    assert!(
        !component.is_pure_passthrough,
        "fragment with multiple children must NOT be marked as pure passthrough",
    );
}

#[test]
fn passthrough_detected_through_parenthesized_element() {
    // `unwrap_single_passthrough_element` ParenthesizedExpression branch.
    let info = parse_tsx("const Wrap = (props) => (<Child {...props} />);");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    assert!(
        component.is_pure_passthrough,
        "parenthesized JSX spread should be detected as pure passthrough",
    );
}

#[test]
fn passthrough_detected_through_ts_as_expression() {
    // `unwrap_single_passthrough_element` TSAsExpression branch.
    let info = parse_tsx("const Wrap = (props) => (<Child {...props} />) as JSX.Element;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    assert!(
        component.is_pure_passthrough,
        "TSAs-cast JSX spread should be detected as pure passthrough",
    );
}

#[test]
fn passthrough_detected_through_ts_satisfies_expression() {
    // `unwrap_single_passthrough_element` TSSatisfiesExpression branch.
    let info = parse_tsx("const Wrap = (props) => (<Child {...props} />) satisfies JSX.Element;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    assert!(
        component.is_pure_passthrough,
        "satisfies-cast JSX spread should be detected as pure passthrough",
    );
}

#[test]
fn passthrough_detected_through_ts_non_null_expression() {
    // `unwrap_single_passthrough_element` TSNonNullExpression branch.
    let info = parse_tsx("const Wrap = (props) => (<Child {...props} />)!;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    assert!(
        component.is_pure_passthrough,
        "non-null asserted JSX spread should be detected as pure passthrough",
    );
}

// ---------------------------------------------------------------------------
// Lines 74-84: react_enter_function with pre-registered pending arrow
// (forwardRef/memo function-expression pre-scan path)
// ---------------------------------------------------------------------------

#[test]
fn forward_ref_with_function_expression_inner_harvests_props() {
    // The inner function in forwardRef is a FunctionExpression (not an arrow).
    // `react_prescan_variable_declaration` pre-registers it; `react_enter_function`
    // consumes the pending entry and harvests props.
    let info = parse_tsx(
        "import { forwardRef } from 'react';\n\
         export const Input = forwardRef(function(props, ref) {\n\
           const { value, onChange } = props;\n\
           return <input value={value} onChange={onChange} ref={ref} />;\n\
         });",
    );
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Input")
        .expect("Input component via forwardRef function expression");
    assert_eq!(component.kind, ComponentFunctionKind::ForwardRefWrapper);
    // The function-expression inner form uses the bare-props identifier `props`,
    // so props are unharvestable (destructuring happens inside the body).
    assert!(
        component.has_unharvestable_props,
        "bare identifier props param must be unharvestable",
    );
}

// ---------------------------------------------------------------------------
// Lines 179-208 (scattered): context-provider tag and children-as-function marks
// ---------------------------------------------------------------------------

#[test]
fn provider_tag_marks_renders_provider_on_enclosing_component() {
    // `react_record_jsx_element` calls `jsx_is_provider_tag` and sets
    // `renders_provider` on the current component.
    let info = parse_tsx(
        "export const App = () => <MyContext.Provider value={42}><Child /></MyContext.Provider>;",
    );
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "App")
        .expect("App component");
    assert!(
        component.renders_provider,
        "a *.Provider child must set renders_provider on the enclosing component",
    );
}

#[test]
fn render_prop_attribute_marks_has_children_as_function() {
    // `jsx_has_function_render_prop` returns true when an attribute value is an
    // arrow function; this must set `has_children_as_function`.
    let info = parse_tsx("export const App = () => <List render={() => <Item />} />;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "App")
        .expect("App component");
    assert!(
        component.has_children_as_function,
        "render-prop attribute must set has_children_as_function on the enclosing component",
    );
}

#[test]
fn children_as_function_in_jsx_body_marks_flag() {
    // `jsx_children_has_function` returns true when JSX children include an
    // arrow function expression container.
    let info = parse_tsx("export const App = () => <List>{() => <Item />}</List>;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "App")
        .expect("App component");
    assert!(
        component.has_children_as_function,
        "children-as-function must set has_children_as_function on the enclosing component",
    );
}

#[test]
fn clone_element_call_marks_uses_clone_element() {
    // `is_clone_element_callee` matches bare `cloneElement`; the flag must be set.
    let info = parse_tsx(
        "export const App = ({ children }) => {\n\
           const el = cloneElement(children, { extra: true });\n\
           return <div>{el}</div>;\n\
         };",
    );
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "App")
        .expect("App component");
    assert!(
        component.uses_clone_element,
        "cloneElement call must set uses_clone_element on the enclosing component",
    );
}

#[test]
fn react_clone_element_member_call_marks_uses_clone_element() {
    // `is_clone_element_callee` also matches `React.cloneElement`.
    let info = parse_tsx(
        "export const App = ({ children }) => {\n\
           const el = React.cloneElement(children, { extra: true });\n\
           return <div>{el}</div>;\n\
         };",
    );
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "App")
        .expect("App component");
    assert!(
        component.uses_clone_element,
        "React.cloneElement call must set uses_clone_element on the enclosing component",
    );
}

// ---------------------------------------------------------------------------
// Lines 698-787 (scattered): collect_jsx_attributes - forward_attrs,
// has_complex_forward, member-expression attribute values, namespaced attrs,
// element/fragment attribute values
// ---------------------------------------------------------------------------

#[test]
fn identifier_valued_attribute_records_forward_attr() {
    // `classify_attr_value` identifier branch records `{ attr, root }` in
    // `forward_attrs`.
    let info = parse_tsx("export const App = ({ label }) => <Child text={label} />;");
    let edge = info
        .render_edges()
        .iter()
        .find(|e| e.child_component_name == "Child")
        .expect("render edge to Child");
    assert!(
        edge.forward_attrs
            .iter()
            .any(|fa| fa.attr == "text" && fa.root == "label"),
        "identifier prop value must be recorded as forward_attr; got {:?}",
        edge.forward_attrs,
    );
}

#[test]
fn member_expression_attribute_value_records_forward_attr_with_root() {
    // `classify_attr_value` member-expression branch: `{x.y.z}` records root `x`.
    let info = parse_tsx("export const App = ({ data }) => <Child value={data.count} />;");
    let edge = info
        .render_edges()
        .iter()
        .find(|e| e.child_component_name == "Child")
        .expect("render edge to Child");
    assert!(
        edge.forward_attrs
            .iter()
            .any(|fa| fa.attr == "value" && fa.root == "data"),
        "member-expression prop value must record root identifier as forward_attr root; got {:?}",
        edge.forward_attrs,
    );
}

#[test]
fn call_expression_attribute_value_sets_has_complex_forward() {
    // `classify_attr_value`: a call expression sets `has_complex_forward`.
    let info = parse_tsx("export const App = ({ fn }) => <Child handler={fn()} />;");
    let edge = info
        .render_edges()
        .iter()
        .find(|e| e.child_component_name == "Child")
        .expect("render edge to Child");
    assert!(
        edge.has_complex_forward,
        "call expression attribute value must set has_complex_forward; got {:?}",
        edge.forward_attrs,
    );
}

#[test]
fn element_as_prop_sets_has_complex_forward() {
    // `classify_attr_value`: passing a JSX element as an attribute value
    // (`icon={<Icon />}`) is treated as complex forward.
    let info = parse_tsx("export const App = () => <Button icon={<Icon />} />;");
    let edge = info
        .render_edges()
        .iter()
        .find(|e| e.child_component_name == "Button")
        .expect("render edge to Button");
    assert!(
        edge.has_complex_forward,
        "element-as-prop attribute value must set has_complex_forward",
    );
}

#[test]
fn namespaced_attribute_name_is_collected() {
    // `collect_jsx_attributes` NamespacedName branch: `xmlns:xl` -> `"xmlns:xl"`.
    let info = parse_tsx("export const App = () => <Svg xmlns:xl=\"http://example.com\" />;");
    let edge = info
        .render_edges()
        .iter()
        .find(|e| e.child_component_name == "Svg")
        .expect("render edge to Svg");
    assert!(
        edge.attr_names.iter().any(|n| n == "xmlns:xl"),
        "namespaced attribute name must be collected; got {:?}",
        edge.attr_names,
    );
}

#[test]
fn jsx_deep_member_expression_tag_flattens_to_dotted_path() {
    // `jsx_member_path` recursing for three-level `A.B.C`.
    let info = parse_tsx("export const App = () => <A.B.C />;");
    assert!(
        render_child_names(&info).contains(&"A.B.C"),
        "three-level member-expression tag must produce 'A.B.C'; got {:?}",
        render_child_names(&info),
    );
}

// ---------------------------------------------------------------------------
// Lines 300-333 (scattered): prop usage tracking (used vs unused, forwarded)
// ---------------------------------------------------------------------------

#[test]
fn unused_prop_has_used_in_script_false() {
    // A declared prop that is never referenced must have `used_in_script = false`.
    let info = parse_tsx("export const App = ({ dead }) => <div />;");
    let prop = info
        .react_props()
        .iter()
        .find(|p| p.name == "dead")
        .expect("dead prop");
    assert!(
        !prop.used_in_script,
        "prop never read in body must have used_in_script = false",
    );
}

#[test]
fn prop_used_only_as_forwarded_attribute_is_used_but_not_outside_forward() {
    // A prop passed unchanged to a child attribute is `used_in_script = true`
    // but `used_outside_forward = false` (a pure forward signal).
    let info = parse_tsx("export const App = ({ label }) => <Child text={label} />;");
    let prop = info
        .react_props()
        .iter()
        .find(|p| p.name == "label")
        .expect("label prop");
    assert!(
        prop.used_in_script,
        "forwarded prop must count as used_in_script"
    );
    assert!(
        !prop.used_outside_forward,
        "prop used only as attribute value must NOT be used_outside_forward",
    );
}

#[test]
fn prop_used_in_text_body_is_used_outside_forward() {
    // A prop read in non-attribute context (children, local variable) sets
    // `used_outside_forward = true`.
    let info = parse_tsx("export const App = ({ title }) => <div><span>{title}</span></div>;");
    let prop = info
        .react_props()
        .iter()
        .find(|p| p.name == "title")
        .expect("title prop");
    assert!(
        prop.used_in_script,
        "prop read in body must be used_in_script"
    );
    assert!(
        prop.used_outside_forward,
        "prop read in JSX children must be used_outside_forward",
    );
}

// ---------------------------------------------------------------------------
// Lines 420-457 (scattered): harvest_destructured_props edge cases
// (assignment-pattern default, string-key prop, computed key abstain)
// ---------------------------------------------------------------------------

#[test]
fn renamed_prop_with_default_value_is_harvested() {
    // `binding_pattern_local_name` AssignmentPattern branch on a rename:
    // `{ value: v = 0 }` harvests name=`value`, local=`v`.
    let info = parse_tsx("export const App = ({ value: v = 0 }) => <div>{v}</div>;");
    let prop = info
        .react_props()
        .iter()
        .find(|p| p.name == "value")
        .expect("value prop");
    assert_eq!(prop.local, "v");
    assert!(prop.used_in_script);
}

#[test]
fn prop_read_only_in_a_parameter_default_is_used() {
    let info = parse_tsx("const App = ({ a, b = a, dead }) => <div>{b}</div>;");
    assert!(
        typed_prop(&info, "a").used_in_script,
        "the default of `b` reads `a`",
    );
    assert!(typed_prop(&info, "a").used_outside_forward);
    assert!(typed_prop(&info, "b").used_in_script);
    assert!(!typed_prop(&info, "dead").used_in_script);
}

#[test]
fn string_key_prop_is_harvested() {
    // `harvest_destructured_props` StringLiteral key branch.
    let info = parse_tsx("export const App = ({ 'data-id': dataId }) => <div id={dataId} />;");
    let prop = info
        .react_props()
        .iter()
        .find(|p| p.name == "data-id")
        .expect("data-id prop");
    assert_eq!(prop.local, "dataId");
}

#[test]
fn nested_destructured_prop_abstains() {
    // `binding_pattern_local_name` returns None for ObjectPattern (nested
    // destructure); the whole component must mark has_unharvestable_props.
    let info = parse_tsx("export const App = ({ user: { name } }) => <div>{name}</div>;");
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "nested destructure must mark has_unharvestable_props",
    );
    assert!(
        info.react_props().is_empty(),
        "nested destructure must yield no harvested props",
    );
}

#[test]
fn computed_key_prop_abstains() {
    // `harvest_destructured_props` returns None on a computed key; whole
    // component abstains.
    let info =
        parse_tsx("const KEY = 'x';\nexport const App = ({ [KEY]: val }) => <div>{val}</div>;");
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "computed key must mark has_unharvestable_props",
    );
}

// ---------------------------------------------------------------------------
// Lines 953-1031 (scattered): hook dep-array arity for useMemo, useCallback,
// custom hooks, and hook-outside-component gate
// ---------------------------------------------------------------------------

#[test]
fn use_memo_dep_array_arity_is_captured() {
    let info = parse_tsx(
        "import { useMemo } from 'react';\n\
         export const App = () => {\n\
           const v = useMemo(() => 1, [a, b, c]);\n\
           return <div>{v}</div>;\n\
         };",
    );
    let hook = info
        .hook_uses()
        .iter()
        .find(|h| h.kind == HookUseKind::UseMemo)
        .expect("useMemo hook");
    assert_eq!(
        hook.dep_array_arity,
        Some(3),
        "useMemo dep array with 3 elements should have arity 3",
    );
}

#[test]
fn use_callback_dep_array_arity_is_captured() {
    let info = parse_tsx(
        "import { useCallback } from 'react';\n\
         export const App = () => {\n\
           const fn = useCallback(() => {}, [x]);\n\
           return <div />;\n\
         };",
    );
    let hook = info
        .hook_uses()
        .iter()
        .find(|h| h.kind == HookUseKind::UseCallback)
        .expect("useCallback hook");
    assert_eq!(
        hook.dep_array_arity,
        Some(1),
        "useCallback dep array with 1 element should have arity 1",
    );
}

#[test]
fn builtin_react_hooks_are_not_classified_as_custom() {
    let info = parse_tsx(
        "import { useContext, useId, useLayoutEffect, useReducer, useRef } from 'react';\n\
         import { useFormState } from 'react-dom';\n\
         import { useErrorBoundary } from 'preact/hooks';\n\
         export const App = () => {\n\
           const [state] = useReducer(reducer, 0);\n\
           const ref = useRef(null);\n\
           const ctx = useContext(ThemeContext);\n\
           const id = useId();\n\
           const [formState] = useFormState(action, null);\n\
           const [err] = useErrorBoundary();\n\
           useLayoutEffect(() => {}, [state, ctx]);\n\
           const custom = useCustomData();\n\
           return <div ref={ref} id={id}>{custom}{formState}{err}</div>;\n\
         };",
    );
    let kinds = hook_kinds(&info);
    assert_eq!(
        kinds
            .iter()
            .filter(|&&k| k == HookUseKind::UseState)
            .count(),
        1,
        "useReducer counts as state: {kinds:?}"
    );
    assert_eq!(
        kinds
            .iter()
            .filter(|&&k| k == HookUseKind::UseEffect)
            .count(),
        1,
        "useLayoutEffect counts as effect: {kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|&&k| k == HookUseKind::Builtin).count(),
        5,
        "useRef, useContext, useId, useFormState, useErrorBoundary count as builtin: {kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|&&k| k == HookUseKind::Custom).count(),
        1,
        "only useCustomData counts as custom: {kinds:?}"
    );
    let effect = info
        .hook_uses()
        .iter()
        .find(|h| h.kind == HookUseKind::UseEffect)
        .expect("useLayoutEffect");
    assert_eq!(effect.dep_array_arity, Some(2));
}

#[test]
fn custom_hook_has_no_dep_array_arity() {
    // `hook_dep_array_arity` returns None for `HookUseKind::Custom`.
    let info = parse_tsx(
        "export const App = () => {\n\
           const v = useCustomData([a, b]);\n\
           return <div>{v}</div>;\n\
         };",
    );
    let hook = info
        .hook_uses()
        .iter()
        .find(|h| h.kind == HookUseKind::Custom)
        .expect("custom hook");
    assert_eq!(
        hook.dep_array_arity, None,
        "custom hooks always have dep_array_arity = None",
    );
}

#[test]
fn is_custom_hook_name_requires_uppercase_after_use() {
    // `is_custom_hook_name`: `usefoo` (lowercase after 'use') is NOT a hook;
    // `useFoo` (uppercase) is. This is tested indirectly via a component that
    // calls both.
    let info = parse_tsx(
        "export const App = () => {\n\
           useFoo();\n\
           usefoo();\n\
           return <div />;\n\
         };",
    );
    let kinds = hook_kinds(&info);
    let custom_count = kinds.iter().filter(|&&k| k == HookUseKind::Custom).count();
    assert_eq!(
        custom_count, 1,
        "only useFoo (uppercase) should be recorded as a custom hook; got {kinds:?}",
    );
}

// ---------------------------------------------------------------------------
// Lines 833-843 (scattered): passthrough_spread_root variants
// ---------------------------------------------------------------------------

#[test]
fn object_rest_spread_root_is_detected_as_passthrough_candidate() {
    // `passthrough_spread_root` ObjectPattern with rest: `{ a, ...rest }` -> `rest`.
    // Since there is a rest element, the component is unharvestable, but the
    // spread root IS extracted and used for the is_pure_passthrough test.
    let info = parse_tsx("const Wrap = ({ className, ...rest }) => <Child {...rest} />;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    // has_unharvestable_props fires because of the rest element.
    assert!(
        component.has_unharvestable_props,
        "rest spread in props must mark has_unharvestable_props",
    );
    // but a bare spread-forward of `rest` still qualifies for passthrough
    assert!(
        component.is_pure_passthrough,
        "spreading the rest local into the single child must mark is_pure_passthrough",
    );
}

#[test]
fn non_identifier_child_in_passthrough_is_not_pure() {
    // `body_is_pure_passthrough` requires the spread root to match: if the
    // props root is `props` but the spread is `{...other}`, it must not fire.
    let info = parse_tsx("const Wrap = (props) => <Child {...other} />;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    assert!(
        !component.is_pure_passthrough,
        "spreading a different object must not mark is_pure_passthrough",
    );
}

#[test]
fn component_with_extra_local_statement_is_not_pure_passthrough() {
    // `body_is_pure_passthrough` requires exactly one statement; a local
    // variable declaration before the return disqualifies.
    let info = parse_tsx(
        "const Wrap = (props) => {\n\
           const extra = 1;\n\
           return <Child {...props} />;\n\
         };",
    );
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    assert!(
        !component.is_pure_passthrough,
        "body with more than one statement must not be pure passthrough",
    );
}

#[test]
fn named_attribute_alongside_spread_is_not_pure_passthrough() {
    // `jsx_element_is_bare_props_spread` returns false when there is any
    // named attribute alongside the spread.
    let info = parse_tsx("const Wrap = (props) => <Child {...props} extra=\"x\" />;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    assert!(
        !component.is_pure_passthrough,
        "named attribute alongside spread must not be pure passthrough",
    );
}

#[test]
fn host_element_child_in_passthrough_is_not_pure() {
    // `jsx_element_is_bare_props_spread` checks `jsx_component_tag_name`; a
    // host element (`div`) must NOT qualify.
    let info = parse_tsx("const Wrap = (props) => <div {...props} />;");
    let component = info
        .component_functions()
        .iter()
        .find(|c| c.name == "Wrap")
        .expect("Wrap component");
    assert!(
        !component.is_pure_passthrough,
        "spread onto a host element must not be pure passthrough",
    );
}

// ---------------------------------------------------------------------------
// Feature A: typed-interface + `props.x` harvest shape-parity matrix.
// Each case is a harvest/credit pairing whose miss would false-positive the
// already-trusted `unused-component-prop` React arm.
// ---------------------------------------------------------------------------

fn typed_prop<'a>(
    info: &'a crate::ModuleInfo,
    name: &str,
) -> &'a fallow_types::extract::ComponentProp {
    info.react_props()
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| {
            panic!(
                "expected harvested prop `{name}`, got {:?}",
                info.react_props()
            )
        })
}

#[test]
fn matrix_a_member_access_credits_prop() {
    // (a) `(props: Props) => <div>{props.size}</div>` -> `size` used.
    let info = parse_tsx(
        "interface Props { size: string }\nexport const App = (props: Props) => <div>{props.size}</div>;",
    );
    let prop = typed_prop(&info, "size");
    assert!(
        prop.used_in_script,
        "props.size member access must credit `size` as used",
    );
    assert!(!info.component_functions()[0].has_unharvestable_props);
}

#[test]
fn matrix_b_renamed_destructure_after_credits_prop() {
    // (b) `const { size: s } = props; s` -> `size` used (the destructure key).
    let info = parse_tsx(
        "interface Props { size: string }\nexport const App = (props: Props) => { const { size: s } = props; return <div>{s}</div>; };",
    );
    let prop = typed_prop(&info, "size");
    assert!(
        prop.used_in_script,
        "const {{ size: s }} = props destructure must credit `size`",
    );
}

#[test]
fn matrix_c_default_valued_inline_destructure_credits_prop() {
    // (c) `({ size = 4 }: Props) =>` -> `size` used (the default-read counts).
    // This goes through the existing inline-destructure path; the type
    // annotation is incidental.
    let info = parse_tsx(
        "interface Props { size: number }\nexport const App = ({ size = 4 }: Props) => <div style={{ width: size }} />;",
    );
    let prop = typed_prop(&info, "size");
    assert_eq!(prop.local, "size");
    assert!(
        prop.used_in_script,
        "default-valued destructure must credit `size`"
    );
}

#[test]
fn matrix_d_rest_after_named_typed_destructure_abstains() {
    // (d) `({ size, ...rest }: Props)` -> abstain (the existing rest guard).
    let info = parse_tsx(
        "interface Props { size: number }\nexport const App = ({ size, ...rest }: Props) => <div {...rest}>{size}</div>;",
    );
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "rest after named must abstain",
    );
    assert!(info.react_props().is_empty());
}

#[test]
fn matrix_e_props_spread_into_child_abstains() {
    // (e) `<X {...props}/>` -> whole-object use -> abstain.
    let info = parse_tsx(
        "interface Props { size: number }\nexport const App = (props: Props) => <Child {...props} />;",
    );
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "spreading props into a child is a whole-object use; must abstain",
    );
    assert!(info.react_props().is_empty());
}

#[test]
fn matrix_e_props_passed_to_hook_abstains() {
    // (e') `useFoo(props)` -> whole-object use -> abstain.
    let info = parse_tsx(
        "interface Props { size: number }\nexport const App = (props: Props) => { const v = useFoo(props); return <div>{v}</div>; };",
    );
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "passing props to a hook is a whole-object use; must abstain",
    );
    assert!(info.react_props().is_empty());
}

#[test]
fn matrix_f_genuinely_unused_typed_prop_is_harvested_unused() {
    // (f) `(props: Props) => <div/>` with `Props { size }` and no `props.size`
    // -> `size` harvested, used_in_script=false (the new TP this unlocks).
    let info = parse_tsx(
        "interface Props { size: number }\nexport const App = (props: Props) => <div />;",
    );
    let prop = typed_prop(&info, "size");
    assert!(
        !prop.used_in_script,
        "a typed prop read nowhere must be harvested with used_in_script=false",
    );
    assert!(!info.component_functions()[0].has_unharvestable_props);
}

#[test]
fn matrix_g_imported_interface_abstains() {
    // (g) `import { Props } from './types'; (props: Props) =>` -> abstain
    // (same-file-only v1; the type is not in `react_object_type_props`).
    let info = parse_tsx(
        "import { Props } from './types';\nexport const App = (props: Props) => <div>{props.size}</div>;",
    );
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "an imported props interface must abstain in v1",
    );
    assert!(info.react_props().is_empty());
}

#[test]
fn type_alias_object_literal_backs_typed_props() {
    // `type Props = { a; b }` object literal resolves the same as an interface.
    let info = parse_tsx(
        "type Props = { a: string; b: number };\nexport const App = (props: Props) => <div>{props.a}</div>;",
    );
    assert!(typed_prop(&info, "a").used_in_script);
    assert!(!typed_prop(&info, "b").used_in_script);
}

#[test]
fn typed_interface_hoists_after_component() {
    // The backing interface declared AFTER the component must still resolve
    // (finalize phase), because TypeScript hoists type declarations.
    let info = parse_tsx(
        "export const App = (props: Props) => <div>{props.size}</div>;\ninterface Props { size: string }",
    );
    assert!(typed_prop(&info, "size").used_in_script);
    assert!(!info.component_functions()[0].has_unharvestable_props);
}

#[test]
fn interface_extends_abstains() {
    // `interface Props extends Base` cannot expand the parent members; abstain.
    let info = parse_tsx(
        "interface Base { x: number }\ninterface Props extends Base { size: string }\nexport const App = (props: Props) => <div>{props.size}</div>;",
    );
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "interface extends must abstain (cannot expand parent members)",
    );
    assert!(info.react_props().is_empty());
}

#[test]
fn generic_props_type_abstains() {
    // `Props<T>` generic-with-args cannot be substituted; abstain.
    let info = parse_tsx(
        "interface Props<T> { value: T }\nexport const App = (props: Props<string>) => <div>{props.value}</div>;",
    );
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "a generic props type reference with args must abstain",
    );
    assert!(info.react_props().is_empty());
}

#[test]
fn props_with_children_wrapper_abstains() {
    // `React.PropsWithChildren<P>` is a qualified-name generic wrapper; abstain.
    let info = parse_tsx(
        "interface Own { size: number }\nexport const App = (props: React.PropsWithChildren<Own>) => <div>{props.size}</div>;",
    );
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "a React.PropsWithChildren wrapper must abstain",
    );
    assert!(info.react_props().is_empty());
}

#[test]
fn function_declaration_typed_props_are_harvested() {
    // The typed-props path also fires for `function Foo(props: Props)`.
    let info = parse_tsx(
        "interface Props { size: number }\nexport function App(props: Props) { return <div>{props.size}</div>; }",
    );
    assert!(typed_prop(&info, "size").used_in_script);
}

#[test]
fn computed_member_access_on_props_abstains() {
    // `props[key]` is opaque (the member name is unknowable); abstain.
    let info = parse_tsx(
        "interface Props { size: number }\nexport const App = (props: Props) => <div>{props[key]}</div>;",
    );
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "computed member access on props must abstain",
    );
}

#[test]
fn computed_key_in_a_props_destructure_abstains() {
    // The pattern can take any prop, as `props[key]` can.
    let info = parse_tsx(
        "interface Props { size: number }\nconst App = (props: Props) => { const { [key]: value } = props; return <div>{value}</div>; };",
    );
    assert_eq!(unharvestable_components(&info), vec!["App"]);
}

// ---------------------------------------------------------------------------
// Feature A v2: forwardRef / memo prop harvest shape-parity matrix.
// The inner render function's body is what is scanned for usage; the props
// local (or the destructured locals) targets the INNER arrow, not the outer
// wrapper call. Each case is a harvest/credit pairing whose miss would
// false-positive the already-trusted `unused-component-prop` React arm.
// ---------------------------------------------------------------------------

#[test]
fn forwardref_inline_destructure_used_and_unused() {
    // `forwardRef(({ a, b }, ref) => ... a ...)` -> inline-destructure harvest on
    // the inner function's FIRST param; `ref` (second param) is ignored.
    let info = parse_tsx(
        "import { forwardRef } from 'react';\n\
         export const Input = forwardRef(({ size, label }, ref) => <input ref={ref}>{size}</input>);",
    );
    assert!(
        typed_prop(&info, "size").used_in_script,
        "destructured `size` read in the inner body must be credited",
    );
    assert!(
        !typed_prop(&info, "label").used_in_script,
        "destructured `label` read nowhere must be unused",
    );
    assert!(!info.component_functions()[0].has_unharvestable_props);
}

#[test]
fn forwardref_bare_typed_param_same_file_used_and_unused() {
    // `forwardRef((props: Props, ref) => props.x)` with same-file `Props` ->
    // bare-typed path (props.x crediting) on the inner body.
    let info = parse_tsx(
        "import { forwardRef } from 'react';\n\
         interface Props { size: number; label: string }\n\
         export const Input = forwardRef((props: Props, ref) => <input ref={ref}>{props.size}</input>);",
    );
    assert!(typed_prop(&info, "size").used_in_script);
    assert!(!typed_prop(&info, "label").used_in_script);
    assert!(!info.component_functions()[0].has_unharvestable_props);
}

#[test]
fn forwardref_generic_type_arg_same_file_used_and_unused() {
    // `forwardRef<Ref, Props>((props, ref) => props.x)` where `Props` is the
    // SECOND generic type arg resolving to a same-file interface. The inner
    // `props` param has no annotation; the type comes from the wrapper generic.
    let info = parse_tsx(
        "import { forwardRef } from 'react';\n\
         interface Props { size: number; label: string }\n\
         export const Input = forwardRef<HTMLInputElement, Props>((props, ref) => <input ref={ref}>{props.size}</input>);",
    );
    assert!(
        typed_prop(&info, "size").used_in_script,
        "props.size read in the inner body must credit `size`",
    );
    assert!(
        !typed_prop(&info, "label").used_in_script,
        "unread `label` from the generic type arg must be harvested unused",
    );
    assert!(!info.component_functions()[0].has_unharvestable_props);
}

#[test]
fn forwardref_generic_inner_annotation_wins_over_generic() {
    // When the inner param IS annotated, that annotation wins over the wrapper
    // generic (the author annotated deliberately).
    let info = parse_tsx(
        "import { forwardRef } from 'react';\n\
         interface A { a: number }\n\
         interface B { b: number }\n\
         export const Input = forwardRef<HTMLInputElement, A>((props: B, ref) => <input ref={ref}>{props.b}</input>);",
    );
    // `b` (from B, the inner annotation) is harvested; `a` (from A) is not.
    assert!(typed_prop(&info, "b").used_in_script);
    assert!(
        info.react_props().iter().all(|p| p.name != "a"),
        "the wrapper generic `A` must not back the harvest when the inner param is annotated",
    );
}

#[test]
fn forwardref_generic_single_type_arg_abstains() {
    // `forwardRef<Ref>(...)` has only the ref type, no props type arg -> the
    // bare inner `props` param abstains (no own annotation, no wrapper type).
    let info = parse_tsx(
        "import { forwardRef } from 'react';\n\
         export const Input = forwardRef<HTMLInputElement>((props, ref) => <input ref={ref}>{props.size}</input>);",
    );
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "a single ref-only generic arg leaves the bare props param unharvestable",
    );
    assert!(info.react_props().is_empty());
}

#[test]
fn forwardref_generic_inline_object_type_arg_abstains() {
    // `forwardRef<Ref, { a: number }>` with an inline object-literal type arg ->
    // abstain (only a bare named type resolves to a same-file declaration).
    let info = parse_tsx(
        "import { forwardRef } from 'react';\n\
         export const Input = forwardRef<HTMLInputElement, { size: number }>((props, ref) => <input ref={ref}>{props.size}</input>);",
    );
    assert!(
        info.component_functions()[0].has_unharvestable_props,
        "an inline object-literal generic type arg must abstain",
    );
    assert!(info.react_props().is_empty());
}

#[test]
fn memo_bare_typed_param_same_file() {
    // `memo((props: Props) => props.x)` with same-file `Props` -> bare-typed path.
    let info = parse_tsx(
        "import { memo } from 'react';\n\
         interface Props { size: number; label: string }\n\
         export const Card = memo((props: Props) => <div>{props.size}</div>);",
    );
    assert!(typed_prop(&info, "size").used_in_script);
    assert!(!typed_prop(&info, "label").used_in_script);
    assert!(!info.component_functions()[0].has_unharvestable_props);
}

#[test]
fn component_contract_optional_default_and_module_level_caller() {
    let info = parse_tsx(
        r#"
        interface Props { title: string; condensed?: boolean; }
        export function Card({ title, condensed = false }: Props) {
            return <div>{condensed ? title : 'expanded'}</div>;
        }
        const node = <Card title="example" />;
    "#,
    );
    let facts = info
        .component_contracts
        .as_deref()
        .expect("component contract facts are missing");
    let prop = facts
        .declarations
        .iter()
        .find(|prop| prop.name == "condensed")
        .expect("optional declaration missing");
    assert_eq!(
        (prop.optional, prop.has_default, prop.is_used),
        (true, true, true)
    );
    assert_eq!(facts.invocations[0].supplied, ["title"]);
}

#[test]
fn component_contract_required_type_wins_over_destructure_default() {
    let info = parse_tsx(
        "function Card({ required = false, optional = false }: { required: boolean; optional?: boolean }) { return <div>{required}{optional}</div>; }",
    );
    let facts = info.component_contracts.as_deref().expect("contracts");
    let required = facts
        .declarations
        .iter()
        .find(|prop| prop.name == "required")
        .expect("required");
    let optional = facts
        .declarations
        .iter()
        .find(|prop| prop.name == "optional")
        .expect("optional");
    assert_eq!((required.optional, required.has_default), (false, true));
    assert_eq!((optional.optional, optional.has_default), (true, true));
}

#[test]
fn component_contract_safe_alias_shadowing_and_escaped_lowercase_import() {
    use fallow_types::extract::ComponentReference;
    let info = parse_tsx(
        r"import { Card as card } from './card'; const Alias = card;
        const a = <Alias />; createElement(card, {flag: true});
        function nested(Card: unknown) { return <Card />; }",
    );
    let facts = info.component_contracts.as_deref().expect("contracts");
    assert!(
        matches!(&facts.invocations[0].target, ComponentReference::Import { local, .. } if local == "card")
    );
    assert!(
        matches!(&facts.invocations[1].target, ComponentReference::Local { name, .. } if name == "Card")
    );
    assert!(facts.escapes.iter().any(
        |escape| matches!(escape, ComponentReference::Import { local, .. } if local == "card")
    ));
}

#[test]
fn component_contract_spread_safety_and_supplied_values() {
    let info = parse_tsx(
        r"import Card from './card';
        const stable = { enabled: undefined }; const mutated = {};
        mutated.enabled = true; export const publicAttrs = {};
        const a = <Card {...stable} flag={false}>child</Card>;
        const b = <Card {...mutated} />;
        const c = <Card {...publicAttrs} />;
        const d = <Card {...{ nested: false, ...{ explicit: undefined } }} />;",
    );
    let facts = info.component_contracts.as_deref().expect("contracts");
    assert_eq!(
        facts.invocations[0].supplied,
        ["children", "enabled", "flag"]
    );
    assert!(!facts.invocations[0].unknown_props);
    assert!(facts.invocations[1].unknown_props);
    assert!(facts.invocations[2].unknown_props);
    assert_eq!(facts.invocations[3].supplied, ["explicit", "nested"]);
    assert!(!facts.invocations[3].unknown_props);
}

#[test]
fn component_contract_distinguishes_property_write_from_read() {
    let info = parse_tsx(
        "function Card(props: { writeOnly?: boolean; read?: boolean }) { props.writeOnly = true; return <div>{String(props.read)}</div>; }",
    );
    let props = &info
        .component_contracts
        .as_deref()
        .expect("contracts")
        .declarations;
    assert!(
        !props
            .iter()
            .find(|p| p.name == "writeOnly")
            .expect("write-only prop")
            .is_used
    );
    assert!(
        props
            .iter()
            .find(|p| p.name == "read")
            .expect("read prop")
            .is_used
    );
}

#[test]
fn component_contract_dotted_tags_escape_their_roots_without_unknown_calls() {
    use fallow_types::extract::ComponentReference;
    let info = parse_tsx(
        "import React from 'react'; import { Dialog } from 'ui'; const Theme = React.createContext(''); const view = <Theme.Provider><React.Fragment/><Dialog.Parts.Root/></Theme.Provider>;",
    );
    let facts = info.component_contracts.as_deref().expect("contracts");
    assert!(facts.invocations.is_empty());
    assert!(facts.incomplete_frameworks.is_empty());
    assert!(facts.escapes.iter().any(|target| matches!(
        target, ComponentReference::Local { name, .. } if name == "Theme"
    )));
    for root in ["React", "Dialog"] {
        assert!(facts.escapes.iter().any(|target| matches!(
            target, ComponentReference::Import { local, .. } if local == root
        )));
    }
}

#[test]
fn component_contract_escapes_expression_and_namespace_components() {
    use fallow_types::extract::ComponentReference;
    let source = "const Parts = { Tree: function Tree({ label, n }: { label?: string; n: number }) { return <div>{label}{n > 0 && <Tree n={n - 1} />}</div>; } };\n\
        const Host: Record<string, unknown> = {};\n\
        Host.Leaf = function Leaf({ label }: { label?: string }) { return <span>{label}</span>; };\n\
        namespace UI {\n\
          export const Badge = ({ label }: { label?: string }) => <p>{label}</p>;\n\
          export function Tag({ label }: { label?: string }) { return <p>{label}</p>; }\n\
        }\n\
        const Outer = function Outer({ label }: { label?: string }) { return <span>{label}</span>; };\n\
        export default function DefaultCard({ label }: { label?: string }) { return <span>{label}</span>; }";
    let info = parse_tsx(source);
    let facts = info.component_contracts.as_deref().expect("contracts");
    for escaped in ["Tree", "Leaf", "Badge", "Tag"] {
        let decl = facts
            .declarations
            .iter()
            .find(|prop| prop.component == escaped)
            .unwrap_or_else(|| panic!("declaration for {escaped}"));
        assert!(
            facts.escapes.contains(&ComponentReference::Local {
                name: escaped.to_string(),
                span_start: decl.component_span,
            }),
            "{escaped} should be escaped: {:?}",
            facts.escapes
        );
    }
    let outer_spans: Vec<u32> = facts
        .declarations
        .iter()
        .filter(|prop| prop.component == "Outer")
        .map(|prop| prop.component_span)
        .collect();
    assert_eq!(outer_spans.len(), 2, "outer binding and inner expression");
    let binding_span = *outer_spans.iter().min().unwrap();
    let inner_span = *outer_spans.iter().max().unwrap();
    assert!(
        !facts.escapes.contains(&ComponentReference::Local {
            name: "Outer".to_string(),
            span_start: binding_span,
        }),
        "outer variable binding must stay unescaped"
    );
    assert!(
        facts.escapes.contains(&ComponentReference::Local {
            name: "Outer".to_string(),
            span_start: inner_span,
        }),
        "inner named function expression must be escaped"
    );
    let default_card = facts
        .declarations
        .iter()
        .find(|prop| prop.component == "DefaultCard")
        .expect("DefaultCard declaration");
    assert!(
        !facts.escapes.contains(&ComponentReference::Local {
            name: "DefaultCard".to_string(),
            span_start: default_card.component_span,
        }),
        "default function declaration must stay unescaped"
    );
}

#[test]
fn component_contract_escapes_namespace_aliases_and_import_equals() {
    use fallow_types::extract::ComponentReference;
    let source = "import { Imported } from './Imported';\n\
        import * as Parts from './Parts';\n\
        const LocalBadge = ({ label }: { label?: string }) => <p>{label}</p>;\n\
        const LocalTag = ({ label }: { label?: string }) => <p>{label}</p>;\n\
        namespace UI {\n\
          export const Label = LocalBadge;\n\
          export const Remote = Imported;\n\
          export const P = Parts;\n\
          export import T = LocalTag;\n\
        }";
    let info = parse_tsx(source);
    let facts = info.component_contracts.as_deref().expect("contracts");
    for local in ["LocalBadge", "LocalTag"] {
        let decl = facts
            .declarations
            .iter()
            .find(|prop| prop.component == local)
            .unwrap_or_else(|| panic!("declaration for {local}"));
        assert!(
            facts.escapes.contains(&ComponentReference::Local {
                name: local.to_string(),
                span_start: decl.component_span,
            }),
            "{local} aliased inside namespace should be escaped: {:?}",
            facts.escapes
        );
    }
    for imported in ["Imported", "Parts"] {
        assert!(
            facts.escapes.iter().any(|target| matches!(
                target,
                ComponentReference::Import { local, .. } if local == imported
            )),
            "{imported} aliased inside namespace should be escaped: {:?}",
            facts.escapes
        );
    }
}

#[test]
fn component_contract_namespace_members_and_export_aliases() {
    use fallow_types::extract::ComponentReference;
    let info = parse_tsx(
        "import * as UI from './barrel'; function Card({flag=false}) { return <div>{flag}</div>; } const Alias=Card; export {Alias as PublicCard}; export default Alias; const view=<UI.Card/>;",
    );
    let facts = info.component_contracts.as_deref().expect("contracts");
    assert!(
        matches!(&facts.invocations[0].target, ComponentReference::NamespaceMember {local,member,..} if local == "UI" && member == "Card")
    );
    let card = facts
        .declarations
        .iter()
        .find(|prop| prop.name == "flag")
        .expect("flag declaration");
    assert!(
        facts
            .exports
            .iter()
            .any(|export| export.export_name == "PublicCard"
                && export.target
                    == ComponentReference::Local {
                        name: "Card".into(),
                        span_start: card.component_span
                    })
    );
    assert!(
        facts
            .exports
            .iter()
            .any(|export| export.export_name == "default"
                && export.target
                    == ComponentReference::Local {
                        name: "Card".into(),
                        span_start: card.component_span
                    })
    );
}

fn unharvestable_components(info: &crate::ModuleInfo) -> Vec<&str> {
    info.component_functions()
        .iter()
        .filter(|c| c.has_unharvestable_props)
        .map(|c| c.name.as_str())
        .collect()
}

#[test]
fn memo_comparator_makes_a_named_component_abstain() {
    // Issue #4725: the comparator reads props that the body does not read.
    let info = parse_tsx(
        "import React from 'react';
type CanvasProps = { label: string; nonce: string };
const Canvas = (props: CanvasProps) => <canvas aria-label={props.label} />;
const areEqual = (prev: CanvasProps, next: CanvasProps) => prev.nonce === next.nonce;
export default React.memo(Canvas, areEqual);",
    );
    assert_eq!(unharvestable_components(&info), vec!["Canvas"]);
}

#[test]
fn memo_comparator_makes_an_inline_component_abstain() {
    let info = parse_tsx(
        "import { memo } from 'react';
type CardProps = { label: string; nonce: string };
const Card = memo(
  ({ label }: CardProps) => <div>{label}</div>,
  (prev, next) => prev.nonce === next.nonce,
);
export const App = () => <Card label=\"a\" nonce=\"n\" />;",
    );
    assert_eq!(unharvestable_components(&info), vec!["Card"]);
}

#[test]
fn memo_comparator_makes_a_component_in_an_inner_wrapper_abstain() {
    for definition in [
        "const Card = ({ label, nonce }: CardProps) => <div>{label}</div>;
export default memo(memo(Card), (prev, next) => prev.nonce === next.nonce);",
        "const Card = memo(memo(function Card({ label, nonce }: CardProps) {
  return <div>{label}</div>;
}), (prev, next) => prev.nonce === next.nonce);",
        "const Card = memo(forwardRef(function Card({ label, nonce }: CardProps, ref) {
  return <div>{label}</div>;
}), (prev, next) => prev.nonce === next.nonce);",
    ] {
        let info = parse_tsx(&format!(
            "type CardProps = {{ label: string; nonce: string }};\n{definition}"
        ));
        assert_eq!(
            unharvestable_components(&info),
            vec!["Card"],
            "{definition}"
        );
    }
}

#[test]
fn memo_without_comparator_keeps_props_harvestable() {
    let info = parse_tsx(
        "import React from 'react';
type CanvasProps = { label: string; nonce: string };
const Canvas = (props: CanvasProps) => <canvas aria-label={props.label} />;
export default React.memo(Canvas);",
    );
    assert!(unharvestable_components(&info).is_empty());
}
