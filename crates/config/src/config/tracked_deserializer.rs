//! Path-tracking serde deserializer over `&serde_json::Value`.
//!
//! Records the dotted/indexed key path (for example `rules.unused-export` or
//! `overrides[0].files`) when deserialization fails so config error messages
//! identify the failing key.

use serde::de::{
    self, DeserializeOwned, DeserializeSeed, Deserializer, EnumAccess, MapAccess, SeqAccess,
    VariantAccess, Visitor,
};
use serde_json::Value;

#[derive(Debug, Clone)]
enum PathSegment {
    Key(String),
    Index(usize),
}

fn format_path(segments: &[PathSegment]) -> Option<String> {
    if segments.is_empty() {
        return None;
    }
    let mut out = String::new();
    for segment in segments {
        match segment {
            PathSegment::Key(key) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(key);
            }
            PathSegment::Index(idx) => {
                use std::fmt::Write as _;
                let _ = write!(out, "[{idx}]");
            }
        }
    }
    Some(out)
}

/// Deserialize `value` into `T`, returning the failing key path alongside any
/// deserialization error.
pub(super) fn deserialize_with_path<T: DeserializeOwned>(
    value: &Value,
) -> Result<T, (Option<String>, serde_json::Error)> {
    let mut path = Vec::new();
    let mut error_path = None;
    let deserializer = TrackedDeserializer {
        value,
        path: &mut path,
        error_path: &mut error_path,
    };
    T::deserialize(deserializer).map_err(|err| {
        let recorded = error_path
            .as_deref()
            .and_then(format_path)
            .or_else(|| format_path(&path));
        (recorded, err)
    })
}

struct TrackedDeserializer<'a, 'de> {
    value: &'de Value,
    path: &'a mut Vec<PathSegment>,
    error_path: &'a mut Option<Vec<PathSegment>>,
}

impl<'de> TrackedDeserializer<'_, 'de> {
    fn record_on_err<T>(
        &mut self,
        result: Result<T, serde_json::Error>,
    ) -> Result<T, serde_json::Error> {
        if result.is_err() && self.error_path.is_none() {
            *self.error_path = Some(self.path.clone());
        }
        result
    }

    fn visit_array<V: Visitor<'de>>(
        mut self,
        seq: &'de [Value],
        visitor: V,
    ) -> Result<V::Value, serde_json::Error> {
        let len = seq.len();
        let mut access = TrackedSeqAccess {
            iter: seq.iter().enumerate(),
            path: self.path,
            error_path: self.error_path,
        };
        let result = visitor.visit_seq(&mut access);
        let remaining = access.iter.len();
        match result {
            Ok(value) if remaining == 0 => Ok(value),
            Ok(_) => self.record_on_err(Err(de::Error::invalid_length(
                len,
                &"fewer elements in array",
            ))),
            Err(err) => self.record_on_err(Err(err)),
        }
    }

    fn visit_object<V: Visitor<'de>>(
        mut self,
        map: &'de serde_json::Map<String, Value>,
        visitor: V,
    ) -> Result<V::Value, serde_json::Error> {
        let len = map.len();
        let mut access = TrackedMapAccess {
            iter: map.iter(),
            pending_value: None,
            path: self.path,
            error_path: self.error_path,
        };
        let result = visitor.visit_map(&mut access);
        let remaining = access.iter.len();
        match result {
            Ok(value) if remaining == 0 => Ok(value),
            Ok(_) => self.record_on_err(Err(de::Error::invalid_length(
                len,
                &"fewer elements in map",
            ))),
            Err(err) => self.record_on_err(Err(err)),
        }
    }
}

macro_rules! delegate_leaf {
    ($($method:ident),* $(,)?) => {
        $(
            fn $method<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
                let result = self.value.$method(visitor);
                self.record_on_err(result)
            }
        )*
    };
}

impl<'de> Deserializer<'de> for TrackedDeserializer<'_, 'de> {
    type Error = serde_json::Error;

    delegate_leaf!(
        deserialize_bool,
        deserialize_i8,
        deserialize_i16,
        deserialize_i32,
        deserialize_i64,
        deserialize_i128,
        deserialize_u8,
        deserialize_u16,
        deserialize_u32,
        deserialize_u64,
        deserialize_u128,
        deserialize_f32,
        deserialize_f64,
        deserialize_char,
        deserialize_str,
        deserialize_string,
        deserialize_bytes,
        deserialize_byte_buf,
        deserialize_unit,
        deserialize_identifier,
        deserialize_ignored_any,
    );

