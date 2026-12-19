//! Compact and indented JSON share one serializer for report data.

use std::io::{self, Write};

use serde::Serialize;
use serde_json::ser::{CompactFormatter, Formatter, PrettyFormatter, Serializer};

const STREAM_BUFFER_BYTES: usize = 64 * 1024;

/// The writer behind every report serializer.
///
/// `serde` compiles one copy of each report type per writer type. Reports for
/// a file, a pipe, a capture buffer and a row in memory all use this type, so
/// the binary holds one copy. The sink sees one call per full buffer.
pub struct JsonOut<'w> {
    bytes: Vec<u8>,
    limit: usize,
    sink: Option<&'w mut (dyn Write + 'w)>,
}

impl<'w> JsonOut<'w> {
    /// Send the bytes to `sink` each time the buffer is full.
    ///
    /// A drop does not send the rest. Call [`Self::finish`] on success, so
    /// that a failed report writes no further bytes.
    pub fn stream(sink: &'w mut (dyn Write + 'w)) -> Self {
        Self {
            bytes: Vec::with_capacity(STREAM_BUFFER_BYTES),
            limit: STREAM_BUFFER_BYTES,
            sink: Some(sink),
        }
    }

    /// Send the remaining bytes and flush the sink.
    pub fn finish(mut self) -> serde_json::Result<()> {
        self.flush().map_err(serde_json::Error::io)
    }

    fn drain(&mut self) -> io::Result<()> {
        if let Some(sink) = &mut self.sink {
            sink.write_all(&self.bytes)?;
            self.bytes.clear();
        }
        Ok(())
    }

    #[cold]
    fn spill(&mut self, data: &[u8]) -> io::Result<()> {
        self.drain()?;
        match &mut self.sink {
            Some(sink) if data.len() >= self.limit => sink.write_all(data),
            _ => {
                self.bytes.extend_from_slice(data);
                Ok(())
            }
        }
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

struct ReportFormat(Option<PrettyFormatter<'static>>);

// Only the array and object separators differ. Use serde_json for both
// layouts, including the indentation of empty and nested containers.
macro_rules! separator {
    ($name:ident $(, $first:ident)?) => {
        fn $name<W: Write + ?Sized>(&mut self, writer: &mut W $(, $first: bool)?) -> io::Result<()> {
            match &mut self.0 {
                Some(pretty) => pretty.$name(writer $(, $first)?),
                None => CompactFormatter.$name(writer $(, $first)?),
            }
        }
    };
}

impl Formatter for ReportFormat {
    separator!(begin_array);
    separator!(end_array);
    separator!(begin_array_value, first);
    separator!(end_array_value);
    separator!(begin_object);
    separator!(end_object);
    separator!(begin_object_key, first);
    separator!(begin_object_value);
    separator!(end_object_value);
}

/// Write a compact or indented JSON report.
///
/// # Errors
/// Returns the serialization or I/O error from the writer.
pub fn write_json<T: Serialize + ?Sized>(
    writer: &mut dyn Write,
    value: &T,
    pretty: bool,
) -> serde_json::Result<()> {
    let format = ReportFormat(pretty.then(PrettyFormatter::new));
    value.serialize(&mut Serializer::with_formatter(writer, format))
}

/// Write one indented JSON document of a spec-defined format.
///
/// The bytes equal those of [`serde_json::to_string_pretty`]. A failed
/// serialization drops the bytes that are still in the buffer.
///
/// # Errors
/// Returns the serialization or I/O error from the writer.
pub fn write_pretty_json<T: Serialize + ?Sized>(
    writer: &mut dyn Write,
    value: &T,
) -> serde_json::Result<()> {
    let mut out = JsonOut::stream(writer);
    crate::wire_stream::write_json_at_depth(&mut out, value, Some(0))?;
    out.finish()
}
