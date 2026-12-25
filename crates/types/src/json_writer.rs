//! The output side of every JSON report: one serializer type, one writer type.
//!
//! `serde` compiles one copy of each report type per pair of writer and
//! formatter. Reports always serialize as compact JSON into [`JsonOut`], which
//! indents the bytes on their way to the sink when a report asks for it.
//!
//! This module lives in `fallow-types` so it compiles at the release
//! optimization level while cold formatting code in `fallow-output` compiles
//! for size.

use std::io::{self, Write};

use memchr::memchr2;
use serde::ser::{
    self, Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant, Serializer,
};

const STREAM_BUFFER_BYTES: usize = 64 * 1024;

/// The buffered writer behind every report serializer.
pub struct JsonOut<'w> {
    bytes: Vec<u8>,
    limit: usize,
    indenter: Option<Indenter>,
    sink: Option<&'w mut (dyn Write + 'w)>,
}

impl<'w> JsonOut<'w> {
    /// Send the bytes to `sink` each time the buffer is full, and indent them
    /// when `pretty` is set.
    ///
    /// A drop does not send the rest. Call [`Self::finish`] on success, so
    /// that a failed report writes no further bytes.
    pub fn stream(sink: &'w mut (dyn Write + 'w), pretty: bool) -> Self {
        Self {
            bytes: Vec::with_capacity(STREAM_BUFFER_BYTES),
            limit: STREAM_BUFFER_BYTES,
            indenter: pretty.then(Indenter::default),
            sink: Some(sink),
        }
    }

    fn into_memory() -> Self {
        Self {
            bytes: Vec::with_capacity(STREAM_BUFFER_BYTES),
            limit: usize::MAX,
            indenter: None,
            sink: None,
        }
    }

    /// Send the remaining bytes and flush the sink.
    pub fn finish(mut self) -> serde_json::Result<()> {
        self.flush().map_err(serde_json::Error::io)
    }

    fn drain(&mut self) -> io::Result<()> {
        let Some(sink) = &mut self.sink else {
            return Ok(());
        };
        match &mut self.indenter {
            Some(indenter) => indenter.write(&self.bytes, *sink)?,
            None => sink.write_all(&self.bytes)?,
        }
        self.bytes.clear();
        Ok(())
    }

    #[cold]
    fn spill(&mut self, data: &[u8]) -> io::Result<()> {
        self.drain()?;
        self.bytes.extend_from_slice(data);
        if self.bytes.len() >= self.limit {
            self.drain()?;
        }
        Ok(())
    }

    #[inline]
    fn push_raw(&mut self, data: &[u8]) -> serde_json::Result<()> {
        self.write_all(data).map_err(serde_json::Error::io)
    }
}

impl Write for JsonOut<'_> {
    #[inline]
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.write_all(data)?;
        Ok(data.len())
    }

    #[inline]
    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        if data.len() > self.limit - self.bytes.len() {
            return self.spill(data);
        }
        self.bytes.extend_from_slice(data);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.drain()?;
        self.sink.as_mut().map_or(Ok(()), |sink| sink.flush())
    }
}

/// Turns compact JSON into the layout of [`serde_json::ser::PrettyFormatter`].
///
/// The input arrives in pieces that can end at any byte, also inside a string
/// or an escape.
#[derive(Default)]
struct Indenter {
    out: Vec<u8>,
    depth: usize,
    /// The previous byte opened an array or an object. An empty one stays on
    /// one line.
    opened: bool,
    string: StringState,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum StringState {
    #[default]
    Outside,
    Inside,
    Escaped,
}

impl Indenter {
    fn write(&mut self, mut rest: &[u8], sink: &mut dyn Write) -> io::Result<()> {
        while let Some((&byte, tail)) = rest.split_first() {
            rest = match self.string {
                StringState::Outside => {
                    self.token(byte);
                    tail
                }
                StringState::Inside => self.string_part(rest),
                StringState::Escaped => {
                    self.out.push(byte);
                    self.string = StringState::Inside;
                    tail
                }
            };
            if self.out.len() >= STREAM_BUFFER_BYTES {
                sink.write_all(&self.out)?;
                self.out.clear();
            }
        }
        sink.write_all(&self.out)?;
        self.out.clear();
        Ok(())
    }

