//! Streaming JSON serializer that strips project-root prefixes in flight.
//!
//! Avoids materializing an intermediate `serde_json::Value` tree for large
//! reports while preserving the exact string-stripping semantics of
//! [`crate::strip_root_prefix`] (including leaving `request_outcomes`
//! untouched).

use std::io;

use serde::ser::{
    self, Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant, Serializer,
};

use crate::json_paths::{RootPrefix, VERBATIM_KEY, strip_root_prefix_str};

/// Serialize `value` as JSON into `writer`, stripping `root_prefix` from every
/// string value outside `request_outcomes`.
///
/// Matches `serde_json::to_value` + [`crate::strip_root_prefix`] +
/// `serde_json::to_writer` byte-for-byte for envelopes that contain no
/// `shared_state` field.
///
/// # Errors
///
/// Returns a `serde_json::Error` if serialization or writing to `writer` fails.
pub fn serialize_json_stripping_root_prefix<T, W>(
    writer: W,
    value: &T,
    root_prefix: &str,
    pretty: bool,
) -> Result<(), serde_json::Error>
where
    T: Serialize + ?Sized,
    W: io::Write,
{
    let prefix = RootPrefix::new(root_prefix);
    if pretty {
        let mut inner = serde_json::Serializer::pretty(writer);
        value.serialize(StrippingSerializer {
            actions: None,
            inner: &mut inner,
            prefix: &prefix,
            verbatim: false,
        })
    } else {
        let mut inner = serde_json::Serializer::new(writer);
        value.serialize(StrippingSerializer {
            actions: None,
            inner: &mut inner,
            prefix: &prefix,
            verbatim: false,
        })
    }
}

/// Apply the same path rules to a field of a larger document.
pub fn relative<'a, T: Serialize + ?Sized>(
    value: &'a T,
    prefix: &'a RootPrefix<'a>,
) -> impl Serialize + 'a {
    StrippingValue {
        value,
        prefix,
        verbatim: false,
    }
}

/// Replace the top-level `actions` field of a finding with its report actions.
/// The caller has already normalized the strings in those actions.
pub fn serialize_finding<S: Serializer, T: Serialize>(
    value: &T,
    prefix: &RootPrefix<'_>,
    actions: &serde_json::Value,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    value.serialize(StrippingSerializer {
        inner: serializer,
        prefix,
        verbatim: false,
        actions: Some(actions),
    })
}

struct StrippingSerializer<'p, S> {
    actions: Option<&'p serde_json::Value>,
    inner: S,
    prefix: &'p RootPrefix<'p>,
    verbatim: bool,
}

