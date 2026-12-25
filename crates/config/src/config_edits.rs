use super::{
    BOM, ConfigFormat, ConfigWriteError, ConfigWriteResult, json_to_cst_input, json_to_toml_item,
    json_to_toml_value, parse_toml_document, preserve_line_endings,
};
use jsonc_parser::cst::{CstArray, CstNode, CstObject, CstRootNode};
use serde_json::{Map, Value};
use toml_edit::{Array, TableLike};

/// The new name of a member that an edit renames, or `None`.
pub type MemberRename<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Apply object member edits to a config. Keep comments and formatting on
/// unchanged members, including those in an override. An array that only gets
/// new entries at its end keeps the comments and layout of its old entries.
/// An array of strings also keeps its comments when each entry stays, gets the
/// name from `rename`, or goes away. A member that `rename` names keeps its
/// place and comments when `after` has the new name and `before` does not.
///
/// # Errors
///
/// Returns an error if the source cannot be parsed or an edit cannot be represented.
pub fn render_config_edits(
    source: &str,
    format: ConfigFormat,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    rename: MemberRename<'_>,
) -> ConfigWriteResult<String> {
    let (bom, body) = source
        .strip_prefix(BOM)
        .map_or(("", source), |body| ("\u{feff}", body));
    let rendered = match format {
        ConfigFormat::Json => {
            let root = CstRootNode::parse(body, &crate::jsonc::parse_options())
                .map_err(ConfigWriteError::JsonParse)?;
            let object = root.object_value().ok_or_else(invalid_shape)?;
            edit_json(&object, before, after, rename)?;
            root.to_string()
        }
        ConfigFormat::Toml => {
            let mut doc = parse_toml_document(body)?;
            edit_table(doc.as_table_mut(), before, after, rename)?;
            doc.to_string()
        }
    };
    Ok(format!("{bom}{}", preserve_line_endings(&rendered, body)))
}

fn invalid_shape() -> ConfigWriteError {
    ConfigWriteError::InvalidShape("config structure changed during migration".into())
}

/// The members of `before` that get a new name, as (old, new) pairs.
fn renamed_members(
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    rename: MemberRename<'_>,
) -> Vec<(String, String)> {
    before
        .keys()
        .filter(|key| !after.contains_key(*key))
        .filter_map(|key| {
            let new = rename(key)?;
            (after.contains_key(&new) && !before.contains_key(&new)).then(|| (key.clone(), new))
        })
        .collect()
}

/// `before` with the new member names, in the same order.
fn with_names(before: &Map<String, Value>, renames: &[(String, String)]) -> Map<String, Value> {
    before
        .iter()
        .map(|(key, value)| {
            let name = renames
                .iter()
                .find(|(old, _)| old == key)
                .map_or(key, |(_, new)| new);
            (name.clone(), value.clone())
        })
        .collect()
}

fn rename_json_members(object: &CstObject, renames: &[(String, String)]) -> ConfigWriteResult<()> {
    for (old, new) in renames {
        let name = object
            .get(old)
            .and_then(|prop| prop.name())
            .ok_or_else(invalid_shape)?;
        let raw = serde_json::to_string(new).map_err(|_| invalid_shape())?;
        match (name.as_string_lit(), name.as_word_lit()) {
            (Some(text), _) => text.set_raw_value(raw),
            (None, Some(word)) => word.set_raw_value(new.clone()),
            (None, None) => return Err(invalid_shape()),
        }
    }
    Ok(())
}

