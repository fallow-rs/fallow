//! Compact and indented JSON share one serializer for report data.

use std::io::{self, BufWriter, Write};

use serde::Serialize;
use serde_json::ser::{CompactFormatter, Formatter, PrettyFormatter, Serializer};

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
    let mut buffer = BufWriter::new(writer);
    match crate::wire_stream::write_json_at_depth(&mut buffer, value, Some(0)) {
        Ok(()) => buffer.flush().map_err(serde_json::Error::io),
        Err(error) => {
            drop(buffer.into_parts());
            Err(error)
        }
    }
}
