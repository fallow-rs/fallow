//! Input for the MDX and Vue parsers and the duplication tokenizer.

use std::path::Path;

use fallow_types::discover::MarkdownDialect;

use crate::mdx::CodeFence;
use crate::template_expression_scan::{
    TemplateScanMode, guarded_import_locals, scan_template_usage, skip_inline_code_span,
};

/// Only the parser sees the host extension. The caller keeps the original
/// path, source and content hash. Vue markup can credit imports from a script.
pub fn with_markdown_source<T>(
    path: &Path,
    source: &str,
    dialect: Option<MarkdownDialect>,
    parse: impl FnOnce(&Path, &str, Option<&str>) -> T,
) -> T {
    match dialect {
        None => parse(path, source, None),
        Some(MarkdownDialect::Mdx) => {
            let body = mask_examples(source, MarkdownDialect::Mdx);
            parse(&path.with_extension("mdx"), &body, None)
        }
        Some(MarkdownDialect::VueScriptBlocks) => {
            let (scripts, markup) = vue_scripts(source);
            parse(&path.with_extension("vue"), &scripts, Some(&markup))
        }
    }
}

/// Keep each script at its original byte offset. Find tags outside examples,
/// then copy the original script so JavaScript template literals stay intact.
fn vue_scripts(source: &str) -> (String, String) {
    let visible = mask_examples(source, MarkdownDialect::VueScriptBlocks);
    let mut scripts = String::with_capacity(source.len());
    let mut markup = String::with_capacity(source.len());
    let mut start = 0;
    for block in crate::sfc::component_script_blocks(&visible) {
        mask(&mut scripts, &visible[start..block.span.start]);
        markup.push_str(&visible[start..block.span.start]);
        markup.push('\n');
        start = block.span.end;
        scripts.push_str(&source[block.span]);
    }
    mask(&mut scripts, &visible[start..]);
    markup.push_str(&visible[start..]);
    (scripts, markup)
}

/// A fence can contain a partial tag or statement. Hide examples before
/// the host parser scans the page.
fn mask_examples(source: &str, dialect: MarkdownDialect) -> String {
    let mut fence: Option<CodeFence> = None;
    let mut visible = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim();
        if let Some(open) = fence {
            if open.is_closing_line(trimmed) {
                fence = None;
            }
        } else {
            // A backtick fence cannot have a backtick in its info string.
            let inline =
                trimmed.starts_with("```") && trimmed.trim_start_matches('`').contains('`');
            if !inline {
                fence = CodeFence::opening(trimmed);
            }
            if fence.is_none() {
                if inline || dialect == MarkdownDialect::VueScriptBlocks {
                    mask_inline_examples(&mut visible, line);
                } else {
                    visible.push_str(line);
                }
                continue;
            }
        }
        mask(&mut visible, line);
    }
    visible
}

fn mask_inline_examples(output: &mut String, mut text: &str) {
    while let Some(open) = text.find('`') {
        let end = skip_inline_code_span(text.as_bytes(), open);
        output.push_str(&text[..open]);
        mask(output, &text[open..end]);
        text = &text[end..];
    }
    output.push_str(text);
}

pub fn credit_markup(module: &mut crate::ModuleInfo, markup: &str) {
    let locals = guarded_import_locals(&module.imports);
    let mut accesses = Vec::new();
    let mut whole = Vec::new();
    for line in markup.lines() {
        scan_template_usage(
            line,
            &locals,
            TemplateScanMode::MdxProse,
            &mut accesses,
            &mut whole,
        );
    }
    crate::visitor::extend_member_accesses(module, accesses);
    crate::visitor::extend_whole_object_uses(module, whole);
}

fn mask(output: &mut String, text: &str) {
    output.extend(text.bytes().map(|b| match b {
        b'\n' | b'\r' => char::from(b),
        _ => ' ',
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_code_does_not_hide_a_script() {
        for example in [
            "Use the `<script setup>` tag.",
            "```npm run docs``` starts it.",
        ] {
            let source = format!("{example}\n<script setup>import './real'</script>");
            assert_eq!(
                vue_scripts(&source).0.trim(),
                "<script setup>import './real'</script>"
            );
        }
    }

    #[test]
    fn vue_scripts_preserve_byte_offsets_and_ignore_incomplete_fenced_tags() {
        let source = "Résumé\r\n~~~~vue\r\n<script setup>\r\n~~~\r\nimport './hidden'\r\n~~~~\r\n\
                      <!-- <script>import './comment'</script> -->\r\n\
                      <script>import './plain'</script>\r\n\
                      <script setup>import './setup'</script>\r\n\
                      ```vue\r\n<script>import './example'</script>";
        let (body, _) = vue_scripts(source);
        assert_eq!(body.len(), source.len());
        assert_eq!(body.lines().count(), source.lines().count());
        for import in ["./plain", "./setup"] {
            let offset = source.find(import).unwrap();
            assert_eq!(body.find(import), Some(offset));
        }
        assert!(!body.contains("./hidden"));
        assert!(!body.contains("./comment"));
        assert!(!body.contains("./example"));
    }
}
