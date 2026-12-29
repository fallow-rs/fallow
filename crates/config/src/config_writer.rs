use std::error::Error;
use std::fmt;
use std::io::Write;
use std::path::Path;

use jsonc_parser::cst::{CstInputValue, CstRootNode, TrailingCommaMode};
use tempfile::NamedTempFile;
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value};

use crate::IgnoreExportRule;

/// Failure while editing a fallow config file in place (`fallow fix` config
/// actions such as appending `ignoreExports` entries).
#[derive(Debug)]
pub enum ConfigWriteError {
    /// Reading or writing the config file failed.
    Io(std::io::Error),
    /// The existing JSON/JSONC config could not be parsed, so an edit cannot
    /// be applied without risking data loss.
    JsonParse(jsonc_parser::errors::ParseError),
    /// The existing TOML config could not be parsed.
    TomlParse(toml_edit::TomlError),
    /// The existing TOML config nests arrays or inline tables too deep to
    /// parse safely.
    TomlTooDeep(crate::toml_input::NestingTooDeep),
    /// The config parsed but a key has a shape the writer cannot edit (e.g.
    /// a non-object root, or `ignoreExports` that is not an array). The
    /// message describes the expected shape.
    InvalidShape(String),
}

impl fmt::Display for ConfigWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::JsonParse(e) => write!(f, "{e}"),
            Self::TomlParse(e) => write!(f, "{e}"),
            Self::TomlTooDeep(e) => write!(f, "{e}"),
            Self::InvalidShape(msg) => f.write_str(msg),
        }
    }
}

impl Error for ConfigWriteError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::JsonParse(e) => Some(e),
            Self::TomlParse(e) => Some(e),
            Self::TomlTooDeep(e) => Some(e),
            Self::InvalidShape(_) => None,
        }
    }
}

impl From<std::io::Error> for ConfigWriteError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// Result alias for config-file editing operations.
pub type ConfigWriteResult<T> = Result<T, ConfigWriteError>;

/// Atomically write content to a file via a temporary file and rename.
///
/// Resolves symlinks first and preserves the target file's existing permissions on Unix.
pub fn atomic_write(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = resolved.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = NamedTempFile::new_in(dir)?;
    tmp.write_all(content)?;
    tmp.as_file().sync_all()?;
    preserve_target_mode(tmp.path(), &resolved);
    tmp.persist(&resolved).map_err(|e| e.error)?;
    Ok(())
}

/// Copy the target file's existing permissions onto the temp file.
#[cfg(unix)]
pub fn preserve_target_mode(temp: &Path, target: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(metadata) = std::fs::metadata(target) else {
        return;
    };
    let mode = metadata.permissions().mode();
    let _ = std::fs::set_permissions(temp, std::fs::Permissions::from_mode(mode & 0o7777));
}

/// Copy the target file's existing permissions onto the temp file.
#[cfg(not(unix))]
pub fn preserve_target_mode(_temp: &Path, _target: &Path) {
    // File-mode bits are a Unix concept; Windows ACLs persist with the existing file.
}

/// Append `ignoreExports` rules to an existing fallow config file.
pub fn add_ignore_exports_rule(path: &Path, entries: &[IgnoreExportRule]) -> ConfigWriteResult<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let content = std::fs::read_to_string(path)?;
    let rendered = add_ignore_exports_rule_to_string(path, &content, entries)?;
    atomic_write(path, rendered.as_bytes())?;
    Ok(())
}

/// Append a rule-pack path to an existing fallow config file.
pub fn add_rule_pack_path(path: &Path, pack_path: &str) -> ConfigWriteResult<bool> {
    let content = std::fs::read_to_string(path)?;
    let (rendered, changed) = add_rule_pack_path_to_string(path, &content, pack_path)?;
    if changed {
        atomic_write(path, rendered.as_bytes())?;
    }
    Ok(changed)
}

/// Render the proposed content of a fallow config after appending a `rulePacks` entry.
pub fn add_rule_pack_path_to_string(
    path: &Path,
    content: &str,
    pack_path: &str,
) -> ConfigWriteResult<(String, bool)> {
    let had_bom = content.starts_with(BOM);
    let body = content.strip_prefix(BOM).unwrap_or(content);
    let (rendered, changed) = if is_json_config(path) {
        append_json_rule_pack_path(body, pack_path)?
    } else {
        append_toml_rule_pack_path(body, pack_path)?
    };
    let with_endings = preserve_line_endings(&rendered, body);
    let final_content = if had_bom {
        let mut out = String::with_capacity(with_endings.len() + BOM.len_utf8());
        out.push(BOM);
        out.push_str(&with_endings);
        out
    } else {
        with_endings
    };
    Ok((final_content, changed))
}

