use std::sync::OnceLock;

use xxhash_rust::xxh3::{Xxh3, xxh3_64};

use super::detect::ConsistencyScope;
use super::token_types::{KeywordType, OperatorType, PunctuationType};
use super::tokenize::{DetailKind, IdentifierRole, TokenKindRef, TokenStream};
use fallow_config::{DetectionMode, DuplicationConfig, NormalizationConfig, ResolvedNormalization};

/// Which identifier roles normalization replaces with a blind placeholder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum IdentifierBlinding {
    /// Preserve every identifier name verbatim (`exact`).
    #[default]
    None,
    /// Blind only the names that the file declares ([`IdentifierRole::is_local`]),
    /// preserving free references (imports/globals) and member/property names.
    LocalsOnly,
    /// Like [`Self::LocalsOnly`], but preserve each reference to a module-level
    /// declaration ([`IdentifierRole::ModuleLevel`]), as for an import.
    NestedLocalsOnly,
    /// Blind every identifier regardless of role (`loose`, `ignoreIdentifiers`).
    All,
}

impl IdentifierBlinding {
    /// Whether `role` is blinded under this policy.
    #[must_use]
    pub const fn blinds(self, role: IdentifierRole) -> bool {
        match self {
            Self::None => false,
            Self::LocalsOnly => role.is_local(),
            Self::NestedLocalsOnly => matches!(role, IdentifierRole::Local),
            Self::All => true,
        }
    }

    /// Stable byte tag for cache mode hashing.
    #[must_use]
    pub(super) const fn cache_tag(self) -> u8 {
        match self {
            Self::None => 0,
            Self::LocalsOnly => 1,
            Self::All => 2,
            Self::NestedLocalsOnly => 3,
        }
    }
}

/// Engine-level normalization parameters for hashing and consistency refinement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NormalizationPlan {
    /// Which identifier roles to blind.
    pub identifiers: IdentifierBlinding,
    /// Blind string and template literal text.
    pub ignore_string_values: bool,
    /// Blind numeric literal text.
    pub ignore_numeric_values: bool,
    /// Require a one-to-one bijection across blinded identifier occurrences.
    pub consistent_identifiers: bool,
}

impl NormalizationPlan {
    /// The normalization that `config` asks for.
    pub(super) fn for_config(config: &DuplicationConfig) -> Self {
        Self::from(ResolvedNormalization::resolve(
            config.mode,
            &config.normalization,
        ))
    }
}

impl From<ResolvedNormalization> for NormalizationPlan {
    fn from(norm: ResolvedNormalization) -> Self {
        Self {
            identifiers: if norm.locals_only {
                IdentifierBlinding::LocalsOnly
            } else if norm.ignore_identifiers {
                IdentifierBlinding::All
            } else {
                IdentifierBlinding::None
            },
            ignore_string_values: norm.ignore_string_values,
            ignore_numeric_values: norm.ignore_numeric_values,
            consistent_identifiers: norm.consistent_identifiers,
        }
    }
}

/// The identifier check that a comparison with `plan` needs.
pub(super) const fn consistency_scope_for_plan(plan: NormalizationPlan) -> ConsistencyScope {
    if !plan.consistent_identifiers {
        return ConsistencyScope::Disabled;
    }
    match plan.identifiers {
        IdentifierBlinding::None => ConsistencyScope::Disabled,
        IdentifierBlinding::LocalsOnly => ConsistencyScope::LocalsOnly,
        IdentifierBlinding::NestedLocalsOnly => ConsistencyScope::NestedLocalsOnly,
        IdentifierBlinding::All => ConsistencyScope::AllRoles,
    }
}

/// A token with a precomputed hash for use in the detection engine.
///
/// The hashed tokens of a file have one entry per token of its
/// [`TokenStream`], in the same order. So the token of the hashed token at
/// index `i` is token `i` of the stream.
#[derive(Debug, Clone)]
pub struct HashedToken {
    /// Hash of the normalized token.
    pub hash: u64,
}

/// Normalize and hash a token sequence according to the detection mode.
///
/// Returns a vector of `HashedToken` values ready for the Rabin-Karp sliding window.
/// Tokens that should be skipped (based on mode) are excluded from the output.
#[must_use]
pub fn normalize_and_hash(tokens: &TokenStream, mode: DetectionMode) -> Vec<HashedToken> {
    let resolved = ResolvedNormalization::resolve(mode, &NormalizationConfig::default());
    normalize_and_hash_resolved(tokens, resolved)
}

/// Normalize and hash with explicit resolved normalization flags.
///
/// This is the primary normalization entry point when using configurable overrides.
#[must_use]
pub(crate) fn normalize_and_hash_resolved(
    tokens: &TokenStream,
    normalization: ResolvedNormalization,
) -> Vec<HashedToken> {
    normalize_and_hash_plan(tokens, NormalizationPlan::from(normalization))
}

const KEYWORD_TABLE_LEN: usize = KeywordType::TsUnknown as usize + 1;
const OPERATOR_TABLE_LEN: usize = OperatorType::In as usize + 1;
const PUNCTUATION_TABLE_LEN: usize = PunctuationType::Dot as usize + 1;

const TS_PRIMITIVE_KEYWORDS: [KeywordType; 8] = [
    KeywordType::TsString,
    KeywordType::TsNumber,
    KeywordType::TsBoolean,
    KeywordType::TsAny,
    KeywordType::TsVoid,
    KeywordType::TsUndefined,
    KeywordType::TsNever,
    KeywordType::TsUnknown,
];

