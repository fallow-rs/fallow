use super::*;

fn depth_of(source: &str) -> u32 {
    max_depth(source, u32::MAX, Dialect::Script)
}

fn style_depth_of(source: &str) -> u32 {
    max_depth(source, u32::MAX, Dialect::Style)
}

#[test]
fn style_sources_skip_strings_and_block_comments_only() {
    assert_eq!(style_depth_of(".a{content:\"(((\"}/* [[[ */"), 1);
    assert_eq!(
        style_depth_of(".b{background:url(//cdn.example.com/a.png)}.c{a:b(c(d))}"),
        3
    );
    assert_eq!(style_depth_of(".d{width:calc(100%/3)}"), 2);
    assert_eq!(
        style_depth_of(".e::before{content:'it\\'s'}.f{g:h((i))}"),
        3
    );
    // A CSS escape is not a quote, and an unquoted url() body is raw text.
    assert_eq!(style_depth_of(".g\\\"{a:b((c))}"), 3);
    assert_eq!(style_depth_of(".h{a:url(/*x.png)}.i{a:b((c))}"), 3);
    assert_eq!(style_depth_of(".j{a:url(it's.png)}.k{a:b((c))}"), 3);
    assert_eq!(style_depth_of(".l{a:URL( \"(((\" )}"), 2);
    assert_eq!(style_depth_of(".m{a:myurl(((b)))}"), 4);
    // A url() body still counts its brackets, so a misread url( hides
    // nothing.
    assert_eq!(style_depth_of("#url({{{{"), 5);
    assert_eq!(style_depth_of(".n{a:\"x\u{c}((((1"), 5);
}

fn color_depth_of(source: &str) -> usize {
    scan_depth(source, u32::MAX, Dialect::Style).max_colors
}

#[test]
fn counts_nested_color_functions() {
    assert_eq!(color_depth_of(".a{color:red}"), 0);
    assert_eq!(
        color_depth_of(".a{color:color-mix(in srgb, LIGHT-DARK(rgb(0 0 0), red), red)}"),
        3
    );
    // Sibling functions and plain brackets do not add depth.
    assert_eq!(color_depth_of(".a{x:rgb(1 2 3) hsl(1 2% 3%) calc((1))}"), 1);
    assert_eq!(color_depth_of(".a{x:rgb(var(--a, hsl(1 2% 3%)))}"), 2);
    // A longer name, a string and a comment are not color functions.
    assert_eq!(color_depth_of(".a{x:myrgb(no-hsl(1))}"), 0);
    assert_eq!(color_depth_of(".a{content:\"rgb(rgb(\"}/* hsl(hsl( */"), 0);
    // An unclosed color function stays open.
    assert_eq!(color_depth_of(".a{x:light-dark(((light-dark(}"), 2);
}

fn color_cost_of(source: &str) -> usize {
    scan_depth(source, u32::MAX, Dialect::Style).color_cost
}

#[test]
fn color_cost_doubles_with_each_nested_color_function() {
    assert_eq!(color_cost_of(".a{color:red}"), 0);
    // An outermost color function costs no extra work.
    assert_eq!(color_cost_of(".a{x:rgb(1)}"), 0);
    // The inner arguments `(1)` span 3 bytes, doubled at the second level.
    assert_eq!(color_cost_of(".a{x:rgb(rgb(1))}"), 6);
    // A third level doubles again.
    assert_eq!(color_cost_of(".a{x:rgb(rgb(rgb(1)))}"), 2 * 8 + 4 * 3);
    // Sibling functions do not add up: the most expensive one counts.
    assert_eq!(color_cost_of(".a{x:rgb(rgb(1)) rgb(rgb(1))}"), 6);
    // An unclosed color function spans the rest of the source.
    assert_eq!(color_cost_of("rgb(rgb(1"), 2 * 2);
}