/// Render the proposed content of a fallow config after appending `ignoreExports` rules.
pub fn add_ignore_exports_rule_to_string(
    path: &Path,
    content: &str,
    entries: &[IgnoreExportRule],
) -> ConfigWriteResult<String> {
    render_ignore_exports_edit(path, content, entries.to_vec()).map(|(content, _)| content)
}

/// Render the config and return the names that were added for each file, in
/// input order. Names for a file that has an own rule go into that rule.
///
/// An own `ignoreExports` list replaces the list that the config inherits
/// through `extends`. When the edit adds the first own list, it writes the
/// inherited rules before the new rules. The returned rules do not include
/// the inherited rules.
pub fn render_ignore_exports_edit(
    path: &Path,
    content: &str,
    mut entries: Vec<IgnoreExportRule>,
) -> ConfigWriteResult<(String, Vec<IgnoreExportRule>)> {
    let had_bom = content.starts_with(BOM);
    let body = content.strip_prefix(BOM).unwrap_or(content);
    let config_dir = path.parent().unwrap_or_else(|| Path::new(""));
    let inherited = inherited_ignore_exports(path, body)?;
    let rendered = if is_json_config(path) {
        append_json_ignore_exports(body, &inherited, &mut entries, config_dir)?
    } else {
        append_toml_ignore_exports(body, &inherited, &mut entries, config_dir)?
    };
    if entries.is_empty() && !inherited.is_empty() {
        return Ok((content.to_owned(), entries));
    }
    let with_endings = preserve_line_endings(&rendered, body);
    let content = if had_bom {
        let mut out = String::with_capacity(with_endings.len() + BOM.len_utf8());
        out.push(BOM);
        out.push_str(&with_endings);
        out
    } else {
        with_endings
    };
    Ok((content, entries))
}

/// The `ignoreExports` rules that the config at `path` inherits and that an own
/// list would replace. Empty when the config has its own list or no `extends`.
fn inherited_ignore_exports(path: &Path, body: &str) -> ConfigWriteResult<Vec<IgnoreExportRule>> {
    let (extends, own) = if is_json_config(path) {
        let root = CstRootNode::parse(body, &crate::jsonc::parse_options())
            .map_err(ConfigWriteError::JsonParse)?;
        let has = |key: &str| {
            root.object_value()
                .is_some_and(|object| object.get(key).is_some())
        };
        (has("extends"), has("ignoreExports"))
    } else {
        let doc = parse_toml_document(body)?;
        (
            doc.contains_key("extends"),
            doc.contains_key("ignoreExports"),
        )
    };
    if !extends || own {
        return Ok(Vec::new());
    }
    crate::FallowConfig::inherited_ignore_exports(path).map_err(|reason| {
        ConfigWriteError::InvalidShape(format!(
            "cannot copy the ignoreExports rules that this config inherits through extends ({reason}). Add ignoreExports to this config by hand"
        ))
    })
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "lib.rs glob re-exports this module, so `pub` would leak the item into the public API; config_value_writer shares it"
)]
pub(crate) const BOM: char = '\u{FEFF}';

fn is_json_config(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("json" | "jsonc")
    )
}

/// A rule of the config with its position in the `ignoreExports` list.
type OwnRule = (usize, IgnoreExportRule);

/// Reduce `entries` to the names that no rule for the same file has yet, with
/// at most one entry for each file. Returns, for each entry that stays, the
/// position of the own rule that gets the names. `None` means a new rule.
///
/// An inherited rule stays as it is, and the missing names go to a new rule.
fn retain_missing_names(
    entries: &mut Vec<IgnoreExportRule>,
    inherited: &[IgnoreExportRule],
    own: &[OwnRule],
    config_dir: &Path,
) -> Vec<Option<usize>> {
    let mut missing: Vec<IgnoreExportRule> = Vec::with_capacity(entries.len());
    for entry in entries.drain(..) {
        let covered: Vec<&str> = own
            .iter()
            .map(|(_, rule)| rule)
            .chain(inherited)
            .filter(|rule| is_same_file(&rule.file, &entry.file, config_dir))
            .flat_map(|rule| rule.exports.iter().map(String::as_str))
            .collect();
        if covered.contains(&"*") {
            continue;
        }
        let position = missing.iter().position(|rule| rule.file == entry.file);
        let mut names = position.map_or_else(Vec::new, |index| missing[index].exports.clone());
        for name in entry.exports {
            if !covered.contains(&name.as_str()) && !names.contains(&name) {
                names.push(name);
            }
        }
        match position {
            Some(index) => missing[index].exports = names,
            None if names.is_empty() => {}
            None => missing.push(IgnoreExportRule {
                file: entry.file,
                exports: names,
            }),
        }
    }
    *entries = missing;
    entries
        .iter()
        .map(|entry| {
            own.iter()
                .find(|(_, rule)| is_same_file(&rule.file, &entry.file, config_dir))
                .map(|(index, _)| *index)
        })
        .collect()
}