impl<'p, S: Serializer> Serializer for StrippingSerializer<'p, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = StrippingSeq<'p, S::SerializeSeq>;
    type SerializeTuple = StrippingTuple<'p, S::SerializeTuple>;
    type SerializeTupleStruct = StrippingTupleStruct<'p, S::SerializeTupleStruct>;
    type SerializeTupleVariant = StrippingTupleVariant<'p, S::SerializeTupleVariant>;
    type SerializeMap = StrippingMap<'p, S::SerializeMap>;
    type SerializeStruct = StrippingStruct<'p, S::SerializeStruct>;
    type SerializeStructVariant = StrippingStructVariant<'p, S::SerializeStructVariant>;

    fn serialize_bool(self, v: bool) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_bool(v)
    }

    fn serialize_i8(self, v: i8) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_i8(v)
    }

    fn serialize_i16(self, v: i16) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_i16(v)
    }

    fn serialize_i32(self, v: i32) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_i32(v)
    }

    fn serialize_i64(self, v: i64) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_i64(v)
    }

    fn serialize_i128(self, v: i128) -> Result<Self::Ok, Self::Error> {
        if let Ok(small) = i64::try_from(v) {
            self.inner.serialize_i64(small)
        } else if let Ok(small) = u64::try_from(v) {
            self.inner.serialize_u64(small)
        } else {
            Err(ser::Error::custom("number out of range"))
        }
    }

    fn serialize_u8(self, v: u8) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_u8(v)
    }

    fn serialize_u16(self, v: u16) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_u16(v)
    }

    fn serialize_u32(self, v: u32) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_u32(v)
    }

    fn serialize_u64(self, v: u64) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_u64(v)
    }

    fn serialize_u128(self, v: u128) -> Result<Self::Ok, Self::Error> {
        u64::try_from(v).map_or_else(
            |_| Err(ser::Error::custom("number out of range")),
            |small| self.inner.serialize_u64(small),
        )
    }

    fn serialize_f32(self, v: f32) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_f64(f64::from(v))
    }

    fn serialize_f64(self, v: f64) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_f64(v)
    }

    fn serialize_char(self, v: char) -> Result<Self::Ok, Self::Error> {
        if self.verbatim {
            return self.inner.serialize_char(v);
        }
        let mut buf = [0_u8; 4];
        let text = v.encode_utf8(&mut buf);
        self.serialize_str(text)
    }

    fn serialize_str(self, v: &str) -> Result<Self::Ok, Self::Error> {
        if self.verbatim {
            return self.inner.serialize_str(v);
        }
        let stripped = strip_root_prefix_str(v, self.prefix);
        self.inner.serialize_str(&stripped)
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_bytes(v)
    }

    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_none()
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        let prefix = self.prefix;
        let verbatim = self.verbatim;
        self.inner.serialize_some(&StrippingValue {
            value,
            prefix,
            verbatim,
        })
    }

    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_unit()
    }

    fn serialize_unit_struct(self, name: &'static str) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_unit_struct(name)
    }

    fn serialize_unit_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        if self.verbatim {
            return self
                .inner
                .serialize_unit_variant(name, variant_index, variant);
        }
        let stripped = strip_root_prefix_str(variant, self.prefix);
        if stripped.as_ref() == variant {
            self.inner
                .serialize_unit_variant(name, variant_index, variant)
        } else {
            self.inner.serialize_str(&stripped)
        }
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        let prefix = self.prefix;
        let verbatim = self.verbatim;
        self.inner.serialize_newtype_struct(
            name,
            &StrippingValue {
                value,
                prefix,
                verbatim,
            },
        )
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        let prefix = self.prefix;
        let verbatim = self.verbatim || variant == VERBATIM_KEY;
        self.inner.serialize_newtype_variant(
            name,
            variant_index,
            variant,
            &StrippingValue {
                value,
                prefix,
                verbatim,
            },
        )
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        let prefix = self.prefix;
        let verbatim = self.verbatim;
        Ok(StrippingSeq {
            inner: self.inner.serialize_seq(len)?,
            prefix,
            verbatim,
        })
    }

    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        let prefix = self.prefix;
        let verbatim = self.verbatim;
        Ok(StrippingTuple {
            inner: self.inner.serialize_tuple(len)?,
            prefix,
            verbatim,
        })
    }

    fn serialize_tuple_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        let prefix = self.prefix;
        let verbatim = self.verbatim;
        Ok(StrippingTupleStruct {
            inner: self.inner.serialize_tuple_struct(name, len)?,
            prefix,
            verbatim,
        })
    }

    fn serialize_tuple_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        let prefix = self.prefix;
        let verbatim = self.verbatim || variant == VERBATIM_KEY;
        Ok(StrippingTupleVariant {
            inner: self
                .inner
                .serialize_tuple_variant(name, variant_index, variant, len)?,
            prefix,
            verbatim,
        })
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        let prefix = self.prefix;
        let verbatim = self.verbatim;
        Ok(StrippingMap {
            actions: self.actions,
            inner: self.inner.serialize_map(len)?,
            prefix,
            verbatim,
            next_value_verbatim: false,
        })
    }

    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        let prefix = self.prefix;
        let verbatim = self.verbatim;
        Ok(StrippingStruct {
            actions: self.actions,
            inner: self.inner.serialize_struct(name, len)?,
            prefix,
            verbatim,
        })
    }

    fn serialize_struct_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        let prefix = self.prefix;
        let verbatim = self.verbatim || variant == VERBATIM_KEY;
        Ok(StrippingStructVariant {
            inner: self
                .inner
                .serialize_struct_variant(name, variant_index, variant, len)?,
            prefix,
            verbatim,
        })
    }
}

struct StrippingValue<'p, T: ?Sized> {
    value: &'p T,
    prefix: &'p RootPrefix<'p>,
    verbatim: bool,
}

impl<T: Serialize + ?Sized> Serialize for StrippingValue<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.value.serialize(StrippingSerializer {
            actions: None,
            inner: serializer,
            prefix: self.prefix,
            verbatim: self.verbatim,
        })
    }
}

struct StrippingSeq<'p, S> {
    inner: S,
    prefix: &'p RootPrefix<'p>,
    verbatim: bool,
}

impl<S: SerializeSeq> SerializeSeq for StrippingSeq<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.inner.serialize_element(&StrippingValue {
            value,
            prefix: self.prefix,
            verbatim: self.verbatim,
        })
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct StrippingTuple<'p, S> {
    inner: S,
    prefix: &'p RootPrefix<'p>,
    verbatim: bool,
}

