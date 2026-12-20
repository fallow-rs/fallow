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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PackedToken {
    kind: PackedKind,
    span: Span,
}

/// The byte span of one token. The token cache stores it, and a warm run moves
/// the stored spans into [`ExactTokens`] without a copy.
#[derive(Debug, Clone, Copy, Encode, Decode)]
pub(super) struct PackedSpan {
    start: u32,
    end: u32,
}

impl From<Span> for PackedSpan {
    fn from(span: Span) -> Self {
        Self {
            start: span.start,
            end: span.end,
        }
    }
}

impl From<PackedSpan> for Span {
    fn from(span: PackedSpan) -> Self {
        Self::new(span.start, span.end)
    }
}

/// After normalization, an exact match needs the source spans, the section
/// boundaries and the semicolons. Only identifier checks need the names.
#[derive(Clone)]
pub(super) struct ExactTokens {
    pub(super) spans: Vec<PackedSpan>,
    pub(super) kinds: Vec<ExactKind>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ExactKind {
    Boundary,
    Semicolon,
    Other,
}

impl PackedKind {
    pub(super) const fn exact_kind(self) -> ExactKind {
        match self {
            Self::Boundary(_) => ExactKind::Boundary,
            Self::Punctuation(PunctuationType::Semicolon) => ExactKind::Semicolon,
            _ => ExactKind::Other,
        }
    }
}

/// The kinds, the spans, the text and the text ends of a [`TokenStream`].
pub(super) type StreamParts<'a> = (Vec<PackedKind>, Vec<PackedSpan>, &'a str, &'a [u32]);

/// A [`TokenKind`] with the index of its text in place of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub(super) enum PackedKind {
    Keyword(KeywordType),
    LocalIdentifier(u32),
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
        }
    }

    /// An empty stream with room for `capacity` tokens.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            tokens: Vec::with_capacity(capacity),
            text: String::new(),
            text_ends: Vec::new(),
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

    /// Add the tokens of `other` at the end.
    pub fn append(&mut self, other: &Self) {
        self.tokens.reserve(other.len());
        for token in other.iter() {
            self.push_kind(token.kind, token.span);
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

    pub(super) fn into_exact(self) -> ExactTokens {
        let spans = self.tokens.iter().map(|token| token.span.into()).collect();
        let kinds = self
            .tokens
            .iter()
            .map(|token| token.kind.exact_kind())
            .collect();
        ExactTokens { spans, kinds }
    }

    /// The byte spans of all tokens in order, without decoding token text.
    pub(super) fn spans(&self) -> impl ExactSizeIterator<Item = Span> + '_ {
        self.tokens.iter().map(|token| token.span)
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

    /// The parts that the token cache stores.
    pub(super) fn parts(&self) -> StreamParts<'_> {
        (
            self.tokens.iter().map(|token| token.kind).collect(),
            self.tokens.iter().map(|token| token.span.into()).collect(),
            &self.text,
            &self.text_ends,
        )
    }

    /// Whether parts that a cache stored make a stream: one span for each
    /// kind, text ends in order on character boundaries, and a text for
    /// each text index.
    pub(super) fn parts_agree(
        kinds: &[PackedKind],
        span_count: usize,
        text: &str,
        text_ends: &[u32],
    ) -> bool {
        let text_count = text_ends.len();
        kinds.len() == span_count
            && text_ends.last().map_or(0, |end| *end as usize) == text.len()
            && text_ends.windows(2).all(|pair| pair[0] <= pair[1])
            && text_ends
                .iter()
                .all(|end| text.is_char_boundary(*end as usize))
            && kinds.iter().all(|kind| match *kind {
                PackedKind::LocalIdentifier(index)
                | PackedKind::FreeIdentifier(index)
                | PackedKind::MemberIdentifier(index)
                | PackedKind::StringLiteral(index)
                | PackedKind::NumericLiteral(index)
                | PackedKind::TemplateLiteral(index)
                | PackedKind::RegExpLiteral(index)
                | PackedKind::Boundary(index) => (index as usize) < text_count,
                _ => true,
            })
    }

    /// The stream of the parts that [`Self::parts`] gave, or `None` when the
    /// parts do not agree.
    pub(super) fn from_parts(
        kinds: &[PackedKind],
        spans: impl ExactSizeIterator<Item = Span>,
        text: String,
        text_ends: Vec<u32>,
    ) -> Option<Self> {
        if !Self::parts_agree(kinds, spans.len(), &text, &text_ends) {
            return None;
        }
        let tokens = kinds
            .iter()
            .zip(spans)
            .map(|(kind, span)| PackedToken { kind: *kind, span })
            .collect();
        Some(Self {
            tokens,
            text,
            text_ends,
        })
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

    #[test]
    fn a_packed_token_takes_16_bytes() {
        assert_eq!(std::mem::size_of::<PackedToken>(), 16);
    }

    #[test]
    fn the_cache_parts_round_trip() {
        let stream = TokenStream::from(sample());
        let (kinds, spans, text, text_ends) = stream.parts();
        let rebuilt = TokenStream::from_parts(
            &kinds,
            spans.iter().map(|&span| span.into()),
            text.to_owned(),
            text_ends.to_vec(),
        );
        assert_eq!(rebuilt, Some(stream));
    }

    #[test]
    fn parts_that_do_not_agree_give_no_stream() {
        let stream = TokenStream::from(sample());
        let (kinds, spans, text, text_ends) = stream.parts();
        let spans = || spans.iter().map(|&span| span.into());
        let short_text = text[..text.len() - 1].to_owned();
        assert_eq!(
            TokenStream::from_parts(&kinds, spans(), short_text, text_ends.to_vec()),
            None
        );
        assert_eq!(
            TokenStream::from_parts(&kinds[1..], spans(), text.to_owned(), text_ends.to_vec()),
            None
        );
        let mut bad_kinds = kinds.clone();
        bad_kinds[2] = PackedKind::LocalIdentifier(u32::MAX);
        assert_eq!(
            TokenStream::from_parts(&bad_kinds, spans(), text.to_owned(), text_ends.to_vec()),
            None
        );
        let mut bad_regex_kinds = kinds.clone();
        bad_regex_kinds[9] = PackedKind::RegExpLiteral(u32::MAX);
        assert_eq!(
            TokenStream::from_parts(
                &bad_regex_kinds,
                spans(),
                text.to_owned(),
                text_ends.to_vec()
            ),
            None
        );
        // "é" is two bytes, so an end inside it is not a char boundary.
        let mut split_char = text_ends.to_vec();
        split_char[1] -= 1;
        assert_eq!(
            TokenStream::from_parts(&kinds, spans(), text.to_owned(), split_char),
            None
        );
    }
}
