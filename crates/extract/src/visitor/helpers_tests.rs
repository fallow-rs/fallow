use super::*;

#[test]
fn regex_suffix_with_caret_anchor() {
    assert_eq!(
        regex_pattern_to_suffix(r"^\.vue$"),
        Some(".vue".to_string())
    );
    assert_eq!(
        regex_pattern_to_suffix(r"^\.json$"),
        Some(".json".to_string())
    );
}

#[test]
fn regex_suffix_with_dotstar_anchor() {
    assert_eq!(
        regex_pattern_to_suffix(r".*\.css$"),
        Some(".css".to_string())
    );
}

#[test]
fn regex_suffix_with_both_anchors() {
    assert_eq!(
        regex_pattern_to_suffix(r"^.*\.ts$"),
        Some(".ts".to_string())
    );
}

#[test]
fn regex_suffix_two_char_optional() {
    assert_eq!(
        regex_pattern_to_suffix(r"\.ts?$"),
        Some(".{t,ts}".to_string())
    );
}

#[test]
fn regex_suffix_no_dollar_sign_returns_none() {
    assert_eq!(regex_pattern_to_suffix(r"\.vue"), None);
}

#[test]
fn regex_suffix_empty_alternation_returns_none() {
    assert_eq!(regex_pattern_to_suffix(r"\.()$"), None);
}

#[test]
fn regex_suffix_complex_wildcard_returns_none() {
    assert_eq!(regex_pattern_to_suffix(r"\..+$"), None);
    assert_eq!(regex_pattern_to_suffix(r"\.[a-z]+$"), None);
}

// --- extract_identifiers_from_host_expr ---

#[test]
fn host_expr_extracts_bare_identifier() {
    // Line 282-286: normal identifier path
    let mut refs = Vec::new();
    extract_identifiers_from_host_expr("color", &mut refs);
    assert_eq!(refs, vec!["color".to_string()]);
}

#[test]
fn host_expr_skips_member_tail() {
    // Lines 279-286: `foo.bar` -> credits `foo`, skips `bar`
    let mut refs = Vec::new();
    extract_identifiers_from_host_expr("foo.bar", &mut refs);
    assert_eq!(refs, vec!["foo".to_string()]);
}

#[test]
fn host_expr_skips_string_literal_contents() {
    // Lines 254-265: string body is skipped
    let mut refs = Vec::new();
    extract_identifiers_from_host_expr(r#""mat-" + color"#, &mut refs);
    assert!(
        refs.contains(&"color".to_string()),
        "should credit `color`; refs={refs:?}"
    );
    assert!(
        !refs.iter().any(|r| r == "mat"),
        "string content must not be credited; refs={refs:?}"
    );
}

#[test]
fn host_expr_skips_single_quote_string_contents() {
    // Line 261: single-quote branch
    let mut refs = Vec::new();
    extract_identifiers_from_host_expr("'primary' || fallback", &mut refs);
    assert_eq!(refs, vec!["fallback".to_string()]);
}

#[test]
fn host_expr_skips_backtick_string_contents() {
    // Line 261: backtick branch
    let mut refs = Vec::new();
    extract_identifiers_from_host_expr("`static` || value", &mut refs);
    assert_eq!(refs, vec!["value".to_string()]);
}

#[test]
fn host_expr_deduplicates_same_identifier() {
    // Line 283: any() dedup guard
    let mut refs = Vec::new();
    extract_identifiers_from_host_expr("color || color", &mut refs);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0], "color");
}

#[test]
fn host_expr_skips_js_global_identifiers() {
    // Lines 281-286: is_valid_member_identifier filters globals
    let mut refs = Vec::new();
    extract_identifiers_from_host_expr("true || false || myFlag", &mut refs);
    assert!(!refs.contains(&"true".to_string()));
    assert!(!refs.contains(&"false".to_string()));
    assert!(refs.contains(&"myFlag".to_string()));
}

