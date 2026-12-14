//! Source encoding and line endings for byte edits.

/// The encoding of a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodingMetadata {
    /// Use the original LF or CRLF sequence for each new line.
    pub line_ending: &'static str,
    /// True if the source starts with a UTF-8 BOM.
    pub had_bom: bool,
}

/// An encoding error that prevents safe edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodingError {
    /// A mix of LF and CRLF or a bare CR makes line offsets unreliable.
    MixedLineEndings {
        /// Number of CRLF pairs.
        crlf_count: usize,
        /// Number of single line feeds.
        lf_only_count: usize,
        /// Number of single carriage returns.
        lone_cr_count: usize,
    },
}

/// Strip the UTF-8 BOM and detect the line endings.
///
/// # Errors
///
/// Returns an error for mixed line endings or a bare carriage return.
pub fn classify_source(raw: &str) -> Result<(String, EncodingMetadata), EncodingError> {
    let had_bom = raw.starts_with('\u{FEFF}');
    let content = raw.strip_prefix('\u{FEFF}').unwrap_or(raw).to_owned();

    let crlf_count = content.matches("\r\n").count();
    let lf_total = content.matches('\n').count();
    let lf_only_count = lf_total.saturating_sub(crlf_count);
    let lone_cr_count = content.matches('\r').count().saturating_sub(crlf_count);
    if (crlf_count > 0 && lf_only_count > 0) || lone_cr_count > 0 {
        return Err(EncodingError::MixedLineEndings {
            crlf_count,
            lf_only_count,
            lone_cr_count,
        });
    }

    let line_ending = if crlf_count > 0 { "\r\n" } else { "\n" };
    Ok((
        content,
        EncodingMetadata {
            line_ending,
            had_bom,
        },
    ))
}

/// Restore the UTF-8 BOM if the original source had one.
pub fn bytes_with_optional_bom(body: String, meta: &EncodingMetadata) -> Vec<u8> {
    if meta.had_bom {
        let bom_bytes = "\u{FEFF}".as_bytes();
        let mut buf = Vec::with_capacity(body.len() + bom_bytes.len());
        buf.extend_from_slice(bom_bytes);
        buf.extend_from_slice(body.as_bytes());
        buf
    } else {
        body.into_bytes()
    }
}