/// Precomputed xxh3 hashes for fixed tokens in the default `"js"` namespace.
struct JsHashTable {
    keywords_unblinded: [u64; KEYWORD_TABLE_LEN],
    keywords_blinded: [u64; KEYWORD_TABLE_LEN],
    operators: [u64; OPERATOR_TABLE_LEN],
    punctuations: [u64; PUNCTUATION_TABLE_LEN],
    booleans: [u64; 2],
    null: u64,
    blinded_ident: u64,
    blinded_string: u64,
    blinded_numeric: u64,
    blinded_template: u64,
}

impl JsHashTable {
    fn get() -> &'static Self {
        static TABLE: OnceLock<JsHashTable> = OnceLock::new();
        TABLE.get_or_init(Self::build)
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "enum discriminants are verified to fit in u8"
    )]
    fn build() -> Self {
        let blinded_ident = hash_namespaced("js", &[1, 0]);
        let mut keywords_unblinded = [0_u64; KEYWORD_TABLE_LEN];
        let mut keywords_blinded = [0_u64; KEYWORD_TABLE_LEN];
        for i in 0..KEYWORD_TABLE_LEN {
            let hash = hash_namespaced("js", &[0, i as u8]);
            keywords_unblinded[i] = hash;
            keywords_blinded[i] = hash;
        }
        for kw in TS_PRIMITIVE_KEYWORDS {
            let idx = kw as usize;
            if let Some(name) = kw.ts_primitive_name() {
                keywords_unblinded[idx] = hash_namespaced_tagged("js", 1, name.as_bytes());
                keywords_blinded[idx] = blinded_ident;
            }
        }

        let mut operators = [0_u64; OPERATOR_TABLE_LEN];
        for (i, slot) in operators.iter_mut().enumerate() {
            *slot = hash_namespaced("js", &[8, i as u8]);
        }

        let mut punctuations = [0_u64; PUNCTUATION_TABLE_LEN];
        for (i, slot) in punctuations.iter_mut().enumerate() {
            *slot = hash_namespaced("js", &[9, i as u8]);
        }

        Self {
            keywords_unblinded,
            keywords_blinded,
            operators,
            punctuations,
            booleans: [
                hash_namespaced("js", &[4, 0]),
                hash_namespaced("js", &[4, 1]),
            ],
            null: hash_namespaced("js", &[5]),
            blinded_ident,
            blinded_string: hash_namespaced("js", &[2, 0]),
            blinded_numeric: hash_namespaced("js", &[3, 0]),
            blinded_template: hash_namespaced("js", &[6, 0]),
        }
    }
}

/// Normalize and hash with an explicit engine [`NormalizationPlan`].
#[must_use]
pub fn normalize_and_hash_plan(tokens: &TokenStream, plan: NormalizationPlan) -> Vec<HashedToken> {
    let mut result = Vec::with_capacity(tokens.len());
    let table = JsHashTable::get();
    let js_keywords = if plan.identifiers == IdentifierBlinding::All {
        &table.keywords_blinded
    } else {
        &table.keywords_unblinded
    };
    let mut namespace = "js";
    let mut is_js = true;
    let mut scratch = [0_u8; 128];
    scratch[0] = b'j';
    scratch[1] = b's';
    scratch[2] = 0;

    for token in tokens.iter() {
        let hash = if let TokenKindRef::Boundary(name) = token.kind {
            namespace = name;
            is_js = name == "js";
            let ns = name.as_bytes();
            if ns.len() + 2 <= scratch.len() {
                scratch[..ns.len()].copy_from_slice(ns);
                scratch[ns.len()] = 0;
            }
            hash_tagged(10, ns)
        } else if is_js {
            hash_js_token_fast(token.kind, plan, table, js_keywords, &mut scratch)
        } else {
            hash_token_plan(token.kind, plan, namespace)
        };
        result.push(HashedToken { hash });
    }

    for (token, kind, text) in tokens.details() {
        let (tag, blind) = match kind {
            DetailKind::Syntax => (0, false),
            DetailKind::Name(role) => (1, plan.identifiers.blinds(role)),
            DetailKind::Text => (2, plan.ignore_string_values),
            DetailKind::Number => (3, plan.ignore_numeric_values),
        };
        let mut hasher = Xxh3::new();
        hasher.update(&result[token].hash.to_le_bytes());
        hasher.update(&[tag, u8::from(blind)]);
        if !blind {
            hasher.update(text.as_bytes());
        }
        result[token].hash = hasher.digest();
    }

    result
}