fn edit_json(
    object: &CstObject,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    rename: MemberRename<'_>,
) -> ConfigWriteResult<()> {
    if object.properties().len() != before.len() {
        return Err(ConfigWriteError::InvalidShape(
            "duplicate config keys".into(),
        ));
    }
    let renames = renamed_members(before, after, rename);
    rename_json_members(object, &renames)?;
    let renamed;
    let before = if renames.is_empty() {
        before
    } else {
        renamed = with_names(before, &renames);
        &renamed
    };
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        object.get(key).ok_or_else(invalid_shape)?.remove();
    }
    for (key, value) in after {
        match (before.get(key), value) {
            (Some(old), _) if old == value => {}
            (Some(Value::Object(old)), Value::Object(new)) => {
                edit_json(
                    &object.object_value(key).ok_or_else(invalid_shape)?,
                    old,
                    new,
                    rename,
                )?;
            }
            (Some(Value::Array(old)), Value::Array(new)) if object_array(old, new) => {
                let array = object.array_value(key).ok_or_else(invalid_shape)?;
                for ((left, right), node) in old.iter().zip(new).zip(array.elements()) {
                    if let (Value::Object(a), Value::Object(b)) = (left, right) {
                        edit_json(&node.as_object().ok_or_else(invalid_shape)?, a, b, rename)?;
                    }
                }
            }
            (Some(Value::Array(old)), Value::Array(new)) if appended(old, new).is_some() => {
                let array = object.array_value(key).ok_or_else(invalid_shape)?;
                for entry in appended(old, new).into_iter().flatten() {
                    array.append(json_to_cst_input(entry));
                }
            }
            (Some(Value::Array(old)), Value::Array(new))
                if entry_edits(old, new, rename).is_some() =>
            {
                let array = object.array_value(key).ok_or_else(invalid_shape)?;
                edit_json_entries(&array, entry_edits(old, new, rename).unwrap_or_default())?;
            }
            (Some(_), _) => object
                .get(key)
                .ok_or_else(invalid_shape)?
                .set_value(json_to_cst_input(value)),
            (None, _) => {
                object.append(key, json_to_cst_input(value));
            }
        }
    }
    Ok(())
}

fn object_array(old: &[Value], new: &[Value]) -> bool {
    old.len() == new.len() && old.iter().chain(new).all(Value::is_object)
}

/// The entries that `new` adds after all entries of `old`, or `None` when the
/// arrays differ in another way.
fn appended<'a>(old: &[Value], new: &'a [Value]) -> Option<&'a [Value]> {
    new.strip_prefix(old).filter(|added| !added.is_empty())
}

/// Append entries to a TOML array in the layout of its last entry. A comment
/// stays on the line of the entry that it describes.
fn append_toml_entries(array: &mut Array, added: &[Value]) -> ConfigWriteResult<()> {
    let line_indent = array
        .iter()
        .filter_map(|entry| entry.decor().prefix()?.as_str()?.rsplit_once('\n'))
        .last()
        .map(|(_, indent)| indent.to_owned());
    let mut trailing = array.trailing().as_str().unwrap_or_default().to_owned();
    if !array.trailing_comma()
        && let Some(last) = array.len().checked_sub(1).and_then(|i| array.get_mut(i))
    {
        // Without a final comma, the text after the last entry is its suffix.
        let suffix = last.decor().suffix().and_then(|text| text.as_str());
        trailing.insert_str(0, suffix.unwrap_or_default());
        last.decor_mut().set_suffix("");
    }
    // The comments that stay in front of the new entries: all of them in an
    // empty array, else the comment on the line of the last entry.
    let kept = if array.is_empty() {
        trailing.trim_end().len()
    } else {
        let line = trailing.lines().next().unwrap_or_default();
        if line.contains('#') { line.len() } else { 0 }
    };
    let rest = trailing.split_off(kept);
    let comment = trailing;
    let separator = match line_indent {
        Some(indent) => format!("\n{indent}"),
        None if !comment.is_empty() => "\n  ".to_owned(),
        None if array.is_empty() => String::new(),
        None => " ".to_owned(),
    };
    let mut prefix = format!("{comment}{separator}");
    for entry in added {
        let value = json_to_toml_value(entry)?;
        array.push_formatted(value.decorated(prefix.as_str(), ""));
        prefix = if separator.is_empty() {
            " ".to_owned()
        } else {
            separator.clone()
        };
    }
    array.set_trailing(rest);
    Ok(())
}

/// Rename members in place. Rebuild the table in its order, so each member
/// keeps its place and the comments on its key.
fn rename_table(table: &mut dyn TableLike, renames: &[(String, String)]) {
    let names: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
    let entries: Vec<_> = names
        .iter()
        .filter_map(|name| {
            let key = table.key(name)?.clone();
            Some((key, table.remove(name)?))
        })
        .collect();
    for (key, item) in entries {
        let key = match renames.iter().find(|(old, _)| old == key.get()) {
            Some((_, new)) => {
                toml_edit::Key::new(new.as_str()).with_leaf_decor(key.leaf_decor().clone())
            }
            None => key,
        };
        table.entry_format(&key).or_insert(item);
    }
}

