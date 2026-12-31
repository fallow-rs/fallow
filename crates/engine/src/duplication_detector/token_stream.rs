//! The compact storage of the tokens of one file.
//!
//! The duplication analysis keeps the tokens of every file in memory at the
//! same time. A [`SourceToken`] holds an owned [`TokenKind`], so each
//! identifier and literal costs a heap allocation, and each token costs 40
//! bytes. A [`TokenStream`] stores each token in 16 bytes, and the text of
//! all identifiers and literals of the file in one buffer.

use bitcode::{Decode, Encode};
use oxc_span::Span;

use super::token_types::{
    IdentifierRole, KeywordType, OperatorType, PunctuationType, SourceToken, TokenKind,
};

/// The tokens of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenStream {
    tokens: Vec<PackedToken>,
    /// The text of each identifier and literal, one after the other.
    text: String,
    /// The end offset in `text` of each text. Text `i` starts at the end of
    /// text `i - 1`.
    text_ends: Vec<u32>,
    /// Syntax that has no token of its own, in source order.
    details: Vec<Detail>,
}

/// Syntax that has no token of its own, such as `?.` or the text of a JSX
/// element. Detection folds it into the hash of the token at `token`, so the
/// syntax changes neither the token count nor the token spans.
///
/// A clone fingerprint leaves details out ([`TokenStream::without_details`]).
/// A new kind of syntax in this list thus keeps every saved clone key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Detail {
    token: u32,
    kind: DetailKind,
    text: u32,
}

/// The part of the normalization that a detail follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailKind {
    /// Compared in every mode.
    Syntax,
    /// Compared as an identifier.
    Name(IdentifierRole),
    /// Compared as a string literal.
    Text,
    /// Compared as a numeric literal.
    Number,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PackedToken {
    kind: PackedKind,
    span: Span,
}

/// After normalization, an exact match needs the source spans, the section
/// boundaries and the semicolons. Only identifier checks need the names.
#[derive(Clone)]
pub(super) struct ExactTokens {
    pub(super) spans: ExactSpans,
    pub(super) kinds: Vec<ExactKind>,
}

/// A cached file of at most 65,535 bytes needs only 16 bits per offset.
#[derive(Clone)]
pub(super) enum ExactSpans {
    Short(Vec<[u16; 2]>),
    Full(Vec<Span>),
}

