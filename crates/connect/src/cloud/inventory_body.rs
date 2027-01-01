//! The gzip request body of `coverage upload-inventory`.
//!
//! Only the inventory endpoint accepts gzip, so no other upload uses this
//! module.

use std::io::{self, BufWriter, Write};

use flate2::Compression;
use flate2::write::GzEncoder;

use super::upload::UploadError;

/// Largest request body that the inventory endpoint reads, in the encoding in
/// which it travels. The server closes the connection on a larger body before
/// it reads all of it, and the upload then fails with a broken pipe instead of
/// an HTTP 413. The CLI checks the size first for this reason.
const MAX_WIRE_BYTES: u64 = 25 * 1024 * 1024;
/// Largest JSON body that the inventory endpoint accepts after it
/// decompresses the request.
const MAX_JSON_BYTES: u64 = 100 * 1024 * 1024;

const SCOPE_HINT: &str =
    "Scope the walk with --include-paths '<glob>' or --exclude-paths '<glob>'.";

/// A compressed inventory that fits the size limits of the server.
#[derive(Debug)]
pub(super) struct InventoryBody {
    gzip: Vec<u8>,
    json_bytes: u64,
}

impl InventoryBody {
    /// Compress `payload` as compact JSON and check both size limits.
    pub(super) fn compress(payload: &impl serde::Serialize) -> Result<Self, UploadError> {
        Self::compress_within(payload, MAX_JSON_BYTES, MAX_WIRE_BYTES)
    }

    fn compress_within(
        payload: &impl serde::Serialize,
        max_json_bytes: u64,
        max_wire_bytes: u64,
    ) -> Result<Self, UploadError> {
        let body = Self::encode(payload).map_err(|err| {
            UploadError::Validation(format!("failed to serialize the inventory: {err}"))
        })?;
        check_size("inventory JSON", body.json_bytes, max_json_bytes)?;
        check_size(
            "gzip-compressed inventory",
            body.gzip.len() as u64,
            max_wire_bytes,
        )?;
        Ok(body)
    }

    /// Stream the JSON into the encoder, so the uncompressed body is never in
    /// memory as a whole.
    fn encode(payload: &impl serde::Serialize) -> io::Result<Self> {
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut writer = BufWriter::new(CountingWriter {
            inner: encoder,
            written: 0,
        });
        serde_json::to_writer(&mut writer, payload)?;
        let counter = writer
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?;
        Ok(Self {
            json_bytes: counter.written,
            gzip: counter.inner.finish()?,
        })
    }

    pub(super) fn gzip(&self) -> &[u8] {
        &self.gzip
    }

    /// Check that an endpoint without gzip support can take the JSON as is.
    pub(super) fn check_uncompressed_size(&self) -> Result<(), UploadError> {
        check_size(
            "the API endpoint does not accept gzip, and the uncompressed inventory",
            self.json_bytes,
            MAX_WIRE_BYTES,
        )
    }
}

fn check_size(subject: &str, bytes: u64, cap: u64) -> Result<(), UploadError> {
    if bytes <= cap {
        return Ok(());
    }
    Err(UploadError::PayloadTooLarge(format!(
        "{subject} is {bytes} bytes, which exceeds the server limit of {cap} bytes ({} MiB). {SCOPE_HINT}",
        cap / (1024 * 1024),
    )))
}

struct CountingWriter<W> {
    inner: W,
    written: u64,
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.written += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A JSON string of `len` bytes, quotes included.
    fn json_of(len: u64) -> String {
        "a".repeat(usize::try_from(len).expect("test length") - 2)
    }

    fn too_large(result: Result<impl std::fmt::Debug, UploadError>) -> String {
        match result {
            Err(UploadError::PayloadTooLarge(message)) => message,
            other => panic!("expected PayloadTooLarge, got {other:?}"),
        }
    }

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn the_json_limit_is_inclusive_and_names_the_exact_size() {
        InventoryBody::compress_within(&json_of(MIB), MIB, MIB).expect("a body at the limit");
        let message = too_large(InventoryBody::compress_within(&json_of(MIB + 1), MIB, MIB));
        assert!(
            message.contains("is 1048577 bytes")
                && message.contains("limit of 1048576 bytes (1 MiB)")
                && message.contains("--include-paths")
                && message.contains("--exclude-paths"),
            "{message}"
        );
    }

    #[test]
    fn the_wire_limit_applies_to_the_compressed_size() {
        let payload = json_of(2 * MIB);
        let size = InventoryBody::compress(&payload)
            .expect("compress")
            .gzip
            .len() as u64;
        InventoryBody::compress_within(&payload, MAX_JSON_BYTES, size).expect("at the limit");
        let message = too_large(InventoryBody::compress_within(
            &payload,
            MAX_JSON_BYTES,
            size - 1,
        ));
        assert!(
            message.starts_with(&format!("gzip-compressed inventory is {size} bytes")),
            "{message}"
        );
    }

    #[test]
    fn an_endpoint_without_gzip_gets_the_wire_limit_on_the_json() {
        let at_limit = InventoryBody::compress(&json_of(26_214_400)).expect("compress");
        at_limit.check_uncompressed_size().expect("at the limit");
        let above = InventoryBody::compress(&json_of(26_214_401)).expect("compress");
        let message = too_large(above.check_uncompressed_size());
        assert!(
            message.contains("does not accept gzip") && message.contains("is 26214401 bytes"),
            "{message}"
        );
    }
}