fn edit_table(
    table: &mut dyn TableLike,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    rename: MemberRename<'_>,
) -> ConfigWriteResult<()> {
    let renames = renamed_members(before, after, rename);
    let renamed;
    let before = if renames.is_empty() {
        before
    } else {
        rename_table(table, &renames);
        renamed = with_names(before, &renames);
        &renamed
    };
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        table.remove(key);
    }
    for (key, value) in after {
        match (before.get(key), value) {
            (Some(old), _) if old == value => {}
            (Some(Value::Object(old)), Value::Object(new)) => {
                let child = table
                    .get_mut(key)
                    .and_then(toml_edit::Item::as_table_like_mut)
                    .ok_or_else(invalid_shape)?;
                edit_table(child, old, new, rename)?;
            }
            (Some(Value::Array(old)), Value::Array(new)) if object_array(old, new) => {
                let items = table.get_mut(key).ok_or_else(invalid_shape)?;
                for (i, (left, right)) in old.iter().zip(new).enumerate() {
                    if let (Value::Object(a), Value::Object(b)) = (left, right) {
                        let child = items
                            .get_mut(i)
                            .and_then(toml_edit::Item::as_table_like_mut)
                            .ok_or_else(invalid_shape)?;
                        edit_table(child, a, b, rename)?;
                    }
                }
            }
            (Some(Value::Array(old)), Value::Array(new))
                if appended(old, new).is_some()
                    && table.get(key).is_some_and(toml_edit::Item::is_array) =>
            {
                let array = table
                    .get_mut(key)
                    .and_then(toml_edit::Item::as_array_mut)
                    .ok_or_else(invalid_shape)?;
                append_toml_entries(array, appended(old, new).unwrap_or_default())?;
            }
            (Some(Value::Array(old)), Value::Array(new))
                if entry_edits(old, new, rename).is_some()
                    && table.get(key).is_some_and(toml_edit::Item::is_array) =>
            {
                let array = table
                    .get_mut(key)
                    .and_then(toml_edit::Item::as_array_mut)
                    .ok_or_else(invalid_shape)?;
                edit_toml_entries(array, entry_edits(old, new, rename).unwrap_or_default());
            }
            _ => replace_toml_member(table, key, json_to_toml_item(value)?),
        }
    }
    Ok(())
}

/// Set a member. `TableLike::insert` clears the comments of a key that the
/// table has, so a plain value changes in place.
fn replace_toml_member(table: &mut dyn TableLike, key: &str, mut item: toml_edit::Item) {
    let old = table.get_mut(key).and_then(toml_edit::Item::as_value_mut);
    if let (Some(old), Some(new)) = (old, item.as_value_mut()) {
        *new.decor_mut() = old.decor().clone();
        *old = new.clone();
    } else {
        table.insert(key, item);
    }
}

#[derive(Clone, Copy)]
enum EntryEdit<'a> {
    Keep,
    Rename(&'a str),
    Remove,
}

/// The edit of each entry of `old` that gives `new`, or `None` when the
/// arrays have another type or differ in another way.
fn entry_edits<'a>(
    old: &[Value],
    new: &'a [Value],
    rename: MemberRename<'_>,
) -> Option<Vec<EntryEdit<'a>>> {
    let mut rest = new.iter().peekable();
    let mut edits = Vec::with_capacity(old.len());
    for entry in old {
        let text = entry.as_str()?;
        let next = rest.peek().and_then(|value| value.as_str());
        let edit = match next {
            Some(next) if next == text => EntryEdit::Keep,
            Some(next) if rename(text).as_deref() == Some(next) => EntryEdit::Rename(next),
            _ => EntryEdit::Remove,
        };
        if !matches!(edit, EntryEdit::Remove) {
            rest.next();
        }
        edits.push(edit);
    }
    rest.next().is_none().then_some(edits)
}