    /// Copy up to the next quote or backslash and return what follows it.
    fn string_part<'b>(&mut self, rest: &'b [u8]) -> &'b [u8] {
        let Some(at) = memchr2(b'"', b'\\', rest) else {
            self.out.extend_from_slice(rest);
            return &[];
        };
        self.string = if rest[at] == b'"' {
            StringState::Outside
        } else {
            StringState::Escaped
        };
        let (part, tail) = rest.split_at(at + 1);
        self.out.extend_from_slice(part);
        tail
    }

    #[inline]
    fn token(&mut self, byte: u8) {
        let closes = matches!(byte, b'}' | b']');
        if closes {
            self.depth -= 1;
        }
        if self.opened != closes {
            self.new_line();
        }
        self.opened = matches!(byte, b'{' | b'[');
        self.out.push(byte);
        match byte {
            b'"' => self.string = StringState::Inside,
            b'{' | b'[' => self.depth += 1,
            b',' => self.new_line(),
            b':' => self.out.push(b' '),
            _ => {}
        }
    }

    fn new_line(&mut self) {
        self.out.push(b'\n');
        self.out.resize(self.out.len() + self.depth * 2, b' ');
    }
}

/// Compact JSON serializer that keeps string escaping and primitive formatting
/// compiled inside `fallow-types` at the release optimization level.
struct CompactJsonSerializer<'a, 'w> {
    out: &'a mut JsonOut<'w>,
}

impl<'a, 'w> CompactJsonSerializer<'a, 'w> {
    fn new(out: &'a mut JsonOut<'w>) -> Self {
        Self { out }
    }

    fn write_raw(&mut self, bytes: &[u8]) -> serde_json::Result<()> {
        self.out.push_raw(bytes)
    }

    fn write_escaped_str(&mut self, value: &str) -> serde_json::Result<()> {
        write_json_str(self.out, value)
    }

    fn write_object_key(&mut self, first: &mut bool, key: &str) -> serde_json::Result<()> {
        let needs_comma = !*first;
        *first = false;
        let needed = key.len() + 3 + usize::from(needs_comma);
        if needed <= self.out.limit - self.out.bytes.len()
            && !key.bytes().any(|b| b < 0x20 || b == b'"' || b == b'\\')
        {
            if needs_comma {
                self.out.bytes.push(b',');
            }
            self.out.bytes.push(b'"');
            self.out.bytes.extend_from_slice(key.as_bytes());
            self.out.bytes.extend_from_slice(b"\":");
            return Ok(());
        }
        if needs_comma {
            self.write_raw(b",")?;
        }
        self.write_escaped_str(key)?;
        self.write_raw(b":")
    }
}

impl<'s, 'a, 'w> Serializer for &'s mut CompactJsonSerializer<'a, 'w> {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = SeqCompound<'s, 'a, 'w>;
    type SerializeTuple = SeqCompound<'s, 'a, 'w>;
    type SerializeTupleStruct = SeqCompound<'s, 'a, 'w>;
    type SerializeTupleVariant = VariantSeqCompound<'s, 'a, 'w>;
    type SerializeMap = MapCompound<'s, 'a, 'w>;
    type SerializeStruct = StructCompound<'s, 'a, 'w>;
    type SerializeStructVariant = VariantStructCompound<'s, 'a, 'w>;

    fn serialize_bool(self, v: bool) -> serde_json::Result<()> {
        self.write_raw(if v { b"true" } else { b"false" })
    }

