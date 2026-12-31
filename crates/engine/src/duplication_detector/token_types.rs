//! Token type definitions for clone detection tokenization.
//!
//! Contains the normalized token types (`TokenKind`, `KeywordType`, `OperatorType`,
//! `PunctuationType`), the `SourceToken` wrapper, and `FileTokens` result struct.

use oxc_span::Span;

/// A single token extracted from the AST with its source location.
#[derive(Debug, Clone)]
pub struct SourceToken {
    /// The kind of token.
    pub kind: TokenKind,
    /// Byte offset into the source file.
    pub span: Span,
}

/// Syntactic role of an identifier token for role-aware clone detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IdentifierRole {
    /// Declared name or parameter that is not an import or ambient, or a
    /// reference to one in a nested scope. Safe to rename consistently in
    /// role-aware matching.
    Local,
    /// Reference to a declaration at the top of the script. A copy in another
    /// file can rename this name, or can import it and keep it.
    ModuleLevel,
    /// Free reference: an imported binding, static `require(...)` binding,
    /// ambient `declare` binding, or global symbol such as `useState` or `Math`.
    Free,
    /// Member, property, method, JSX, export-alias, or non-JS lexical name
    /// (`expr.property`, `{ key: value }`, `<div className>`).
    Member,
}

impl IdentifierRole {
    /// Whether the file itself declares the name, so a copy can rename it.
    #[must_use]
    pub const fn is_local(self) -> bool {
        matches!(self, Self::Local | Self::ModuleLevel)
    }
}

/// Which TypeScript type syntax the tokenizer removes before matching.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TypeStripping {
    /// Keep all TypeScript type syntax.
    #[default]
    None,
    /// Strip parameter, variable, and return type annotations (plus generic
    /// type parameter lists) inside functions that have bodies, while keeping
    /// top-level type declarations, interfaces, and call type arguments.
    FunctionBodies,
    /// Strip all TypeScript type annotations, interfaces, type aliases,
    /// generics, type imports/exports, and type assertions (`crossLanguage`).
    All,
}

impl TypeStripping {
    pub(super) const fn for_config(config: &fallow_config::DuplicationConfig) -> Self {
        if config.cross_language {
            Self::All
        } else if matches!(config.mode, fallow_config::DetectionMode::Structural) {
            Self::FunctionBodies
        } else {
            Self::None
        }
    }

    /// Map the legacy `crossLanguage` boolean to a [`TypeStripping`] mode.
    #[must_use]
    pub const fn from_cross_language(cross_language: bool) -> Self {
        if cross_language {
            Self::All
        } else {
            Self::None
        }
    }

    /// Stable byte tag for cache mode hashing.
    #[must_use]
    pub(super) const fn cache_tag(self) -> u8 {
        match self {
            Self::None => 0,
            Self::FunctionBodies => 1,
            Self::All => 2,
        }
    }
}

/// Normalized token types for clone detection.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// A language keyword.
    Keyword(KeywordType),
    /// An identifier with its name and syntactic role; normalization may erase
    /// the name.
    Identifier(String, IdentifierRole),
    /// A string literal with its raw text; normalization may erase the value.
    StringLiteral(String),
    /// A numeric literal with its raw text; normalization may erase the value.
    NumericLiteral(String),
    /// A `true` / `false` literal.
    BooleanLiteral(bool),
    /// The `null` literal.
    NullLiteral,
    /// A template literal with its static text: the cooked text of each quasi,
    /// joined with `${}` where an expression stands. Normalization may erase
    /// the text. The expressions follow as their own tokens.
    TemplateLiteral(String),
    /// A regular expression literal with its canonical `/pattern/flags` text
    /// (flags in alphabetical order).
    RegExpLiteral(String),
    /// An operator.
    Operator(OperatorType),
    /// A punctuation / delimiter token.
    Punctuation(PunctuationType),
    /// Logical separator between independently tokenized regions in the same file.
    ///
    /// Duplicate detection must not report a clone that starts in a script block
    /// and continues into template or style markup just because the token streams
    /// were concatenated. Boundary tokens hash to their own stable value and are
    /// excluded from source fragments by virtue of their zero-width span.
    Boundary(String),
}

/// TypeScript/JavaScript keyword types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeywordType {
    /// `var`
    Var,
    /// `let`
    Let,
    /// `const`
    Const,
    /// `function`
    Function,
    /// `return`
    Return,
    /// `if`
    If,
    /// `else`
    Else,
    /// `for`
    For,
    /// `while`
    While,
    /// `do`
    Do,
    /// `switch`
    Switch,
    /// `case`
    Case,
    /// `break`
    Break,
    /// `continue`
    Continue,
    /// `default`
    Default,
    /// `throw`
    Throw,
    /// `try`
    Try,
    /// `catch`
    Catch,
    /// `finally`
    Finally,
    /// `new`
    New,
    /// `delete`
    Delete,
    /// `typeof`
    Typeof,
    /// `instanceof`
    Instanceof,
    /// `in`
    In,
    /// `of`
    Of,
    /// `void`
    Void,
    /// `this`
    This,
    /// `super`
    Super,
    /// `class`
    Class,
    /// `extends`
    Extends,
    /// `import`
    Import,
    /// `export`
    Export,
    /// `from`
    From,
    /// `as`
    As,
    /// `async`
    Async,
    /// `await`
    Await,
    /// `yield`
    Yield,
    /// `static`
    Static,
    /// `get`
    Get,
    /// `set`
    Set,
    /// `type`
    Type,
    /// `interface`
    Interface,
    /// `enum`
    Enum,
    /// `implements`
    Implements,
    /// `abstract`
    Abstract,
    /// `declare`
    Declare,
    /// `readonly`
    Readonly,
    /// `keyof`
    Keyof,
    /// `satisfies`
    Satisfies,
    /// TypeScript `string` type keyword.
    TsString,
    /// TypeScript `number` type keyword.
    TsNumber,
    /// TypeScript `boolean` type keyword.
    TsBoolean,
    /// TypeScript `any` type keyword.
    TsAny,
    /// TypeScript `void` type keyword.
    TsVoid,
    /// TypeScript `undefined` type keyword.
    TsUndefined,
    /// TypeScript `never` type keyword.
    TsNever,
    /// TypeScript `unknown` type keyword.
    TsUnknown,
}