/// Edit the string entries of a JSON array in place.
fn edit_json_entries(array: &CstArray, edits: Vec<EntryEdit<'_>>) -> ConfigWriteResult<()> {
    for (entry, edit) in array.elements().iter().zip(edits) {
        match edit {
            EntryEdit::Keep => {}
            EntryEdit::Rename(text) => {
                let raw = serde_json::to_string(text).map_err(|_| invalid_shape())?;
                entry
                    .as_string_lit()
                    .ok_or_else(invalid_shape)?
                    .set_raw_value(raw);
            }
            EntryEdit::Remove => remove_json_entry(entry)?,
        }
    }
    Ok(())
}

/// Remove a string entry and its comma from a JSON array. `CstNode::remove`
/// also removes the comments next to the entry, so remove single tokens here.
fn remove_json_entry(entry: &CstNode) -> ConfigWriteResult<()> {
    let text = entry.as_string_lit().ok_or_else(invalid_shape)?;
    let after: Vec<_> = entry.next_siblings().collect();
    let next = after.iter().find(|node| !node.is_trivia());
    // Without a comma after the last entry, the entry before it loses its own.
    let comma = next
        .filter(|node| node.is_comma())
        .cloned()
        .or_else(|| entry.previous_siblings().find(CstNode::is_comma));
    let mut spaces: Vec<_> = after
        .iter()
        .take_while(|node| node.is_whitespace() || node.is_comma())
        .cloned()
        .collect();
    if let Some(newline) = after.get(spaces.len()).filter(|node| node.is_newline()) {
        let before: Vec<_> = entry
            .previous_siblings()
            .take_while(|node| !node.is_newline())
            .collect();
        // Remove the complete line when it has no other text.
        if before.iter().all(|node| node.to_string().trim().is_empty()) {
            spaces.extend(before);
            spaces.push(newline.clone());
        }
    }
    text.set_raw_value(String::new());
    for node in spaces.into_iter().filter(|node| node.is_trivia()) {
        node.remove();
    }
    if let Some(comma) = comma {
        comma.remove();
    }
    Ok(())
}

/// Join the text around a removed TOML entry with the text that follows it. A
/// comment stays on its line, and an entry keeps its own line and indent.
fn join_toml_text(removed: &str, next: &str) -> String {
    let rest = next.trim_start();
    if next[..next.len() - rest.len()].contains('\n') {
        format!("{}{next}", removed.trim_end())
    } else {
        format!("{removed}{rest}")
    }
}