/// Fast path for hashing tokens in the `"js"` namespace using precomputed fixed
/// hashes and a pre-prefixed scratch buffer.
#[inline]
fn hash_js_token_fast(
    kind: TokenKindRef<'_>,
    plan: NormalizationPlan,
    table: &JsHashTable,
    js_keywords: &[u64; KEYWORD_TABLE_LEN],
    scratch: &mut [u8; 128],
) -> u64 {
    match kind {
        TokenKindRef::Keyword(kw) => js_keywords[kw as usize],
        TokenKindRef::Identifier(name, role) => {
            if plan.identifiers.blinds(role) {
                table.blinded_ident
            } else {
                hash_js_tagged_scratch(scratch, 1, name.as_bytes())
            }
        }
        TokenKindRef::StringLiteral(val) => {
            if plan.ignore_string_values {
                table.blinded_string
            } else {
                hash_js_tagged_scratch(scratch, 2, val.as_bytes())
            }
        }
        TokenKindRef::NumericLiteral(val) => {
            if plan.ignore_numeric_values {
                table.blinded_numeric
            } else {
                hash_js_tagged_scratch(scratch, 3, val.as_bytes())
            }
        }
        TokenKindRef::BooleanLiteral(val) => table.booleans[usize::from(val)],
        TokenKindRef::NullLiteral => table.null,
        TokenKindRef::TemplateLiteral(text) => {
            if plan.ignore_string_values {
                table.blinded_template
            } else {
                hash_js_tagged_scratch(scratch, 6, text.as_bytes())
            }
        }
        TokenKindRef::RegExpLiteral(val) => hash_js_tagged_scratch(scratch, 7, val.as_bytes()),
        TokenKindRef::Operator(op) => table.operators[op as usize],
        TokenKindRef::Punctuation(p) => table.punctuations[p as usize],
        TokenKindRef::Boundary(name) => hash_tagged(10, name.as_bytes()),
    }
}

/// Hash `"js\0" + tag + payload` reusing the pre-prefixed scratch buffer.
#[inline]
fn hash_js_tagged_scratch(scratch: &mut [u8; 128], tag: u8, payload: &[u8]) -> u64 {
    let total = 4 + payload.len();
    if total <= scratch.len() {
        scratch[3] = tag;
        scratch[4..total].copy_from_slice(payload);
        return hash_bytes(&scratch[..total]);
    }
    hash_namespaced_tagged("js", tag, payload)
}

/// Hash a single token using a [`NormalizationPlan`].
fn hash_token_plan(kind: TokenKindRef<'_>, plan: NormalizationPlan, namespace: &str) -> u64 {
    match kind {
        TokenKindRef::Keyword(kw) => {
            if let Some(name) = kw.ts_primitive_name() {
                match plan.identifiers {
                    IdentifierBlinding::All => hash_namespaced(namespace, &[1, 0]),
                    IdentifierBlinding::None
                    | IdentifierBlinding::LocalsOnly
                    | IdentifierBlinding::NestedLocalsOnly => {
                        hash_namespaced_tagged(namespace, 1, name.as_bytes())
                    }
                }
            } else {
                hash_namespaced(namespace, &[0, kw as u8])
            }
        }
        TokenKindRef::Identifier(name, role) => {
            if plan.identifiers.blinds(role) {
                hash_namespaced(namespace, &[1, 0])
            } else {
                hash_namespaced_tagged(namespace, 1, name.as_bytes())
            }
        }
        TokenKindRef::StringLiteral(val) => {
            if plan.ignore_string_values {
                hash_namespaced(namespace, &[2, 0])
            } else {
                hash_namespaced_tagged(namespace, 2, val.as_bytes())
            }
        }
        TokenKindRef::NumericLiteral(val) => {
            if plan.ignore_numeric_values {
                hash_namespaced(namespace, &[3, 0])
            } else {
                hash_namespaced_tagged(namespace, 3, val.as_bytes())
            }
        }
        TokenKindRef::BooleanLiteral(val) => hash_namespaced(namespace, &[4, u8::from(val)]),
        TokenKindRef::NullLiteral => hash_namespaced(namespace, &[5]),
        TokenKindRef::TemplateLiteral(text) => {
            if plan.ignore_string_values {
                hash_namespaced(namespace, &[6, 0])
            } else {
                hash_namespaced_tagged(namespace, 6, text.as_bytes())
            }
        }
        TokenKindRef::RegExpLiteral(val) => hash_namespaced_tagged(namespace, 7, val.as_bytes()),
        TokenKindRef::Operator(op) => hash_namespaced(namespace, &[8, op as u8]),
        TokenKindRef::Punctuation(p) => hash_namespaced(namespace, &[9, p as u8]),
        TokenKindRef::Boundary(name) => hash_tagged(10, name.as_bytes()),
    }
}

fn hash_namespaced(namespace: &str, data: &[u8]) -> u64 {
    let ns = namespace.as_bytes();
    let total = ns.len() + 1 + data.len();
    if total <= 128 {
        let mut buf = [0_u8; 128];
        buf[..ns.len()].copy_from_slice(ns);
        buf[ns.len()] = 0;
        buf[ns.len() + 1..total].copy_from_slice(data);
        return hash_bytes(&buf[..total]);
    }
    let mut buf = Vec::with_capacity(total);
    buf.extend_from_slice(ns);
    buf.push(0);
    buf.extend_from_slice(data);
    hash_bytes(&buf)
}

fn hash_namespaced_tagged(namespace: &str, tag: u8, payload: &[u8]) -> u64 {
    let ns = namespace.as_bytes();
    let total = ns.len() + 2 + payload.len();
    if total <= 128 {
        let mut buf = [0_u8; 128];
        buf[..ns.len()].copy_from_slice(ns);
        buf[ns.len()] = 0;
        buf[ns.len() + 1] = tag;
        buf[ns.len() + 2..total].copy_from_slice(payload);
        return hash_bytes(&buf[..total]);
    }
    let mut buf = Vec::with_capacity(total);
    buf.extend_from_slice(ns);
    buf.push(0);
    buf.push(tag);
    buf.extend_from_slice(payload);
    hash_bytes(&buf)
}

