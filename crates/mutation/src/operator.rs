//! Mutation operators and their stable kebab-case names.

use serde::Serialize;

/// One mutation operator.
///
/// The default set ([`Operator::DEFAULT`]) comes from selective-mutation
/// research: it keeps the operators that give most of the test-strength
/// signal and drops redundant ones. The other operators of [`Operator::ALL`]
/// are opt-in: they make more mutants, many of them equivalent or killed by
/// any test, so they run only when a run names them.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, serde::Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum Operator {
    /// `+` and `-` swap, `*` and `/` swap, `%` becomes `*`. The compound
    /// assignments `+=` and `-=`, `*=` and `/=`, `<<=` and `>>=`, `&=` and
    /// `|=` swap, and `%=` becomes `*=`.
    ArithmeticOperator,
    /// The non-redundant relational subset (Kaminski), and the constant
    /// result of the comparison.
    RelationalOperator,
    /// `&&` and `||` swap, `??` becomes `&&`. `&&=` and `||=` swap, `??=`
    /// becomes `&&=`.
    LogicalOperator,
    /// A branch or loop test becomes `true` and `false`, and a boolean
    /// operand of `&&` or `||` becomes the constant that does not decide
    /// the whole expression.
    NegateCondition,
    /// `!x`, `-x` and `~x` become `x`. `-x` and `+x` swap.
    UnaryOperator,
    /// `++` and `--` swap.
    UpdateOperator,
    /// A call statement becomes a no-op.
    RemovedCall,
    /// `return expr` and the concise body of `x => expr` become `undefined`.
    ReturnValue,
    /// `true` and `false` swap.
    BooleanLiteral,
    /// A non-empty string or template becomes empty. An empty one becomes
    /// `"fallow"` or `` `fallow` ``.
    StringLiteral,
    /// `a?.b` becomes `a.b`, `a?.()` becomes `a()`.
    OptionalChaining,
    /// One token of a regular expression literal changes: an anchor or a
    /// quantifier is removed, a `{n,m}` range becomes `{n}`, a character
    /// class is negated, or a class escape gets the opposite case.
    RegexLiteral,
    /// One call link of a fluent chain in a module-level `const`
    /// initializer is removed: `r.m(args)` becomes `r`, when `r` is a call.
    RemovedChainLink,
    /// Opt-in. The statements of a non-empty block or function body are
    /// removed.
    BlockStatement,
    /// Opt-in. `[x]` becomes `[]`, and `[]` becomes `["fallow"]`.
    ArrayLiteral,
    /// Opt-in. A non-empty object literal becomes `{}`.
    ObjectLiteral,
    /// Opt-in. A string, array or date method call becomes its pair
    /// (`startsWith` and `endsWith`), or the call is removed (`s.trim()`
    /// becomes `s`).
    MethodExpression,
    /// Opt-in. The statements of a `case` or `default` clause are removed,
    /// so the clause falls through.
    SwitchCase,
    /// Opt-in. A call in an expression position becomes `void 0`.
    CallExpression,
    /// Opt-in. A `throw new X(...)` statement is removed.
    ThrowStatement,
    /// Opt-in. The `regex-literal` and `regex-assertion` changes, applied
    /// to the string pattern of `new RegExp("...")` or `RegExp("...")`.
    RegexConstructor,
    /// Opt-in. A lookaround of a regular expression literal is negated
    /// (`(?=` and `(?!` swap, `(?<=` and `(?<!` swap), or `\b` and `\B`
    /// swap.
    RegexAssertion,
    /// Opt-in. `a ?? b` becomes `a`: the fallback of a nullish coalescing
    /// expression is removed.
    NullishFallback,
    /// Opt-in, changed scope only. The body of a changed function becomes
    /// its text at the base ref. A survivor shows that no test detects the
    /// behavior change of the function. See [`MutationOptions::base_source`](crate::MutationOptions::base_source).
    RevertedChange,
    /// An edit that a person or a tool outside Fallow writes (see
    /// [`crate::AuthoredEdit`]). It is in no operator set, so a run cannot
    /// select it by name.
    Authored,
}

/// Rules for the mutants of one operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MutantPolicy {
    /// A covered mutant uses one place under `--max-mutants`.
    pub counts_toward_limit: bool,
    /// The per-line sample includes this operator.
    pub sampled: bool,
    /// The scheduler can skip static mutants with `--ignore-static`.
    pub honors_ignore_static: bool,
    /// Results contribute to the mutation score.
    pub scored: bool,
}

/// Priority tier of a mutant for execution ranking and task review.
/// Lower tiers run and appear first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OperatorTier {
    /// Behavioral operators: control flow, comparisons, arithmetic, logic,
    /// calls, return values, optional chaining, regexes, reverted changes and
    /// authored edits.
    Behavioral = 0,
    /// Non-string literal and structural operators (`boolean-literal`,
    /// `array-literal`, `object-literal`, `block-statement`).
    Literal = 1,
    /// Regular `string-literal` mutants outside structured logger calls.
    StringLiteral = 2,
    /// String literals inside structured logger calls (`*.debug`, `*.trace`,
    /// `logger.*`, `log.*`) and pure structured logger call removals.
    LoggerNoise = 3,
}

