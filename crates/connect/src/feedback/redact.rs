//! Remove secrets and home directory paths from the text of a public
//! `fallow feedback` issue.
//!
//! The scan is a best effort for common shapes: access tokens with a known
//! prefix, JWTs, `Bearer` and `Basic` values, `Authorization` headers,
//! assignments such as `*_KEY=`, `*_TOKEN=` and `password=`, passwords in URLs
//! and PEM private keys. It cannot find every secret, so the command and the
//! MCP tool also tell the caller not to put secrets in the report.

use std::ops::Range;

const REDACTED: &str = "[redacted]";
const PRIVATE_KEY_REDACTED: &str = "[redacted private key]";
/// Prefixes of access tokens. A match also needs a tail of
/// [`MIN_TOKEN_TAIL`] token characters with at least one digit, so that words
/// such as `npm_config_user_agent` stay.
const TOKEN_PREFIXES: &[&str] = &[
    "fallow_live_",
    "fallow_read_",
    "fallow_pub_",
    "fallow_srv_",
    "github_pat_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "glpat-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "sk-",
    "xoxa-",
    "xoxb-",
    "xoxp-",
    "xoxr-",
    "xoxs-",
    "xapp-",
    "AKIA",
    "ASIA",
    "AIza",
    "npm_",
    "eyJ",
];
/// A JWT has three dot-separated parts.
const JWT_PREFIX: &str = "eyJ";
const BEARER: &str = "bearer ";
const BASIC: &str = "basic ";
const AUTHORIZATION: &str = "authorization";
/// Schemes whose credential is the one word after the scheme name.
const AUTHORIZATION_SCHEMES: &[&str] = &["basic", "bearer", "token", "apikey"];
/// Endings of a secret name in any case, with `-` read as `_`.
const SECRET_NAME_ENDINGS: &[&str] = &[
    "password",
    "passwd",
    "api_key",
    "apikey",
    "access_key",
    "secret_key",
    "private_key",
    "access_token",
    "auth_token",
];
/// Endings of a secret name that has no lowercase letter, as an environment
/// variable has. In lowercase, names such as `cache_key` are not secrets.
const SECRET_VARIABLE_ENDINGS: &[&str] = &["_KEY", "_TOKEN", "_SECRET"];
/// Limit on the name in an assignment, so the scan stays linear.
const MAX_NAME_LEN: usize = 128;
const MIN_TOKEN_TAIL: usize = 16;
const PEM_BEGIN: &str = "-----BEGIN ";
const PEM_PRIVATE_KEY_END: &str = "PRIVATE KEY-----";
const PEM_END: &str = "-----END ";
const URL_SCHEME_END: &str = "://";

/// Remove secrets, then replace the home directory with `~`.
pub fn redact(text: &str, home: Option<&str>) -> String {
    let text = redact_private_keys(text);
    let text = redact_url_passwords(&text);
    let text = redact_tokens(&text);
    match home {
        Some(home) => replace_home(&text, home),
        None => text,
    }
}

fn redact_private_keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(PEM_BEGIN) {
        let header_end = rest[start..].find('\n').map_or(rest.len(), |i| start + i);
        if !rest[start..header_end].contains(PEM_PRIVATE_KEY_END) {
            out.push_str(&rest[..start + PEM_BEGIN.len()]);
            rest = &rest[start + PEM_BEGIN.len()..];
            continue;
        }
        out.push_str(&rest[..start]);
        out.push_str(PRIVATE_KEY_REDACTED);
        // Without an END line, the rest of the text is key material.
        rest = rest[start..]
            .find(PEM_END)
            .and_then(|end| {
                let end = start + end;
                rest[end..]
                    .find(PEM_PRIVATE_KEY_END)
                    .map(|tail| end + tail + PEM_PRIVATE_KEY_END.len())
            })
            .map_or("", |stop| &rest[stop..]);
    }
    out.push_str(rest);
    out
}

/// `https://user:secret@host` becomes `https://[redacted]@host`.
fn redact_url_passwords(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find(URL_SCHEME_END) {
        let after = index + URL_SCHEME_END.len();
        out.push_str(&rest[..after]);
        rest = &rest[after..];
        let authority_len = rest
            .find(|ch: char| ch.is_whitespace() || matches!(ch, '/' | '?' | '#'))
            .unwrap_or(rest.len());
        if let Some(at) = rest[..authority_len].rfind('@')
            && rest[..at].contains(':')
        {
            out.push_str(REDACTED);
            rest = &rest[at..];
        }
    }
    out.push_str(rest);
    out
}