/// OSS-Fuzz test case 6315655184580608: eight nested `light-dark(` calls
/// that are never closed, with 90 KB of text after them, made the parse
/// take more than a minute.
#[test]
fn deeply_nested_unclosed_color_functions_skip_the_parse() {
    let source = format!("@x {}{}", "light-dark(".repeat(8), "a b ".repeat(20_000));
    assert!(crate::parse_style_bounded(&source, || ()).is_none());
    // A large stylesheet of many short color functions stays parsed.
    let flat =
        ".a{color:color-mix(in oklab, light-dark(red, blue) 50%, transparent)}\n".repeat(60_000);
    assert!(crate::parse_style_bounded(&flat, || ()).is_some());
}

#[test]
fn an_escaped_function_name_counts_as_a_color_function() {
    assert_eq!(color_depth_of(".a{x:r\\67 b(r\\gb(\\72\tgb(1)))}"), 3);
    assert_eq!(color_depth_of(".a{x:f\\(1)}"), 0);
    // CSS reads `\r\n` after a hex escape as one whitespace.
    assert_eq!(color_depth_of(".a{x:r\\67\r\nb(r\\67\r\nb(1))}"), 2);
}

/// An escape before `url` makes a longer name such as `aurl`, a plain
/// function whose body lightningcss parses. Its color functions count.
#[test]
fn an_escaped_name_that_ends_in_url_is_not_a_url() {
    let nested = "rgb(".repeat(3);
    for prefix in ["a\\", "\\61 ", "\\61\r\n", "\\61\t"] {
        let source = format!(".a{{x:{prefix}url({nested}");
        // The escaped name itself can also spell a color function.
        assert!(color_depth_of(&source) >= 3, "{prefix:?}");
    }
    assert_eq!(color_depth_of(".a{x:url(rgb(rgb(}"), 0);
}

#[test]
fn color_function_depth_at_the_cap_is_allowed() {
    let at_limit = format!(".a{{x:{}", "rgb(".repeat(MAX_COLOR_FUNCTION_DEPTH));
    assert!(parse_style_bounded(&at_limit, || ()).is_some());
    assert!(parse_style_bounded(&format!("{at_limit}hsl("), || ()).is_none());
}

#[test]
fn counts_code_brackets_only() {
    assert_eq!(depth_of("f(a[b{c}])"), 3);
    assert_eq!(
        depth_of("'((('; \"[[[\"; `{{{`; /\\(\\(/; // (((\n/* ((( */"),
        0
    );
    assert_eq!(depth_of("`a${b(`c${d}`)}`"), 3);
    assert_eq!(depth_of("a / (b) / c"), 1);
    assert_eq!(depth_of("x = /[/(]/ + (1)"), 2);
    assert_eq!(depth_of("return /[(]/.test(a)"), 2);
}

#[test]
fn misread_literals_do_not_hide_brackets() {
    assert_eq!(depth_of("x = i++ / (((1"), 3);
    assert_eq!(depth_of("x = i++ / (((1 / 2)))"), 3);
    assert_eq!(depth_of("<p>it's {{{a}}}</p>"), 3);
    let lines = "x = i++ / ((1 / 2\n".repeat(500);
    assert_eq!(depth_of(&lines), 1000);
    for terminator in ["\r", "\u{2028}", "\u{2029}"] {
        assert_eq!(depth_of(&format!("// a{terminator}(((1")), 3);
        assert_eq!(depth_of(&format!("x = i++ / a{terminator}(((1")), 3);
    }
    assert_eq!(depth_of("'a\rb' + (((1"), 3);
    assert_eq!(depth_of("((('a\\\r\n)))' + (((1"), 6);
    assert_eq!(depth_of("((('a\\\u{2028})))' + (((1"), 6);
    assert_eq!(depth_of("x = i++ /a\\\n(((1 /"), 3);
}

#[test]
fn regex_character_classes_do_not_accumulate() {
    let regex = format!("x = /{}/;\n", "[a-z(][^)]".repeat(2000));
    assert_eq!(depth_of(&regex), 2);
}