    fn deserialize_any<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.value {
            Value::Object(map) => self.visit_object(map, visitor),
            Value::Array(seq) => self.visit_array(seq, visitor),
            _ => {
                let result = self.value.deserialize_any(visitor);
                self.record_on_err(result)
            }
        }
    }

    fn deserialize_option<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.value {
            Value::Null => {
                let result = visitor.visit_none();
                self.record_on_err(result)
            }
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        mut self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        let result = self.value.deserialize_unit_struct(name, visitor);
        self.record_on_err(result)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        if let Value::Array(seq) = self.value {
            self.visit_array(seq, visitor)
        } else {
            let result = self.value.deserialize_seq(visitor);
            self.record_on_err(result)
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(mut self, visitor: V) -> Result<V::Value, Self::Error> {
        if let Value::Object(map) = self.value {
            self.visit_object(map, visitor)
        } else {
            let result = self.value.deserialize_map(visitor);
            self.record_on_err(result)
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        mut self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        if let Value::Object(map) = self.value {
            self.visit_object(map, visitor)
        } else {
            let result = self.value.deserialize_struct(name, fields, visitor);
            self.record_on_err(result)
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        mut self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        if let Value::Object(map) = self.value
            && map.len() == 1
            && let Some((key, val)) = map.iter().next()
        {
            let result = visitor.visit_enum(TrackedEnumAccess {
                key,
                value: val,
                path: self.path,
                error_path: self.error_path,
            });
            if result.is_err() && self.error_path.is_none() {
                *self.error_path = Some(self.path.clone());
            }
            return result;
        }
        let result = self.value.deserialize_enum(name, variants, visitor);
        self.record_on_err(result)
    }
}

struct TrackedMapAccess<'a, 'de> {
    iter: serde_json::map::Iter<'de>,
    pending_value: Option<(&'de str, &'de Value)>,
    path: &'a mut Vec<PathSegment>,
    error_path: &'a mut Option<Vec<PathSegment>>,
}

impl<'de> MapAccess<'de> for TrackedMapAccess<'_, 'de> {
    type Error = serde_json::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        let Some((key, value)) = self.iter.next() else {
            return Ok(None);
        };
        self.pending_value = Some((key.as_str(), value));
        let key_de = de::value::BorrowedStrDeserializer::<serde_json::Error>::new(key.as_str());
        let result = seed.deserialize(key_de);
        if result.is_err() && self.error_path.is_none() {
            *self.error_path = Some(self.path.clone());
        }
        result.map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, Self::Error> {
        let (key, value) = self
            .pending_value
            .take()
            .ok_or_else(|| de::Error::custom("value is missing"))?;
        self.path.push(PathSegment::Key(key.to_owned()));
        let result = seed.deserialize(TrackedDeserializer {
            value,
            path: self.path,
            error_path: self.error_path,
        });
        if result.is_err() && self.error_path.is_none() {
            *self.error_path = Some(self.path.clone());
        }
        self.path.pop();
        result
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.iter.len())
    }
}

struct TrackedSeqAccess<'a, 'de> {
    iter: std::iter::Enumerate<std::slice::Iter<'de, Value>>,
    path: &'a mut Vec<PathSegment>,
    error_path: &'a mut Option<Vec<PathSegment>>,
}

impl<'de> SeqAccess<'de> for TrackedSeqAccess<'_, 'de> {
    type Error = serde_json::Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Self::Error> {
        let Some((idx, value)) = self.iter.next() else {
            return Ok(None);
        };
        self.path.push(PathSegment::Index(idx));
        let result = seed.deserialize(TrackedDeserializer {
            value,
            path: self.path,
            error_path: self.error_path,
        });
        if result.is_err() && self.error_path.is_none() {
            *self.error_path = Some(self.path.clone());
        }
        self.path.pop();
        result.map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.iter.len())
    }
}

struct TrackedEnumAccess<'a, 'de> {
    key: &'de str,
    value: &'de Value,
    path: &'a mut Vec<PathSegment>,
    error_path: &'a mut Option<Vec<PathSegment>>,
}

impl<'a, 'de> EnumAccess<'de> for TrackedEnumAccess<'a, 'de> {
    type Error = serde_json::Error;
    type Variant = TrackedVariantAccess<'a, 'de>;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), Self::Error> {
        let key_de = de::value::BorrowedStrDeserializer::<serde_json::Error>::new(self.key);
        let variant = seed.deserialize(key_de)?;
        Ok((
            variant,
            TrackedVariantAccess {
                key: self.key,
                value: self.value,
                path: self.path,
                error_path: self.error_path,
            },
        ))
    }
}

struct TrackedVariantAccess<'a, 'de> {
    key: &'de str,
    value: &'de Value,
    path: &'a mut Vec<PathSegment>,
    error_path: &'a mut Option<Vec<PathSegment>>,
}

impl<'de> VariantAccess<'de> for TrackedVariantAccess<'_, 'de> {
    type Error = serde_json::Error;

    fn unit_variant(self) -> Result<(), Self::Error> {
        de::Deserialize::deserialize(self.value)
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(
        self,
        seed: T,
    ) -> Result<T::Value, Self::Error> {
        self.path.push(PathSegment::Key(self.key.to_owned()));
        let result = seed.deserialize(TrackedDeserializer {
            value: self.value,
            path: self.path,
            error_path: self.error_path,
        });
        if result.is_err() && self.error_path.is_none() {
            *self.error_path = Some(self.path.clone());
        }
        self.path.pop();
        result
    }

    fn tuple_variant<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.path.push(PathSegment::Key(self.key.to_owned()));
        let result = TrackedDeserializer {
            value: self.value,
            path: self.path,
            error_path: self.error_path,
        }
        .deserialize_seq(visitor);
        self.path.pop();
        result
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.path.push(PathSegment::Key(self.key.to_owned()));
        let result = TrackedDeserializer {
            value: self.value,
            path: self.path,
            error_path: self.error_path,
        }
        .deserialize_struct("", fields, visitor);
        self.path.pop();
        result
    }
}