impl ExactSpans {
    pub(super) fn get(&self, index: usize) -> Option<Span> {
        match self {
            Self::Short(spans) => {
                let &[start, end] = spans.get(index)?;
                Some(Span::new(u32::from(start), u32::from(end)))
            }
            Self::Full(spans) => spans.get(index).copied(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub(super) enum ExactKind {
    Boundary,
    Semicolon,
    Other,
}

impl PackedKind {
    const fn exact_kind(self) -> ExactKind {
        match self {
            Self::Boundary(_) => ExactKind::Boundary,
            Self::Punctuation(PunctuationType::Semicolon) => ExactKind::Semicolon,
            _ => ExactKind::Other,
        }
    }
}

/// A [`TokenKind`] with the index of its text in place of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackedKind {
    Keyword(KeywordType),
    LocalIdentifier(u32),
    ModuleLevelIdentifier(u32),
    FreeIdentifier(u32),
    MemberIdentifier(u32),
    StringLiteral(u32),
    NumericLiteral(u32),
    BooleanLiteral(bool),
    NullLiteral,
    TemplateLiteral(u32),
    RegExpLiteral(u32),
    Operator(OperatorType),
    Punctuation(PunctuationType),
    Boundary(u32),
}

/// A [`TokenKind`] that borrows its text from a [`TokenStream`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKindRef<'a> {
    /// A language keyword.
    Keyword(KeywordType),
    /// An identifier with its name and syntactic role.
    Identifier(&'a str, IdentifierRole),
    /// A string literal with its raw text.
    StringLiteral(&'a str),
    /// A numeric literal with its raw text.
    NumericLiteral(&'a str),
    /// A `true` / `false` literal.
    BooleanLiteral(bool),
    /// The `null` literal.
    NullLiteral,
    /// A template literal with its static text.
    TemplateLiteral(&'a str),
    /// A regular expression literal with its canonical `/pattern/flags` text.
    RegExpLiteral(&'a str),
    /// An operator.
    Operator(OperatorType),
    /// A punctuation token.
    Punctuation(PunctuationType),
    /// The separator between two tokenized regions of a file.
    Boundary(&'a str),
}

/// One token of a [`TokenStream`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenRef<'a> {
    /// The kind of the token.
    pub kind: TokenKindRef<'a>,
    /// Byte offset into the source file.
    pub span: Span,
}

impl TokenKind {
    /// This kind with borrowed text.
    #[must_use]
    pub fn as_kind_ref(&self) -> TokenKindRef<'_> {
        match self {
            Self::Keyword(keyword) => TokenKindRef::Keyword(*keyword),
            Self::Identifier(text, role) => TokenKindRef::Identifier(text, *role),
            Self::StringLiteral(text) => TokenKindRef::StringLiteral(text),
            Self::NumericLiteral(text) => TokenKindRef::NumericLiteral(text),
            Self::BooleanLiteral(value) => TokenKindRef::BooleanLiteral(*value),
            Self::NullLiteral => TokenKindRef::NullLiteral,
            Self::TemplateLiteral(text) => TokenKindRef::TemplateLiteral(text),
            Self::RegExpLiteral(text) => TokenKindRef::RegExpLiteral(text),
            Self::Operator(operator) => TokenKindRef::Operator(*operator),
            Self::Punctuation(punctuation) => TokenKindRef::Punctuation(*punctuation),
            Self::Boundary(text) => TokenKindRef::Boundary(text),
        }
    }
}

impl TokenKindRef<'_> {
    /// The owned [`TokenKind`] of this kind.
    #[must_use]
    pub fn to_owned_kind(self) -> TokenKind {
        match self {
            Self::Keyword(keyword) => TokenKind::Keyword(keyword),
            Self::Identifier(text, role) => TokenKind::Identifier(text.to_owned(), role),
            Self::StringLiteral(text) => TokenKind::StringLiteral(text.to_owned()),
            Self::NumericLiteral(text) => TokenKind::NumericLiteral(text.to_owned()),
            Self::BooleanLiteral(value) => TokenKind::BooleanLiteral(value),
            Self::NullLiteral => TokenKind::NullLiteral,
            Self::TemplateLiteral(text) => TokenKind::TemplateLiteral(text.to_owned()),
            Self::RegExpLiteral(text) => TokenKind::RegExpLiteral(text.to_owned()),
            Self::Operator(operator) => TokenKind::Operator(operator),
            Self::Punctuation(punctuation) => TokenKind::Punctuation(punctuation),
            Self::Boundary(text) => TokenKind::Boundary(text.to_owned()),
        }
    }
}

impl TokenStream {
    /// An empty stream.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            tokens: Vec::new(),
            text: String::new(),
            text_ends: Vec::new(),
            details: Vec::new(),
        }
    }

    /// An empty stream with room for `capacity` tokens.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            tokens: Vec::with_capacity(capacity),
            text: String::new(),
            text_ends: Vec::new(),
            details: Vec::new(),
        }
    }

    /// The number of tokens.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tokens.len()
    }

    /// Whether the stream has no tokens.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// Add a token at the end.
    pub fn push(&mut self, token: &SourceToken) {
        self.push_kind(token.kind.as_kind_ref(), token.span);
    }