#[test]
fn compact_jsx_closers_keep_the_depth_balanced() {
    let line = "<ul>{xs.map(i => (<li>{i}</li>))}</ul>\n{xs.map(i => <Item {...i} />)}\n";
    assert_eq!(depth_of(line), 4);
    assert_eq!(depth_of(&line.repeat(2000)), 4);
}

fn type_argument_nesting_of(source: &str) -> u32 {
    scan_nesting(source, Dialect::Script).type_arguments
}

#[test]
fn type_argument_nesting_counts_open_lists_behind_expression_brackets() {
    assert_eq!(type_argument_nesting_of(&"t<{[".repeat(5)), 5);
    // A `<` at the same depth replaces the open one.
    assert_eq!(type_argument_nesting_of("f(a<b, c<d, e<(g<h))"), 2);
    // `&&`, `||`, `??` and `=` cannot appear in a type, so they end the
    // open list.
    assert_eq!(
        type_argument_nesting_of("a < b && f(c < d || g(e < f ?? h(i = j < k)))"),
        1
    );
    // An object type holds no expression, so it adds no level.
    assert_eq!(
        type_argument_nesting_of(
            "useQuery<{ data: Array<{ id: string; tags: Map<string, Set<number>> }> }>()"
        ),
        1
    );
    assert_eq!(
        type_argument_nesting_of(&format!("{}x{}", "Z<{ a: ".repeat(40), " }>".repeat(40))),
        1
    );
    // `>`, `;` and closing brackets end a list. `=>`, `<=` and `<<=` do
    // not open or end one.
    assert_eq!(
        type_argument_nesting_of(
            "for (let i = 0; i < n; i++) { if (x[i] <= y) { f(() => a <<= b) } }"
        ),
        1
    );
    assert_eq!(
        type_argument_nesting_of("<ul>{xs.map(i => <li key={i}>{i < 2}</li>)}</ul>"),
        1
    );
    // Stylesheets have no type arguments.
    assert_eq!(
        scan_nesting(&"a>{[".repeat(40), Dialect::Style).type_arguments,
        0
    );
}

/// The parser also tries a grouping `(` before a pattern as a parameter
/// list, so it reads each level of `t<({[` three times.
#[test]
fn a_parenthesized_pattern_adds_a_type_argument_level() {
    assert_eq!(type_argument_nesting_of(&"t<({[".repeat(5)), 9);
    assert_eq!(type_argument_nesting_of(&"t<( /**/ [{[".repeat(5)), 9);
    assert_eq!(type_argument_nesting_of(&"t<(({[".repeat(5)), 9);
    assert!(exceeds_nesting_limit(&"t<({[".repeat(6)));
    assert_eq!(type_argument_nesting_of("a < ({ [k]: b < c })"), 3);
    assert_eq!(type_argument_nesting_of("a < (typeof ({ [k]: b < c }))"), 3);
    // A call and a `(` before an operand hold no pattern of parameters.
    assert_eq!(type_argument_nesting_of(&"t<f({[".repeat(5)), 5);
    assert_eq!(type_argument_nesting_of(&"t<(a, {[".repeat(5)), 5);
    assert_eq!(type_argument_nesting_of("a < (b) + f(c < d)"), 2);
}

#[test]
fn type_argument_nesting_at_the_cap_is_allowed() {
    let at_limit = "t<{[".repeat(MAX_TYPE_ARGUMENT_NESTING as usize);
    assert!(!exceeds_nesting_limit(&at_limit));
    assert!(exceeds_nesting_limit(&format!("{at_limit}t<")));
}

/// After `{}` the scanner reads `/` as the start of a regex, but the
/// parser can read it as a division. The `<` in such a body must still
/// count.
#[test]
fn type_arguments_in_a_guessed_regex_body_count() {
    let nested = "t<{[".repeat(MAX_TYPE_ARGUMENT_NESTING as usize + 2);
    let close = "]".repeat(MAX_TYPE_ARGUMENT_NESTING as usize + 2);
    assert!(exceeds_nesting_limit(&format!(
        "x = {{}} / {nested}{close}/ 1"
    )));
    assert!(!exceeds_nesting_limit("const re = /<a<b<c>/; f(re)"));
}