impl KeywordType {
    /// Identifier spelling for TypeScript primitive type keywords.
    ///
    /// Hashing these keywords with the identifier tag (`1`) keeps unblinded
    /// clone groups and `dup:` fingerprints byte-identical while letting
    /// `LocalsOnly` blinding keep primitive types distinct.
    #[must_use]
    pub const fn ts_primitive_name(self) -> Option<&'static str> {
        match self {
            Self::TsString => Some("string"),
            Self::TsNumber => Some("number"),
            Self::TsBoolean => Some("boolean"),
            Self::TsAny => Some("any"),
            Self::TsVoid => Some("void"),
            Self::TsUndefined => Some("undefined"),
            Self::TsNever => Some("never"),
            Self::TsUnknown => Some("unknown"),
            _ => None,
        }
    }
}

/// Operator categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OperatorType {
    /// `=`
    Assign,
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `%`
    Mod,
    /// `**`
    Exp,
    /// `==`
    Eq,
    /// `!=`
    NEq,
    /// `===`
    StrictEq,
    /// `!==`
    StrictNEq,
    /// `<`
    Lt,
    /// `>`
    Gt,
    /// `<=`
    LtEq,
    /// `>=`
    GtEq,
    /// `&&`
    And,
    /// `||`
    Or,
    /// `!`
    Not,
    /// `&`
    BitwiseAnd,
    /// `|`
    BitwiseOr,
    /// `^`
    BitwiseXor,
    /// `~`
    BitwiseNot,
    /// `<<`
    ShiftLeft,
    /// `>>`
    ShiftRight,
    /// `>>>`
    UnsignedShiftRight,
    /// `??`
    NullishCoalescing,
    /// `?.`
    OptionalChaining,
    /// `...`
    Spread,
    /// `? :`
    Ternary,
    /// `=>`
    Arrow,
    /// `,`
    Comma,
    /// `+=`
    AddAssign,
    /// `-=`
    SubAssign,
    /// `*=`
    MulAssign,
    /// `/=`
    DivAssign,
    /// `%=`
    ModAssign,
    /// `**=`
    ExpAssign,
    /// `&&=`
    AndAssign,
    /// `||=`
    OrAssign,
    /// `??=`
    NullishAssign,
    /// `&=`
    BitwiseAndAssign,
    /// `|=`
    BitwiseOrAssign,
    /// `^=`
    BitwiseXorAssign,
    /// `<<=`
    ShiftLeftAssign,
    /// `>>=`
    ShiftRightAssign,
    /// `>>>=`
    UnsignedShiftRightAssign,
    /// `++`
    Increment,
    /// `--`
    Decrement,
    /// `instanceof` in operator position.
    Instanceof,
    /// `in` in operator position.
    In,
}

/// Punctuation / delimiter types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PunctuationType {
    /// `(`
    OpenParen,
    /// `)`
    CloseParen,
    /// `{`
    OpenBrace,
    /// `}`
    CloseBrace,
    /// `[`
    OpenBracket,
    /// `]`
    CloseBracket,
    /// `;`
    Semicolon,
    /// `:`
    Colon,
    /// `.`
    Dot,
}

/// How much of a source file the tokenizer read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ParseStatus {
    /// Every parse was clean.
    #[default]
    Clean,
    /// A parse gave errors, so the tokens can be incomplete.
    Errors,
    /// The file or one of its scripts nests too deep, so it was not parsed.
    TooDeep,
}

impl ParseStatus {
    /// The status of one parse.
    pub(super) fn of(parsed: &oxc_parser::ParserReturn<'_>) -> Self {
        if parsed.fatal_error || !parsed.diagnostics.is_empty() {
            Self::Errors
        } else {
            Self::Clean
        }
    }
}

/// Result of tokenizing a source file.
#[derive(Debug, Clone)]
pub struct FileTokens {
    /// The extracted token sequence.
    pub tokens: super::token_stream::TokenStream,
    /// Source spans for function-like regions eligible for near-miss clone
    /// detection. Includes declarations, expressions, arrows, and methods.
    pub function_spans: Vec<Span>,
    /// Source spans for invocation-shaped expressions that should not be
    /// reported as actionable duplicate code when the clone starts at the
    /// first token of the span, fits inside it, and invokes the same callee.
    pub atomic_invocation_spans: Vec<Span>,
    /// Source spans of the object and array literal arguments of atomic
    /// invocations. A clone that starts inside one of these spans is exempt
    /// from the atomic invocation filter, including nested calls inside a
    /// copied literal.
    pub literal_argument_spans: Vec<Span>,
    /// Source text (needed for extracting fragments).
    pub source: String,
    /// Total number of lines in the source.
    pub line_count: usize,
    /// Whether the tokens cover the complete file.
    pub parse_status: ParseStatus,
}

/// Create a 1-byte span at the given byte position.
///
/// Used for synthetic punctuation tokens (`(`, `)`, `,`, `.`) that don't
/// have their own AST span. Using the parent expression's full span would
/// inflate clone line ranges, especially in chained method calls.
pub(super) const fn point_span(pos: u32) -> Span {
    Span::new(pos, pos + 1)
}
