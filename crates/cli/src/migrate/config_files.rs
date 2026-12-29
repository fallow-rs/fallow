//! Config files in the order that each tool checks them.

use std::path::Path;

use serde_json::{Map, Value};

use super::{
    MigrationWarning, detected_file_readable, load_json_or_jsonc, migrate_jscpd_with_patterns,
    migrate_knip, migrate_stylelint, read_config_text, source_path, v4::config::V3TestPatterns,
};

type JsonMap = Map<String, Value>;

pub(super) struct ConfigTool {
    pub(super) source: &'static str,
    files: &'static [&'static str],
    unsupported: &'static [(&'static str, &'static str)],
    convert_to: &'static str,
    load: fn(Option<&Path>, &Path) -> Result<Value, String>,
    pub(super) migrate: fn(&Path, &Value, &mut JsonMap, &mut Vec<MigrationWarning>),
}

pub(super) const TOOLS: &[ConfigTool] = &[
    ConfigTool {
        source: "knip",
        files: &[
            "knip.json",
            "knip.jsonc",
            ".knip.json",
            ".knip.jsonc",
            "knip.ts",
            "knip.js",
            "knip.config.ts",
            "knip.config.js",
        ],
        unsupported: &[("ts", "TypeScript"), ("js", "JavaScript")],
        convert_to: "knip.json",
        load: load_json_or_jsonc,
        migrate: |_, value, config, warnings| migrate_knip(value, config, warnings),
    },
    ConfigTool {
        source: "jscpd",
        files: &[".jscpd.json"],
        unsupported: &[],
        convert_to: ".jscpd.json",
        load: load_json_or_jsonc,
        migrate: |root, value, config, warnings| {
            migrate_jscpd_with_patterns(value, config, warnings, V3TestPatterns::matching_in(root));
        },
    },
    ConfigTool {
        source: "stylelint",
        files: &[
            ".stylelintrc",
            ".stylelintrc.json",
            ".stylelintrc.jsonc",
            ".stylelintrc.yaml",
            ".stylelintrc.yml",
            ".stylelintrc.js",
            ".stylelintrc.ts",
            ".stylelintrc.cjs",
            ".stylelintrc.mjs",
            ".stylelintrc.mts",
            ".stylelintrc.cts",
            "stylelint.config.js",
            "stylelint.config.ts",
            "stylelint.config.cjs",
            "stylelint.config.mjs",
            "stylelint.config.mts",
            "stylelint.config.cts",
        ],
        unsupported: &[
            ("ts", "TypeScript"),
            ("mts", "TypeScript"),
            ("cts", "TypeScript"),
            ("yaml", "YAML"),
            ("yml", "YAML"),
        ],
        convert_to: ".stylelintrc.json",
        load: load_stylelint_config,
        migrate: |_, value, config, warnings| migrate_stylelint(value, config, warnings),
    },
];

impl ConfigTool {
    pub(super) fn read(&self, root: Option<&Path>, path: &Path) -> Result<Value, String> {
        if let Some(ext) = path.extension()
            && let Some((_, format)) = self.unsupported.iter().find(|(known, _)| ext == *known)
        {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            return Err(format!(
                "{format} config files ({name}) cannot be parsed. Convert to {} first, then run migrate again.",
                self.convert_to
            ));
        }
        let value = (self.load)(root, path)?;
        if !value.is_object() {
            return Err(format!(
                "failed to parse {}: expected a config object",
                source_path(root, path).display()
            ));
        }
        Ok(value)
    }

    /// Keep the first readable file. Report each failed attempt before it.
    pub(super) fn migrate_first_file(
        &self,
        root: &Path,
        config: &mut JsonMap,
        warnings: &mut Vec<MigrationWarning>,
        sources: &mut Vec<String>,
    ) -> bool {
        for &name in self.files {
            let path = root.join(name);
            if !detected_file_readable(root, &path, self.source, warnings) {
                continue;
            }
            match self.read(Some(root), &path) {
                Ok(value) => {
                    (self.migrate)(root, &value, config, warnings);
                    sources.push(name.to_owned());
                    return true;
                }
                Err(message) => warnings.push(skipped_file(self.source, name, message)),
            }
        }
        false
    }
}

pub(super) fn skipped_file(source: &'static str, name: &str, message: String) -> MigrationWarning {
    MigrationWarning {
        source,
        field: name.to_owned(),
        message,
        suggestion: None,
    }
}