/// The type-argument lists that stay open at the end of a guessed regex
/// body stay open after its `/`, as in the parse of a division.
#[test]
fn open_type_arguments_of_a_guessed_regex_body_stay_open() {
    let half = MAX_TYPE_ARGUMENT_NESTING as usize / 2 + 1;
    let body = format!("{}]", "t<{[".repeat(half));
    let after = "t<{[".repeat(half);
    assert!(exceeds_nesting_limit(&format!(
        "x = {{}} / {body}/ {after}"
    )));
    // A regex class can hold a further guessed regex after an escaped
    // `\]`, which ends the class bracket only in code. That regex body
    // carries its open lists too.
    let inner = format!("[\\] {{}} / {}/ ]", "t<".repeat(half));
    assert!(exceeds_nesting_limit(&format!(
        "x = {{}} / {inner}/ {after}"
    )));
}

#[test]
fn depth_at_the_cap_is_allowed() {
    let at_limit = "[".repeat(MAX_NESTING_DEPTH as usize);
    assert!(!exceeds_nesting_limit(&at_limit));
    assert!(exceeds_nesting_limit(&format!("{at_limit}[")));
}

/// Nested type-argument lists far past the cap: `t<{[` 40 times, then
/// `1` and the closing brackets.
fn nested_type_arguments() -> String {
    format!("{}1{}", "t<{[".repeat(40), "]".repeat(40))
}

/// The parser tries each `a<` of a flat chain as a type-argument list that
/// holds the rest of the chain, so it reads the chain once per `<`.
#[test]
fn a_flat_less_than_chain_exceeds_the_reread_budget() {
    let chain = format!("let a = 1;\nexport const x = {}a;\n", "a<".repeat(12_000));
    assert!(exceeds_nesting_limit(&chain));
    let list = format!("export const x = [{}];\n", "a<a,".repeat(6_000));
    assert!(exceeds_nesting_limit(&list));
    let closed = format!(
        "export const x = {}a{} a;\n",
        "a<".repeat(4_000),
        ">".repeat(4_000)
    );
    assert!(exceeds_nesting_limit(&closed));
}

/// Each `<` of a flat chain finds its enclosing list in constant time, so
/// the scan of a long chain stays linear.
#[test]
fn a_long_flat_chain_scans_in_time() {
    let chain = format!("x = {}a;", "a<".repeat(1_000_000));
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(exceeds_nesting_limit(&chain));
    });
    let refused = finished
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the scan must end in time");
    assert!(refused);
}

/// Flat comparisons that the parser reads once stay under the budget.
#[test]
fn ordinary_comparisons_stay_under_the_reread_budget() {
    let ternary = "x < 10 ? 1 : ".repeat(400);
    assert!(!exceeds_nesting_limit(&format!("const y = {ternary}0;")));
    let entries = "a < 10, ".repeat(200);
    assert!(!exceeds_nesting_limit(&format!("const y = [{entries}];")));
    let object = "k: a < 10, f() { return [1, 2, 3].map((v) => v * 2); },\n".repeat(2_000);
    assert!(!exceeds_nesting_limit(&format!(
        "const y = {{ {object} }};"
    )));
    let shifts = "K.a << 1, -1, -1, -1, -1, -1, -1, -1, -1, -1,\n".repeat(2_000);
    assert!(!exceeds_nesting_limit(&format!("const t = [{shifts}];")));
    let generic = format!("type T = {}x{};", "A<".repeat(200), ">".repeat(200));
    assert!(!exceeds_nesting_limit(&generic));
    // The parser keeps a list that a call follows, and reads it once.
    let call = format!(
        "const v = f<{}x{}>();",
        "A<".repeat(5_000),
        ">".repeat(5_000)
    );
    assert!(!exceeds_nesting_limit(&call));
    let conditional = "T extends U ? A<B> : C<D> | ".repeat(500);
    assert!(!exceeds_nesting_limit(&format!(
        "type X<T> = F<{conditional} never>;"
    )));
}