impl<S: SerializeTuple> SerializeTuple for StrippingTuple<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.inner.serialize_element(&StrippingValue {
            value,
            prefix: self.prefix,
            verbatim: self.verbatim,
        })
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct StrippingTupleStruct<'p, S> {
    inner: S,
    prefix: &'p RootPrefix<'p>,
    verbatim: bool,
}

impl<S: SerializeTupleStruct> SerializeTupleStruct for StrippingTupleStruct<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.inner.serialize_field(&StrippingValue {
            value,
            prefix: self.prefix,
            verbatim: self.verbatim,
        })
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct StrippingTupleVariant<'p, S> {
    inner: S,
    prefix: &'p RootPrefix<'p>,
    verbatim: bool,
}

impl<S: SerializeTupleVariant> SerializeTupleVariant for StrippingTupleVariant<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        self.inner.serialize_field(&StrippingValue {
            value,
            prefix: self.prefix,
            verbatim: self.verbatim,
        })
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct StrippingMap<'p, S> {
    actions: Option<&'p serde_json::Value>,
    inner: S,
    prefix: &'p RootPrefix<'p>,
    verbatim: bool,
    next_value_verbatim: bool,
}

impl<S: SerializeMap> SerializeMap for StrippingMap<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Self::Error> {
        self.next_value_verbatim = key.serialize(KeyMatcher::Verbatim).unwrap_or(false);
        self.inner.serialize_key(key)
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        let verbatim = self.verbatim || self.next_value_verbatim;
        self.next_value_verbatim = false;
        self.inner.serialize_value(&StrippingValue {
            value,
            prefix: self.prefix,
            verbatim,
        })
    }

    fn serialize_entry<K: Serialize + ?Sized, V: Serialize + ?Sized>(
        &mut self,
        key: &K,
        value: &V,
    ) -> Result<(), Self::Error> {
        if let Some(actions) = self.actions
            && key.serialize(KeyMatcher::Actions).unwrap_or(false)
        {
            return self.inner.serialize_entry(key, actions);
        }
        let is_verbatim = key.serialize(KeyMatcher::Verbatim).unwrap_or(false);
        self.inner.serialize_entry(
            key,
            &StrippingValue {
                value,
                prefix: self.prefix,
                verbatim: self.verbatim || is_verbatim,
            },
        )
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct StrippingStruct<'p, S> {
    actions: Option<&'p serde_json::Value>,
    inner: S,
    prefix: &'p RootPrefix<'p>,
    verbatim: bool,
}

impl<S: SerializeStruct> SerializeStruct for StrippingStruct<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        if key == "actions"
            && let Some(actions) = self.actions
        {
            return self.inner.serialize_field(key, actions);
        }
        self.inner.serialize_field(
            key,
            &StrippingValue {
                value,
                prefix: self.prefix,
                verbatim: self.verbatim || key == VERBATIM_KEY,
            },
        )
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct StrippingStructVariant<'p, S> {
    inner: S,
    prefix: &'p RootPrefix<'p>,
    verbatim: bool,
}

impl<S: SerializeStructVariant> SerializeStructVariant for StrippingStructVariant<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.inner.serialize_field(
            key,
            &StrippingValue {
                value,
                prefix: self.prefix,
                verbatim: self.verbatim || key == VERBATIM_KEY,
            },
        )
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

enum KeyMatcher {
    Verbatim,
    Actions,
}

impl Serializer for KeyMatcher {
    type Ok = bool;
    type Error = KeyMatchError;
    type SerializeSeq = ser::Impossible<bool, KeyMatchError>;
    type SerializeTuple = ser::Impossible<bool, KeyMatchError>;
    type SerializeTupleStruct = ser::Impossible<bool, KeyMatchError>;
    type SerializeTupleVariant = ser::Impossible<bool, KeyMatchError>;
    type SerializeMap = ser::Impossible<bool, KeyMatchError>;
    type SerializeStruct = ser::Impossible<bool, KeyMatchError>;
    type SerializeStructVariant = ser::Impossible<bool, KeyMatchError>;

