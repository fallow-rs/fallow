//! Angular template pipe expression splitting and nested pipe extraction.

use crate::template_usage::TemplateSnippetKind;

use super::angular::{AngularTemplateRefs, collect_snippet_refs};

const MAX_PIPE_EXPRESSION_DEPTH: usize = 32;

/// Collect unresolved identifier references from an Angular template
/// expression, handling top-level and nested pipe expressions.
pub(super) fn collect_expression_refs(
    expr: &str,
    locals: &[String],
    refs: &mut AngularTemplateRefs,
) {
    collect_expression_refs_depth(expr, locals, refs, 0);
}

fn collect_expression_refs_depth(
    expr: &str,
    locals: &[String],
    refs: &mut AngularTemplateRefs,
    depth: usize,
) {
    let expr = expr.trim();
    if expr.is_empty() {
        return;
    }
    if depth >= MAX_PIPE_EXPRESSION_DEPTH || !expr.as_bytes().contains(&b'|') {
        collect_snippet_refs(expr, TemplateSnippetKind::Expression, locals, refs);
        return;
    }

    let (main_expr, pipe_segments) = split_pipe_segments(expr);
    if !pipe_segments.is_empty() {
        collect_expression_refs_depth(main_expr, locals, refs, depth + 1);
        for segment in pipe_segments {
            let mut parts = split_pipe_arguments(segment).into_iter();
            let pipe_name = parts.next().unwrap_or("").trim();
            if !pipe_name.is_empty() {
                refs.identifiers.insert(pipe_name.to_string());
            }
            for argument in parts {
                collect_expression_refs_depth(argument, locals, refs, depth + 1);
            }
        }
        return;
    }

    if let Some(rewritten) = extract_nested_pipe_groups(expr, locals, refs, depth) {
        collect_snippet_refs(&rewritten, TemplateSnippetKind::Expression, locals, refs);
    } else {
        collect_snippet_refs(expr, TemplateSnippetKind::Expression, locals, refs);
    }
}

/// Extract Angular pipes nested inside `(...)` or `[...]` groups and replace
/// each matched group with `(0)` or `[0]`. Without this rewrite, Oxc rejects
/// pipe argument colons such as `(value | date: format()) ?? ''`.
fn extract_nested_pipe_groups(
    expr: &str,
    locals: &[String],
    refs: &mut AngularTemplateRefs,
    depth: usize,
) -> Option<String> {
    let mut valid_spans = find_nested_pipe_group_spans(expr);
    if valid_spans.is_empty() {
        return None;
    }

    // Keep only outermost non-overlapping spans; recursion handles nested groups.
    valid_spans.sort_unstable_by_key(|&(open, _, _)| open);
    let mut outermost: Vec<(usize, usize, u8)> = Vec::with_capacity(valid_spans.len());
    let mut covered_end = 0usize;
    for span in valid_spans {
        if span.0 >= covered_end {
            covered_end = span.1 + 1;
            outermost.push(span);
        }
    }

    let mut rewritten = String::with_capacity(expr.len());
    let mut cursor = 0usize;
    for (open, close, open_byte) in outermost {
        let inner = &expr[open + 1..close];
        for item in split_top_level_commas(inner) {
            collect_expression_refs_depth(item, locals, refs, depth + 1);
        }
        rewritten.push_str(&expr[cursor..open]);
        rewritten.push_str(if open_byte == b'[' { "[0]" } else { "(0)" });
        cursor = close + 1;
    }
    rewritten.push_str(&expr[cursor..]);
    Some(rewritten)
}

/// Open delimiter frame tracked during the single-pass nested-pipe scan.
struct GroupFrame {
    open_idx: usize,
    open_byte: u8,
    has_valid_pipe: bool,
    has_invalid_pipe: bool,
}

/// Find `(...)` and `[...]` spans that directly contain valid Angular pipe
/// tokens at their own nesting level in a single pass.
fn find_nested_pipe_group_spans(expr: &str) -> Vec<(usize, usize, u8)> {
    let bytes = expr.as_bytes();
    let mut stack: Vec<GroupFrame> = Vec::new();
    let mut spans = Vec::new();
    let mut in_string: Option<u8> = None;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(quote) = in_string {
            i += advance_in_string(b, quote, &mut in_string);
            continue;
        }

        match b {
            b'\'' | b'"' | b'`' => in_string = Some(b),
            b'(' | b'[' | b'{' => stack.push(GroupFrame {
                open_idx: i,
                open_byte: b,
                has_valid_pipe: false,
                has_invalid_pipe: false,
            }),
            b')' | b']' | b'}' => {
                if let Some(span) = pop_matching_pipe_group(&mut stack, i, b) {
                    spans.push(span);
                }
            }
            b'|' if is_single_pipe(bytes, i) => {
                mark_pipe_on_top_group(&mut stack, &expr[i + 1..]);
            }
            _ => {}
        }
        i += 1;
    }

    spans
}