/// A string or regex guess that does not close reads at most to the end
/// of its line. A later guess that reaches a byte in the same state ends
/// the same way, so each byte is read a bounded number of times.
#[test]
fn failed_literal_guesses_read_each_byte_a_bounded_number_of_times() {
    let shapes = [
        ("/[}".repeat(4_000), Dialect::Script),
        ("\"\\\"".repeat(4_000), Dialect::Script),
        ("'\\'".repeat(4_000), Dialect::Script),
        ("\"\\\"\\\n".repeat(3_000), Dialect::Script),
        ("x = {} / a /[(".repeat(1_000), Dialect::Script),
        ("\"\\\"\\\n".repeat(3_000), Dialect::Style),
    ];
    for (source, dialect) in shapes {
        let (_, work) = crate::cost::measure(|| scan_nesting(&source, dialect));
        assert!(
            work.walk_steps <= 4 * source.len(),
            "{} steps for {} bytes of {:?}",
            work.walk_steps,
            source.len(),
            &source[..12]
        );
    }
}

/// A guess that fails does not change the result of a later guess in
/// another state.
#[test]
fn a_failed_guess_does_not_stop_a_later_guess_that_closes() {
    assert_eq!(depth_of("a = b / c; d = /'/; e = '/' + (((1)))"), 3);
    assert_eq!(depth_of("a = \"x; b = 'x\"(' + (1)"), 2);
}

/// JSX text is not code. A quote pair, a comment opener or a backtick
/// there does not start a literal for the parser, so it must not hide
/// the expression container that follows it.
#[test]
fn literal_openers_in_jsx_text_do_not_hide_type_arguments() {
    let nested = nested_type_arguments();
    for (open, close) in [
        ("'", "'"),
        ("\"", "\""),
        ("//", ""),
        ("/*", "*/"),
        ("`", "`"),
    ] {
        let source = format!("export const x = <p>{open} {{{nested}}} {close}</p>;\n");
        assert!(exceeds_nesting_limit(&source), "{open}");
    }
    // Text and attribute strings of real markup stay under the cap.
    let markup = "<a href=\"x\" title='it&apos;s'>it's {n} items (of {total})</a>\n";
    assert!(!exceeds_nesting_limit(&format!(
        "export const x = <div>{}</div>;",
        markup.repeat(500)
    )));
}

/// A `)` in JSX text is text, so it does not close the `(` that opened
/// before the element.
#[test]
fn a_closer_in_jsx_text_does_not_end_type_arguments() {
    let source = format!("export const x = {}1;\n", "t<(a=<p>)</p>+".repeat(40));
    assert!(exceeds_nesting_limit(&source));
}

/// A `/` after the `)` of an `if`, `while`, `for` or `with` header starts
/// a regex, so a quote in it does not start a string.
#[test]
fn a_regex_after_a_control_header_does_not_hide_type_arguments() {
    let nested = nested_type_arguments();
    for keyword in ["if", "while", "for", "with"] {
        let source = format!("{keyword} (a) /'/.test(b); {nested}; {keyword} (a) /'/.test(b);\n");
        assert!(exceeds_nesting_limit(&source), "{keyword}");
    }
    // A `)` of a call still ends an operand.
    assert_eq!(depth_of("f(a) / ((b)) / c"), 2);
}

/// The parser reads the `#!` line at the start of a source as a comment.
#[test]
fn a_backtick_on_the_hashbang_line_does_not_hide_type_arguments() {
    let source = format!(
        "#!/usr/bin/env node `\n{};\n// `\n",
        nested_type_arguments()
    );
    assert!(exceeds_nesting_limit(&source));
}

