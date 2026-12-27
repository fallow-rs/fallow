//! Identify the coverage format without a tree of scripts, functions or ranges.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

pub(super) fn looks_like_istanbul(path: &Path, json: Option<&str>) -> bool {
    json.and_then(probe).unwrap_or_else(|| {
        path.file_name()
            .is_some_and(|name| name == "coverage-final.json")
    })
}

fn probe(json: &str) -> Option<bool> {
    let mut parser = serde_json::Deserializer::from_str(json);
    let shape = Probe::Root.deserialize(&mut parser).ok()?;
    parser.end().ok()?;
    Some(shape == Shape::Istanbul)
}

#[derive(PartialEq, Eq)]
enum Shape {
    Array,
    Istanbul,
    Other,
}

enum Probe {
    Root,
    Entry,
    Ignore,
}

impl<'de> DeserializeSeed<'de> for Probe {
    type Value = Shape;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Shape, D::Error> {
        // Even discarded values must pass the JSON number, Unicode and depth checks.
        // deserialize_ignored_any skips those checks on nested values.
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Probe {
    type Value = Shape;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Shape, M::Error> {
        match self {
            Self::Root => root_shape(map),
            Self::Entry => entry_shape(map),
            Self::Ignore => {
                while map.next_key::<IgnoredAny>()?.is_some() {
                    map.next_value_seed(Self::Ignore)?;
                }
                Ok(Shape::Other)
            }
        }
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Shape, S::Error> {
        while seq.next_element_seed(Self::Ignore)?.is_some() {}
        Ok(Shape::Array)
    }

    fn visit_unit<E>(self) -> Result<Shape, E> {
        Ok(Shape::Other)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Shape, E> {
        Ok(Shape::Other)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Shape, E> {
        Ok(Shape::Other)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Shape, E> {
        Ok(Shape::Other)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Shape, E> {
        Ok(Shape::Other)
    }

    fn visit_str<E>(self, _: &str) -> Result<Shape, E> {
        Ok(Shape::Other)
    }
}

fn root_shape<'de, M: MapAccess<'de>>(mut map: M) -> Result<Shape, M::Error> {
    // A duplicate key replaces the earlier value, including a previous result array.
    let mut entries = BTreeMap::new();
    while let Some(key) = map.next_key::<String>()? {
        entries.insert(key, map.next_value_seed(Probe::Entry)?);
    }
    if entries.get("result") == Some(&Shape::Array) {
        return Ok(Shape::Other);
    }
    if entries.is_empty() || entries.values().any(|entry| *entry == Shape::Istanbul) {
        return Ok(Shape::Istanbul);
    }
    Ok(Shape::Other)
}

fn entry_shape<'de, M: MapAccess<'de>>(mut map: M) -> Result<Shape, M::Error> {
    const KEYS: [&str; 7] = ["path", "statementMap", "fnMap", "branchMap", "s", "f", "b"];
    let mut present = [false; KEYS.len()];
    while let Some(key) = map.next_key::<String>()? {
        if let Some(index) = KEYS.iter().position(|&required| required == key) {
            present[index] = true;
        }
        map.next_value_seed(Probe::Ignore)?;
    }
    Ok(if present.into_iter().all(|found| found) {
        Shape::Istanbul
    } else {
        Shape::Other
    })
}

#[cfg(test)]
mod tests {
    use super::{looks_like_istanbul, probe};
    use std::path::Path;

    #[test]
    fn result_array_takes_precedence_over_a_complete_istanbul_entry() {
        let entry =
            r#"{"path":null,"statementMap":{},"fnMap":[],"branchMap":{},"s":0,"f":false,"b":1}"#;
        for (fields, expected) in [
            (format!(r#""meta":null,"a":{entry}"#), true),
            (format!(r#""a":{entry},"result":[]"#), false),
            (format!(r#""result":[],"a":{entry}"#), false),
            (format!(r#""result":[],"result":{entry}"#), true),
            (format!(r#""a":{entry},"a":null"#), false),
            (format!(r#""a":{{"nested":{entry}}}"#), false),
        ] {
            assert_eq!(probe(&format!("{{{fields}}}")), Some(expected), "{fields}");
        }
        let partial =
            r#"{"a":{"path":1,"statementMap":2,"fnMap":3,"branchMap":4,"s":5,"f":6,"f":7}}"#;
        assert_eq!(probe(partial), Some(false));
    }

    #[test]
    fn only_a_failed_probe_uses_the_filename() {
        let path = Path::new("coverage-final.json");
        for json in ["null", "[]", "true", "42", r#"{"result":null}"#] {
            assert!(!looks_like_istanbul(path, Some(json)), "{json}");
        }
        for json in [
            r#"{"result":[]} trailing"#,
            r#"{"result":[{"count":1e999}]}"#,
            r#"{"result":[{"url":"\uD800"}]}"#,
        ] {
            assert!(looks_like_istanbul(path, Some(json)), "{json}");
            assert!(
                !looks_like_istanbul(Path::new("v8.json"), Some(json)),
                "{json}"
            );
        }
    }
}