#[test]
fn host_expr_handles_empty_string() {
    let mut refs = Vec::new();
    extract_identifiers_from_host_expr("", &mut refs);
    assert!(refs.is_empty());
}

// --- regex_pattern_to_suffix: additional edge-case branches ---

#[test]
fn regex_suffix_alternation_valid_extensions() {
    // Lines 1201-1209: paren alternation path
    assert_eq!(
        regex_pattern_to_suffix(r"\.(js|ts)$"),
        Some(".{js,ts}".to_string())
    );
    assert_eq!(
        regex_pattern_to_suffix(r"\.(jsx|tsx|js|ts)$"),
        Some(".{jsx,tsx,js,ts}".to_string())
    );
}

#[test]
fn regex_suffix_alternation_empty_arm_returns_none() {
    // Line 1208 guard: empty arm inside parens
    // "(|ts)" has an empty arm
    assert_eq!(regex_pattern_to_suffix(r"\.(|ts)$"), None);
}

#[test]
fn regex_suffix_optional_with_empty_base_returns_none() {
    // Lines 1193-1195: single-char optional where without_last is empty
    // e.g. "\.t?$" -> base = "t", without_last = "" -> None
    assert_eq!(regex_pattern_to_suffix(r"\.t?$"), None);
}

#[test]
fn regex_suffix_optional_with_non_alphanumeric_returns_none() {
    // Line 1198: optional branch where base has non-alphanumeric chars
    assert_eq!(regex_pattern_to_suffix(r"\.-?$"), None);
}

#[test]
fn regex_suffix_with_non_alphanumeric_tail_returns_none() {
    // Line 1216: final alphanumeric guard fails for special chars
    assert_eq!(regex_pattern_to_suffix(r"\.-js$"), None);
}

// --- extract_identifiers_from_host_expr: prev_significant tracking ---

#[test]
fn host_expr_operator_breaks_member_tail_chain() {
    // Lines 290-293: prev_significant set for non-ident, non-whitespace bytes
    // After "+", the next ident is not a member tail
    let mut refs = Vec::new();
    extract_identifiers_from_host_expr("a.b + c", &mut refs);
    // `a` is root, `b` is member tail (skipped), `c` is after `+` (not tail)
    assert!(refs.contains(&"a".to_string()), "refs={refs:?}");
    assert!(refs.contains(&"c".to_string()), "refs={refs:?}");
    assert!(
        !refs.contains(&"b".to_string()),
        "b is member tail; refs={refs:?}"
    );
}

// --- extract_class_members via parse_ts (lines 523-541) ---

fn method_member_starts(source: &str, class: &str, member: &str) -> Vec<u32> {
    let info = crate::tests::parse_ts(source);
    let export = info
        .exports
        .iter()
        .find(|e| e.name.matches_str(class))
        .expect("class export expected");
    export
        .members()
        .iter()
        .filter(|m| m.name == member)
        .map(|m| m.span.start)
        .collect()
}

#[test]
fn overloaded_method_is_one_member_at_the_implementation() {
    // Issue #4735: overload signatures and the implementation are one member.
    let source = r"
export class Svc {
  public propfind(handler: () => void): void
  public propfind(path: string, handler: () => void): void
  public propfind(...args: any[]): void {
    void args
  }
}
";
    let implementation = u32::try_from(source.find("public propfind(...args").unwrap()).unwrap();
    assert_eq!(
        method_member_starts(source, "Svc", "propfind"),
        vec![implementation]
    );
}

#[test]
fn bodyless_methods_without_implementation_stay_one_member() {
    let abstract_source = r"
export abstract class Base {
  abstract run(): void
  abstract run(value: string): void
}
";
    assert_eq!(
        method_member_starts(abstract_source, "Base", "run").len(),
        1
    );
    let single_abstract = r"
export abstract class Base {
  abstract run(): void
}
";
    assert_eq!(
        method_member_starts(single_abstract, "Base", "run").len(),
        1
    );
}