fn redact_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let at_word_start = out
            .chars()
            .next_back()
            .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_');
        if at_word_start && let Some(secret) = secret_range(rest) {
            out.push_str(&rest[..secret.start]);
            out.push_str(REDACTED);
            rest = &rest[secret.end..];
            continue;
        }
        let mut chars = rest.chars();
        if let Some(ch) = chars.next() {
            out.push(ch);
        }
        rest = chars.as_str();
    }
    out
}

/// The bytes to redact when a secret or its label starts `text`. The text
/// before the range stays, so the report still names the header or variable.
fn secret_range(text: &str) -> Option<Range<usize>> {
    authorization_range(text)
        .or_else(|| assignment_range(text))
        .or_else(|| bearer_range(text))
        .or_else(|| basic_range(text))
        .or_else(|| token_len(text).map(|len| 0..len))
}

/// The credential of an `Authorization: <scheme> <credential>` header, also
/// in the quoted form of JSON or a shell command.
fn authorization_range(text: &str) -> Option<Range<usize>> {
    strip_prefix_ignore_case(text, AUTHORIZATION)?;
    let is_quote = |ch: char| matches!(ch, '"' | '\'' | '\\');
    let after_name = text[AUTHORIZATION.len()..]
        .trim_start_matches(is_quote)
        .trim_start_matches(' ');
    let value = after_name
        .strip_prefix([':', '='])?
        .trim_start_matches(|ch: char| ch == ' ' || is_quote(ch));
    let scheme_len = value.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (scheme, after_scheme) = value.split_at(scheme_len);
    let known_scheme = after_scheme.starts_with(' ')
        && AUTHORIZATION_SCHEMES
            .iter()
            .any(|known| scheme.eq_ignore_ascii_case(known));
    let credential = if known_scheme {
        after_scheme.trim_start_matches(' ')
    } else {
        value
    };
    let len = unquoted_len(credential);
    let secret = &credential[..len];
    let is_secret =
        known_scheme || (len >= MIN_TOKEN_TAIL && secret.bytes().any(|byte| byte.is_ascii_digit()));
    if secret.is_empty() || !is_secret || is_placeholder(secret) {
        return None;
    }
    let start = text.len() - credential.len();
    Some(start..start + len)
}

/// The value of an assignment to a secret name, such as `FALLOW_API_KEY=...`,
/// `--api-key=...` or `password = "..."`.
fn assignment_range(text: &str) -> Option<Range<usize>> {
    let name_len = text
        .bytes()
        .take(MAX_NAME_LEN)
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        .count();
    let value = text[name_len..]
        .trim_start_matches(' ')
        .strip_prefix('=')?
        .trim_start_matches(' ');
    if !is_secret_name(&text[..name_len]) {
        return None;
    }
    let unescaped = value.trim_start_matches('\\');
    let quote = unescaped
        .chars()
        .next()
        .filter(|ch| matches!(ch, '"' | '\''));
    let (value, len) = match quote {
        Some(quote) => {
            let quoted = &unescaped[quote.len_utf8()..];
            // Without a closing quote, the rest of the line is the value.
            let len = quoted.find([quote, '\n']).unwrap_or(quoted.len());
            (quoted, quoted[..len].trim_end_matches('\\').len())
        }
        None => (value, unquoted_len(value)),
    };
    if len == 0 || is_placeholder(&value[..len]) {
        return None;
    }
    let start = text.len() - value.len();
    Some(start..start + len)
}

fn is_secret_name(name: &str) -> bool {
    let normalized = name.to_ascii_lowercase().replace('-', "_");
    SECRET_NAME_ENDINGS
        .iter()
        .any(|ending| normalized.ends_with(ending))
        || (!name.bytes().any(|byte| byte.is_ascii_lowercase())
            && SECRET_VARIABLE_ENDINGS
                .iter()
                .any(|ending| name.ends_with(ending)))
}

/// The length of a value without quotes, up to a space, a quote or a
/// separator of a shell command, a URL query or a connection string.
fn unquoted_len(text: &str) -> usize {
    text.find(|ch: char| {
        ch.is_whitespace() || matches!(ch, '"' | '\'' | '`' | '\\' | '&' | ';' | ',')
    })
    .unwrap_or(text.len())
}

/// Whether a value names a secret and does not hold it: `$NAME`, `${NAME}`
/// or `<name>`.
fn is_placeholder(value: &str) -> bool {
    let is_name = |name: &str| {
        name.bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
    };
    value.starts_with(REDACTED)
        || (value.starts_with('<') && value.ends_with('>'))
        || value
            .strip_prefix("${")
            .and_then(|rest| rest.strip_suffix('}'))
            .or_else(|| value.strip_prefix('$'))
            .is_some_and(|name| !name.is_empty() && is_name(name))
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())?
        .eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn bearer_range(text: &str) -> Option<Range<usize>> {
    let tail = tail_len(strip_prefix_ignore_case(text, BEARER)?, true);
    (tail >= MIN_TOKEN_TAIL).then_some(BEARER.len()..BEARER.len() + tail)
}

