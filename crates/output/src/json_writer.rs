//! The output side of every JSON report: one serializer type, one writer type.
//!
//! `serde` compiles one copy of each report type per pair of writer and
//! formatter. Reports always serialize as compact JSON into [`JsonOut`], which
//! indents the bytes on their way to the sink when a report asks for it.

use std::io::{self, Write};

use memchr::memchr2;
use serde::Serialize;

const STREAM_BUFFER_BYTES: usize = 64 * 1024;

/// The buffered writer behind every report serializer.
pub struct JsonOut<'w> {
    bytes: Vec<u8>,
    indenter: Option<Indenter>,
    sink: Option<&'w mut (dyn Write + 'w)>,
}

impl JsonOut<'static> {
    /// Collect compact JSON in memory.
    pub fn memory(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
            indenter: None,
            sink: None,
        }
    }

    /// Reuse the buffer for another value.
    pub fn clear(&mut self) {
        self.bytes.clear();
    }

    /// The bytes written so far.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Take the collected bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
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
            indenter: pretty.then(Indenter::default),
            sink: Some(sink),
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

    /// The buffer has no space for `data`. Send the buffer to the sink, or let
    /// it grow when there is no sink.
    #[cold]
    fn spill(&mut self, data: &[u8]) -> io::Result<()> {
        self.drain()?;
        if data.len() >= STREAM_BUFFER_BYTES
            && self.indenter.is_none()
            && let Some(sink) = &mut self.sink
        {
            return sink.write_all(data);
        }
        self.bytes.extend_from_slice(data);
        if self.bytes.len() >= STREAM_BUFFER_BYTES {
            self.drain()?;
            if self.sink.is_some() && self.bytes.capacity() > STREAM_BUFFER_BYTES {
                self.bytes = Vec::with_capacity(STREAM_BUFFER_BYTES);
            }
        }
        Ok(())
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
        // `Vec` makes the same comparison, so the compiler keeps only one.
        if data.len() > self.bytes.capacity() - self.bytes.len() {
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
    value.serialize(&mut serde_json::Serializer::new(out))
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
}