#[test]
fn static_and_instance_overloads_stay_separate_members() {
    let source = r"
export class Svc {
  static make(): Svc
  static make(value?: string): Svc { return new Svc() }
  make(): void
  make(value?: string): void {}
}
";
    assert_eq!(method_member_starts(source, "Svc", "make").len(), 2);
}

fn method_member<'a>(
    info: &'a crate::ModuleInfo,
    class: &str,
    member: &str,
) -> &'a crate::MemberInfo {
    info.exports
        .iter()
        .find(|e| e.name.matches_str(class))
        .expect("class export expected")
        .members()
        .iter()
        .find(|m| m.name == member)
        .expect("member expected")
}

#[test]
fn overload_signature_return_type_marks_the_kept_member() {
    // Only the signatures name the class as return type. The implementation
    // returns `any`, so the kept member must take the flags of the signatures.
    let source = r"
export class Foo {
  static from(x: string): Foo
  static from(x: number): Foo
  static from(x: unknown): any { return build(x) }
  chain(x: string): Foo
  chain(x: unknown): any { return x }
}
";
    let info = crate::tests::parse_ts(source);
    assert!(method_member(&info, "Foo", "from").is_instance_returning_static);
    assert!(method_member(&info, "Foo", "chain").is_self_returning);
}

// --- build_property_member: angular signal initializer (lines 592-597) ---

#[test]
fn angular_signal_property_sets_has_decorator() {
    // Lines 593-597: is_angular_signal_initializer branch when is_angular_class=true
    let info = crate::tests::parse_ts(
        r"
@Component({ template: '' })
export class FooComponent {
    count = input(0);
}
",
    );
    let export = info
        .exports
        .iter()
        .find(|e| e.name.matches_str("FooComponent"))
        .expect("FooComponent export");
    let member = export.members().iter().find(|m| m.name == "count");
    // With is_angular_class=true and input() initializer, has_decorator should be true
    assert!(
        member.is_some_and(|m| m.has_decorator),
        "count with input() on angular class must have has_decorator=true"
    );
}

// --- output_is_event_emitter (lines 713-724) ---

#[test]
fn output_is_event_emitter_false_for_observable_output() {
    // Lines 653-663: only EventEmitter outputs are harvested
    // An @Output() with non-EventEmitter initializer should NOT be in outputs
    let info = crate::tests::parse_ts(
        r"
@Component({ template: '' })
export class FooComponent {
    @Output() clicks = new Subject<void>();
}
",
    );
    // angular_outputs would be populated only for EventEmitter-initialized outputs
    assert!(
        info.angular_outputs().is_empty()
            || !info.angular_outputs().iter().any(|o| o.name == "clicks"),
        "Subject-initialized @Output should not be harvested; outputs={:?}",
        info.angular_outputs()
    );
}

#[test]
fn output_is_event_emitter_true_for_event_emitter() {
    // Lines 718-721: EventEmitter via Identifier
    let info = crate::tests::parse_ts(
        r"
@Component({ template: '' })
export class FooComponent {
    @Output() clicked = new EventEmitter<void>();
}
",
    );
    assert!(
        info.angular_outputs().iter().any(|o| o.name == "clicked"),
        "EventEmitter @Output should be harvested; outputs={:?}",
        info.angular_outputs()
    );
}

// --- angular_signal_initializer_name: static member form (lines 417-425) ---

#[test]
fn signal_input_required_form_is_harvested_as_input() {
    // Lines 417-425: StaticMemberExpression form e.g. `input.required()`
    let info = crate::tests::parse_ts(
        r"
@Component({ template: '' })
export class FooComponent {
    title = input.required<string>();
}
",
    );
    assert!(
        info.angular_inputs().iter().any(|i| i.name == "title"),
        "input.required() must be harvested as input; inputs={:?}",
        info.angular_inputs()
    );
}