/// Edit the entries of a TOML array in place. TOML keeps a comment in the
/// text around an entry, so the text of a removed entry moves to the next
/// entry or to the end of the array.
fn edit_toml_entries(array: &mut Array, edits: Vec<EntryEdit<'_>>) {
    fn text(raw: Option<&toml_edit::RawString>) -> &str {
        raw.and_then(toml_edit::RawString::as_str)
            .unwrap_or_default()
    }
    let mut moved: Option<String> = None;
    let mut index = 0;
    for edit in edits {
        let Some(entry) = array.get_mut(index) else {
            return;
        };
        let mut prefix = text(entry.decor().prefix()).to_owned();
        if let Some(removed) = moved.take() {
            prefix = join_toml_text(&removed, &prefix);
        }
        match edit {
            EntryEdit::Remove => {
                moved = Some(join_toml_text(&prefix, text(entry.decor().suffix())));
                array.remove(index);
                continue;
            }
            EntryEdit::Keep => entry.decor_mut().set_prefix(prefix),
            EntryEdit::Rename(name) => {
                let mut value = toml_edit::Value::from(name);
                *value.decor_mut() = entry.decor().clone();
                value.decor_mut().set_prefix(prefix);
                *entry = value;
            }
        }
        index += 1;
    }
    let Some(removed) = moved else { return };
    let mut trailing = join_toml_text(&removed, array.trailing().as_str().unwrap_or_default());
    // The closing bracket cannot share the line of a comment.
    if !trailing.contains('#') {
        return;
    }
    if !trailing.trim_end_matches([' ', '\t']).ends_with('\n') {
        trailing.push('\n');
    }
    array.set_trailing(trailing);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(fields) => fields,
            _ => Map::new(),
        }
    }

    #[test]
    fn a_renamed_member_keeps_its_place_and_comment() {
        let rename = |key: &str| (key == "old").then(|| "new".to_owned());
        let before = object(json!({"old":{"a":1},"last":true}));
        let after = object(json!({"new":{"a":2},"last":true}));
        let json = render_config_edits(
            "{\n  // About old\n  \"old\": {\"a\": 1},\n  \"last\": true\n}\n",
            ConfigFormat::Json,
            &before,
            &after,
            &rename,
        )
        .unwrap();
        assert_eq!(
            json,
            "{\n  // About old\n  \"new\": {\"a\": 2},\n  \"last\": true\n}\n"
        );
        let toml = render_config_edits(
            "# About old\nold = {a = 1}\nlast = true\n",
            ConfigFormat::Toml,
            &before,
            &after,
            &rename,
        )
        .unwrap();
        assert_eq!(toml, "# About old\nnew = {a = 2}\nlast = true\n");
    }

    fn check_entry_edits(
        format: ConfigFormat,
        source: &str,
        old: &Value,
        new: &Value,
        expected: &str,
    ) {
        let rendered = render_config_edits(
            source,
            format,
            &object(json!({"a": old})),
            &object(json!({"a": new})),
            &|key| (key == "short").then(|| "full".to_owned()),
        )
        .unwrap();
        let parsed: Value = match format {
            ConfigFormat::Json => crate::jsonc::parse_to_value(&rendered).unwrap(),
            ConfigFormat::Toml => toml::from_str(&rendered).unwrap(),
        };
        assert_eq!(parsed, json!({"a": new}), "{rendered}");
        assert_eq!(rendered, expected);
    }

    #[test]
    fn string_entries_of_json_change_in_place_and_keep_every_comment() {
        for (source, old, new, expected) in [
            (
                "{\n  \"a\": [\n    // one\n    \"x\", // same x\n    // two\n    \"short\", // same short\n    // three\n    \"y\"\n    // end\n  ]\n}\n",
                json!(["x", "short", "y"]),
                json!(["full"]),
                "{\n  \"a\": [\n    // one\n    // same x\n    // two\n    \"full\" // same short\n    // three\n    // end\n  ]\n}\n",
            ),
            (
                "{\"a\": [\"x\", /* short */ \"short\", \"y\" /* y */]}",
                json!(["x", "short", "y"]),
                json!(["full"]),
                "{\"a\": [/* short */ \"full\" /* y */]}",
            ),
            (
                "{\"a\": [/* why */ \"x\", \"short\"]}",
                json!(["x", "short"]),
                json!(["full"]),
                "{\"a\": [/* why */ \"full\"]}",
            ),
            (
                "{\"a\": [\"x\" // why\n, \"short\"\n, \"y\"]}",
                json!(["x", "short", "y"]),
                json!(["full"]),
                "{\"a\": [// why\n \"full\"\n ]}",
            ),
            (
                "{\"a\": [\n  \"short\", // one\n  \"x\",\n  \"y\"\n]}",
                json!(["short", "x", "y"]),
                json!(["full"]),
                "{\"a\": [\n  \"full\" // one\n]}",
            ),
        ] {
            check_entry_edits(ConfigFormat::Json, source, &old, &new, expected);
        }
    }

    #[test]
    fn string_entries_of_toml_change_in_place_and_keep_every_comment() {
        for (source, old, new, expected) in [
            (
                "a = [\n  # one\n  \"x\", # same x\n  # two\n  \"short\", # same short\n  # three\n  \"y\", # same y\n  # end\n]\n",
                json!(["x", "short", "y"]),
                json!(["full"]),
                "a = [\n  # one\n  # same x\n  # two\n  \"full\", # same short\n  # three\n  # same y\n  # end\n]\n",
            ),
            (
                "a = [\n  \"short\",\n  # gone\n  \"x\" # same x\n]\n",
                json!(["short", "x"]),
                json!(["full"]),
                "a = [\n  \"full\"\n  # gone\n  # same x\n]\n",
            ),
            (
                "a = [\"short\", \"x\",\n  # next\n  \"y\",\n]\n",
                json!(["short", "x", "y"]),
                json!(["full", "y"]),
                "a = [\"full\",\n  # next\n  \"y\",\n]\n",
            ),
            (
                "a = [\n  \"short\",\n  \"x\", # same x\n]\n",
                json!(["short", "x"]),
                json!(["full"]),
                "a = [\n  \"full\",\n  # same x\n]\n",
            ),
            (
                "# list\na = [\"x\", \"short\"] # after\n",
                json!(["x", "short"]),
                json!(["full"]),
                "# list\na = [\"full\"] # after\n",
            ),
            (
                "a = [\n  # one\n  \"x\",\n]\n",
                json!(["x"]),
                json!([]),
                "a = [\n  # one\n]\n",
            ),
            (
                "# mode\na = \"mild\" # same line\n",
                json!("mild"),
                json!("exact"),
                "# mode\na = \"exact\" # same line\n",
            ),
        ] {
            check_entry_edits(ConfigFormat::Toml, source, &old, &new, expected);
        }
    }

    fn append_entry(source: &str, format: ConfigFormat, old: &Value) -> String {
        let mut new = old.as_array().unwrap().clone();
        new.extend([json!("x"), json!("y")]);
        let rendered = render_config_edits(
            source,
            format,
            &object(json!({"a": old, "z": 1})),
            &object(json!({"a": new, "z": 1})),
            &|_| None,
        )
        .unwrap();
        let parsed: Value = match format {
            ConfigFormat::Json => crate::jsonc::parse_to_value(&rendered).unwrap(),
            ConfigFormat::Toml => toml::from_str(&rendered).unwrap(),
        };
        assert_eq!(parsed["a"], json!(new), "{rendered}");
        rendered
    }

    #[test]
    fn appended_entries_keep_the_comments_and_layout_of_a_json_array() {
        for (source, old, expected) in [
            (
                "{\n  \"a\": [\n    // one\n    \"g\", // same line\n    // end\n  ],\n  \"z\": 1,\n}\n",
                json!(["g"]),
                "{\n  \"a\": [\n    // one\n    \"g\", // same line\n    \"x\",\n    \"y\",\n    // end\n  ],\n  \"z\": 1,\n}\n",
            ),
            (
                "{\r\n  \"a\": [\r\n    \"g\" // same line\r\n  ],\r\n  \"z\": 1\r\n}\r\n",
                json!(["g"]),
                "{\r\n  \"a\": [\r\n    \"g\", // same line\r\n    \"x\",\r\n    \"y\"\r\n  ],\r\n  \"z\": 1\r\n}\r\n",
            ),
            (
                r#"{"a": [/* one */ "g"], "z": 1}"#,
                json!(["g"]),
                r#"{"a": [/* one */ "g", "x", "y"], "z": 1}"#,
            ),
        ] {
            assert_eq!(append_entry(source, ConfigFormat::Json, &old), expected);
        }
    }

    #[test]
    fn appended_entries_keep_the_comments_and_layout_of_a_toml_array() {
        for (source, old, expected) in [
            (
                "a = [\n  # one\n  \"g\", # same line\n  # end\n]\nz = 1\n",
                json!(["g"]),
                "a = [\n  # one\n  \"g\", # same line\n  \"x\",\n  \"y\",\n  # end\n]\nz = 1\n",
            ),
            (
                "a = [\r\n  \"g\" # same line\r\n]\r\nz = 1\r\n",
                json!(["g"]),
                "a = [\r\n  \"g\", # same line\r\n  \"x\",\r\n  \"y\"\r\n]\r\nz = 1\r\n",
            ),
            (
                "a = [\n  # none yet\n]\nz = 1\n",
                json!([]),
                "a = [\n  # none yet\n  \"x\",\n  \"y\"\n]\nz = 1\n",
            ),
            (
                "a = [ \"g\" ] # after\nz = 1\n",
                json!(["g"]),
                "a = [ \"g\", \"x\", \"y\" ] # after\nz = 1\n",
            ),
            ("a = []\nz = 1\n", json!([]), "a = [\"x\", \"y\"]\nz = 1\n"),
        ] {
            assert_eq!(append_entry(source, ConfigFormat::Toml, &old), expected);
        }
    }
}