    /// Add a token of `kind` at `span` at the end. The stream copies the text
    /// of the kind.
    pub fn push_kind(&mut self, kind: TokenKindRef<'_>, span: Span) {
        let kind = match kind {
            TokenKindRef::Keyword(keyword) => PackedKind::Keyword(keyword),
            TokenKindRef::Identifier(text, IdentifierRole::Local) => {
                PackedKind::LocalIdentifier(self.push_text(text))
            }
            TokenKindRef::Identifier(text, IdentifierRole::ModuleLevel) => {
                PackedKind::ModuleLevelIdentifier(self.push_text(text))
            }
            TokenKindRef::Identifier(text, IdentifierRole::Free) => {
                PackedKind::FreeIdentifier(self.push_text(text))
            }
            TokenKindRef::Identifier(text, IdentifierRole::Member) => {
                PackedKind::MemberIdentifier(self.push_text(text))
            }
            TokenKindRef::StringLiteral(text) => PackedKind::StringLiteral(self.push_text(text)),
            TokenKindRef::NumericLiteral(text) => PackedKind::NumericLiteral(self.push_text(text)),
            TokenKindRef::BooleanLiteral(value) => PackedKind::BooleanLiteral(value),
            TokenKindRef::NullLiteral => PackedKind::NullLiteral,
            TokenKindRef::TemplateLiteral(text) => {
                PackedKind::TemplateLiteral(self.push_text(text))
            }
            TokenKindRef::RegExpLiteral(text) => PackedKind::RegExpLiteral(self.push_text(text)),
            TokenKindRef::Operator(operator) => PackedKind::Operator(operator),
            TokenKindRef::Punctuation(punctuation) => PackedKind::Punctuation(punctuation),
            TokenKindRef::Boundary(text) => PackedKind::Boundary(self.push_text(text)),
        };
        self.tokens.push(PackedToken { kind, span });
    }

    /// Add a detail to the last token, or to the first one when the stream has
    /// no token yet.
    pub fn push_detail_after(&mut self, kind: DetailKind, text: &str) {
        self.push_detail(self.tokens.len().saturating_sub(1), kind, text);
    }

    /// Add a detail to the next token, or to the last one when no token
    /// follows.
    pub fn push_detail_before(&mut self, kind: DetailKind, text: &str) {
        self.push_detail(self.tokens.len(), kind, text);
    }

    /// Add JSX text to the last token. A comment between two parts of a text
    /// has no token, so the parts join to one detail.
    pub fn extend_text_detail_after(&mut self, text: &str) {
        let token = u32::try_from(self.tokens.len().saturating_sub(1)).unwrap_or(u32::MAX);
        match self.details.last().copied() {
            Some(last) if last.kind == DetailKind::Text && last.token == token => {
                let before = self.text(last.text);
                let text = match text.strip_prefix(' ') {
                    Some(rest) if before.ends_with(' ') => rest,
                    _ => text,
                };
                let joined = format!("{before}{text}");
                let joined = self.push_text(&joined);
                if let Some(last) = self.details.last_mut() {
                    last.text = joined;
                }
            }
            _ => self.push_detail_after(DetailKind::Text, text),
        }
    }

    fn push_detail(&mut self, token: usize, kind: DetailKind, text: &str) {
        let token = u32::try_from(token).unwrap_or(u32::MAX);
        let text = self.push_text(text);
        self.details.push(Detail { token, kind, text });
    }