#[test]
fn signal_model_is_harvested_as_input_only() {
    // Lines 675-678: model() -> input, not output
    let info = crate::tests::parse_ts(
        r"
@Component({ template: '' })
export class FooComponent {
    count = model(0);
}
",
    );
    assert!(
        info.angular_inputs().iter().any(|i| i.name == "count"),
        "model() must be input; inputs={:?}",
        info.angular_inputs()
    );
    assert!(
        !info.angular_outputs().iter().any(|o| o.name == "count"),
        "model() must NOT be output; outputs={:?}",
        info.angular_outputs()
    );
}

#[test]
fn signal_output_from_observable_is_harvested_as_output() {
    // Lines 679-682: outputFromObservable -> output
    let info = crate::tests::parse_ts(
        r"
@Component({ template: '' })
export class FooComponent {
    stream = outputFromObservable(someObs$);
}
",
    );
    assert!(
        info.angular_outputs().iter().any(|o| o.name == "stream"),
        "outputFromObservable() must be output; outputs={:?}",
        info.angular_outputs()
    );
}

// --- extract_angular_component_metadata: selector and styleUrls (lines 92-157) ---

#[test]
fn angular_metadata_extracts_selector() {
    // Lines 127-130: selector branch (is_component=true)
    let info = crate::tests::parse_ts(
        r"
@Component({ selector: 'app-root', template: '' })
export class AppComponent {}
",
    );
    // Selector presence is visible via ModuleInfo.angular_component_selectors
    assert!(
        !info.angular_component_selectors().is_empty(),
        "selector should be extracted for @Component"
    );
    assert!(
        info.angular_component_selectors()
            .iter()
            .any(|s| s.selectors.iter().any(|sel| sel == "app-root")),
        "app-root selector expected; got {:?}",
        info.angular_component_selectors()
    );
}

#[test]
fn angular_directive_does_not_extract_selector() {
    // Lines 127: `selector if is_component` guard
    let info = crate::tests::parse_ts(
        r"
@Directive({ selector: '[appHighlight]' })
export class HighlightDirective {}
",
    );
    // Directive: selector is NOT put into angular_component_selectors
    assert!(
        info.angular_component_selectors().is_empty(),
        "selector should NOT be extracted for @Directive; got {:?}",
        info.angular_component_selectors()
    );
}

// --- is_instance_returning_static_method and is_self_returning_instance_method
// (lines 726-760) ---

#[test]
fn static_method_with_return_new_this_is_instance_returning() {
    // Lines 736-738: body statement path - return new this()
    let info = crate::tests::parse_ts(
        r"
export class Builder {
    static make() { return new this(); }
}
",
    );
    let export = info
        .exports
        .iter()
        .find(|e| e.name.matches_str("Builder"))
        .expect("Builder export");
    let make = export.members().iter().find(|m| m.name == "make");
    assert!(
        make.is_some_and(|m| m.is_instance_returning_static),
        "make() with `return new this()` must be instance-returning static"
    );
}

// --- decorator_path: CallExpression, ParenthesizedExpression, empty fallback (lines 1089-1103) ---

#[test]
fn decorator_path_from_call_expression() {
    // Line 1100: CallExpression branch - `@Column()` -> "Column"
    let info = crate::tests::parse_ts(
        r"
export class Entity {
    @Column()
    name: string = '';
}
",
    );
    let export = info
        .exports
        .iter()
        .find(|e| e.name.matches_str("Entity"))
        .expect("Entity export");
    let member = export.members().iter().find(|m| m.name == "name");
    assert!(
        member.is_some(),
        "name member should exist; members={:?}",
        export.members().iter().map(|m| &m.name).collect::<Vec<_>>()
    );
    assert!(
        member.is_some_and(|m| m.decorator_names.contains(&"Column".to_string())),
        "decorator name 'Column' expected"
    );
}

#[test]
fn decorator_path_member_expression() {
    // Lines 1092-1098: StaticMemberExpression branch - `@ns.Get()` -> "ns.Get"
    let info = crate::tests::parse_ts(
        r"
export class MyController {
    @ns.Get('/path')
    handler() {}
}
",
    );
    let export = info
        .exports
        .iter()
        .find(|e| e.name.matches_str("MyController"))
        .expect("MyController export");
    let member = export.members().iter().find(|m| m.name == "handler");
    assert!(
        member.is_some_and(|m| m.decorator_names.iter().any(|n| n.contains("Get"))),
        "ns.Get decorator expected; got {:?}",
        member.map(|m| &m.decorator_names)
    );
}