fn hash_tagged(tag: u8, payload: &[u8]) -> u64 {
    let total = 1 + payload.len();
    if total <= 128 {
        let mut buf = [0_u8; 128];
        buf[0] = tag;
        buf[1..total].copy_from_slice(payload);
        return hash_bytes(&buf[..total]);
    }
    let mut buf = Vec::with_capacity(total);
    buf.push(tag);
    buf.extend_from_slice(payload);
    hash_bytes(&buf)
}

/// Hash a byte slice using xxh3.
fn hash_bytes(data: &[u8]) -> u64 {
    xxh3_64(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::duplication::tokenize::{
        KeywordType, OperatorType, PunctuationType, SourceToken, TokenKind,
    };
    use oxc_span::Span;

    fn stream(tokens: &[SourceToken]) -> TokenStream {
        TokenStream::from(tokens.to_vec())
    }

    fn make_token(kind: TokenKind) -> SourceToken {
        SourceToken {
            kind,
            span: Span::new(0, 0),
        }
    }

    #[test]
    fn exact_mode_preserves_identifiers() {
        let tokens = vec![
            make_token(TokenKind::Identifier(
                "foo".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Identifier(
                "bar".to_string(),
                IdentifierRole::Local,
            )),
        ];

        let hashed = normalize_and_hash(&stream(&tokens), DetectionMode::Exact);
        assert_eq!(hashed.len(), 2);
        assert_ne!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn loose_mode_blinds_identifiers() {
        let tokens = vec![
            make_token(TokenKind::Identifier(
                "foo".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Identifier(
                "bar".to_string(),
                IdentifierRole::Free,
            )),
        ];

        let hashed = normalize_and_hash(&stream(&tokens), DetectionMode::Loose);
        assert_eq!(hashed.len(), 2);
        assert_eq!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn unblinded_identifier_roles_and_ts_primitives_hash_identically() {
        let tokens = vec![
            make_token(TokenKind::Identifier(
                "string".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Identifier(
                "string".to_string(),
                IdentifierRole::Free,
            )),
            make_token(TokenKind::Identifier(
                "string".to_string(),
                IdentifierRole::Member,
            )),
            make_token(TokenKind::Keyword(KeywordType::TsString)),
        ];

        let hashed = normalize_and_hash(&stream(&tokens), DetectionMode::Exact);
        let expected = xxh3_64(b"js\0\x01string");
        for token in hashed {
            assert_eq!(token.hash, expected);
        }
    }

    #[test]
    fn locals_only_blinds_only_local_identifiers_and_never_ts_primitives() {
        let plan = NormalizationPlan {
            identifiers: IdentifierBlinding::LocalsOnly,
            ignore_string_values: false,
            ignore_numeric_values: false,
            consistent_identifiers: true,
        };
        let tokens = vec![
            make_token(TokenKind::Identifier(
                "alpha".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Identifier(
                "beta".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Identifier(
                "useState".to_string(),
                IdentifierRole::Free,
            )),
            make_token(TokenKind::Identifier(
                "useMemo".to_string(),
                IdentifierRole::Free,
            )),
            make_token(TokenKind::Identifier(
                "foo".to_string(),
                IdentifierRole::Member,
            )),
            make_token(TokenKind::Identifier(
                "bar".to_string(),
                IdentifierRole::Member,
            )),
            make_token(TokenKind::Keyword(KeywordType::TsString)),
            make_token(TokenKind::Keyword(KeywordType::TsNumber)),
        ];

        let hashed = normalize_and_hash_plan(&stream(&tokens), plan);
        assert_eq!(hashed[0].hash, hashed[1].hash, "locals blind to same hash");
        assert_ne!(
            hashed[2].hash, hashed[3].hash,
            "free references stay distinct"
        );
        assert_ne!(hashed[4].hash, hashed[5].hash, "member names stay distinct");
        assert_ne!(
            hashed[6].hash, hashed[7].hash,
            "TS primitive keywords stay distinct"
        );
        assert_ne!(hashed[0].hash, hashed[2].hash);
        assert_ne!(hashed[0].hash, hashed[4].hash);
        assert_ne!(hashed[0].hash, hashed[6].hash);
    }

    #[test]
    fn semantic_and_ignore_identifiers_blind_ts_primitives_like_identifiers() {
        let tokens = vec![
            make_token(TokenKind::Identifier(
                "foo".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Keyword(KeywordType::TsString)),
            make_token(TokenKind::Keyword(KeywordType::TsNumber)),
        ];

        let semantic = normalize_and_hash(&stream(&tokens), DetectionMode::Loose);
        assert_eq!(semantic[0].hash, semantic[1].hash);
        assert_eq!(semantic[1].hash, semantic[2].hash);

        let mild_ignore_ids = normalize_and_hash_resolved(
            &stream(&tokens),
            ResolvedNormalization {
                locals_only: false,
                ignore_identifiers: true,
                ignore_string_values: false,
                ignore_numeric_values: false,
                consistent_identifiers: false,
            },
        );
        assert_eq!(mild_ignore_ids[0].hash, mild_ignore_ids[1].hash);
        assert_eq!(mild_ignore_ids[1].hash, mild_ignore_ids[2].hash);
    }

    #[test]
    fn loose_mode_blinds_string_literals() {
        let tokens = vec![
            make_token(TokenKind::StringLiteral("hello".to_string())),
            make_token(TokenKind::StringLiteral("world".to_string())),
        ];

        let hashed = normalize_and_hash(&stream(&tokens), DetectionMode::Loose);
        assert_eq!(hashed.len(), 2);
        assert_eq!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn loose_mode_blinds_numeric_literals() {
        let tokens = vec![
            make_token(TokenKind::NumericLiteral("42".to_string())),
            make_token(TokenKind::NumericLiteral("99".to_string())),
        ];

        let hashed = normalize_and_hash(&stream(&tokens), DetectionMode::Loose);
        assert_eq!(hashed.len(), 2);
        assert_eq!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn loose_mode_preserves_booleans() {
        let tokens = vec![
            make_token(TokenKind::BooleanLiteral(true)),
            make_token(TokenKind::BooleanLiteral(false)),
        ];

        let hashed = normalize_and_hash(&stream(&tokens), DetectionMode::Loose);
        assert_eq!(hashed.len(), 2);
        assert_ne!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn loose_mode_preserves_keywords() {
        let tokens = vec![
            make_token(TokenKind::Keyword(KeywordType::If)),
            make_token(TokenKind::Keyword(KeywordType::While)),
        ];

        let hashed = normalize_and_hash(&stream(&tokens), DetectionMode::Loose);
        assert_eq!(hashed.len(), 2);
        assert_ne!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn operators_have_distinct_hashes() {
        let tokens = vec![
            make_token(TokenKind::Operator(OperatorType::Add)),
            make_token(TokenKind::Operator(OperatorType::Sub)),
        ];

        let hashed = normalize_and_hash(&stream(&tokens), DetectionMode::Exact);
        assert_ne!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn punctuation_has_distinct_hashes() {
        let tokens = vec![
            make_token(TokenKind::Punctuation(PunctuationType::OpenParen)),
            make_token(TokenKind::Punctuation(PunctuationType::CloseParen)),
        ];

        let hashed = normalize_and_hash(&stream(&tokens), DetectionMode::Exact);
        assert_ne!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn template_literal_text_follows_string_normalization() {
        let tokens = vec![
            make_token(TokenKind::TemplateLiteral("Invoice ${}".to_string())),
            make_token(TokenKind::TemplateLiteral("Order ${}".to_string())),
        ];
        let exact = normalize_and_hash(&stream(&tokens), DetectionMode::Exact);
        assert_ne!(exact[0].hash, exact[1].hash);
        let strings_blinded = normalize_and_hash_resolved(
            &stream(&tokens),
            ResolvedNormalization::resolve(
                DetectionMode::Exact,
                &NormalizationConfig {
                    ignore_string_values: Some(true),
                    ..NormalizationConfig::default()
                },
            ),
        );
        assert_eq!(strings_blinded[0].hash, strings_blinded[1].hash);
    }

    #[test]
    fn regexp_literal_hashes_pattern_and_flags_across_all_modes() {
        let tokens = vec![
            make_token(TokenKind::RegExpLiteral("/foo/g".to_string())),
            make_token(TokenKind::RegExpLiteral("/bar/g".to_string())),
            make_token(TokenKind::RegExpLiteral("/foo/i".to_string())),
            make_token(TokenKind::RegExpLiteral("/foo/g".to_string())),
        ];
        for mode in [
            DetectionMode::Exact,
            DetectionMode::Structural,
            DetectionMode::Loose,
        ] {
            let hashed = normalize_and_hash(&stream(&tokens), mode);
            assert_ne!(
                hashed[0].hash, hashed[1].hash,
                "mode {mode:?} must distinguish regex patterns"
            );
            assert_ne!(
                hashed[0].hash, hashed[2].hash,
                "mode {mode:?} must distinguish regex flags"
            );
            assert_eq!(
                hashed[0].hash, hashed[3].hash,
                "mode {mode:?} must produce stable hash for equal regexes"
            );
        }
    }

    #[test]
    fn exact_mode_preserves_identifiers_and_literals() {
        let id_tokens = vec![
            make_token(TokenKind::Identifier(
                "foo".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Identifier(
                "bar".to_string(),
                IdentifierRole::Local,
            )),
        ];
        let hashed = normalize_and_hash(&stream(&id_tokens), DetectionMode::Exact);
        assert_ne!(hashed[0].hash, hashed[1].hash);

        let str_tokens = vec![
            make_token(TokenKind::StringLiteral("hello".to_string())),
            make_token(TokenKind::StringLiteral("world".to_string())),
        ];
        let hashed = normalize_and_hash(&stream(&str_tokens), DetectionMode::Exact);
        assert_ne!(hashed[0].hash, hashed[1].hash);

        let num_tokens = vec![
            make_token(TokenKind::NumericLiteral("42".to_string())),
            make_token(TokenKind::NumericLiteral("99".to_string())),
        ];
        let hashed = normalize_and_hash(&stream(&num_tokens), DetectionMode::Exact);
        assert_ne!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn exact_with_ignore_string_values_blinds_strings_only() {
        let resolved = ResolvedNormalization::resolve(
            DetectionMode::Exact,
            &NormalizationConfig {
                ignore_string_values: Some(true),
                ..NormalizationConfig::default()
            },
        );
        let id_tokens = vec![
            make_token(TokenKind::Identifier(
                "foo".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Identifier(
                "bar".to_string(),
                IdentifierRole::Local,
            )),
        ];
        let hashed = normalize_and_hash_resolved(&stream(&id_tokens), resolved);
        assert_ne!(
            hashed[0].hash, hashed[1].hash,
            "ignore_string_values preserves identifiers"
        );

        let num_tokens = vec![
            make_token(TokenKind::NumericLiteral("42".to_string())),
            make_token(TokenKind::NumericLiteral("99".to_string())),
        ];
        let hashed = normalize_and_hash_resolved(&stream(&num_tokens), resolved);
        assert_ne!(
            hashed[0].hash, hashed[1].hash,
            "ignore_string_values preserves numbers"
        );
    }

    #[test]
    fn different_token_kinds_produce_distinct_hashes() {
        let tokens = vec![
            make_token(TokenKind::Keyword(KeywordType::Const)),
            make_token(TokenKind::Identifier(
                "x".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::StringLiteral("x".to_string())),
            make_token(TokenKind::NumericLiteral("1".to_string())),
            make_token(TokenKind::BooleanLiteral(true)),
            make_token(TokenKind::NullLiteral),
            make_token(TokenKind::TemplateLiteral(String::new())),
            make_token(TokenKind::RegExpLiteral("/x/".to_string())),
            make_token(TokenKind::Operator(OperatorType::Add)),
            make_token(TokenKind::Punctuation(PunctuationType::OpenParen)),
        ];
        let hashed = normalize_and_hash(&stream(&tokens), DetectionMode::Exact);
        for i in 0..hashed.len() {
            for j in (i + 1)..hashed.len() {
                assert_ne!(
                    hashed[i].hash, hashed[j].hash,
                    "Token at index {i} and {j} should have distinct hashes"
                );
            }
        }
    }

    #[test]
    fn resolved_exact_with_ignore_identifiers_override() {
        let norm = ResolvedNormalization {
            locals_only: false,
            ignore_identifiers: true,
            ignore_string_values: false,
            ignore_numeric_values: false,
            consistent_identifiers: false,
        };
        let tokens = vec![
            make_token(TokenKind::Identifier(
                "foo".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Identifier(
                "bar".to_string(),
                IdentifierRole::Local,
            )),
        ];

        let hashed = normalize_and_hash_resolved(&stream(&tokens), norm);
        assert_eq!(hashed.len(), 2);
        assert_eq!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn resolved_exact_with_ignore_strings_override() {
        let norm = ResolvedNormalization {
            locals_only: false,
            ignore_identifiers: false,
            ignore_string_values: true,
            ignore_numeric_values: false,
            consistent_identifiers: false,
        };
        let tokens = vec![
            make_token(TokenKind::StringLiteral("hello".to_string())),
            make_token(TokenKind::StringLiteral("world".to_string())),
        ];

        let hashed = normalize_and_hash_resolved(&stream(&tokens), norm);
        assert_eq!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn resolved_exact_with_ignore_numbers_override() {
        let norm = ResolvedNormalization {
            locals_only: false,
            ignore_identifiers: false,
            ignore_string_values: false,
            ignore_numeric_values: true,
            consistent_identifiers: false,
        };
        let tokens = vec![
            make_token(TokenKind::NumericLiteral("42".to_string())),
            make_token(TokenKind::NumericLiteral("99".to_string())),
        ];

        let hashed = normalize_and_hash_resolved(&stream(&tokens), norm);
        assert_eq!(hashed[0].hash, hashed[1].hash);
    }

    #[test]
    fn resolved_loose_with_preserve_identifiers_override() {
        let norm = ResolvedNormalization {
            locals_only: false,
            ignore_identifiers: false,
            ignore_string_values: true,
            ignore_numeric_values: true,
            consistent_identifiers: false,
        };
        let tokens = vec![
            make_token(TokenKind::Identifier(
                "foo".to_string(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Identifier(
                "bar".to_string(),
                IdentifierRole::Local,
            )),
        ];

        let hashed = normalize_and_hash_resolved(&stream(&tokens), norm);
        assert_ne!(hashed[0].hash, hashed[1].hash);
    }

    mod proptests {
        use super::*;
        use crate::duplication::tokenize::{
            KeywordType, OperatorType, PunctuationType, SourceToken, TokenKind,
        };
        use oxc_span::Span;
        use proptest::prelude::*;

        fn make_token(kind: TokenKind) -> SourceToken {
            SourceToken {
                kind,
                span: Span::new(0, 0),
            }
        }

        fn arb_detection_mode() -> impl Strategy<Value = DetectionMode> {
            prop::sample::select(vec![
                DetectionMode::Exact,
                DetectionMode::Structural,
                DetectionMode::Loose,
            ])
        }

        fn arb_normalization() -> impl Strategy<Value = ResolvedNormalization> {
            (any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(ids, strings, nums)| {
                ResolvedNormalization {
                    locals_only: false,
                    ignore_identifiers: ids,
                    ignore_string_values: strings,
                    ignore_numeric_values: nums,
                    consistent_identifiers: false,
                }
            })
        }

        fn arb_token_kind() -> impl Strategy<Value = TokenKind> {
            prop_oneof![
                Just(TokenKind::Keyword(KeywordType::Const)),
                Just(TokenKind::Keyword(KeywordType::If)),
                Just(TokenKind::Keyword(KeywordType::Return)),
                (
                    "[a-zA-Z_][a-zA-Z0-9_]{0,30}",
                    prop::sample::select(vec![
                        IdentifierRole::Local,
                        IdentifierRole::Free,
                        IdentifierRole::Member,
                    ]),
                )
                    .prop_map(|(name, role)| TokenKind::Identifier(name, role)),
                "[a-zA-Z0-9 _.,!?]{0,50}".prop_map(TokenKind::StringLiteral),
                "[0-9]{1,10}(\\.[0-9]{1,5})?".prop_map(TokenKind::NumericLiteral),
                any::<bool>().prop_map(TokenKind::BooleanLiteral),
                Just(TokenKind::NullLiteral),
                Just(TokenKind::TemplateLiteral(String::new())),
                "/[a-z]{1,10}/[gim]{0,3}".prop_map(TokenKind::RegExpLiteral),
                Just(TokenKind::Operator(OperatorType::Add)),
                Just(TokenKind::Operator(OperatorType::Assign)),
                Just(TokenKind::Punctuation(PunctuationType::OpenParen)),
                Just(TokenKind::Punctuation(PunctuationType::CloseParen)),
            ]
        }

        proptest! {

            /// Same input always produces the same output (determinism).
            #[test]
            fn normalization_is_deterministic(
                kinds in prop::collection::vec(arb_token_kind(), 1..20),
                mode in arb_detection_mode(),
            ) {
                let tokens: Vec<SourceToken> = kinds.into_iter().map(make_token).collect();
                let result1 = normalize_and_hash(&stream(&tokens), mode);
                let result2 = normalize_and_hash(&stream(&tokens), mode);
                prop_assert_eq!(result1.len(), result2.len());
                for (a, b) in result1.iter().zip(result2.iter()) {
                    prop_assert_eq!(a.hash, b.hash, "Same input must produce same hash");
                }
            }

            /// Each normalization gives one hash per token.
            #[test]
            fn each_normalization_gives_one_hash_per_token(
                kinds in prop::collection::vec(arb_token_kind(), 0..30),
                norm in arb_normalization(),
            ) {
                let tokens: Vec<SourceToken> = kinds.into_iter().map(make_token).collect();
                let result = normalize_and_hash_resolved(&stream(&tokens), norm);
                prop_assert_eq!(result.len(), tokens.len());
            }

            /// The hash at index `i` is the hash of token `i`. A boundary
            /// token changes the hash of the tokens after it, so the inputs
            /// hold no boundary.
            #[test]
            fn the_hash_at_each_index_is_the_hash_of_that_token(
                kinds in prop::collection::vec(arb_token_kind(), 1..30),
                norm in arb_normalization(),
            ) {
                prop_assume!(!kinds.iter().any(|kind| matches!(kind, TokenKind::Boundary(_))));
                let tokens: Vec<SourceToken> = kinds.into_iter().map(make_token).collect();
                let result = normalize_and_hash_resolved(&stream(&tokens), norm);
                for (hashed, token) in result.iter().zip(&tokens) {
                    let alone = normalize_and_hash_resolved(&stream(std::slice::from_ref(token)), norm);
                    prop_assert_eq!(hashed.hash, alone[0].hash);
                }
            }
        }
    }

    const ALL_KEYWORDS: &[KeywordType] = &[
        KeywordType::Var,
        KeywordType::Let,
        KeywordType::Const,
        KeywordType::Function,
        KeywordType::Return,
        KeywordType::If,
        KeywordType::Else,
        KeywordType::For,
        KeywordType::While,
        KeywordType::Do,
        KeywordType::Switch,
        KeywordType::Case,
        KeywordType::Break,
        KeywordType::Continue,
        KeywordType::Default,
        KeywordType::Throw,
        KeywordType::Try,
        KeywordType::Catch,
        KeywordType::Finally,
        KeywordType::New,
        KeywordType::Delete,
        KeywordType::Typeof,
        KeywordType::Instanceof,
        KeywordType::In,
        KeywordType::Of,
        KeywordType::Void,
        KeywordType::This,
        KeywordType::Super,
        KeywordType::Class,
        KeywordType::Extends,
        KeywordType::Import,
        KeywordType::Export,
        KeywordType::From,
        KeywordType::As,
        KeywordType::Async,
        KeywordType::Await,
        KeywordType::Yield,
        KeywordType::Static,
        KeywordType::Get,
        KeywordType::Set,
        KeywordType::Type,
        KeywordType::Interface,
        KeywordType::Enum,
        KeywordType::Implements,
        KeywordType::Abstract,
        KeywordType::Declare,
        KeywordType::Readonly,
        KeywordType::Keyof,
        KeywordType::Satisfies,
        KeywordType::TsString,
        KeywordType::TsNumber,
        KeywordType::TsBoolean,
        KeywordType::TsAny,
        KeywordType::TsVoid,
        KeywordType::TsUndefined,
        KeywordType::TsNever,
        KeywordType::TsUnknown,
    ];

    const ALL_OPERATORS: &[OperatorType] = &[
        OperatorType::Assign,
        OperatorType::Add,
        OperatorType::Sub,
        OperatorType::Mul,
        OperatorType::Div,
        OperatorType::Mod,
        OperatorType::Exp,
        OperatorType::Eq,
        OperatorType::NEq,
        OperatorType::StrictEq,
        OperatorType::StrictNEq,
        OperatorType::Lt,
        OperatorType::Gt,
        OperatorType::LtEq,
        OperatorType::GtEq,
        OperatorType::And,
        OperatorType::Or,
        OperatorType::Not,
        OperatorType::BitwiseAnd,
        OperatorType::BitwiseOr,
        OperatorType::BitwiseXor,
        OperatorType::BitwiseNot,
        OperatorType::ShiftLeft,
        OperatorType::ShiftRight,
        OperatorType::UnsignedShiftRight,
        OperatorType::NullishCoalescing,
        OperatorType::OptionalChaining,
        OperatorType::Spread,
        OperatorType::Ternary,
        OperatorType::Arrow,
        OperatorType::Comma,
        OperatorType::AddAssign,
        OperatorType::SubAssign,
        OperatorType::MulAssign,
        OperatorType::DivAssign,
        OperatorType::ModAssign,
        OperatorType::ExpAssign,
        OperatorType::AndAssign,
        OperatorType::OrAssign,
        OperatorType::NullishAssign,
        OperatorType::BitwiseAndAssign,
        OperatorType::BitwiseOrAssign,
        OperatorType::BitwiseXorAssign,
        OperatorType::ShiftLeftAssign,
        OperatorType::ShiftRightAssign,
        OperatorType::UnsignedShiftRightAssign,
        OperatorType::Increment,
        OperatorType::Decrement,
        OperatorType::Instanceof,
        OperatorType::In,
    ];

    const ALL_PUNCTUATIONS: &[PunctuationType] = &[
        PunctuationType::OpenParen,
        PunctuationType::CloseParen,
        PunctuationType::OpenBrace,
        PunctuationType::CloseBrace,
        PunctuationType::OpenBracket,
        PunctuationType::CloseBracket,
        PunctuationType::Semicolon,
        PunctuationType::Colon,
        PunctuationType::Dot,
    ];

    #[test]
    fn precomputed_js_hash_table_matches_reference_hashing() {
        let mut tokens = Vec::new();
        for &kw in ALL_KEYWORDS {
            tokens.push(make_token(TokenKind::Keyword(kw)));
        }
        for &op in ALL_OPERATORS {
            tokens.push(make_token(TokenKind::Operator(op)));
        }
        for &p in ALL_PUNCTUATIONS {
            tokens.push(make_token(TokenKind::Punctuation(p)));
        }
        tokens.extend([
            make_token(TokenKind::BooleanLiteral(false)),
            make_token(TokenKind::BooleanLiteral(true)),
            make_token(TokenKind::NullLiteral),
            make_token(TokenKind::Identifier(
                "localVar".into(),
                IdentifierRole::Local,
            )),
            make_token(TokenKind::Identifier("Math".into(), IdentifierRole::Free)),
            make_token(TokenKind::Identifier("prop".into(), IdentifierRole::Member)),
            make_token(TokenKind::StringLiteral("hello".into())),
            make_token(TokenKind::StringLiteral("x".repeat(200))),
            make_token(TokenKind::NumericLiteral("42".into())),
            make_token(TokenKind::TemplateLiteral("tpl".into())),
            make_token(TokenKind::RegExpLiteral("/abc/gi".into())),
            make_token(TokenKind::Boundary("markup".into())),
            make_token(TokenKind::Keyword(KeywordType::Const)),
            make_token(TokenKind::Identifier("div".into(), IdentifierRole::Member)),
            make_token(TokenKind::Boundary("js".into())),
            make_token(TokenKind::Keyword(KeywordType::TsString)),
            make_token(TokenKind::Identifier("after".into(), IdentifierRole::Local)),
        ]);
        let ts = stream(&tokens);

        for identifiers in [
            IdentifierBlinding::None,
            IdentifierBlinding::LocalsOnly,
            IdentifierBlinding::All,
        ] {
            for ignore_string_values in [false, true] {
                for ignore_numeric_values in [false, true] {
                    let plan = NormalizationPlan {
                        identifiers,
                        ignore_string_values,
                        ignore_numeric_values,
                        consistent_identifiers: false,
                    };
                    let fast = normalize_and_hash_plan(&ts, plan);
                    let mut ns = "js";
                    let expected: Vec<u64> = ts
                        .iter()
                        .map(|tok| {
                            if let TokenKindRef::Boundary(name) = tok.kind {
                                ns = name;
                            }
                            hash_token_plan(tok.kind, plan, ns)
                        })
                        .collect();
                    let actual: Vec<u64> = fast.iter().map(|t| t.hash).collect();
                    assert_eq!(actual, expected, "mismatch for plan {plan:?}");
                }
            }
        }
    }

    #[test]
    fn role_tracking_skip_matches_full_role_tracking_for_non_local_plans() {
        let source = "\
import { useState } from 'react';
export function compute<T>(items: T[], require: (s: string) => T): T[] {
  const local = require('./x');
  const [count, setCount] = useState(0);
  if (count > 0) {
    var hoisted = items.length;
    setCount(hoisted + Math.max(1, count));
  }
  return [...items, local];
}
";
        let path = std::path::Path::new("sample.tsx");
        let with_roles = crate::duplication::tokenize::tokenize_file_with_role_tracking(
            path,
            source,
            super::super::token_types::TypeStripping::None,
            true,
            true,
        );
        let without_roles = crate::duplication::tokenize::tokenize_file_with_role_tracking(
            path,
            source,
            super::super::token_types::TypeStripping::None,
            true,
            false,
        );

        for mode in [DetectionMode::Exact, DetectionMode::Loose] {
            let a: Vec<u64> = normalize_and_hash(&with_roles.tokens, mode)
                .into_iter()
                .map(|t| t.hash)
                .collect();
            let b: Vec<u64> = normalize_and_hash(&without_roles.tokens, mode)
                .into_iter()
                .map(|t| t.hash)
                .collect();
            assert_eq!(a, b, "hashes must match for mode {mode:?}");
        }
    }
}