fn advance_in_string(b: u8, quote: u8, in_string: &mut Option<u8>) -> usize {
    if b == b'\\' {
        return 2;
    }
    if b == quote {
        *in_string = None;
    }
    1
}

fn is_single_pipe(bytes: &[u8], i: usize) -> bool {
    let prev_is_pipe = i > 0 && bytes[i - 1] == b'|';
    let next_is_pipe = i + 1 < bytes.len() && bytes[i + 1] == b'|';
    !prev_is_pipe && !next_is_pipe
}

fn pop_matching_pipe_group(
    stack: &mut Vec<GroupFrame>,
    close_idx: usize,
    close_byte: u8,
) -> Option<(usize, usize, u8)> {
    let top = stack.last()?;
    if !matches!(
        (top.open_byte, close_byte),
        (b'(', b')') | (b'[', b']') | (b'{', b'}')
    ) {
        return None;
    }
    let frame = stack.pop()?;
    (frame.has_valid_pipe && !frame.has_invalid_pipe && matches!(frame.open_byte, b'(' | b'['))
        .then_some((frame.open_idx, close_idx, frame.open_byte))
}

fn mark_pipe_on_top_group(stack: &mut [GroupFrame], after_pipe: &str) {
    let Some(top) = stack.last_mut() else {
        return;
    };
    if !matches!(top.open_byte, b'(' | b'[') {
        return;
    }
    if looks_like_pipe_token_at(after_pipe) {
        top.has_valid_pipe = true;
    } else {
        top.has_invalid_pipe = true;
    }
}

/// Check that the text immediately after `|` starts with a pipe identifier
/// followed by `:`, a single `|`, `,`, `)`, `]`, or end-of-slice. This
/// distinguishes Angular pipes from JavaScript bitwise OR expressions such as
/// `a | b.c` or `a | fn()`.
fn looks_like_pipe_token_at(after_pipe: &str) -> bool {
    let trimmed = after_pipe.trim_start();
    let bytes = trimmed.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_' || first == b'$') {
        return false;
    }
    let ident_end = bytes
        .iter()
        .position(|&b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b'$'))
        .unwrap_or(bytes.len());
    let rest = trimmed[ident_end..].trim_start();
    rest.is_empty()
        || matches!(rest.as_bytes().first(), Some(b':' | b',' | b')' | b']'))
        || (rest.starts_with('|') && !rest.starts_with("||"))
}

