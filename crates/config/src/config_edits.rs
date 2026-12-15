use super::{
    BOM, ConfigFormat, ConfigWriteError, ConfigWriteResult, json_to_cst_input, json_to_toml_item,
    parse_toml_document, preserve_line_endings,
};
use jsonc_parser::cst::{CstObject, CstRootNode, ObjectPropName};
use serde_json::{Map, Value};
use toml_edit::TableLike;

/// Apply object member edits to a config. Keep comments and formatting on
/// unchanged members, including those in an override.
///
/// # Errors
///
/// Returns an error if the source cannot be parsed or an edit cannot be represented.
pub fn render_config_edits(
    source: &str,
    format: ConfigFormat,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
) -> ConfigWriteResult<String> {
    let (bom, body) = source
        .strip_prefix(BOM)
        .map_or(("", source), |body| ("\u{feff}", body));
    // Rename the key on the existing node so section comments and inline
    // tables survive edits to the settings inside it.
    let renamed = before
        .get("duplicates")
        .filter(|_| {
            !before.contains_key("duplication")
                && after.contains_key("duplication")
                && !after.contains_key("duplicates")
        })
        .map(|section| {
            let mut keys = before.clone();
            keys.remove("duplicates");
            keys.insert("duplication".into(), section.clone());
            keys
        });
    let before = renamed.as_ref().unwrap_or(before);
    let rendered = match format {
        ConfigFormat::Json => {
            let root = CstRootNode::parse(body, &crate::jsonc::parse_options())
                .map_err(ConfigWriteError::JsonParse)?;
            let object = root.object_value().ok_or_else(invalid_shape)?;
            if renamed.is_some() {
                match object
                    .get("duplicates")
                    .and_then(|property| property.name())
                    .ok_or_else(invalid_shape)?
                {
                    ObjectPropName::String(key) => key.set_raw_value(r#""duplication""#.into()),
                    ObjectPropName::Word(key) => key.set_raw_value("duplication".into()),
                }
            }
            edit_json(&object, before, after)?;
            root.to_string()
        }
        ConfigFormat::Toml => {
            let mut doc = parse_toml_document(body)?;
            if renamed.is_some() {
                let (old, value) = doc
                    .as_table_mut()
                    .remove_entry("duplicates")
                    .ok_or_else(invalid_shape)?;
                let key = toml_edit::Key::new("duplication")
                    .with_leaf_decor(old.leaf_decor().clone())
                    .with_dotted_decor(old.dotted_decor().clone());
                doc.as_table_mut().insert_formatted(&key, value);
            }
            edit_table(doc.as_table_mut(), before, after)?;
            doc.to_string()
        }
    };
    Ok(format!("{bom}{}", preserve_line_endings(&rendered, body)))
}

fn invalid_shape() -> ConfigWriteError {
    ConfigWriteError::InvalidShape("config structure changed during migration".into())
}

fn edit_json(
    object: &CstObject,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
) -> ConfigWriteResult<()> {
    if object.properties().len() != before.len() {
        return Err(ConfigWriteError::InvalidShape(
            "duplicate config keys".into(),
        ));
    }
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
                )?;
            }
            (Some(Value::Array(old)), Value::Array(new)) if object_array(old, new) => {
                let array = object.array_value(key).ok_or_else(invalid_shape)?;
                for ((left, right), node) in old.iter().zip(new).zip(array.elements()) {
                    if let (Value::Object(a), Value::Object(b)) = (left, right) {
                        edit_json(&node.as_object().ok_or_else(invalid_shape)?, a, b)?;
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

fn edit_table(
    table: &mut dyn TableLike,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
) -> ConfigWriteResult<()> {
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
                edit_table(child, old, new)?;
            }
            (Some(Value::Array(old)), Value::Array(new)) if object_array(old, new) => {
                let items = table.get_mut(key).ok_or_else(invalid_shape)?;
                for (i, (left, right)) in old.iter().zip(new).enumerate() {
                    if let (Value::Object(a), Value::Object(b)) = (left, right) {
                        let child = items
                            .get_mut(i)
                            .and_then(toml_edit::Item::as_table_like_mut)
                            .ok_or_else(invalid_shape)?;
                        edit_table(child, a, b)?;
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
