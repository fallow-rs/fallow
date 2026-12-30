//! Literal property reads outside the CSS value visitor.

use cssparser::{ParseError, Parser, ParserInput, Token};
use rustc_hash::FxHashSet;

/// Find literal reads before Sass, Less, or PostCSS removes a variable,
/// style query, or utility directive. The caller blanks line comments and
/// passes only stylesheet text.
#[must_use]
pub fn preprocessor_custom_property_reads(source: &str) -> Vec<String> {
    crate::parse_style_bounded(source, || {
        let mut reads = FxHashSet::default();
        collect(source, &mut reads);
        let mut values: Vec<String> = reads.into_iter().collect();
        values.sort_unstable();
        values
    })
    .unwrap_or_default()
}

/// Ordinary values and their fallbacks go through the value visitor. Style
/// queries, supports conditions and Tailwind utility arguments need tokens.
pub fn collect_conditions(source: &str, reads: &mut FxHashSet<String>) {
    if has_condition_property_syntax(source) {
        collect(source, reads);
    }
}

/// Whether `source` contains condition or `@apply` syntax that can carry custom
/// property reads missed by the regular value visitor.
#[must_use]
pub fn has_condition_property_syntax(source: &str) -> bool {
    static CONDITIONS: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| crate::static_regex(r"(?i-u:style\(|@supports|@apply)"));
    source.contains("--") && CONDITIONS.is_match(source)
}

fn collect(source: &str, reads: &mut FxHashSet<String>) {
    let mut input = ParserInput::new(source);
    let mut parser = Parser::new(&mut input);
    walk(&mut parser, Context::Other, reads);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    Other,
    Variable,
    Style,
    Utility,
}

fn walk(parser: &mut Parser<'_, '_>, context: Context, reads: &mut FxHashSet<String>) {
    let mut argument = context != Context::Other;
    let mut apply = false;
    while let Ok(token) = parser.next() {
        let nested = match token {
            Token::AtKeyword(name) => {
                apply = name.eq_ignore_ascii_case("apply");
                continue;
            }
            Token::Semicolon => {
                apply = false;
                continue;
            }
            Token::Function(name) if name.eq_ignore_ascii_case("var") => Context::Variable,
            Token::Function(name) if name.eq_ignore_ascii_case("style") => Context::Style,
            Token::Function(name) if apply && name.ends_with('-') => Context::Utility,
            Token::ParenthesisBlock if context == Context::Style => Context::Style,
            Token::Function(_)
            | Token::ParenthesisBlock
            | Token::CurlyBracketBlock
            | Token::SquareBracketBlock => Context::Other,
            _ => {
                if argument
                    && let Token::Ident(name) = token
                    && name.starts_with("--")
                {
                    reads.insert(name.to_string());
                }
                // A Tailwind type hint can precede the name, as in text-(length:--size).
                argument = context == Context::Utility && matches!(token, Token::Colon);
                continue;
            }
        };
        argument = false;
        let _ = parser.parse_nested_block(|inner| -> Result<(), ParseError<'_, ()>> {
            walk(inner, nested, reads);
            Ok(())
        });
    }
}