    /// Each detail with the index of its token, in source order.
    pub fn details(&self) -> impl Iterator<Item = (usize, DetailKind, &str)> + '_ {
        let last = self.tokens.len().checked_sub(1);
        self.details.iter().filter_map(move |detail| {
            let token = (detail.token as usize).min(last?);
            Some((token, detail.kind, self.text(detail.text)))
        })
    }

    /// The stream without its details, for a clone fingerprint.
    #[must_use]
    pub fn without_details(mut self) -> Self {
        self.details.clear();
        self
    }

    /// Add the tokens of `other` at the end.
    pub fn append(&mut self, other: &Self) {
        let offset = self.len();
        self.tokens.reserve(other.len());
        for token in other.iter() {
            self.push_kind(token.kind, token.span);
        }
        for (token, kind, text) in other.details() {
            self.push_detail(offset + token, kind, text);
        }
    }

    /// Replace the span of each token with `map` of it.
    pub fn map_spans(&mut self, mut map: impl FnMut(Span) -> Span) {
        for token in &mut self.tokens {
            token.span = map(token.span);
        }
    }

    fn push_text(&mut self, text: &str) -> u32 {
        let index = u32::try_from(self.text_ends.len()).unwrap_or(u32::MAX);
        self.text.push_str(text);
        self.text_ends
            .push(u32::try_from(self.text.len()).unwrap_or(u32::MAX));
        index
    }

    fn text(&self, index: u32) -> &str {
        let index = index as usize;
        let start = index
            .checked_sub(1)
            .and_then(|previous| self.text_ends.get(previous))
            .map_or(0, |end| *end as usize);
        let end = self.text_ends.get(index).map_or(start, |end| *end as usize);
        self.text.get(start..end).unwrap_or("")
    }

    /// The token at `index`, or `None` past the end.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<TokenRef<'_>> {
        self.tokens.get(index).map(|token| self.token_ref(*token))
    }

    /// The tokens in order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = TokenRef<'_>> + '_ {
        self.tokens.iter().map(|token| self.token_ref(*token))
    }

    pub(super) fn exact_kind(&self, index: usize) -> Option<ExactKind> {
        self.tokens.get(index).map(|token| token.kind.exact_kind())
    }

    /// The token data that exact detection reads.
    pub(super) fn to_exact(&self) -> ExactTokens {
        ExactTokens {
            spans: ExactSpans::Full(self.spans().collect()),
            kinds: self.exact_kinds(),
        }
    }

    pub(super) fn exact_kinds(&self) -> Vec<ExactKind> {
        self.tokens
            .iter()
            .map(|token| token.kind.exact_kind())
            .collect()
    }

    /// The byte spans of all tokens in order, without decoding token text.
    pub(super) fn spans(&self) -> impl ExactSizeIterator<Item = Span> + '_ {
        self.tokens.iter().map(|token| token.span)
    }

    /// Whether a token refers to a declaration at the top of the script.
    pub(super) fn has_module_level_references(&self) -> bool {
        self.tokens
            .iter()
            .any(|token| matches!(token.kind, PackedKind::ModuleLevelIdentifier(_)))
    }

    /// The byte span of the token at `index`, without decoding token text.
    #[must_use]
    pub(super) fn span_at(&self, index: usize) -> Option<Span> {
        self.tokens.get(index).map(|token| token.span)
    }

    /// First token index in `0..len` whose `span.start` is at least
    /// `target_start`, assuming the prefix is sorted by `start`.
    #[must_use]
    pub(super) fn partition_point_start_in(&self, len: usize, target_start: u32) -> usize {
        let prefix_len = len.min(self.tokens.len());
        self.tokens[..prefix_len].partition_point(|token| token.span.start < target_start)
    }

    fn token_ref(&self, token: PackedToken) -> TokenRef<'_> {
        let kind = match token.kind {
            PackedKind::Keyword(keyword) => TokenKindRef::Keyword(keyword),
            PackedKind::LocalIdentifier(text) => {
                TokenKindRef::Identifier(self.text(text), IdentifierRole::Local)
            }
            PackedKind::ModuleLevelIdentifier(text) => {
                TokenKindRef::Identifier(self.text(text), IdentifierRole::ModuleLevel)
            }
            PackedKind::FreeIdentifier(text) => {
                TokenKindRef::Identifier(self.text(text), IdentifierRole::Free)
            }
            PackedKind::MemberIdentifier(text) => {
                TokenKindRef::Identifier(self.text(text), IdentifierRole::Member)
            }
            PackedKind::StringLiteral(text) => TokenKindRef::StringLiteral(self.text(text)),
            PackedKind::NumericLiteral(text) => TokenKindRef::NumericLiteral(self.text(text)),
            PackedKind::BooleanLiteral(value) => TokenKindRef::BooleanLiteral(value),
            PackedKind::NullLiteral => TokenKindRef::NullLiteral,
            PackedKind::TemplateLiteral(text) => TokenKindRef::TemplateLiteral(self.text(text)),
            PackedKind::RegExpLiteral(text) => TokenKindRef::RegExpLiteral(self.text(text)),
            PackedKind::Operator(operator) => TokenKindRef::Operator(operator),
            PackedKind::Punctuation(punctuation) => TokenKindRef::Punctuation(punctuation),
            PackedKind::Boundary(text) => TokenKindRef::Boundary(self.text(text)),
        };
        TokenRef {
            kind,
            span: token.span,
        }
    }

    /// The tokens as owned [`SourceToken`] values.
    #[must_use]
    pub fn to_tokens(&self) -> Vec<SourceToken> {
        self.iter()
            .map(|token| SourceToken {
                kind: token.kind.to_owned_kind(),
                span: token.span,
            })
            .collect()
    }
}

