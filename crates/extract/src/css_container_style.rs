//! Custom property read extraction for CSS `@container` style queries.
//!
//! Container style queries (`@container style(--brand: red)`,
//! `@container card style(--brand)`, range comparisons, and boolean
//! combinators) read the computed value of the queried custom property without
//! a `var()` call.

use lightningcss::properties::custom::{CustomPropertyName, Token, TokenOrValue};
use lightningcss::properties::{Property, PropertyId};
use lightningcss::rules::container::{ContainerCondition, StyleQuery};
use rustc_hash::FxHashSet;

/// Collect custom properties queried by an `@container` condition into
/// `referenced` and located `(name, line)` reads into `located`.
///
/// `ValueCollector` handles `var()` references on the value side of
/// declarations and inside fallback token lists.
pub fn collect_container_condition_custom_properties(
    condition: &ContainerCondition<'_>,
    line: u32,
    referenced: &mut FxHashSet<String>,
    located: &mut FxHashSet<(String, u32)>,
) {
    match condition {
        ContainerCondition::Style(query) => {
            collect_style_query_custom_properties(query, line, referenced, located);
        }
        ContainerCondition::Not(inner) => {
            collect_container_condition_custom_properties(inner, line, referenced, located);
        }
        ContainerCondition::Operation { conditions, .. } => {
            for inner in conditions {
                collect_container_condition_custom_properties(inner, line, referenced, located);
            }
        }
        ContainerCondition::Unknown(tokens) => {
            collect_unknown_container_style_properties(&tokens.0, line, referenced, located);
        }
        ContainerCondition::Feature(_) | ContainerCondition::ScrollState(_) => {}
    }
}

fn record_read(
    name: &str,
    line: u32,
    referenced: &mut FxHashSet<String>,
    located: &mut FxHashSet<(String, u32)>,
) {
    if name.len() <= 2 {
        return;
    }
    let owned = name.to_owned();
    referenced.insert(owned.clone());
    located.insert((owned, line));
}

fn collect_style_query_custom_properties(
    query: &StyleQuery<'_>,
    line: u32,
    referenced: &mut FxHashSet<String>,
    located: &mut FxHashSet<(String, u32)>,
) {
    match query {
        StyleQuery::Declaration(Property::Custom(custom)) => {
            if let CustomPropertyName::Custom(name) = &custom.name {
                record_read(name.0.as_ref(), line, referenced, located);
            }
        }
        StyleQuery::Property(PropertyId::Custom(CustomPropertyName::Custom(name))) => {
            record_read(name.0.as_ref(), line, referenced, located);
        }
        StyleQuery::Not(inner) => {
            collect_style_query_custom_properties(inner, line, referenced, located);
        }
        StyleQuery::Operation { conditions, .. } => {
            for inner in conditions {
                collect_style_query_custom_properties(inner, line, referenced, located);
            }
        }
        StyleQuery::Declaration(_) | StyleQuery::Property(_) => {}
    }
}

/// Inspect a fallback `ContainerCondition::Unknown` token list for `style(...)`
/// functions (ASCII case-insensitive), such as CSS Conditional 5 range queries
/// (`style(--width > 10px)`) or `style(...)` combined with an unsupported query
/// feature.
fn collect_unknown_container_style_properties(
    tokens: &[TokenOrValue<'_>],
    line: u32,
    referenced: &mut FxHashSet<String>,
    located: &mut FxHashSet<(String, u32)>,
) {
    for token in tokens {
        if let TokenOrValue::Function(function) = token
            && function.name.0.eq_ignore_ascii_case("style")
        {
            collect_style_query_token_slice(&function.arguments.0, line, referenced, located);
        }
    }
}

fn collect_style_query_token_slice(
    tokens: &[TokenOrValue<'_>],
    line: u32,
    referenced: &mut FxHashSet<String>,
    located: &mut FxHashSet<(String, u32)>,
) {
    if let Some(colon_idx) = find_top_level_colon(tokens) {
        let mut lhs = tokens[..colon_idx].iter().filter(|token| {
            !matches!(
                token,
                TokenOrValue::Token(Token::WhiteSpace(_) | Token::Comment(_))
            )
        });
        if let Some(first) = lhs.next()
            && lhs.next().is_none()
            && let Some(name) = dashed_ident_name(first)
        {
            record_read(name, line, referenced, located);
        }
        return;
    }

    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            TokenOrValue::Token(Token::ParenthesisBlock) => {
                let close = find_matching_delimiter(tokens, i);
                collect_style_query_token_slice(&tokens[i + 1..close], line, referenced, located);
                i = close.saturating_add(1);
            }
            TokenOrValue::Token(Token::SquareBracketBlock | Token::CurlyBracketBlock) => {
                i = find_matching_delimiter(tokens, i).saturating_add(1);
            }
            token => {
                if let Some(name) = dashed_ident_name(token) {
                    record_read(name, line, referenced, located);
                }
                i += 1;
            }
        }
    }
}