// --- extract_static_expression_name: StaticMemberExpression (lines 1106-1115) ---

#[test]
fn super_class_name_from_static_member() {
    // Lines 1109-1112: member-expression superclass e.g. `class Foo extends ns.Bar`
    let info = crate::tests::parse_ts(
        r"
export class Derived extends ns.BaseClass {}
",
    );
    let export = info.exports.iter().find(|e| e.name.matches_str("Derived"));
    assert!(export.is_some());
    // The class_heritage entry should reflect ns.BaseClass
    assert!(
        info.class_heritage
            .iter()
            .any(|h| h.super_class.as_deref() == Some("ns.BaseClass")),
        "super class ns.BaseClass expected; heritage={:?}",
        info.class_heritage
    );
}

// --- extract_type_name: QualifiedName and ThisExpression branches (lines 1118-1127) ---

#[test]
fn implemented_interface_from_qualified_name() {
    // Lines 1121-1124: QualifiedName branch in extract_type_name
    let info = crate::tests::parse_ts(
        r"
export class MyClass implements ns.MyInterface {}
",
    );
    let heritage = info
        .class_heritage
        .iter()
        .find(|h| h.export_name == "MyClass");
    assert!(
        heritage.is_some_and(|h| h.implements.iter().any(|i| i == "ns.MyInterface")),
        "ns.MyInterface should be in implements; heritage={heritage:?}"
    );
}

// --- has_angular_plural_query_decorator (lines 509-521) ---

#[test]
fn view_children_decorator_is_plural_query() {
    // Lines 519: ViewChildren match
    let info = crate::tests::parse_ts(
        r"
@Component({ template: '' })
export class FooComponent {
    @ViewChildren('ref') items: any;
}
",
    );
    let export = info
        .exports
        .iter()
        .find(|e| e.name.matches_str("FooComponent"));
    assert!(export.is_some());
    // has_angular_plural_query_decorator fires for @ViewChildren
    // The member should be present
    assert!(
        export.unwrap().members().iter().any(|m| m.name == "items"),
        "items member expected"
    );
}

// --- output_is_event_emitter: member expression callee (lines 719-722) ---

#[test]
fn output_event_emitter_via_member_expression_callee() {
    // Lines 719-721: StaticMemberExpression callee form e.g. `new core.EventEmitter()`
    let info = crate::tests::parse_ts(
        r"
@Component({ template: '' })
export class FooComponent {
    @Output() clicked = new core.EventEmitter<void>();
}
",
    );
    assert!(
        info.angular_outputs().iter().any(|o| o.name == "clicked"),
        "core.EventEmitter @Output should be harvested; outputs={:?}",
        info.angular_outputs()
    );
}

// --- regex_pattern_to_suffix: remaining branches ---

#[test]
fn regex_suffix_no_escaped_dot_before_content_returns_none() {
    // Line 1186: strip_prefix("\\.")? fails when no escaped dot
    assert_eq!(regex_pattern_to_suffix(r"^vue$"), None);
    assert_eq!(regex_pattern_to_suffix(r"^\."), None); // no $ -> line 1188 fails
}

#[test]
fn regex_suffix_alternation_with_non_alphanumeric_arm_returns_none() {
    // Line 1207 guard: all arms must be alphanumeric
    assert_eq!(regex_pattern_to_suffix(r"\.(js|ts-x)$"), None);
}

// --- extract_custom_elements_define (lines 373-393) ---

#[test]
fn custom_elements_define_call_recognized() {
    // Lines 376-393: customElements.define('tag', ClassName)
    let info = crate::tests::parse_ts(
        r"
export class MyWidget {}
customElements.define('my-widget', MyWidget);
",
    );
    let export = info
        .exports
        .iter()
        .find(|e| e.name.matches_str("MyWidget"))
        .expect("MyWidget export");
    assert!(
        export.is_side_effect_used(),
        "customElements.define should mark export as side-effect-used"
    );
}