/// The credential of a `Basic` value without a header name. Only text that
/// decodes to `user:password` counts, so "basic functionality" stays.
fn basic_range(text: &str) -> Option<Range<usize>> {
    let credential = strip_prefix_ignore_case(text, BASIC)?;
    let len = credential
        .bytes()
        .take_while(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_' | b'=')
        })
        .count();
    decodes_to_user_and_password(&credential[..len]).then_some(BASIC.len()..BASIC.len() + len)
}

fn decodes_to_user_and_password(base64: &str) -> bool {
    let mut decoded = Vec::with_capacity(base64.len());
    let mut buffer = 0_u32;
    let mut bits = 0;
    for byte in base64.trim_end_matches('=').bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return false,
        };
        buffer = ((buffer << 6) | u32::from(value)) & 0xFFFF;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            let [.., low] = (buffer >> bits).to_be_bytes();
            decoded.push(low);
        }
    }
    std::str::from_utf8(&decoded)
        .is_ok_and(|text| text.contains(':') && !text.chars().any(char::is_control))
}

fn token_len(text: &str) -> Option<usize> {
    let prefix = TOKEN_PREFIXES
        .iter()
        .find(|prefix| text.starts_with(**prefix))?;
    let rest = &text[prefix.len()..];
    let tail = tail_len(rest, *prefix == JWT_PREFIX);
    let has_digit = rest[..tail].bytes().any(|byte| byte.is_ascii_digit());
    (tail >= MIN_TOKEN_TAIL && has_digit).then_some(prefix.len() + tail)
}

fn tail_len(text: &str, allow_dots: bool) -> usize {
    text.bytes()
        .take_while(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'_' | b'-')
                || (allow_dots && matches!(byte, b'.' | b'+' | b'/' | b'='))
        })
        .count()
}

/// Replace each path that starts with `home` by `~`. A match must end at a
/// path separator or at the end of a path, so `/home/dev` does not change
/// `/home/developer`. The match ignores ASCII case and the slash direction,
/// because Windows and macOS paths can differ in both.
fn replace_home(text: &str, home: &str) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    if home.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        if let Some(len) = home_match_len(rest, home)
            && starts_path(&text[..index])
            && ends_path(&rest[len..])
        {
            out.push('~');
            index += len;
            continue;
        }
        let ch = rest.chars().next().unwrap_or_default();
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn home_match_len(text: &str, home: &str) -> Option<usize> {
    let candidate = text.get(..home.len())?;
    let same = candidate
        .bytes()
        .zip(home.bytes())
        .all(|(a, b)| normalize_path_byte(a) == normalize_path_byte(b));
    same.then_some(home.len())
}

const fn normalize_path_byte(byte: u8) -> u8 {
    if byte == b'\\' {
        b'/'
    } else {
        byte.to_ascii_lowercase()
    }
}

fn starts_path(before: &str) -> bool {
    before
        .chars()
        .next_back()
        .is_none_or(|ch| !(ch.is_alphanumeric() || matches!(ch, '/' | '\\' | '.' | '_' | '-')))
}