    fn serialize_bool(self, _: bool) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_i8(self, _: i8) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_i16(self, _: i16) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_i32(self, _: i32) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_i64(self, _: i64) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_u8(self, _: u8) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_u16(self, _: u16) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_u32(self, _: u32) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_u64(self, _: u64) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_f32(self, _: f32) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_f64(self, _: f64) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_char(self, _: char) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_str(self, v: &str) -> Result<bool, KeyMatchError> {
        // The check serializer handles the typed inventory separately.
        // Other map values named `shared_state` keep their literal strings.
        Ok(match self {
            Self::Verbatim => matches!(v, VERBATIM_KEY | "shared_state"),
            Self::Actions => v == "actions",
        })
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_none(self) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<bool, KeyMatchError> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<bool, KeyMatchError> {
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<bool, KeyMatchError> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<bool, KeyMatchError> {
        Ok(false)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, KeyMatchError> {
        Err(KeyMatchError)
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, KeyMatchError> {
        Err(KeyMatchError)
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, KeyMatchError> {
        Err(KeyMatchError)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, KeyMatchError> {
        Err(KeyMatchError)
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, KeyMatchError> {
        Err(KeyMatchError)
    }
    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, KeyMatchError> {
        Err(KeyMatchError)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, KeyMatchError> {
        Err(KeyMatchError)
    }
}

#[derive(Debug)]
struct KeyMatchError;

impl std::fmt::Display for KeyMatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("non-string map key")
    }
}

impl std::error::Error for KeyMatchError {}

impl ser::Error for KeyMatchError {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Self
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Serialize;

    use super::*;
    use crate::strip_root_prefix;

    #[derive(Serialize)]
    struct FlattenedInner {
        path: String,
        items: Vec<String>,
        note: String,
    }

    #[derive(Serialize)]
    struct OuterDoc {
        kind: &'static str,
        #[serde(flatten)]
        inner: FlattenedInner,
        request_outcomes: BTreeMap<String, BTreeMap<String, String>>,
        trailing: String,
    }

    fn assert_matches_dom_strip<T: Serialize>(value: &T, root_prefix: &str) {
        for pretty in [false, true] {
            let mut dom = serde_json::to_value(value).expect("to_value");
            strip_root_prefix(&mut dom, root_prefix);
            let expected = if pretty {
                serde_json::to_string_pretty(&dom).expect("to_string_pretty")
            } else {
                serde_json::to_string(&dom).expect("to_string")
            };

            let mut buf = Vec::new();
            serialize_json_stripping_root_prefix(&mut buf, value, root_prefix, pretty)
                .expect("stream serialize");
            let actual = String::from_utf8(buf).expect("valid utf-8");
            assert_eq!(actual, expected, "mismatch for pretty={pretty}");
        }
    }

    #[test]
    fn matches_dom_strip_for_flattened_structs_and_request_outcomes() {
        let mut outcome = BTreeMap::new();
        outcome.insert(
            "requested".to_string(),
            "/project/out/results.sarif".to_string(),
        );
        outcome.insert(
            "message".to_string(),
            "failed to write '/project/out/results.sarif'".to_string(),
        );
        let mut outcomes = BTreeMap::new();
        outcomes.insert("sarif-file".to_string(), outcome);

        let doc = OuterDoc {
            kind: "dupes",
            inner: FlattenedInner {
                path: "/project/src/app.ts".to_string(),
                items: vec![
                    "/project/src/a.ts".to_string(),
                    "See /project/src/b.ts and (/project/src/c.ts)".to_string(),
                    "x/project/src/keep.ts".to_string(),
                ],
                note: "C:\\project\\app\\[id]\\page.tsx".to_string(),
            },
            request_outcomes: outcomes,
            trailing: "/project/end.ts".to_string(),
        };

        assert_matches_dom_strip(&doc, "/project/");
    }

    #[test]
    fn matches_dom_strip_for_windows_paths_and_brackets() {
        let mut map = BTreeMap::new();
        map.insert("a", "C:\\repo\\app\\blog\\[id]\\page.tsx");
        map.insert("b", "See C:\\repo\\src\\a.ts and C:\\repo\\b.ts");
        map.insert("request_outcomes", "C:\\repo\\keep\\verbatim.ts");
        assert_matches_dom_strip(&map, "C:/repo/");
    }

    #[test]
    fn matches_dom_for_f32_and_rejects_out_of_range_u128() {
        #[derive(Serialize)]
        struct NumericDoc {
            ratio: f32,
            small_u128: u128,
        }
        assert_matches_dom_strip(
            &NumericDoc {
                ratio: 0.1_f32,
                small_u128: 42,
            },
            "/project/",
        );

        let mut buf = Vec::new();
        assert!(
            serialize_json_stripping_root_prefix(&mut buf, &u128::MAX, "/project/", false).is_err()
        );
    }
}