fn append_json_ignore_exports(
    content: &str,
    inherited: &[IgnoreExportRule],
    entries: &mut Vec<IgnoreExportRule>,
    config_dir: &Path,
) -> ConfigWriteResult<String> {
    let root = CstRootNode::parse(content, &crate::jsonc::parse_options())
        .map_err(ConfigWriteError::JsonParse)?;
    let object = root.object_value_or_create().ok_or_else(|| {
        ConfigWriteError::InvalidShape("fallow config root must be an object".into())
    })?;
    let array = object
        .array_value_or_create("ignoreExports")
        .ok_or_else(|| {
            ConfigWriteError::InvalidShape("ignoreExports must be an array in fallow config".into())
        })?;
    let inherit_trailing_commas = array.elements().is_empty() && object.uses_trailing_commas();

    let elements = array.elements();
    let own: Vec<OwnRule> = elements
        .iter()
        .enumerate()
        .filter_map(|(index, element)| {
            let rule = serde_json::from_value(element.to_serde_value()?).ok()?;
            Some((index, rule))
        })
        .collect();
    let targets = retain_missing_names(entries, inherited, &own, config_dir);
    let mut new_rules: Vec<&IgnoreExportRule> = inherited.iter().collect();
    for (entry, target) in entries.iter().zip(targets) {
        let exports = target
            .and_then(|index| elements[index].as_object())
            .and_then(|rule| rule.array_value("exports"));
        let Some(exports) = exports else {
            new_rules.push(entry);
            continue;
        };
        for name in &entry.exports {
            exports.append(CstInputValue::String(name.clone()));
        }
    }
    for entry in new_rules {
        array.append(CstInputValue::Object(vec![
            ("file".to_owned(), CstInputValue::String(entry.file.clone())),
            (
                "exports".to_owned(),
                CstInputValue::Array(
                    entry
                        .exports
                        .iter()
                        .cloned()
                        .map(CstInputValue::String)
                        .collect(),
                ),
            ),
        ]));
    }
    if inherit_trailing_commas {
        array.set_trailing_commas(TrailingCommaMode::IfMultiline);
    }
    Ok(root.to_string())
}

fn append_json_rule_pack_path(content: &str, pack_path: &str) -> ConfigWriteResult<(String, bool)> {
    let root = CstRootNode::parse(content, &crate::jsonc::parse_options())
        .map_err(ConfigWriteError::JsonParse)?;
    let object = root.object_value_or_create().ok_or_else(|| {
        ConfigWriteError::InvalidShape("fallow config root must be an object".into())
    })?;
    let array = object.array_value_or_create("rulePacks").ok_or_else(|| {
        ConfigWriteError::InvalidShape("rulePacks must be an array in fallow config".into())
    })?;
    let inherit_trailing_commas = array.elements().is_empty() && object.uses_trailing_commas();

    for element in array.elements() {
        if element
            .to_serde_value()
            .and_then(|value| value.as_str().map(|existing| existing == pack_path))
            == Some(true)
        {
            return Ok((root.to_string(), false));
        }
    }

    array.append(CstInputValue::String(pack_path.to_owned()));
    if inherit_trailing_commas {
        array.set_trailing_commas(TrailingCommaMode::IfMultiline);
    }
    Ok((root.to_string(), true))
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "lib.rs glob re-exports this module, so `pub` would leak the item into the public API; config_value_writer shares it"
)]
pub(crate) fn parse_toml_document(content: &str) -> ConfigWriteResult<DocumentMut> {
    crate::toml_input::check_nesting(content).map_err(ConfigWriteError::TomlTooDeep)?;
    content
        .parse::<DocumentMut>()
        .map_err(ConfigWriteError::TomlParse)
}