fn ends_path(after: &str) -> bool {
    after
        .chars()
        .next()
        .is_none_or(|ch| !(ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-')))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(prefix: &str) -> String {
        format!("{prefix}{}", "a1B2".repeat(6))
    }

    #[test]
    fn known_token_shapes_are_redacted() {
        for prefix in ["ghp_", "github_pat_", "sk_live_", "xoxs-", "AIza", "npm_"] {
            let text = format!("key {} end", token(prefix));
            assert_eq!(redact(&text, None), "key [redacted] end", "{prefix}");
        }
        let jwt = format!("{}.{}.{}", token("eyJ"), "eyJzdWIi0", "c2lnbmF0dXJl1");
        assert_eq!(redact(&jwt, None), REDACTED);
        let header = format!("Authorization: Bearer {}", "x9Y8".repeat(5));
        assert_eq!(redact(&header, None), "Authorization: Bearer [redacted]");
    }

    #[test]
    fn fallow_api_keys_are_redacted() {
        for prefix in [
            "fallow_live_",
            "fallow_live_k1_",
            "fallow_read_k1_",
            "fallow_pub_k1_",
            "fallow_srv_k1_",
        ] {
            let text = format!("key {} end", token(prefix));
            assert_eq!(redact(&text, None), "key [redacted] end", "{prefix}");
        }
    }

    #[test]
    fn authorization_and_basic_credentials_are_redacted() {
        for (text, expected) in [
            (
                "Authorization: Basic dXNlcjpwYXNz end",
                "Authorization: Basic [redacted] end",
            ),
            (
                "curl -H 'authorization: basic dXNlcjpwYXNz' url",
                "curl -H 'authorization: basic [redacted]' url",
            ),
            (
                r#"{"Authorization": "Bearer short.key+1/2="}"#,
                r#"{"Authorization": "Bearer [redacted]"}"#,
            ),
            (
                "AUTHORIZATION: token abc",
                "AUTHORIZATION: token [redacted]",
            ),
            (
                "Authorization: a1b2c3d4e5f6a7b8c9",
                "Authorization: [redacted]",
            ),
            ("sent Basic dXNlcjpwYXNz.", "sent Basic [redacted]."),
            ("sent Basic dXNlcjpwYXNz", "sent Basic [redacted]"),
            ("sent basic dXNlcjpwYXNzMQ== ok", "sent basic [redacted] ok"),
        ] {
            assert_eq!(redact(text, None), expected);
        }
    }

    #[test]
    fn assigned_secrets_are_redacted() {
        for (text, expected) in [
            (
                "FALLOW_API_KEY=abc fallow",
                "FALLOW_API_KEY=[redacted] fallow",
            ),
            ("export GH_TOKEN='a b' x", "export GH_TOKEN='[redacted]' x"),
            ("CLIENT_SECRET=\"a b\"", "CLIENT_SECRET=\"[redacted]\""),
            ("NPM_TOKEN=\"open end\nnext", "NPM_TOKEN=\"[redacted]\nnext"),
            (
                r#"{"a":"MY_KEY=\"b c\""}"#,
                r#"{"a":"MY_KEY=\"[redacted]\""}"#,
            ),
            ("--api-key=abc --quiet", "--api-key=[redacted] --quiet"),
            ("password=hunter2&x=1", "password=[redacted]&x=1"),
            ("Db_PassWord = hunter2", "Db_PassWord = [redacted]"),
            (
                "Host=h;Password=p@ss;Db=x",
                "Host=h;Password=[redacted];Db=x",
            ),
        ] {
            assert_eq!(redact(text, None), expected);
        }
    }

    #[test]
    fn names_and_placeholders_without_a_secret_stay() {
        for text in [
            "FALLOW_API_KEY=$FALLOW_KEY fallow",
            "FALLOW_API_KEY=${FALLOW_KEY} fallow",
            "FALLOW_API_KEY=<key> fallow",
            "Authorization: Bearer $TOKEN",
            "Authorization: required for each call",
            "cache_key=src/a.ts",
            "the password field",
            "basic functionality",
            "Basic IntelliJ support",
            "basic authentication",
        ] {
            assert_eq!(redact(text, None), text);
        }
    }

    #[test]
    fn ordinary_words_stay() {
        for text in [
            "npm_config_user_agent is set",
            "ghp_short",
            "the risk-free path",
            "xsk-abcdefghijklmnopqrstuvwxyz1234",
            "Bearer token",
        ] {
            assert_eq!(redact(text, None), text);
        }
    }

    #[test]
    fn url_passwords_and_private_keys_are_redacted() {
        assert_eq!(
            redact("clone https://me:hunter2@git.example.com/repo.git", None),
            "clone https://[redacted]@git.example.com/repo.git"
        );
        assert_eq!(
            redact("see https://git.example.com/a@b", None),
            "see https://git.example.com/a@b"
        );
        let key = "a\n-----BEGIN RSA PRIVATE KEY-----\nMIIE\n-----END RSA PRIVATE KEY-----\nb";
        assert_eq!(redact(key, None), "a\n[redacted private key]\nb");
        let open = "-----BEGIN PRIVATE KEY-----\nMIIE";
        assert_eq!(redact(open, None), PRIVATE_KEY_REDACTED);
        let cert = "-----BEGIN CERTIFICATE-----";
        assert_eq!(redact(cert, None), cert);
    }

    #[test]
    fn home_is_replaced_only_at_a_path_boundary() {
        let home = Some("/home/dev");
        assert_eq!(redact("/home/dev/app/a.ts", home), "~/app/a.ts");
        assert_eq!(redact("in /home/dev", home), "in ~");
        assert_eq!(redact("/home/developer/x", home), "/home/developer/x");
        assert_eq!(redact("/mnt/home/dev/x", home), "/mnt/home/dev/x");
    }

    #[test]
    fn home_matches_any_case_and_slash() {
        let home = r"C:\Users\Bob";
        assert_eq!(replace_home(r"c:\users\bob\app", home), r"~\app");
        assert_eq!(replace_home("C:/Users/Bob/app", home), "~/app");
        assert_eq!(replace_home(r"C:\Users\Bobby", home), r"C:\Users\Bobby");
        assert_eq!(replace_home("/Users/bob/x", "/Users/Bob"), "~/x");
    }
}