// --- infer_array_binding_element_type (issue #1707) ---

fn element_type_of_first_declarator(source: &str) -> Option<String> {
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, source, SourceType::ts()).parse();
    for stmt in &ret.program.body {
        if let Statement::VariableDeclaration(decl) = stmt
            && let Some(declarator) = decl.declarations.first()
        {
            return infer_array_binding_element_type(
                declarator.type_annotation.as_deref(),
                declarator.init.as_ref(),
            );
        }
    }
    None
}

#[test]
fn element_type_from_plain_array_annotation() {
    assert_eq!(
        element_type_of_first_declarator("const utils: Util[] = []"),
        Some("Util".to_string())
    );
}

#[test]
fn element_type_from_generic_array_annotations() {
    assert_eq!(
        element_type_of_first_declarator("const utils: Array<Util> = []"),
        Some("Util".to_string())
    );
    assert_eq!(
        element_type_of_first_declarator("const utils: ReadonlyArray<Util> = []"),
        Some("Util".to_string())
    );
}

#[test]
fn element_type_from_readonly_and_nullable_array_annotations() {
    assert_eq!(
        element_type_of_first_declarator("const utils: readonly Util[] = []"),
        Some("Util".to_string())
    );
    assert_eq!(
        element_type_of_first_declarator("const utils: Util[] | null = null"),
        Some("Util".to_string())
    );
}

#[test]
fn element_type_from_reactivity_wrapper_generic() {
    assert_eq!(
        element_type_of_first_declarator("const utils = ref<Util[]>([])"),
        Some("Util".to_string())
    );
    assert_eq!(
        element_type_of_first_declarator("const utils = computed<Util[]>(() => [])"),
        Some("Util".to_string())
    );
    assert_eq!(
        element_type_of_first_declarator("const utils = shallowRef<readonly Util[]>([])"),
        Some("Util".to_string())
    );
}

#[test]
fn element_type_from_computed_returning_local_typed_array() {
    // The issue #1707 repro shape: no explicit generic, the callback returns a
    // locally-declared, array-annotated binding.
    assert_eq!(
        element_type_of_first_declarator(
            "const utils = computed(() => { const utls: Util[] = []; for (let i = 0; i < 10; i++) { utls.push(new Util()) } return utls })"
        ),
        Some("Util".to_string())
    );
}

#[test]
fn element_type_from_computed_returning_new_array_literal() {
    assert_eq!(
        element_type_of_first_declarator("const utils = computed(() => [new Util(), new Util()])"),
        Some("Util".to_string())
    );
}

#[test]
fn element_type_from_direct_new_array_literal() {
    assert_eq!(
        element_type_of_first_declarator("const utils = [new Util(), new Util()]"),
        Some("Util".to_string())
    );
}

#[test]
fn element_type_none_for_builtin_element() {
    assert_eq!(
        element_type_of_first_declarator("const nums: number[] = []"),
        None
    );
    assert_eq!(
        element_type_of_first_declarator("const dates = [new Date(), new Date()]"),
        None
    );
}

#[test]
fn element_type_none_for_mixed_or_non_new_array_literal() {
    assert_eq!(
        element_type_of_first_declarator("const utils = [new Util(), new Other()]"),
        None
    );
    assert_eq!(
        element_type_of_first_declarator("const utils = [makeUtil(), makeUtil()]"),
        None
    );
}

#[test]
fn element_type_none_for_non_array_and_non_wrapper() {
    assert_eq!(
        element_type_of_first_declarator("const util = new Util()"),
        None
    );
    assert_eq!(
        element_type_of_first_declarator("const utils = makeThings()"),
        None
    );
    assert_eq!(
        element_type_of_first_declarator("const utils = computed(() => { return someUntyped })"),
        None
    );
}