fn load_stylelint_config(root: Option<&Path>, path: &Path) -> Result<Value, String> {
    if matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("js" | "cjs" | "mjs")
    ) {
        let content = read_config_text(root, path)?;
        let object = exported_object_text(&content).ok_or_else(|| {
            format!(
                "failed to parse {}: no object literal found in the export",
                source_path(root, path).display()
            )
        })?;
        return jsonc_parser::parse_to_serde_value(
            object,
            &jsonc_parser::ParseOptions {
                allow_loose_object_property_names: true,
                allow_single_quoted_strings: true,
                ..fallow_config::jsonc::parse_options()
            },
        )
        .map_err(|e| format!("failed to parse {}: {e}", source_path(root, path).display()));
    }
    load_json_or_jsonc(root, path).map_err(|mut error| {
        if path.file_name().is_some_and(|name| name == ".stylelintrc") {
            error.push_str(". If the file uses YAML, convert it to .stylelintrc.json first.");
        }
        error
    })
}

/// Read only the exported object. Imports and comments can also contain braces.
fn exported_object_text(source: &str) -> Option<&str> {
    let exported = after_statement(
        source,
        &[&["export", "default"], &["module", ".", "exports", "="]],
    )?;
    let (first, rest) = token(exported)?;
    let value = match first {
        "{" | "defineConfig" | "(" => exported,
        name if matches!(token(rest), None | Some((";", _))) => {
            let declarations = &source[..source.len() - exported.len()];
            after_statement(declarations, &[&["const", name, "="]])?
        }
        _ => return None,
    };
    let (first, rest) = token(value)?;
    let (object, wrapped) = match first {
        "{" => (value, false),
        "defineConfig" => (after_tokens(rest, &["("])?, true),
        "(" => (rest, true),
        _ => return None,
    };
    let mut tail = after_tokens(object, &["{"])?;
    let mut depth = 1;
    while depth > 0 {
        let (part, next) = token(tail)?;
        match part {
            "{" => depth += 1,
            "}" => depth -= 1,
            _ => {}
        }
        tail = next;
    }
    let literal = &object[..object.len() - tail.len()];
    if wrapped {
        tail = after_tokens(tail, &[")"])?;
    }
    matches!(token(tail), None | Some((";", _))).then_some(literal)
}

/// Find a top-level declaration or export outside strings and comments.
fn after_statement<'a>(mut text: &'a str, prefixes: &[&[&str]]) -> Option<&'a str> {
    let mut depth = 0_usize;
    while let Some((part, rest)) = token(text) {
        if depth == 0
            && let Some(value) = prefixes
                .iter()
                .find_map(|prefix| after_tokens(text, prefix))
        {
            return Some(value);
        }
        match part {
            "{" | "(" | "[" => depth += 1,
            "}" | ")" | "]" => depth = depth.checked_sub(1)?,
            _ => {}
        }
        text = rest;
    }
    None
}

fn after_tokens<'a>(mut text: &'a str, prefix: &[&str]) -> Option<&'a str> {
    for &expected in prefix {
        let (part, rest) = token(text)?;
        if part != expected {
            return None;
        }
        text = rest;
    }
    Some(text)
}

/// Split a script at the next word, string or punctuation mark.
fn token(mut text: &str) -> Option<(&str, &str)> {
    loop {
        text = text.trim_start();
        if let Some(comment) = text.strip_prefix("//") {
            text = comment.split_once(['\n', '\r'])?.1;
        } else if let Some(comment) = text.strip_prefix("/*") {
            text = comment.split_once("*/")?.1;
        } else {
            break;
        }
    }
    let mut chars = text.chars();
    let first = chars.next()?;
    let word = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '$');
    match first {
        '"' | '\'' => loop {
            match chars.next()? {
                '\\' => {
                    chars.next()?;
                }
                ch if ch == first => break,
                _ => {}
            }
        },
        ch if word(ch) => {
            return Some(text.split_at(text.find(|ch| !word(ch)).unwrap_or(text.len())));
        }
        '/' | '\x60' => return None,
        _ => {}
    }
    Some(text.split_at(text.len() - chars.as_str().len()))
}

#[test]
fn stylelint_names_cover_the_root_files_of_the_plugin() {
    let (patterns, _) =
        fallow_engine::plugins::registry::builtin_config_lookup("stylelint").unwrap();
    let tool = TOOLS
        .iter()
        .find(|tool| tool.source == "stylelint")
        .unwrap();
    for pattern in patterns.iter().filter(|pattern| !pattern.contains('/')) {
        for name in crate::plugin_check::expand_braces(pattern) {
            assert!(tool.files.contains(&name.as_str()), "{name}");
        }
    }
}
