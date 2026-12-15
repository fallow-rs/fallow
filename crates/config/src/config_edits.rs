use super::{
    BOM, ConfigFormat, ConfigWriteError, ConfigWriteResult, json_to_cst_input, json_to_toml_item,
    parse_toml_document, preserve_line_endings,
};
use jsonc_parser::cst::{CstObject, CstRootNode};
use serde_json::{Map, Value};
use toml_edit::TableLike;

/// The new name of a member that an edit renames, or `None`.
pub type MemberRename<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Apply object member edits to a config. Keep comments and formatting on
/// unchanged members, including those in an override. A member that
/// `rename` names keeps its place and comments when `after` has the new
/// name and `before` does not.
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
    for (old, new) in &renames {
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
            _ => {
                table.insert(key, json_to_toml_item(value)?);
            }
        }
    }
    Ok(())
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
        assert_eq!(toml, "# About old\nnew = { a = 2 }\nlast = true\n");
    }
}