#[test]
fn jsx_resume_snapshot_matches_full_jsx_view() {
    let cases = [
        "import React from 'react';\nconst s = \"(((\";\nexport const C = () => <div>{a(b)}</div>;",
        "#!/usr/bin/env tsx\nconst x: Map<string, number> = new Map();\nexport const C = () => <p>it's {f(1)}</p>;",
        "const a = x < y;\nexport const C = () => <Card title=\"a'b\">({z})</Card>;",
        "const r = /<tag>/;\nexport const C = () => <div>{ok()}</div>;",
        "const s = \"unclosed\nconst C = () => <div>{f(g(h))}</div>;",
        "type A<T> = T extends string ? number : boolean;\nexport const C = () => <><span /></>;",
        "const x = a < (b = <div>{f(1)}</div>);",
    ];
    for source in cases {
        let fast = scan_nesting(source, Dialect::Script);
        let code = scan_view(source, Dialect::Script, false);
        let jsx = scan_view(source, Dialect::Script, true);
        let expected_brackets = code.brackets.max(jsx.brackets);
        let expected_type_args = code.type_arguments.max(jsx.type_arguments);
        let expected_rereads = if code.exceeds_limits() || !code.jsx_tag {
            code.rereads_exceeded
        } else {
            jsx.rereads_exceeded
        };
        assert_eq!(fast.brackets, expected_brackets, "{source}");
        assert_eq!(fast.type_arguments, expected_type_args, "{source}");
        assert_eq!(fast.rereads_exceeded, expected_rereads, "{source}");
        assert_eq!(fast.jsx_tag, code.jsx_tag, "{source}");
    }
}

#[test]
fn fast_string_and_comment_skippers_handle_edge_cases() {
    // Non-terminator UTF-8 sequence starting with 0xE2 (bullet U+2022) inside a line comment.
    assert_eq!(depth_of("// bullet \u{2022} ((( still comment\n(1)"), 1);
    // U+2028 line separator ends a line comment.
    assert_eq!(depth_of("// sep \u{2028}(((1)))"), 3);
    // Repeated stars inside a block comment do not end it early, and `/*/` stays open.
    assert_eq!(depth_of("/*** ((( ***/ (1)"), 1);
    assert_eq!(depth_of("/*/ ((( */ (1)"), 1);
    assert_eq!(depth_of("/***/ (1)"), 1);
    // Dollar sign without brace and escaped substitutions stay template text.
    assert_eq!(depth_of("`price $100 ((( ${f(1)} )`"), 2);
    assert_eq!(depth_of("`\\${(((} \\` ((( ${f(1)}`"), 2);
    // Trailing backslash at EOF inside an unclosed string falls back cleanly.
    assert_eq!(depth_of("const a = \"abc\\"), 0);
    // Bare CR inside a string fails the string guess so following brackets count.
    assert_eq!(depth_of("const s = \"a\r(((\""), 3);
    assert_eq!(depth_of("const s = \"a\r(((\" + (1)"), 4);
    // Escaped CRLF continues a string so brackets inside stay hidden.
    assert_eq!(depth_of("const s = \"a\\\r\n(((\" + (1)"), 1);
}

/// A `.js` or `.ts` file whose code view treats `/*` inside JSX text as a
/// comment still nests deeply in JSX mode. `parse_bounded_for_file` must
/// refuse it before an external caller (such as the duplication tokenizer)
/// runs a JSX retry parse, and `parse_source_to_module` must not overflow.
#[test]
fn parse_bounded_for_file_refuses_deep_jsx_hidden_behind_comment_opener() {
    let source = format!(
        "const a = <b>/*</b>;\nexport const x = {}1;\n// */\n",
        "(".repeat(200_000)
    );
    for path in [Path::new("src/deep.js"), Path::new("src/deep.ts")] {
        assert!(
            parse_bounded_for_file(path, &source, || ()).is_none(),
            "parse_bounded_for_file must refuse deep JSX in {}",
            path.display()
        );
        let module = crate::parse_source_to_module(FileId(0), path, &source, 0, false);
        assert!(
            module.exports.is_empty(),
            "parse_source_to_module must not overflow or extract hidden JSX in {}",
            path.display()
        );
    }
}