fn find_top_level_colon(tokens: &[TokenOrValue<'_>]) -> Option<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            TokenOrValue::Token(
                Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock,
            ) => depth += 1,
            TokenOrValue::Token(
                Token::CloseParenthesis | Token::CloseSquareBracket | Token::CloseCurlyBracket,
            ) => depth = depth.saturating_sub(1),
            TokenOrValue::Token(Token::Colon) if depth == 0 => return Some(index),
            _ => {}
        }
    }
    None
}

fn find_matching_delimiter(tokens: &[TokenOrValue<'_>], open_idx: usize) -> usize {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open_idx) {
        match token {
            TokenOrValue::Token(
                Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock,
            ) => depth += 1,
            TokenOrValue::Token(
                Token::CloseParenthesis | Token::CloseSquareBracket | Token::CloseCurlyBracket,
            ) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

fn dashed_ident_name<'a>(token: &'a TokenOrValue<'a>) -> Option<&'a str> {
    match token {
        TokenOrValue::DashedIdent(ident) => Some(ident.0.as_ref()),
        TokenOrValue::Token(Token::Ident(ident)) if ident.starts_with("--") => Some(ident.as_ref()),
        _ => None,
    }
}

#[cfg(all(test, not(miri)))]
mod tests {
    use crate::css_metrics::compute_css_analytics;

    #[test]
    fn container_style_query_counts_as_custom_property_read() {
        let a = compute_css_analytics(
            ":root {\n\
               --brand: red; --flag: 1; --neg: 1; --inner-neg: 1; --and-a: 1; --and-b: 2;\n\
               --or-a: 1; --or-b: 2; --with-var: 1; --fallback: 2; --default: 3; --color-ref: red;\n\
               --upper: 1; --Case: 1; --case: 1; --nested: 1; --range: 10px; --mid: 15px;\n\
               --cmp: 1; --cmp-rhs: 2; --unknown-upper: 1; --mixed: 1; --unused: 0;\n\
               --literal-val: 0; --literal-val2: 0; --anchor-val: 0; --cname: 0; --other-fn: 0;\n\
             }\n\
             @container style(--brand: --literal-val) { a { color: blue; } }\n\
             @container card style(--flag) { a { color: blue; } }\n\
             @container not style(--neg: 1) { a { color: blue; } }\n\
             @container style(not (--inner-neg: 1)) { a { color: blue; } }\n\
             @container style((--and-a: 1) and (--and-b: 2)) { a { color: blue; } }\n\
             @container style(--or-a: 1) or style(--or-b: 2) { a { color: blue; } }\n\
             @container style(--with-var: var(--fallback, var(--default))) { a { color: blue; } }\n\
             @container style(color: var(--color-ref)) { a { color: blue; } }\n\
             @CONTAINER STYLE(--upper: 1) and STYLE(--Case: 1) { a { color: blue; } }\n\
             .wrap { @container style(--nested: 1) { color: blue; } }\n\
             @container style(--range > 10px) { a { color: blue; } }\n\
             @container style(10px < --mid < 20px) { a { color: blue; } }\n\
             @container style(--cmp >= var(--cmp-rhs)) { a { color: blue; } }\n\
             @container STYLE(--unknown-upper > 1px) { a { color: blue; } }\n\
             @container style(--mixed: --literal-val2) and style(anchor-name: --anchor-val) and anchored(fallback: flip-block) { a { color: blue; } }\n\
             @container --cname (width > 100px) { a { color: blue; } }\n\
             @container unknown-fn(--other-fn) { a { color: blue; } }\n",
        )
        .expect("standard CSS parses");

        let expected_referenced: Vec<String> = [
            "--Case",
            "--and-a",
            "--and-b",
            "--brand",
            "--cmp",
            "--cmp-rhs",
            "--color-ref",
            "--default",
            "--fallback",
            "--flag",
            "--inner-neg",
            "--mid",
            "--mixed",
            "--neg",
            "--nested",
            "--or-a",
            "--or-b",
            "--range",
            "--unknown-upper",
            "--upper",
            "--with-var",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(a.referenced_custom_properties, expected_referenced);
        assert!(
            a.container_style_property_reads
                .contains(&("--brand".to_string(), 8)),
            "reads: {:?}",
            a.container_style_property_reads
        );
    }

    #[test]
    fn var_fallback_credits_nested_var_without_inflating_unique_colors() {
        let a = compute_css_analytics(
            ":root { --a: red; --b: blue; }\n\
             .x { color: var(--a, #123456); background: var(--a, var(--b)); }\n",
        )
        .expect("standard CSS parses");
        assert_eq!(
            a.referenced_custom_properties,
            vec!["--a".to_string(), "--b".to_string()]
        );
        assert!(
            a.colors.is_empty(),
            "fallback color inside var() must not inflate unique_colors: {:?}",
            a.colors
        );
    }
}
