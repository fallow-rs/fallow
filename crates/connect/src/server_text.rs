//! Remove credentials from the text of a server answer.
//!
//! A server can repeat the credential of the request in its answer. Each text
//! from a server goes through this module before Fallow prints it. Call it
//! again after a JSON parse, because the parse decodes escaped text.

use std::borrow::Cow;

use crate::http::{redact_bearer_values, redact_header_token};

const REDACTED: &str = "***";
/// Shortest secret that [`redact_known_secret`] replaces. A shorter value is
/// not a real credential, and its replacement would damage ordinary words.
const MIN_KNOWN_SECRET_LEN: usize = 8;
/// A copy of this many first characters also counts as the secret. The value
/// is longer than the key prefixes that Fallow shows on purpose.
const PARTIAL_SECRET_LEN: usize = 20;
/// Shortest `Bearer` value that is a credential without a digit or `_`.
const MIN_PLAIN_BEARER_LEN: usize = 16;
/// Shortest `Bearer` value that counts as the start of the known secret.
const MIN_BEARER_PREFIX_LEN: usize = 4;

/// Remove `secret`, each other `Bearer` credential and each `PRIVATE-TOKEN`
/// value from the text of an error message.
pub fn redact_server_text(text: &str, secret: &str) -> String {
    let secret = secret.trim();
    let text = redact_known_secret(text, secret);
    let text = redact_bearer_values(&text, |value| {
        value.len() >= MIN_PLAIN_BEARER_LEN
            || value
                .bytes()
                .any(|byte| byte.is_ascii_digit() || byte == b'_')
            || (value.len() >= MIN_BEARER_PREFIX_LEN && secret.starts_with(value))
    });
    redact_header_token(&text, "PRIVATE-TOKEN")
}

/// Replace each copy of `secret` in `text` with `***`.
///
/// A copy can use percent escapes, JSON escapes or both. The text stays valid
/// JSON, so a caller can use this function on a body before the parse.
pub fn redact_known_secret<'a>(text: &'a str, secret: &str) -> Cow<'a, str> {
    let secret = secret.trim().as_bytes();
    if secret.len() < MIN_KNOWN_SECRET_LEN {
        return Cow::Borrowed(text);
    }
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        let can_start = byte == secret[0] || matches!(byte, b'%' | b'\\');
        match can_start
            .then(|| secret_copy_len(&bytes[index..], secret))
            .flatten()
        {
            Some(len) if text.is_char_boundary(index + len) => {
                out.push_str(&text[copied..index]);
                out.push_str(REDACTED);
                index += len;
                copied = index;
            }
            _ => index += 1,
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

/// The length of the copy of `secret` at the start of `text`.
fn secret_copy_len(text: &[u8], secret: &[u8]) -> Option<usize> {
    let mut len = 0;
    let mut matched = 0;
    for expected in secret {
        let Some(next) = text.get(len) else { break };
        if next == expected {
            len += 1;
        } else if let Some((_, escape_len)) =
            decode_escape(&text[len..]).filter(|(decoded, _)| decoded == expected)
        {
            len += escape_len;
        } else {
            break;
        }
        matched += 1;
    }
    (matched >= secret.len().min(PARTIAL_SECRET_LEN)).then_some(len)
}

/// The ASCII byte and the length of a percent escape or a JSON escape at the
/// start of `text`. An escape can be encoded more than one time.
fn decode_escape(text: &[u8]) -> Option<(u8, usize)> {
    match text.first()? {
        b'%' => {
            let mut start = 1;
            while text[start..].starts_with(b"25") && hex_value(text, start + 2, 2).is_some() {
                start += 2;
            }
            Some((hex_value(text, start, 2)?, start + 2))
        }
        b'\\' => {
            let start = text.iter().take_while(|byte| **byte == b'\\').count();
            match text.get(start)? {
                b'/' => Some((b'/', start + 1)),
                b'u' => Some((hex_value(text, start + 1, 4)?, start + 5)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The value of `digits` hexadecimal digits, when it fits in one byte.
fn hex_value(text: &[u8], start: usize, digits: usize) -> Option<u8> {
    let hex = text.get(start..start + digits)?;
    let mut value = 0_u32;
    for digit in hex {
        value = value * 16 + char::from(*digit).to_digit(16)?;
    }
    u8::try_from(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "fallow_live_k1_aB3dE5fG7hI9";

    fn percent(text: &str) -> String {
        let bytes: Vec<_> = text.bytes().map(|byte| format!("%{byte:02x}")).collect();
        bytes.concat()
    }

    fn json_escape(text: &str) -> String {
        let bytes: Vec<_> = text.bytes().map(|byte| format!("\\u{byte:04X}")).collect();
        bytes.concat()
    }

    #[test]
    fn a_known_secret_is_replaced_in_each_spelling() {
        for copy in [
            KEY.to_owned(),
            percent(KEY),
            percent(KEY).replace('%', "%25"),
            KEY.replace('_', "%5F"),
            json_escape(KEY),
            json_escape(KEY).replace('\\', "\\\\"),
            KEY.replace('_', "\\u005f"),
            KEY[..PARTIAL_SECRET_LEN].to_owned(),
        ] {
            assert_eq!(
                redact_known_secret(&format!("é {copy} is bad: \"{copy}\""), KEY),
                "é *** is bad: \"***\"",
                "{copy}"
            );
        }
        assert_eq!(redact_known_secret("a\\/b+c/d1 x", "a/b+c/d1"), "*** x");
        assert_eq!(redact_known_secret(KEY, &format!(" {KEY}\n")), "***");
    }

    #[test]
    fn text_without_the_secret_stays() {
        for text in [
            "a plain text",
            "key fallow_live_k1_aB3...",
            "100% \\u00 %",
            "",
        ] {
            assert!(matches!(redact_known_secret(text, KEY), Cow::Borrowed(same) if same == text));
        }
        assert_eq!(redact_known_secret("a plain text", ""), "a plain text");
        assert_eq!(redact_known_secret("a plain text", "a"), "a plain text");
    }

    #[test]
    fn bearer_and_header_credentials_are_replaced() {
        for (text, expected) in [
            ("got Bearer fallow_live", "got Bearer ***"),
            ("got bearer  abc+1/2~x end", "got bearer  *** end"),
            ("auth=Bearer%20abc123&x", "auth=Bearer%20***&x"),
            ("got Bearer fall", "got Bearer ***"),
            ("PRIVATE-TOKEN: glpat-a/b", "PRIVATE-TOKEN: ***"),
            ("Bearer token required", "Bearer token required"),
            ("Bearer authentication", "Bearer authentication"),
        ] {
            assert_eq!(redact_server_text(text, KEY), expected);
        }
    }
}