/// Split an expression list inside `(...)` or `[...]` on top-level commas so
/// each call argument or array element is processed separately.
fn split_top_level_commas(expr: &str) -> Vec<&str> {
    let bytes = expr.as_bytes();
    let mut parts = Vec::new();
    let mut part_start = 0usize;
    let mut depth = 0u32;
    let mut in_string: Option<u8> = None;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(quote) = in_string {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == quote {
                in_string = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' | b'`' => in_string = Some(b),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                parts.push(&expr[part_start..i]);
                part_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(&expr[part_start..]);
    parts
}

/// Split one pipe segment (`slice: start : end`) into the pipe name followed
/// by its arguments. A `:` that closes a top-level ternary (`a ? b : c`) is
/// part of the argument, not a separator.
pub(super) fn split_pipe_arguments(segment: &str) -> Vec<&str> {
    let bytes = segment.as_bytes();
    let mut parts = Vec::new();
    let mut part_start = 0;
    let mut depth = 0u32;
    let mut open_ternaries = 0u32;
    let mut in_string: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(quote) = in_string {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == quote {
                in_string = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' | b'`' => in_string = Some(b),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            // `?.` and `??` are not ternaries.
            b'?' if matches!(bytes.get(i + 1), Some(b'.' | b'?')) => i += 1,
            b'?' if depth == 0 => open_ternaries += 1,
            b':' if depth == 0 && open_ternaries > 0 => open_ternaries -= 1,
            b':' if depth == 0 => {
                parts.push(&segment[part_start..i]);
                part_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(&segment[part_start..]);
    parts
}

/// Split an Angular expression on top-level pipe operators (`|`). Returns the
/// main expression and each pipe segment (`date:'short'`) with its arguments.
/// Correctly distinguishes pipes from logical OR (`||`).
pub(super) fn split_pipe_segments(expr: &str) -> (&str, Vec<&str>) {
    let bytes = expr.as_bytes();
    let mut pipe_positions = Vec::new();
    let mut i = 0;
    let mut depth = 0u32;
    let mut in_string: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];

        if let Some(quote) = in_string {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == quote {
                in_string = None;
            }
            i += 1;
            continue;
        }

        match b {
            b'\'' | b'"' | b'`' => in_string = Some(b),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'|' if depth == 0 => {
                let prev_is_pipe = i > 0 && bytes[i - 1] == b'|';
                let next_is_pipe = i + 1 < bytes.len() && bytes[i + 1] == b'|';
                if !prev_is_pipe && !next_is_pipe {
                    pipe_positions.push(i);
                }
            }
            _ => {}
        }
        i += 1;
    }

    if pipe_positions.is_empty() {
        return (expr, Vec::new());
    }

    let main_expr = expr[..pipe_positions[0]].trim();
    let mut segments = Vec::new();
    for (j, &pos) in pipe_positions.iter().enumerate() {
        let end = pipe_positions.get(j + 1).copied().unwrap_or(expr.len());
        let pipe_part = expr[pos + 1..end].trim();
        if !pipe_part.is_empty() {
            segments.push(pipe_part);
        }
    }

    (main_expr, segments)
}

#[cfg(test)]
mod tests {
    use super::super::angular::collect_angular_template_refs;

    #[test]
    fn parenthesized_pipe_arguments_are_credited() {
        let refs = collect_angular_template_refs(
            r#"<div [title]="(`${item.key}-${formatDay(day)}` | date: defaultDateFormat()) ?? fallback()"></div>"#,
        );
        for name in [
            "item",
            "formatDay",
            "day",
            "date",
            "defaultDateFormat",
            "fallback",
        ] {
            assert!(
                refs.contains(name),
                "{name} missing: {:?}",
                refs.identifiers
            );
        }
    }

    #[test]
    fn nested_pipes_in_pipe_arguments_and_conditionals_are_credited() {
        let refs = collect_angular_template_refs(
            "<p>{{ cond ? (a | date: fmtA()) : (b | slice: (start | clamp: minVal()) : end) }}</p>",
        );
        for name in [
            "cond", "a", "date", "fmtA", "b", "slice", "start", "clamp", "minVal", "end",
        ] {
            assert!(
                refs.contains(name),
                "{name} missing: {:?}",
                refs.identifiers
            );
        }
    }

    #[test]
    fn comma_separated_pipes_in_calls_and_arrays_credit_all_arguments() {
        let refs = collect_angular_template_refs(
            r#"<p>{{ render(value | async, fallback()) }}</p><div [items]="[first | pipeA, second()]"></div>"#,
        );
        for name in [
            "render", "value", "async", "fallback", "first", "pipeA", "second",
        ] {
            assert!(
                refs.contains(name),
                "{name} missing: {:?}",
                refs.identifiers
            );
        }
        assert!(
            !refs.identifiers.iter().any(|id| id.contains(',')),
            "comma leaked into identifier: {:?}",
            refs.identifiers
        );
    }

    #[test]
    fn bitwise_or_member_access_inside_parens_is_preserved() {
        let refs = collect_angular_template_refs("<p>{{ fn(flags.read | mask.write) }}</p>");
        for name in ["fn", "flags", "mask"] {
            assert!(
                refs.contains(name),
                "{name} missing: {:?}",
                refs.identifiers
            );
        }
        assert!(
            refs.member_accesses
                .iter()
                .any(|a| a.object == "mask" && a.member == "write"),
            "mask.write missing: {:?}",
            refs.member_accesses
        );
    }

    #[test]
    fn deeply_nested_pipes_do_not_overflow_or_drop_inner_refs() {
        let mut expr = "seed".to_string();
        for _ in 0..48 {
            expr = format!("({expr} | p)");
        }
        let template = format!("<p>{{{{ {expr} }}}}</p>");
        let refs = collect_angular_template_refs(&template);
        assert!(refs.contains("p"), "{:?}", refs.identifiers);
    }
}