impl From<Vec<SourceToken>> for TokenStream {
    fn from(tokens: Vec<SourceToken>) -> Self {
        let mut stream = Self::with_capacity(tokens.len());
        for token in &tokens {
            stream.push(token);
        }
        stream
    }
}

impl FromIterator<SourceToken> for TokenStream {
    fn from_iter<I: IntoIterator<Item = SourceToken>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let mut stream = Self::with_capacity(iter.size_hint().0);
        for token in iter {
            stream.push(&token);
        }
        stream
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(kind: TokenKind, start: u32) -> SourceToken {
        SourceToken {
            kind,
            span: Span::new(start, start + 1),
        }
    }

    fn sample() -> Vec<SourceToken> {
        vec![
            token(TokenKind::Boundary("js".to_owned()), 0),
            token(TokenKind::Keyword(KeywordType::Const), 0),
            token(
                TokenKind::Identifier("é".to_owned(), IdentifierRole::Local),
                6,
            ),
            token(
                TokenKind::Identifier("Math".to_owned(), IdentifierRole::Free),
                7,
            ),
            token(
                TokenKind::Identifier("max".to_owned(), IdentifierRole::Member),
                8,
            ),
            token(TokenKind::Operator(OperatorType::Assign), 8),
            token(TokenKind::StringLiteral(String::new()), 10),
            token(TokenKind::NumericLiteral("1_000".to_owned()), 12),
            token(TokenKind::TemplateLiteral("a${}b".to_owned()), 14),
            token(TokenKind::BooleanLiteral(true), 16),
            token(TokenKind::NullLiteral, 18),
            token(TokenKind::RegExpLiteral("/a+/gi".to_owned()), 20),
            token(TokenKind::Punctuation(PunctuationType::Semicolon), 22),
        ]
    }

    #[test]
    fn a_stream_gives_back_each_token() {
        let tokens = sample();
        let stream = TokenStream::from(tokens.clone());
        assert_eq!(stream.len(), tokens.len());
        assert_eq!(stream.to_tokens().len(), tokens.len());
        for (index, (owned, stored)) in tokens.iter().zip(stream.to_tokens()).enumerate() {
            assert_eq!(owned.kind, stored.kind, "kind of token {index}");
            assert_eq!(owned.span, stored.span, "span of token {index}");
        }
        assert_eq!(stream.get(tokens.len()), None);
    }

    /// A detail at the end of one section must not reach the boundary token of
    /// the next section.
    #[test]
    fn a_detail_stays_inside_its_section() {
        let mut section = TokenStream::new();
        section.push(&token(TokenKind::NullLiteral, 0));
        section.push_detail_before(DetailKind::Syntax, "debugger");

        let mut merged = TokenStream::from(sample());
        let last = merged.len();
        merged.append(&section);
        merged.push(&token(TokenKind::Boundary("style".to_owned()), 30));

        assert_eq!(
            merged.details().collect::<Vec<_>>(),
            [(last, DetailKind::Syntax, "debugger")]
        );
    }

    #[test]
    fn a_packed_token_takes_16_bytes() {
        assert_eq!(std::mem::size_of::<PackedToken>(), 16);
    }
}