impl Operator {
    /// The rules for planning, execution and scoring.
    pub const fn policy(self) -> MutantPolicy {
        match self {
            Self::Authored => MutantPolicy {
                counts_toward_limit: false,
                sampled: false,
                honors_ignore_static: false,
                scored: false,
            },
            Self::RevertedChange => MutantPolicy {
                counts_toward_limit: false,
                sampled: false,
                honors_ignore_static: true,
                scored: false,
            },
            _ => MutantPolicy {
                counts_toward_limit: true,
                sampled: true,
                honors_ignore_static: true,
                scored: true,
            },
        }
    }

    /// The priority tier of the operator without call-site context.
    pub const fn priority_tier(self) -> OperatorTier {
        match self {
            Self::StringLiteral => OperatorTier::StringLiteral,
            Self::BooleanLiteral
            | Self::ArrayLiteral
            | Self::ObjectLiteral
            | Self::BlockStatement => OperatorTier::Literal,
            Self::ArithmeticOperator
            | Self::RelationalOperator
            | Self::LogicalOperator
            | Self::NegateCondition
            | Self::UnaryOperator
            | Self::UpdateOperator
            | Self::RemovedCall
            | Self::ReturnValue
            | Self::OptionalChaining
            | Self::RegexLiteral
            | Self::RemovedChainLink
            | Self::MethodExpression
            | Self::CallExpression
            | Self::ThrowStatement
            | Self::SwitchCase
            | Self::RegexConstructor
            | Self::RegexAssertion
            | Self::NullishFallback
            | Self::RevertedChange
            | Self::Authored => OperatorTier::Behavioral,
        }
    }

    /// The operators of a run that names no operator.
    pub const DEFAULT: [Self; 13] = [
        Self::ArithmeticOperator,
        Self::RelationalOperator,
        Self::LogicalOperator,
        Self::NegateCondition,
        Self::UnaryOperator,
        Self::UpdateOperator,
        Self::RemovedCall,
        Self::ReturnValue,
        Self::BooleanLiteral,
        Self::StringLiteral,
        Self::OptionalChaining,
        Self::RegexLiteral,
        Self::RemovedChainLink,
    ];

    /// The operators that run only when a run names them.
    pub const OPT_IN: [Self; 11] = [
        Self::BlockStatement,
        Self::ArrayLiteral,
        Self::ObjectLiteral,
        Self::MethodExpression,
        Self::SwitchCase,
        Self::CallExpression,
        Self::ThrowStatement,
        Self::RegexConstructor,
        Self::RegexAssertion,
        Self::NullishFallback,
        Self::RevertedChange,
    ];

    /// Every operator, in a stable order: the default set, then the opt-in
    /// set.
    pub const ALL: [Self; 24] = [
        Self::ArithmeticOperator,
        Self::RelationalOperator,
        Self::LogicalOperator,
        Self::NegateCondition,
        Self::UnaryOperator,
        Self::UpdateOperator,
        Self::RemovedCall,
        Self::ReturnValue,
        Self::BooleanLiteral,
        Self::StringLiteral,
        Self::OptionalChaining,
        Self::RegexLiteral,
        Self::RemovedChainLink,
        Self::BlockStatement,
        Self::ArrayLiteral,
        Self::ObjectLiteral,
        Self::MethodExpression,
        Self::SwitchCase,
        Self::CallExpression,
        Self::ThrowStatement,
        Self::RegexConstructor,
        Self::RegexAssertion,
        Self::NullishFallback,
        Self::RevertedChange,
    ];

    /// True for an operator of [`Operator::DEFAULT`].
    pub fn is_default(self) -> bool {
        Self::DEFAULT.contains(&self)
    }

    /// The stable kebab-case name of the operator.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ArithmeticOperator => "arithmetic-operator",
            Self::RelationalOperator => "relational-operator",
            Self::LogicalOperator => "logical-operator",
            Self::NegateCondition => "negate-condition",
            Self::UnaryOperator => "unary-operator",
            Self::UpdateOperator => "update-operator",
            Self::RemovedCall => "removed-call",
            Self::ReturnValue => "return-value",
            Self::BooleanLiteral => "boolean-literal",
            Self::StringLiteral => "string-literal",
            Self::OptionalChaining => "optional-chaining",
            Self::RegexLiteral => "regex-literal",
            Self::RemovedChainLink => "removed-chain-link",
            Self::BlockStatement => "block-statement",
            Self::ArrayLiteral => "array-literal",
            Self::ObjectLiteral => "object-literal",
            Self::MethodExpression => "method-expression",
            Self::SwitchCase => "switch-case",
            Self::CallExpression => "call-expression",
            Self::ThrowStatement => "throw-statement",
            Self::RegexConstructor => "regex-constructor",
            Self::RegexAssertion => "regex-assertion",
            Self::NullishFallback => "nullish-fallback",
            Self::RevertedChange => "reverted-change",
            Self::Authored => "authored",
        }
    }

    /// Parses a kebab-case operator name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|operator| operator.as_str() == name)
    }
}

impl std::fmt::Display for Operator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