    fn serialize_i8(self, v: i8) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_i8(v)
    }

    fn serialize_i16(self, v: i16) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_i16(v)
    }

    fn serialize_i32(self, v: i32) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_i32(v)
    }

    fn serialize_i64(self, v: i64) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_i64(v)
    }

    fn serialize_i128(self, v: i128) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_i128(v)
    }

    fn serialize_u8(self, v: u8) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_u8(v)
    }

    fn serialize_u16(self, v: u16) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_u16(v)
    }

    fn serialize_u32(self, v: u32) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_u32(v)
    }

    fn serialize_u64(self, v: u64) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_u64(v)
    }

    fn serialize_u128(self, v: u128) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_u128(v)
    }

    fn serialize_f32(self, v: f32) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_f32(v)
    }

    fn serialize_f64(self, v: f64) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_f64(v)
    }

    fn serialize_char(self, v: char) -> serde_json::Result<()> {
        let mut buf = [0u8; 4];
        self.write_escaped_str(v.encode_utf8(&mut buf))
    }

    fn serialize_str(self, v: &str) -> serde_json::Result<()> {
        self.write_escaped_str(v)
    }

    fn serialize_bytes(self, v: &[u8]) -> serde_json::Result<()> {
        serde_json::Serializer::new(&mut *self.out).serialize_bytes(v)
    }

    fn serialize_none(self) -> serde_json::Result<()> {
        self.write_raw(b"null")
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> serde_json::Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> serde_json::Result<()> {
        self.write_raw(b"null")
    }

    fn serialize_unit_struct(self, _name: &'static str) -> serde_json::Result<()> {
        self.write_raw(b"null")
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> serde_json::Result<()> {
        self.write_escaped_str(variant)
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> serde_json::Result<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> serde_json::Result<()> {
        self.write_raw(b"{")?;
        self.write_escaped_str(variant)?;
        self.write_raw(b":")?;
        value.serialize(&mut *self)?;
        self.write_raw(b"}")
    }

    fn serialize_seq(self, _len: Option<usize>) -> serde_json::Result<Self::SerializeSeq> {
        self.write_raw(b"[")?;
        Ok(SeqCompound {
            ser: self,
            first: true,
        })
    }

    fn serialize_tuple(self, len: usize) -> serde_json::Result<Self::SerializeTuple> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> serde_json::Result<Self::SerializeTupleStruct> {
        self.serialize_seq(Some(len))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        _len: usize,
    ) -> serde_json::Result<Self::SerializeTupleVariant> {
        self.write_raw(b"{")?;
        self.write_escaped_str(variant)?;
        self.write_raw(b":[")?;
        Ok(VariantSeqCompound {
            ser: self,
            first: true,
        })
    }

    fn serialize_map(self, _len: Option<usize>) -> serde_json::Result<Self::SerializeMap> {
        self.write_raw(b"{")?;
        Ok(MapCompound {
            ser: self,
            first: true,
        })
    }

    fn serialize_struct(
        self,
        name: &'static str,
        _len: usize,
    ) -> serde_json::Result<Self::SerializeStruct> {
        if name.starts_with("$serde_json::private::") {
            return Ok(StructCompound::Raw { ser: self });
        }
        self.write_raw(b"{")?;
        Ok(StructCompound::Normal {
            ser: self,
            first: true,
        })
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        _len: usize,
    ) -> serde_json::Result<Self::SerializeStructVariant> {
        self.write_raw(b"{")?;
        self.write_escaped_str(variant)?;
        self.write_raw(b":{")?;
        Ok(VariantStructCompound {
            ser: self,
            first: true,
        })
    }
}

struct SeqCompound<'s, 'a, 'w> {
    ser: &'s mut CompactJsonSerializer<'a, 'w>,
    first: bool,
}

impl SerializeSeq for SeqCompound<'_, '_, '_> {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> serde_json::Result<()> {
        if !self.first {
            self.ser.write_raw(b",")?;
        }
        self.first = false;
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> serde_json::Result<()> {
        self.ser.write_raw(b"]")
    }
}

impl SerializeTuple for SeqCompound<'_, '_, '_> {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> serde_json::Result<()> {
        SerializeSeq::serialize_element(self, value)
    }

    fn end(self) -> serde_json::Result<()> {
        SerializeSeq::end(self)
    }
}

impl SerializeTupleStruct for SeqCompound<'_, '_, '_> {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> serde_json::Result<()> {
        SerializeSeq::serialize_element(self, value)
    }

    fn end(self) -> serde_json::Result<()> {
        SerializeSeq::end(self)
    }
}

struct VariantSeqCompound<'s, 'a, 'w> {
    ser: &'s mut CompactJsonSerializer<'a, 'w>,
    first: bool,
}