fn append_toml_ignore_exports(
    content: &str,
    inherited: &[IgnoreExportRule],
    entries: &mut Vec<IgnoreExportRule>,
    config_dir: &Path,
) -> ConfigWriteResult<String> {
    let mut doc = parse_toml_document(content)?;
    match doc
        .as_table_mut()
        .entry("ignoreExports")
        .or_insert(Item::None)
    {
        Item::None => {
            let mut tables = ArrayOfTables::new();
            retain_missing_names(entries, inherited, &[], config_dir);
            for entry in inherited.iter().chain(entries.iter()) {
                tables.push(toml_ignore_export_table(entry));
            }
            doc.as_table_mut()
                .insert("ignoreExports", Item::ArrayOfTables(tables));
        }
        Item::ArrayOfTables(tables) => {
            let own = own_toml_rules(tables.iter().map(|table| table as &dyn TableLike));
            let targets = retain_missing_names(entries, inherited, &own, config_dir);
            for (entry, target) in entries.iter().zip(targets) {
                match target.and_then(|index| tables.get_mut(index)) {
                    Some(table) => extend_toml_exports(table, entry),
                    None => tables.push(toml_ignore_export_table(entry)),
                }
            }
        }
        Item::Value(Value::Array(array)) => {
            let own = own_toml_rules(
                array
                    .iter()
                    .filter_map(Value::as_inline_table)
                    .map(|table| table as &dyn TableLike),
            );
            let targets = retain_missing_names(entries, inherited, &own, config_dir);
            for (entry, target) in entries.iter().zip(targets) {
                let table = target
                    .and_then(|index| array.get_mut(index))
                    .and_then(Value::as_inline_table_mut);
                match table {
                    Some(table) => extend_toml_exports(table, entry),
                    None => {
                        array.push(Value::InlineTable(toml_ignore_export_inline_table(entry)));
                    }
                }
            }
        }
        _ => {
            return Err(ConfigWriteError::InvalidShape(
                "ignoreExports must be an array of tables or inline array in fallow config".into(),
            ));
        }
    }
    Ok(doc.to_string())
}

fn append_toml_rule_pack_path(content: &str, pack_path: &str) -> ConfigWriteResult<(String, bool)> {
    let mut doc = parse_toml_document(content)?;
    match doc.as_table_mut().entry("rulePacks").or_insert(Item::None) {
        Item::None => {
            let mut array = Array::new();
            array.push(pack_path);
            doc.as_table_mut()
                .insert("rulePacks", Item::Value(Value::Array(array)));
            Ok((doc.to_string(), true))
        }
        Item::Value(Value::Array(array)) => {
            if array.iter().any(|value| value.as_str() == Some(pack_path)) {
                return Ok((doc.to_string(), false));
            }
            array.push(pack_path);
            Ok((doc.to_string(), true))
        }
        _ => Err(ConfigWriteError::InvalidShape(
            "rulePacks must be an array in fallow config".into(),
        )),
    }
}

fn toml_ignore_export_table(entry: &IgnoreExportRule) -> Table {
    let mut table = Table::new();
    table.insert("file", toml_edit::value(entry.file.clone()));
    table.insert("exports", Item::Value(Value::Array(exports_array(entry))));
    table
}

/// The rules in a TOML `ignoreExports` list, with their positions.
fn own_toml_rules<'a>(tables: impl Iterator<Item = &'a dyn TableLike>) -> Vec<OwnRule> {
    tables
        .enumerate()
        .filter_map(|(index, table)| {
            let file = table.get("file")?.as_str()?.to_owned();
            let exports = table
                .get("exports")?
                .as_array()?
                .iter()
                .filter_map(|name| name.as_str().map(str::to_owned))
                .collect();
            Some((index, IgnoreExportRule { file, exports }))
        })
        .collect()
}

fn extend_toml_exports(table: &mut dyn TableLike, entry: &IgnoreExportRule) {
    if let Some(exports) = table.get_mut("exports").and_then(Item::as_array_mut) {
        exports.extend(entry.exports.iter().map(String::as_str));
    }
}

/// Whether the `file` of an existing rule is the file of a new entry.
///
/// A new entry is relative to the config directory. An existing rule can also
/// name the file with an absolute path below that directory. `strip_prefix`
/// has no `Path::is_absolute` check before it, because on Windows a path such
/// as `/project/src/a.ts` has no drive letter and is not absolute.
fn is_same_file(existing: &str, file: &str, config_dir: &Path) -> bool {
    existing == file
        || Path::new(existing)
            .strip_prefix(config_dir)
            .is_ok_and(|relative| relative.to_string_lossy().replace('\\', "/") == file)
}

fn toml_ignore_export_inline_table(entry: &IgnoreExportRule) -> InlineTable {
    let mut table = InlineTable::new();
    table.insert("file", Value::from(entry.file.clone()));
    table.insert("exports", Value::Array(exports_array(entry)));
    table
}

fn exports_array(entry: &IgnoreExportRule) -> Array {
    let mut exports = Array::new();
    for export in &entry.exports {
        exports.push(export.as_str());
    }
    exports
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "lib.rs glob re-exports this module, so `pub` would leak the item into the public API; config_value_writer shares it"
)]
pub(crate) fn preserve_line_endings(rendered: &str, original: &str) -> String {
    if original.contains("\r\n") {
        rendered.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        rendered.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(file: &str) -> IgnoreExportRule {
        IgnoreExportRule {
            file: file.to_owned(),
            exports: vec!["*".to_owned()],
        }
    }

    #[test]
    fn appends_json_ignore_exports() {
        let output = add_ignore_exports_rule_to_string(
            Path::new(".fallowrc.json"),
            "{\n}\n",
            &[rule("src/index.ts")],
        )
        .unwrap();
        assert!(output.contains("\"ignoreExports\": ["));
        assert!(output.contains("\"file\": \"src/index.ts\""));
        assert!(output.ends_with('\n'));
    }

    /// Each `[]` inside an inline table that expects a key lowers the depth
    /// counter of the TOML parser, so the nested array after it would
    /// overflow the stack without the nesting check.
    #[test]
    fn rejects_toml_config_nesting_that_evades_the_parser_limit() {
        const REPEATS: usize = 200_000;
        let input = format!(
            "a = {{{}}}\nb = {}{}\n",
            "[]".repeat(REPEATS),
            "[".repeat(REPEATS),
            "]".repeat(REPEATS)
        );
        let err = add_rule_pack_path_to_string(Path::new("fallow.toml"), &input, "pack.toml")
            .unwrap_err();
        assert!(matches!(err, ConfigWriteError::TomlTooDeep(_)), "{err}");
    }

    #[test]
    fn appends_json_rule_pack_path() {
        let (output, changed) = add_rule_pack_path_to_string(
            Path::new(".fallowrc.json"),
            "{\n  \"rules\": {}\n}\n",
            "rule-packs/team-policy.jsonc",
        )
        .unwrap();
        assert!(changed);
        assert!(output.contains("\"rules\": {}"));
        assert!(output.contains("\"rulePacks\": ["));
        assert!(output.contains("\"rule-packs/team-policy.jsonc\""));
    }

    #[test]
    fn appends_jsonc_rule_pack_path_preserving_comments() {
        let input = "{\n  // keep this\n  \"rules\": {}\n}\n";
        let (output, changed) = add_rule_pack_path_to_string(
            Path::new(".fallowrc.jsonc"),
            input,
            "rule-packs/team-policy.jsonc",
        )
        .unwrap();
        assert!(changed);
        assert!(output.contains("// keep this"));
        assert!(output.contains("\"rule-packs/team-policy.jsonc\""));
    }

    #[test]
    fn dedupes_existing_rule_pack_path() {
        let input = "{\n  \"rulePacks\": [\"rule-packs/team-policy.jsonc\"]\n}\n";
        let (output, changed) = add_rule_pack_path_to_string(
            Path::new(".fallowrc.json"),
            input,
            "rule-packs/team-policy.jsonc",
        )
        .unwrap();
        assert!(!changed);
        assert_eq!(output.matches("rule-packs/team-policy.jsonc").count(), 1);
    }

    #[test]
    fn appends_toml_rule_pack_path() {
        let (output, changed) = add_rule_pack_path_to_string(
            Path::new("fallow.toml"),
            "production = true\n",
            "rule-packs/team-policy.jsonc",
        )
        .unwrap();
        assert!(changed);
        assert!(output.contains("production = true"));
        assert!(output.contains("rulePacks = [\"rule-packs/team-policy.jsonc\"]"));
    }

    #[test]
    fn appends_jsonc_preserving_comments() {
        let input = "{\n  // keep this\n  \"rules\": {}\n}\n";
        let output = add_ignore_exports_rule_to_string(
            Path::new(".fallowrc.jsonc"),
            input,
            &[rule("src/a.ts")],
        )
        .unwrap();
        assert!(output.contains("// keep this"));
        assert!(output.contains("\"rules\": {}"));
        assert!(output.contains("\"file\": \"src/a.ts\""));
    }

    #[test]
    fn new_jsonc_ignore_exports_inherits_parent_trailing_commas() {
        let input = "{\n\t// keep this\n\t\"rules\": {},\n}\n";
        let output = add_ignore_exports_rule_to_string(
            Path::new(".fallowrc.jsonc"),
            input,
            &[rule("src/a.ts")],
        )
        .unwrap();
        assert_eq!(
            output,
            "{\n\t// keep this\n\t\"rules\": {},\n\t\"ignoreExports\": [\n\t\t{\n\t\t\t\"file\": \"src/a.ts\",\n\t\t\t\"exports\": [\"*\"],\n\t\t},\n\t],\n}\n"
        );
        let repeated = add_ignore_exports_rule_to_string(
            Path::new(".fallowrc.jsonc"),
            &output,
            &[rule("src/a.ts")],
        )
        .unwrap();
        assert_eq!(repeated, output);
    }

    #[test]
    fn empty_multiline_jsonc_rule_pack_array_inherits_parent_trailing_commas() {
        let input = "{\n  // keep this\n  \"rules\": {},\n  \"rulePacks\": [\n  ],\n}\n";
        let (output, changed) =
            add_rule_pack_path_to_string(Path::new(".fallowrc.jsonc"), input, "rules/custom.jsonc")
                .unwrap();
        assert!(changed);
        assert_eq!(
            output,
            "{\n  // keep this\n  \"rules\": {},\n  \"rulePacks\": [\n    \"rules/custom.jsonc\",\n  ],\n}\n"
        );
    }

    #[test]
    fn empty_jsonc_ignore_exports_inherits_parent_without_restyling_other_nodes() {
        let input = "{\r\n  \"entry\": [\r\n    \"src/index.ts\"\r\n  ],\r\n  \"ignoreExports\": [],\r\n}\r\n";
        let output = add_ignore_exports_rule_to_string(
            Path::new(".fallowrc.jsonc"),
            input,
            &[rule("src/a.ts")],
        )
        .unwrap();
        assert_eq!(
            output,
            "{\r\n  \"entry\": [\r\n    \"src/index.ts\"\r\n  ],\r\n  \"ignoreExports\": [\r\n    {\r\n      \"file\": \"src/a.ts\",\r\n      \"exports\": [\"*\"],\r\n    },\r\n  ],\r\n}\r\n"
        );
    }

    #[test]
    fn merges_existing_json_ignore_exports_without_reordering_or_replacing() {
        let input = "{\n  \"ignoreExports\": [\n    { \"file\": \"src/a.ts\", \"exports\": [\"*\"] }\n  ],\n  \"rules\": {}\n}\n";
        let output = add_ignore_exports_rule_to_string(
            Path::new(".fallowrc.json"),
            input,
            &[rule("src/a.ts"), rule("src/b.ts")],
        )
        .unwrap();
        assert_eq!(output.matches("\"file\": \"src/a.ts\"").count(), 1);
        assert!(output.find("\"file\": \"src/a.ts\"") < output.find("\"file\": \"src/b.ts\""));
        assert!(output.contains("\"rules\": {}"));
    }

    #[test]
    fn adds_missing_names_to_the_existing_rule_of_a_file() {
        let rule = |file: &str, exports: &[&str]| IgnoreExportRule {
            file: file.to_owned(),
            exports: exports.iter().map(|name| (*name).to_owned()).collect(),
        };
        let new = [
            rule("src/a.ts", &["load", "save"]),
            rule("src/b.ts", &["save"]),
            rule("src/c.ts", &["save"]),
        ];
        for (name, input, expected) in [
            (
                ".fallowrc.jsonc",
                "{\n  \"ignoreExports\": [\n    // keep this\n    { \"file\": \"src/a.ts\", \"exports\": [\"load\"] },\n    { \"file\": \"src/b.ts\", \"exports\": [\"*\"] }\n  ]\n}\n",
                "{\n  \"ignoreExports\": [\n    // keep this\n    { \"file\": \"src/a.ts\", \"exports\": [\"load\", \"save\"] },\n    { \"file\": \"src/b.ts\", \"exports\": [\"*\"] },\n    {\n      \"file\": \"src/c.ts\",\n      \"exports\": [\"save\"]\n    }\n  ]\n}\n",
            ),
            (
                "fallow.toml",
                "[[ignoreExports]]\nfile = \"src/a.ts\"\nexports = [\"load\"]\n\n[[ignoreExports]]\nfile = \"src/b.ts\"\nexports = [\"*\"]\n",
                "[[ignoreExports]]\nfile = \"src/a.ts\"\nexports = [\"load\", \"save\"]\n\n[[ignoreExports]]\nfile = \"src/b.ts\"\nexports = [\"*\"]\n\n[[ignoreExports]]\nfile = \"src/c.ts\"\nexports = [\"save\"]\n",
            ),
            (
                "fallow.toml",
                "ignoreExports = [{ file = \"src/a.ts\", exports = [\"load\"] }, { file = \"src/b.ts\", exports = [\"*\"] }]\n",
                "ignoreExports = [{ file = \"src/a.ts\", exports = [\"load\", \"save\"] }, { file = \"src/b.ts\", exports = [\"*\"] }, { file = \"src/c.ts\", exports = [\"save\"] }]\n",
            ),
        ] {
            let (content, added) =
                render_ignore_exports_edit(Path::new(name), input, new.to_vec()).unwrap();
            assert_eq!(content, expected, "{name}");
            assert_eq!(
                added,
                [rule("src/a.ts", &["save"]), rule("src/c.ts", &["save"])],
                "{name}"
            );
        }
    }

    #[test]
    fn appends_toml_ignore_exports() {
        let output = add_ignore_exports_rule_to_string(
            Path::new("fallow.toml"),
            "production = true\n",
            &[rule("src/index.ts")],
        )
        .unwrap();
        assert!(output.contains("production = true"));
        assert!(output.contains("[[ignoreExports]]"));
        assert!(output.contains("file = \"src/index.ts\""));
        assert!(output.contains("exports = [\"*\"]"));
    }

    #[test]
    fn merges_existing_toml_ignore_exports() {
        let input = "[[ignoreExports]]\nfile = \"src/a.ts\"\nexports = [\"*\"]\n";
        let output = add_ignore_exports_rule_to_string(
            Path::new("fallow.toml"),
            input,
            &[rule("src/a.ts"), rule("src/b.ts")],
        )
        .unwrap();
        assert_eq!(output.matches("file = \"src/a.ts\"").count(), 1);
        assert!(output.contains("file = \"src/b.ts\""));
    }

    #[test]
    fn preserves_crlf_line_endings() {
        let input = "{\r\n  \"rules\": {}\r\n}\r\n";
        let output = add_ignore_exports_rule_to_string(
            Path::new(".fallowrc.json"),
            input,
            &[rule("src/a.ts")],
        )
        .unwrap();
        assert!(output.contains("\r\n"));
        assert!(!output.contains("\r\r"));
        assert!(!output.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn preserves_toml_crlf_line_endings_without_double_carriage_returns() {
        let input = "production = true\r\n";
        let output =
            add_ignore_exports_rule_to_string(Path::new("fallow.toml"), input, &[rule("src/a.ts")])
                .unwrap();
        assert!(output.contains("\r\n"));
        assert!(!output.contains("\r\r"));
        assert!(!output.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn preserves_utf8_bom_on_json_config() {
        let input = "\u{FEFF}{\n  \"rules\": {}\n}\n";
        let output = add_ignore_exports_rule_to_string(
            Path::new(".fallowrc.json"),
            input,
            &[rule("src/a.ts")],
        )
        .unwrap();
        assert!(output.starts_with('\u{FEFF}'), "BOM stripped from output");
        assert!(output.matches('\u{FEFF}').count() == 1, "BOM duplicated");
        assert!(output.contains("\"file\": \"src/a.ts\""));
    }

    #[test]
    fn preserves_utf8_bom_on_toml_config() {
        let input = "\u{FEFF}production = true\n";
        let output =
            add_ignore_exports_rule_to_string(Path::new("fallow.toml"), input, &[rule("src/a.ts")])
                .unwrap();
        assert!(output.starts_with('\u{FEFF}'), "BOM stripped from output");
        assert!(output.matches('\u{FEFF}').count() == 1, "BOM duplicated");
        assert!(output.contains("[[ignoreExports]]"));
    }

    #[test]
    fn dedupes_existing_absolute_paths_against_relative_emissions() {
        let config_dir = Path::new("/project");
        let config_path = config_dir.join(".fallowrc.json");
        let input = "{\n  \"ignoreExports\": [\n    { \"file\": \"/project/src/a.ts\", \"exports\": [\"*\"] }\n  ]\n}\n";
        let output =
            add_ignore_exports_rule_to_string(&config_path, input, &[rule("src/a.ts")]).unwrap();
        assert_eq!(
            output.matches("\"src/a.ts\"").count(),
            0,
            "writer must not add a relative duplicate of an existing absolute entry"
        );
        assert_eq!(
            output.matches("\"/project/src/a.ts\"").count(),
            1,
            "existing absolute entry must remain"
        );
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_preserves_existing_target_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config.json");
        std::fs::write(&target, "{}").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();

        atomic_write(&target, b"{\"updated\": true}").unwrap();

        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o7777;
        assert_eq!(
            mode, 0o644,
            "atomic_write must preserve the target file mode"
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "{\"updated\": true}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_on_fresh_target_uses_default_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let fresh = dir.path().join("brand-new.json");
        atomic_write(&fresh, b"{}").unwrap();
        let mode = std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o7777;
        assert!(mode != 0, "fresh file should have a non-zero mode");
    }

    #[test]
    fn dedupes_existing_absolute_paths_against_relative_emissions_toml() {
        let config_dir = Path::new("/project");
        let config_path = config_dir.join("fallow.toml");
        let input = "[[ignoreExports]]\nfile = \"/project/src/a.ts\"\nexports = [\"*\"]\n";
        let output =
            add_ignore_exports_rule_to_string(&config_path, input, &[rule("src/a.ts")]).unwrap();
        assert_eq!(
            output.matches("file = \"src/a.ts\"").count(),
            0,
            "writer must not add a relative duplicate of an existing absolute TOML entry"
        );
        assert_eq!(output.matches("file = \"/project/src/a.ts\"").count(), 1);
    }

    #[test]
    fn the_first_own_list_keeps_the_inherited_rules() {
        let dir = tempfile::tempdir().unwrap();
        let rule = |file: &str| IgnoreExportRule {
            file: file.to_owned(),
            exports: vec!["keepMe".to_owned()],
        };
        std::fs::write(
            dir.path().join("base.json"),
            r#"{"ignoreExports":[{"file":"src/z.ts","exports":["keepMe"]}]}"#,
        )
        .unwrap();
        for (name, source) in [
            (".fallowrc.json", "{\n  \"extends\": \"./base.json\"\n}\n"),
            ("fallow.toml", "extends = [\"./base.json\"]\n"),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, source).unwrap();
            let (content, added) =
                render_ignore_exports_edit(&path, source, vec![rule("src/a.ts")]).unwrap();
            assert_eq!(added, [rule("src/a.ts")]);
            std::fs::write(&path, &content).unwrap();
            let config = crate::FallowConfig::load(&path).unwrap();
            assert_eq!(config.ignore_exports, [rule("src/z.ts"), rule("src/a.ts")]);

            // The inherited rule already covers the file.
            let (content, added) =
                render_ignore_exports_edit(&path, source, vec![rule("src/z.ts")]).unwrap();
            assert_eq!((content.as_str(), added.len()), (source, 0));
        }
    }

    #[test]
    fn inherited_rules_for_one_file_keep_all_their_exports() {
        let dir = tempfile::tempdir().unwrap();
        let rule = |file: &str, export: &str| IgnoreExportRule {
            file: file.to_owned(),
            exports: vec![export.to_owned()],
        };
        std::fs::write(
            dir.path().join("base.json"),
            r#"{"ignoreExports":[{"file":"src/z.ts","exports":["a"]},{"file":"src/z.ts","exports":["b"]}]}"#,
        )
        .unwrap();
        for (name, source) in [
            (".fallowrc.json", "{\n  \"extends\": \"./base.json\"\n}\n"),
            ("fallow.toml", "extends = [\"./base.json\"]\n"),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, source).unwrap();
            let new = [rule("src/a.ts", "x"), rule("src/a.ts", "x")];
            let (content, added) = render_ignore_exports_edit(&path, source, new.to_vec()).unwrap();
            assert_eq!(added, [rule("src/a.ts", "x")], "{name}");
            std::fs::write(&path, &content).unwrap();
            assert_eq!(
                crate::FallowConfig::load(&path).unwrap().ignore_exports,
                [
                    rule("src/z.ts", "a"),
                    rule("src/z.ts", "b"),
                    rule("src/a.ts", "x")
                ],
                "{name}"
            );
        }
    }

    #[test]
    fn an_unreadable_parent_withholds_the_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".fallowrc.json");
        let source = r#"{"extends":"https://example.com/fallow.json"}"#;
        std::fs::write(&path, source).unwrap();
        let entry = IgnoreExportRule {
            file: "src/a.ts".to_owned(),
            exports: vec!["*".to_owned()],
        };
        let error = render_ignore_exports_edit(&path, source, vec![entry]).unwrap_err();
        assert!(error.to_string().contains("inherits through extends"));
    }
}