impl SerializeTupleVariant for VariantSeqCompound<'_, '_, '_> {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> serde_json::Result<()> {
        if !self.first {
            self.ser.write_raw(b",")?;
        }
        self.first = false;
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> serde_json::Result<()> {
        self.ser.write_raw(b"]}")
    }
}

struct MapCompound<'s, 'a, 'w> {
    ser: &'s mut CompactJsonSerializer<'a, 'w>,
    first: bool,
}

impl SerializeMap for MapCompound<'_, '_, '_> {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> serde_json::Result<()> {
        if !self.first {
            self.ser.write_raw(b",")?;
        }
        self.first = false;
        key.serialize(MapKeySerializer { ser: self.ser })
    }

    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> serde_json::Result<()> {
        self.ser.write_raw(b":")?;
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> serde_json::Result<()> {
        self.ser.write_raw(b"}")
    }
}

enum StructCompound<'s, 'a, 'w> {
    Normal {
        ser: &'s mut CompactJsonSerializer<'a, 'w>,
        first: bool,
    },
    Raw {
        ser: &'s mut CompactJsonSerializer<'a, 'w>,
    },
}

impl SerializeStruct for StructCompound<'_, '_, '_> {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> serde_json::Result<()> {
        match self {
            Self::Normal { ser, first } => {
                ser.write_object_key(first, key)?;
                value.serialize(&mut **ser)
            }
            Self::Raw { ser } => {
                let mut inner = serde_json::Serializer::new(&mut *ser.out);
                let mut compound = (&mut inner).serialize_struct(key, 1)?;
                SerializeStruct::serialize_field(&mut compound, key, value)?;
                SerializeStruct::end(compound)
            }
        }
    }

    fn end(self) -> serde_json::Result<()> {
        match self {
            Self::Normal { ser, .. } => ser.write_raw(b"}"),
            Self::Raw { .. } => Ok(()),
        }
    }
}

struct VariantStructCompound<'s, 'a, 'w> {
    ser: &'s mut CompactJsonSerializer<'a, 'w>,
    first: bool,
}

impl SerializeStructVariant for VariantStructCompound<'_, '_, '_> {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> serde_json::Result<()> {
        self.ser.write_object_key(&mut self.first, key)?;
        value.serialize(&mut *self.ser)
    }

    fn end(self) -> serde_json::Result<()> {
        self.ser.write_raw(b"}}")
    }
}

struct MapKeySerializer<'s, 'a, 'w> {
    ser: &'s mut CompactJsonSerializer<'a, 'w>,
}

fn key_must_be_a_string() -> serde_json::Error {
    ser::Error::custom("key must be a string")
}

impl Serializer for MapKeySerializer<'_, '_, '_> {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = ser::Impossible<(), serde_json::Error>;
    type SerializeTuple = ser::Impossible<(), serde_json::Error>;
    type SerializeTupleStruct = ser::Impossible<(), serde_json::Error>;
    type SerializeTupleVariant = ser::Impossible<(), serde_json::Error>;
    type SerializeMap = ser::Impossible<(), serde_json::Error>;
    type SerializeStruct = ser::Impossible<(), serde_json::Error>;
    type SerializeStructVariant = ser::Impossible<(), serde_json::Error>;

    fn serialize_bool(self, v: bool) -> serde_json::Result<()> {
        self.ser
            .write_raw(if v { b"\"true\"" } else { b"\"false\"" })
    }

    fn serialize_i8(self, v: i8) -> serde_json::Result<()> {
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_i8(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_i16(self, v: i16) -> serde_json::Result<()> {
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_i16(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_i32(self, v: i32) -> serde_json::Result<()> {
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_i32(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_i64(self, v: i64) -> serde_json::Result<()> {
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_i64(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_i128(self, v: i128) -> serde_json::Result<()> {
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_i128(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_u8(self, v: u8) -> serde_json::Result<()> {
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_u8(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_u16(self, v: u16) -> serde_json::Result<()> {
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_u16(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_u32(self, v: u32) -> serde_json::Result<()> {
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_u32(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_u64(self, v: u64) -> serde_json::Result<()> {
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_u64(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_u128(self, v: u128) -> serde_json::Result<()> {
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_u128(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_f32(self, v: f32) -> serde_json::Result<()> {
        if !v.is_finite() {
            return Err(key_must_be_a_string());
        }
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_f32(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_f64(self, v: f64) -> serde_json::Result<()> {
        if !v.is_finite() {
            return Err(key_must_be_a_string());
        }
        self.ser.write_raw(b"\"")?;
        serde_json::Serializer::new(&mut *self.ser.out).serialize_f64(v)?;
        self.ser.write_raw(b"\"")
    }

    fn serialize_char(self, v: char) -> serde_json::Result<()> {
        let mut buf = [0u8; 4];
        self.ser.write_escaped_str(v.encode_utf8(&mut buf))
    }

    fn serialize_str(self, v: &str) -> serde_json::Result<()> {
        self.ser.write_escaped_str(v)
    }

    fn serialize_bytes(self, _v: &[u8]) -> serde_json::Result<()> {
        Err(key_must_be_a_string())
    }

    fn serialize_none(self) -> serde_json::Result<()> {
        Err(key_must_be_a_string())
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> serde_json::Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> serde_json::Result<()> {
        Err(key_must_be_a_string())
    }

    fn serialize_unit_struct(self, _name: &'static str) -> serde_json::Result<()> {
        Err(key_must_be_a_string())
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> serde_json::Result<()> {
        self.ser.write_escaped_str(variant)
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> serde_json::Result<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> serde_json::Result<()> {
        Err(key_must_be_a_string())
    }

    fn serialize_seq(self, _len: Option<usize>) -> serde_json::Result<Self::SerializeSeq> {
        Err(key_must_be_a_string())
    }

    fn serialize_tuple(self, _len: usize) -> serde_json::Result<Self::SerializeTuple> {
        Err(key_must_be_a_string())
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> serde_json::Result<Self::SerializeTupleStruct> {
        Err(key_must_be_a_string())
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> serde_json::Result<Self::SerializeTupleVariant> {
        Err(key_must_be_a_string())
    }

    fn serialize_map(self, _len: Option<usize>) -> serde_json::Result<Self::SerializeMap> {
        Err(key_must_be_a_string())
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> serde_json::Result<Self::SerializeStruct> {
        Err(key_must_be_a_string())
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _len: usize,
    ) -> serde_json::Result<Self::SerializeStructVariant> {
        Err(key_must_be_a_string())
    }
}

/// Write a compact or indented JSON report.
///
/// The bytes equal those of [`serde_json::to_string`] or
/// [`serde_json::to_string_pretty`]. A failed serialization drops the bytes
/// that are still in the buffer. The caller flushes `writer`.
///
/// # Errors
/// Returns the serialization or I/O error from the writer.
pub fn write_json<T: Serialize + ?Sized>(
    writer: &mut dyn Write,
    value: &T,
    pretty: bool,
) -> serde_json::Result<()> {
    let mut out = JsonOut::stream(writer, pretty);
    write_compact(&mut out, value)?;
    out.drain().map_err(serde_json::Error::io)
}

/// Write one indented JSON document of a spec-defined format, then flush.
///
/// # Errors
/// Returns the serialization or I/O error from the writer.
pub fn write_pretty_json<T: Serialize + ?Sized>(
    writer: &mut dyn Write,
    value: &T,
) -> serde_json::Result<()> {
    write_json(writer, value, true)?;
    writer.flush().map_err(serde_json::Error::io)
}

/// Serialize `value` into `out` with the one serializer type of all reports.
pub fn write_compact<T: Serialize + ?Sized>(
    out: &mut JsonOut<'_>,
    value: &T,
) -> serde_json::Result<()> {
    value.serialize(&mut CompactJsonSerializer::new(out))
}

/// Serialize `value` into `buf` with the one serializer type of all reports.
pub fn write_compact_to_vec<T: Serialize + ?Sized>(
    buf: &mut Vec<u8>,
    value: &T,
) -> serde_json::Result<()> {
    let mut out = JsonOut {
        bytes: std::mem::take(buf),
        limit: usize::MAX,
        indenter: None,
        sink: None,
    };
    let result = write_compact(&mut out, value);
    *buf = out.bytes;
    result
}

/// Serialize `value` into a new compact JSON byte vector through [`JsonOut`].
pub fn to_compact_vec<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<Vec<u8>> {
    let mut out = JsonOut::into_memory();
    write_compact(&mut out, value)?;
    Ok(out.bytes)
}

/// Write one JSON-escaped string into `out`.
pub fn write_json_str(out: &mut JsonOut<'_>, value: &str) -> serde_json::Result<()> {
    if !value.bytes().any(|b| b < 0x20 || b == b'"' || b == b'\\') {
        if value.len() + 2 <= out.limit - out.bytes.len() {
            out.bytes.push(b'"');
            out.bytes.extend_from_slice(value.as_bytes());
            out.bytes.push(b'"');
            return Ok(());
        }
        out.push_raw(b"\"")?;
        out.push_raw(value.as_bytes())?;
        return out.push_raw(b"\"");
    }
    serde_json::to_writer(out, value)
}

/// Write one JSON-escaped string into `buf`.
pub fn write_json_str_to_vec(buf: &mut Vec<u8>, value: &str) -> serde_json::Result<()> {
    if !value.bytes().any(|b| b < 0x20 || b == b'"' || b == b'\\') {
        buf.push(b'"');
        buf.extend_from_slice(value.as_bytes());
        buf.push(b'"');
        return Ok(());
    }
    write_compact_to_vec(buf, value)
}

/// Serialize a [`serde_json::Value`] to a compact or indented JSON string
/// through [`JsonOut`].
pub fn serialize_value_to_string(
    value: &serde_json::Value,
    pretty: bool,
) -> serde_json::Result<String> {
    if pretty {
        let mut buf = Vec::with_capacity(STREAM_BUFFER_BYTES);
        write_json(&mut buf, value, true)?;
        String::from_utf8(buf).map_err(ser::Error::custom)
    } else {
        let mut out = JsonOut::into_memory();
        write_compact(&mut out, value)?;
        String::from_utf8(out.bytes).map_err(ser::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full buffer can end at any byte, also between a backslash and the
    /// character that it escapes.
    #[test]
    fn a_split_at_any_byte_keeps_the_pretty_layout() {
        let document = serde_json::json!({
            "empty": [{}, [], ""],
            "nested": {"list": [1, -2.5, true, null, {"key": ["value"]}]},
            "text": "quote \" backslash \\ braces {[,:]} newline \n \u{1f600}",
            "tail\\": "\\",
        });
        let compact = serde_json::to_vec(&document).expect("compact");
        let expected = serde_json::to_string_pretty(&document).expect("pretty");
        for split in 0..=compact.len() {
            let (head, tail) = compact.split_at(split);
            let mut indenter = Indenter::default();
            let mut actual = Vec::new();
            indenter.write(head, &mut actual).expect("write to memory");
            indenter.write(tail, &mut actual).expect("write to memory");
            assert_eq!(
                String::from_utf8(actual).expect("UTF-8"),
                expected,
                "{split}"
            );
        }
    }

    #[test]
    fn value_string_matches_serde_json_compact_and_pretty() {
        let document = serde_json::json!({
            "empty": [{}, [], ""],
            "numbers": [0, -1, 42, 1.5, -2.25],
            "flags": [true, false, null],
            "text": "quote \" backslash \\ newline \n tab \t",
        });
        assert_eq!(
            serialize_value_to_string(&document, false).expect("compact"),
            serde_json::to_string(&document).expect("serde compact")
        );
        assert_eq!(
            serialize_value_to_string(&document, true).expect("pretty"),
            serde_json::to_string_pretty(&document).expect("serde pretty")
        );
    }

    #[test]
    fn compact_serializer_matches_serde_json_on_edge_cases() {
        use std::collections::BTreeMap;

        struct SingleMap<K: Serialize, V: Serialize>(K, V);

        impl<K: Serialize, V: Serialize> SingleMap<K, V> {
            fn serialize_as_map(&self) -> impl Serialize + '_ {
                struct AsMap<'a, K, V>(&'a K, &'a V);
                impl<K: Serialize, V: Serialize> Serialize for AsMap<'_, K, V> {
                    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                        let mut map = serializer.serialize_map(Some(1))?;
                        map.serialize_entry(self.0, self.1)?;
                        map.end()
                    }
                }
                AsMap(&self.0, &self.1)
            }
        }

        #[derive(serde::Serialize)]
        enum KeyEnum {
            Unit,
        }

        #[derive(serde::Serialize)]
        enum ValueEnum {
            Unit,
            Newtype(i32),
            Tuple(i32, &'static str),
            Struct { a: bool, b: &'static str },
        }

        fn write_compact_str<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
            let mut out = Vec::new();
            write_json(&mut out, value, false)?;
            String::from_utf8(out).map_err(ser::Error::custom)
        }

        fn assert_matches<T: Serialize + ?Sized>(label: &str, value: &T) {
            let expected = serde_json::to_string(value);
            let actual = write_compact_str(value);
            assert_eq!(
                actual.is_ok(),
                expected.is_ok(),
                "{label}: ok mismatch (actual={actual:?}, expected={expected:?})"
            );
            if let (Ok(actual), Ok(expected)) = (actual, expected) {
                assert_eq!(actual, expected, "{label}");
            }
        }

        // Option<String> map keys: Some succeeds, None fails.
        assert_matches(
            "some-key",
            &SingleMap(Some("a".to_owned()), 1).serialize_as_map(),
        );
        assert!(write_compact_str(&SingleMap(None::<String>, 1).serialize_as_map()).is_err());
        assert_matches("none-key", &SingleMap(None::<String>, 1).serialize_as_map());

        // Finite float map keys succeed; non-finite float map keys fail.
        assert_matches("finite-f32-key", &SingleMap(1.5_f32, 1).serialize_as_map());
        assert_matches(
            "finite-f64-key",
            &SingleMap(-2.25_f64, 2).serialize_as_map(),
        );
        assert!(write_compact_str(&SingleMap(f32::NAN, 1).serialize_as_map()).is_err());
        assert!(write_compact_str(&SingleMap(f64::INFINITY, 1).serialize_as_map()).is_err());
        assert!(write_compact_str(&SingleMap(f64::NEG_INFINITY, 1).serialize_as_map()).is_err());
        assert_matches("nan-f32-key", &SingleMap(f32::NAN, 1).serialize_as_map());
        assert_matches(
            "inf-f64-key",
            &SingleMap(f64::INFINITY, 1).serialize_as_map(),
        );

        // Integer, bool, char, and enum unit variant map keys.
        let mut int_map = BTreeMap::new();
        int_map.insert(-7_i32, "neg");
        int_map.insert(42_i32, "pos");
        assert_matches("int-map", &int_map);
        assert_matches("bool-key", &SingleMap(true, 1).serialize_as_map());
        assert_matches("char-key", &SingleMap('\"', 1).serialize_as_map());
        assert_matches("enum-key", &SingleMap(KeyEnum::Unit, 1).serialize_as_map());

        // Enum variants, non-finite float values (null), and control chars.
        let values = (
            ValueEnum::Unit,
            ValueEnum::Newtype(9),
            ValueEnum::Tuple(1, "x"),
            ValueEnum::Struct { a: true, b: "y" },
            f32::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            "\x00\x08\x0c\n\r\t\x1f\"\\",
        );
        assert_matches("variants-floats-controls", &values);

        // Payload larger than STREAM_BUFFER_BYTES (64 KiB) to exercise buffer spill.
        let long_text = "a".repeat(2048);
        let rows: Vec<_> = (0..64)
            .map(|i| serde_json::json!({ "index": i, "payload": long_text, "quote": "a\"b\\c" }))
            .collect();
        let mut compact = Vec::new();
        write_json(&mut compact, &rows, false).expect("compact spill");
        assert!(compact.len() > STREAM_BUFFER_BYTES);
        assert_eq!(
            String::from_utf8(compact).expect("UTF-8"),
            serde_json::to_string(&rows).expect("serde compact spill")
        );
        let mut pretty = Vec::new();
        write_json(&mut pretty, &rows, true).expect("pretty spill");
        assert_eq!(
            String::from_utf8(pretty).expect("UTF-8"),
            serde_json::to_string_pretty(&rows).expect("serde pretty spill")
        );
    }
}
