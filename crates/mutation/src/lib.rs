//! Mutant site discovery and mutation-switching instrumentation.
//!
//! The crate is pure: it reads one source text and returns the mutants and
//! the instrumented text. It does no IO, and it depends on no other Fallow
//! workspace crate. The engine joins the mutants to graph, diff and
//! complexity facts.
//!
//! The instrumented text is a splice over the original text. The crate never
//! reprints the AST, so the output keeps the language of the input (TypeScript
//! stays TypeScript, JSX stays JSX) and runner transforms see the original
//! syntax.
//!
//! Two rules can give the same replacement at the same span, for example the
//! relational constant `true` of `a === b` and the `negate-condition` mutant
//! of `a === b` as an operand of `&&`. The site keeps the first candidate
//! that the selected operators allow, so each mutated text is one mutant.
//!
//! A candidate that a syntactic rule proves equivalent gives no mutant. The
//! ids are assigned before the rule applies, so it changes no other id. See
//! [`SkipReason`] and [`Instrumented::skipped`].
//!
//! User documentation is on [`fallow mutation`](https://fallow.tools/docs/cli/mutation/).

mod authored;
mod blocks;
mod code_digest;
mod collect;
mod emit;
mod exports;
mod fingerprint;
mod id;
mod logging_only;
mod observe;
mod operator;
mod outline;
mod outline_held;
mod outline_refs;
mod owner;
mod reach;
mod record;
mod regex;
mod replacements;
mod revert;
mod runtime_eq;

use serde::Serialize;

pub use authored::{AuthoredEdit, authored_mutant_id};
pub use blocks::{ScriptBlock, ScriptRole, instrument_blocks};
pub use code_digest::code_digest;
pub use collect::SkipReason;
pub use collect::server_fn::{
    ModuleServerFnExports, ServerFnBinding, ServerFnImports, is_tanstack_start_package,
};
pub use exports::export_containing;
pub use id::IdEpoch;
pub use operator::{MutantPolicy, Operator, OperatorTier};
pub use outline::MEMBER_CALL;
pub use reach::{Outline, OutlineBody, PROBE_FUNCTION, function_probe, module_probe, probe_key};
pub use revert::{RevertSkip, RevertSkipReason};
pub use runtime_eq::{RuntimeComparison, compare_runtime, same_runtime};

/// The language of a source text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceKind {
    /// JavaScript. JSX syntax is accepted, and module or script mode is
    /// detected from the content.
    Js,
    /// JavaScript with JSX.
    Jsx,
    /// TypeScript without JSX.
    Ts,
    /// TypeScript with JSX.
    Tsx,
}

impl SourceKind {
    /// Selects the kind from the file extension of `path`.
    pub fn from_path(path: &str) -> Option<Self> {
        let extension = path.rsplit_once('.')?.1;
        match extension {
            "js" | "mjs" | "cjs" => Some(Self::Js),
            "jsx" => Some(Self::Jsx),
            "ts" | "mts" | "cts" => Some(Self::Ts),
            "tsx" => Some(Self::Tsx),
            _ => None,
        }
    }

    /// The Oxc source type for this kind.
    pub const fn source_type(self) -> oxc_span::SourceType {
        match self {
            Self::Js => oxc_span::SourceType::unambiguous().with_jsx(true),
            Self::Jsx => oxc_span::SourceType::jsx(),
            Self::Ts => oxc_span::SourceType::ts(),
            Self::Tsx => oxc_span::SourceType::tsx(),
        }
    }
}

/// Options for [`instrument`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationOptions {
    /// The operators that may produce mutants. The default is
    /// [`Operator::DEFAULT`].
    pub operators: Vec<Operator>,
    /// Byte ranges in the original text. When set, a mutant is kept only when
    /// its span overlaps one of the ranges. `None` mutates the whole file.
    pub ranges: Option<Vec<(u32, u32)>>,
    /// Wrap each exported function that holds a kept mutant, so that the
    /// runtime can record its arguments. The wraps do not change the mutant
    /// ids. A script block of a component gets no wrap.
    pub record_exports: bool,
    /// Give each pure expression site an observer: the original branch also
    /// evaluates each mutant of the site and reports to the runtime whether
    /// the two values differ. See `observe.rs`. The observers do not change
    /// the mutant ids.
    pub observe: bool,
    /// The ids of mutants that the output leaves out. The text of an excluded
    /// mutant stays as in the original, and the ids of the other mutants do
    /// not change.
    pub excluded: std::collections::BTreeSet<MutantId>,
    /// The ids of mutants that the caller names. No [`SkipReason`] leaves out
    /// such a mutant, so a mutant of a saved report can run again whatever the
    /// operators of the run that found it.
    pub requested: std::collections::BTreeSet<MutantId>,
    /// The text of the file at the base ref. With [`Operator::RevertedChange`],
    /// each changed function of a whole file gets a mutant that replaces its
    /// body with the base body. `None`, a script block of a component and a
    /// base text that does not parse give no such mutant.
    pub base_source: Option<std::sync::Arc<str>>,
    /// Authored edits of a whole-file text, with the operator
    /// [`Operator::Authored`]. The operators and the ranges do not filter
    /// them. An edit with no host node gives no mutant (see `authored`). A
    /// script block ignores them.
    pub authored: Vec<AuthoredEdit>,
    /// TanStack Start server-function bindings imported from other project
    /// modules, keyed by `(module_specifier, local_name)`. Static calls along
    /// chains rooted at these bindings stay unswitched so the Start compiler
    /// baseline passes.
    pub server_fn_imports: std::collections::BTreeMap<(String, String), ServerFnBinding>,
}

impl Default for MutationOptions {
    fn default() -> Self {
        Self {
            operators: Operator::DEFAULT.to_vec(),
            ranges: None,
            record_exports: false,
            observe: false,
            excluded: std::collections::BTreeSet::new(),
            requested: std::collections::BTreeSet::new(),
            base_source: None,
            authored: Vec::new(),
            server_fn_imports: std::collections::BTreeMap::new(),
        }
    }
}

/// The stable identity of a mutant: 16 lowercase hex digits.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct MutantId(pub String);

impl MutantId {
    /// The id as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for MutantId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The function that contains a mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FunctionRef {
    /// The function name, when the syntax gives one.
    pub name: Option<String>,
    /// The original byte span of the function.
    pub span: (u32, u32),
}

/// One mutant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Mutant {
    /// The stable id.
    pub id: MutantId,
    /// The operator that produced the mutant.
    pub operator: Operator,
    /// The original byte span that the mutant replaces.
    pub span: (u32, u32),
    /// The 1-based line of the span start.
    pub line: u32,
    /// The 0-based byte column of the span start.
    pub column: u32,
    /// The original text of the span.
    pub original: String,
    /// The text that replaces the span. The original source with this
    /// replacement applied is the mutated program. At the start of an
    /// expression statement, the text can start with `void 0,`, so that the
    /// statement does not join the line before it.
    pub replacement: String,
    /// The innermost function that contains the mutant.
    pub enclosing_function: Option<FunctionRef>,
    /// The edit in a form without project text.
    pub change: MutantChange,
    /// True when the mutant is a string literal inside a structured logger
    /// call (`*.debug`, `*.trace`, `logger.*`, `log.*`) or a pure removal of
    /// one. Ranking places these mutants behind behavioral and regular literal
    /// mutants instead of skipping them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_logger_call: bool,
}

impl Mutant {
    /// The priority tier of the mutant for execution ranking and task review.
    pub const fn priority_tier(&self) -> OperatorTier {
        if self.in_logger_call {
            OperatorTier::LoggerNoise
        } else {
            self.operator.priority_tier()
        }
    }
}

/// A mutant that the output leaves out, because a syntactic rule proves
/// that no test can detect it or that another mutant gives the same program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedMutant {
    /// The mutant, with the id that it has without the rule.
    pub mutant: Mutant,
    /// The rule.
    pub reason: SkipReason,
}

/// The edit of a mutant without project text.
///
/// Each side is an operator token, a fixed literal, or a placeholder for a
/// side that is project code. The values are `&'static str`, so a side can
/// never hold text of the source. An empty side means that the edit removes
/// the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MutantChange {
    /// The token or placeholder before the edit.
    pub from: &'static str,
    /// The token or placeholder after the edit.
    pub to: &'static str,
}

impl MutantChange {
    /// Placeholder for the test of a condition.
    const CONDITION: &'static str = "<condition>";
    /// Placeholder for a call statement.
    const CALL: &'static str = "<call>";
    /// Placeholder for an expression, for example a returned value or a
    /// comparison.
    const EXPRESSION: &'static str = "<expression>";
    /// Placeholder for a non-empty string literal.
    pub const STRING: &'static str = "<string>";
    /// Placeholder for a non-empty template literal.
    const TEMPLATE: &'static str = "<template>";
    /// Placeholder for one statement, for example a `throw` statement.
    const STATEMENT: &'static str = "<statement>";
    /// Placeholder for the statements of a block, a function body or a
    /// `case` clause.
    const STATEMENTS: &'static str = "<statements>";
    /// Placeholder for a non-empty array literal.
    const ARRAY: &'static str = "<array>";
    /// Placeholder for a non-empty object literal.
    const OBJECT: &'static str = "<object>";
    /// The `??` token and the fallback operand that `nullish-fallback`
    /// removes.
    const FALLBACK: &'static str = "?? <expression>";
    /// Placeholder for the body of a changed function.
    const FUNCTION_BODY: &'static str = "<function body>";
    /// Placeholder for the body of the function at the base ref.
    const BASE_BODY: &'static str = "<base body>";
    /// Placeholder for both sides of an authored edit. The report never
    /// holds the text of an authored edit.
    const AUTHORED: &'static str = "<authored>";

    /// A change from `from` to `to`.
    pub const fn new(from: &'static str, to: &'static str) -> Self {
        Self { from, to }
    }
}

/// One copied run of original text in the instrumented output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SpliceSegment {
    /// The byte offset in the instrumented output.
    pub generated_start: u32,
    /// The byte offset in the original text.
    pub original_start: u32,
    /// The length in bytes.
    pub len: u32,
}

/// Maps instrumented byte offsets back to original byte offsets.
///
/// Each segment is a run of original text that the output copies unchanged.
/// Text that the instrumentation adds has no segment. The segments are in
/// increasing `generated_start` order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SpliceMap {
    /// The copied runs, in output order.
    pub segments: Vec<SpliceSegment>,
}

impl SpliceMap {
    /// The original offset of a generated offset, or `None` when the
    /// instrumentation added the byte.
    pub fn original_offset(&self, generated: u32) -> Option<u32> {
        let index = self
            .segments
            .partition_point(|segment| segment.generated_start <= generated);
        let segment = self.segments.get(index.checked_sub(1)?)?;
        let delta = generated - segment.generated_start;
        (delta < segment.len).then_some(segment.original_start + delta)
    }
}

/// The result of [`instrument`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instrumented {
    /// The mutants, in source order.
    pub mutants: Vec<Mutant>,
    /// The mutants that a syntactic rule proves equivalent, in source order.
    /// The instrumented text has no switch for them.
    pub skipped: Vec<SkippedMutant>,
    /// The instrumented source text.
    pub code: String,
    /// The map from output offsets to original offsets.
    pub map: SpliceMap,
    /// The changed functions that have no [`Operator::RevertedChange`]
    /// mutant, in source order. Empty unless the run selects that operator
    /// and gives a [`MutationOptions::base_source`].
    pub reverts_skipped: Vec<RevertSkip>,
    /// The span of the base function of each [`Operator::RevertedChange`]
    /// mutant, in the base text. The planner checks the base body for side
    /// effects with it.
    pub revert_bases: std::collections::BTreeMap<MutantId, (u32, u32)>,
}

/// An error from [`instrument`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationError {
    /// Two distinct inputs produced the same file-local ID.
    IdCollision {
        /// The conflicting digest.
        id: MutantId,
        /// File byte range of the first candidate.
        first: (u32, u32),
        /// File byte range of the second candidate.
        second: (u32, u32),
        /// Operator of the second candidate.
        operator: Operator,
    },
    /// The source text does not parse.
    Parse {
        /// The parser messages.
        messages: Vec<String>,
    },
    /// The source text or the instrumented text is larger than `u32::MAX`
    /// bytes.
    TooLarge,
    /// The source declares a binding with a name that the prelude uses. See
    /// [`RESERVED_PREFIX`].
    ReservedName {
        /// The declared name.
        name: String,
    },
    /// An entry probe found no place in the instrumented text.
    ProbePlacement,
}

impl std::fmt::Display for MutationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IdCollision {
                id,
                first,
                second,
                operator,
            } => write!(
                f,
                "mutant ID {id} occurs at {first:?} and {second:?} ({})",
                operator.as_str()
            ),
            Self::Parse { messages } => {
                write!(f, "the source does not parse: {}", messages.join("; "))
            }
            Self::TooLarge => {
                f.write_str("the source or the instrumented output is larger than 4 GiB")
            }
            Self::ProbePlacement => {
                f.write_str("an entry probe found no place in the instrumented text")
            }
            Self::ReservedName { name } => write!(
                f,
                "the source declares `{name}`, a name that the mutation prelude reserves"
            ),
        }
    }
}

impl std::error::Error for MutationError {}

/// True for a byte that can continue an identifier. Non-ASCII bytes count,
/// so that an edit never joins a Unicode identifier with a keyword.
const fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || byte >= 0x80
}

/// The name prefix that the instrumentation reserves.
///
/// The prelude declares [`ACTIVE_FUNCTION`] and [`HIT_FUNCTION`] at the top
/// level of each instrumented file, and a record plan or an observe plan
/// adds the record wrap or [`OBSERVE_FUNCTION`]. A source that declares a
/// binding with the name of one of these functions, at any scope, gives
/// [`MutationError::ReservedName`] in each plan, because that binding would
/// replace or shadow the prelude function. Other names with this prefix do
/// not give an error now. Do not use names with
/// this prefix in project code, because a later prelude can use them.
pub const RESERVED_PREFIX: &str = "__fallow_m_";

/// The prelude function that asks the runtime whether a mutant is active.
///
/// The instrumented output calls `__fallow_m_a(id)` before each mutated
/// branch. The function returns `globalThis.__fallowMutation.a(id)`, or
/// `false` when the runtime object is not set. Each call has a `typeof`
/// guard, so code that runs in another realm without the prelude runs the
/// original branch.
pub const ACTIVE_FUNCTION: &str = "__fallow_m_a";

/// The prelude function that reports a hit on the original branch.
///
/// The instrumented output calls `__fallow_m_c(id)` for each mutant of a site
/// before the original branch runs. The function calls
/// `globalThis.__fallowMutation.c(id)` when the runtime object is set.
pub const HIT_FUNCTION: &str = "__fallow_m_c";

/// The prelude function of the observers of an observe plan.
///
/// The original branch of a pure expression site calls
/// `__fallow_m_o(value, operands, id, mutant, ...)` and gets `value` back.
/// The function passes the call to `globalThis.__fallowMutation.o` when the
/// runtime has it. See `observe.rs`.
pub const OBSERVE_FUNCTION: &str = "__fallow_m_o";

/// Finds the mutants in `source` and returns the instrumented text.
///
/// `path` is part of each mutant id. Use the project-relative path, so that
/// ids are the same on each machine.
pub fn instrument(
    source: &str,
    path: &str,
    source_type: SourceKind,
    options: &MutationOptions,
) -> Result<Instrumented, MutationError> {
    let text = TextInput {
        source,
        path,
        kind: source_type,
        role: None,
        prelude: true,
        probe: None,
    };
    instrument_text(&text, options, &mut id::IdTable::default(), 0).map(|(result, _)| result)
}

/// [`instrument`] with an entry probe at the start of the module and of each
/// outer function body (see [`PROBE_FUNCTION`]), and the [`Outline`] of
/// `source`. The probe ids use the [`probe_key`] of `path`. The mutants and
/// their ids are the same as without probes.
pub fn instrument_with_probes(
    source: &str,
    path: &str,
    source_type: SourceKind,
    options: &MutationOptions,
) -> Result<(Instrumented, Outline), MutationError> {
    let key = probe_key(path);
    let text = TextInput {
        source,
        path,
        kind: source_type,
        role: None,
        prelude: true,
        probe: Some(&key),
    };
    let (result, outline) = instrument_text(&text, options, &mut id::IdTable::default(), 0)?;
    outline
        .map(|outline| (result, outline))
        .ok_or(MutationError::ProbePlacement)
}

/// The [`Outline`] of `source`.
pub fn outline(source: &str, source_type: SourceKind) -> Result<Outline, MutationError> {
    let input = TextInput {
        source,
        path: "",
        kind: source_type,
        role: None,
        prelude: false,
        probe: None,
    };
    let allocator = oxc_allocator::Allocator::default();
    let parsed = parse_input(&allocator, &input)?;
    Ok(reach::outline_of(&parsed.program, source))
}

/// Evaluates the top-level TanStack Start server-function exports of `source`,
/// given the Start bindings already resolved for its local import names.
/// Returns `None` when `source` does not parse.
#[must_use]
pub fn server_fn_exports(
    source: &str,
    source_type: SourceKind,
    imported: &std::collections::BTreeMap<(String, String), ServerFnBinding>,
) -> Option<ModuleServerFnExports> {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = parse_text(&allocator, source, source_type);
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        return None;
    }
    Some(collect::server_fn::exports(&parsed.program, imported))
}

/// True when `source` parses as `source_type`, with no check of reserved
/// names. An instrumented text declares the prelude functions, so
/// [`outline()`] refuses it.
pub fn parses(source: &str, source_type: SourceKind) -> bool {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = parse_text(&allocator, source, source_type);
    !parsed.fatal_error && !parsed.diagnostics.has_errors()
}

/// Parses `source` as `kind`. Each parse of the crate goes through here, so
/// a caller can bound the stack depth of every parse in one place.
fn parse_text<'a>(
    allocator: &'a oxc_allocator::Allocator,
    source: &'a str,
    kind: SourceKind,
) -> oxc_parser::ParserReturn<'a> {
    oxc_parser::Parser::new(allocator, source, kind.source_type()).parse()
}

/// One source text for [`instrument_text`]: a whole file or one script block.
struct TextInput<'s> {
    pub(crate) source: &'s str,
    pub(crate) path: &'s str,
    pub(crate) kind: SourceKind,
    /// The role of a script block, or `None` for a whole file.
    pub(crate) role: Option<ScriptRole>,
    /// True when the text gets the prelude.
    pub(crate) prelude: bool,
    /// The probe key of the text when it gets entry probes.
    pub(crate) probe: Option<&'s str>,
}

/// Instruments one text. The spans, lines and columns of the result are
/// relative to the text. Collision diagnostics use file offsets.
fn instrument_text(
    input: &TextInput<'_>,
    options: &MutationOptions,
    table: &mut id::IdTable,
    offset: u32,
) -> Result<(Instrumented, Option<Outline>), MutationError> {
    let source = input.source;
    let allocator = oxc_allocator::Allocator::default();
    let parsed = parse_input(&allocator, input)?;
    let mut collected = collect::collect(
        &parsed.program,
        source,
        &options.server_fn_imports,
        input.role.is_some(),
    );
    let line_starts = line_starts(source);
    let reverts = add_reverts(input, options, &parsed.program, &mut collected);
    let ids = table.assign(input.path, offset, &parsed.program, &collected)?;
    // A component block has no module exports to wrap.
    let record = options.record_exports && input.role.is_none();
    let probed = input
        .probe
        .map(|key| (reach::probes(&parsed.program, source, key), key));

    let selection = SelectionInput {
        program: &parsed.program,
        text: input,
        options,
        line_starts: &line_starts,
    };
    let Selected {
        mut mutants,
        skipped,
        mut emit_sites,
    } = select_sites(
        &selection,
        collected.sites,
        &collected.statement_starts,
        &ids,
    );
    add_authored(&selection, table, &mut mutants, &mut emit_sites)?;
    mutants.sort_by_key(|mutant| mutant.span);
    let insertions = text_header(
        &parsed.program,
        input,
        probed.as_ref(),
        Wraps {
            record,
            observe: options.observe,
        },
        emit_sites.is_empty(),
    );
    let top_level = if record {
        record_insertions(&parsed.program, input.path, &mutants, &emit_sites)
    } else {
        Vec::new()
    };
    let probes = probed
        .as_ref()
        .map_or(&[][..], |((probes, _), _)| probes.as_slice());
    let (code, map, placed) = emit::emit(
        source,
        &emit::EmitInput {
            sites: &emit_sites,
            statement_starts: &collected.statement_starts,
            insertions: &insertions,
            top_level: &top_level,
            probes,
        },
    );
    if !placed {
        return Err(MutationError::ProbePlacement);
    }
    // The splice map holds `u32` offsets. When the output fits, no offset
    // was truncated.
    if u32::try_from(code.len()).is_err() {
        return Err(MutationError::TooLarge);
    }
    let outline = probed.map(|((_, outline), _)| outline);
    let instrumented = Instrumented {
        revert_bases: reverts.bases_of(&mutants),
        mutants,
        skipped,
        code,
        map,
        reverts_skipped: reverts.skipped,
    };
    Ok((instrumented, outline))
}

/// The candidates of one text after the selection.
#[derive(Default)]
struct Selected {
    mutants: Vec<Mutant>,
    skipped: Vec<SkippedMutant>,
    emit_sites: Vec<emit::EmitSite>,
}

fn select_sites(
    input: &SelectionInput<'_, '_>,
    sites: Vec<collect::Site>,
    statement_starts: &std::collections::BTreeSet<u32>,
    mut ids: &[u64],
) -> Selected {
    let source = input.text.source;
    let options = input.options;
    let observers = observe::observers(input.program, options.observe);
    let protected = input
        .text
        .role
        .map_or_default(|role| blocks::protected_spans(input.program, role));
    let mut selected = Selected::default();
    let mut kept_flips = rustc_hash::FxHashSet::default();
    let mut last_unary_deletion = None;
    for mut site in sites {
        let (site_ids, rest) = ids.split_at(site.candidates.len());
        ids = rest;
        if protected.excludes(site.span) {
            continue;
        }
        let kept = select_candidates(source, &mut site, site_ids, statement_starts, options);
        // The sites are in source order, outer first, so the test of a
        // constant is here before the literal inside it.
        kept_flips.extend(
            kept.iter()
                .filter(|(candidate, _)| candidate.operator == Operator::NegateCondition)
                .map(|(candidate, _)| collect::TruthFlip {
                    region: candidate.region,
                    value: candidate.change.to,
                }),
        );
        let mut emit_mutants = Vec::with_capacity(kept.len());
        for (candidate, hash) in kept {
            if duplicate_unary_deletion(source, &candidate, &mut last_unary_deletion) {
                continue;
            }
            let id = MutantId(format!("{hash:016x}"));
            let reason = skip_reason(&candidate, &kept_flips, options)
                .filter(|_| !options.requested.contains(&id));
            let excluded = options.excluded.contains(&id);
            let (emit_mutant, mutant) =
                site_mutant(source, input.line_starts, &site, candidate, id);
            if let Some(reason) = reason {
                selected.skipped.push(SkippedMutant { mutant, reason });
            } else if !excluded {
                emit_mutants.push(emit_mutant);
                selected.mutants.push(mutant);
            }
        }
        if emit_mutants.is_empty() {
            continue;
        }
        selected.emit_sites.push(emit::EmitSite {
            span: site.span,
            statement: site.statement,
            mutants: emit_mutants,
            observer: observers
                .get(&site.span)
                .filter(|_| !site.statement)
                .copied(),
        });
    }
    selected.skipped.sort_by_key(|entry| entry.mutant.span);
    selected
}

/// Why the selection drops `candidate` as equivalent, or `None` to keep it.
///
/// `kept_flips` also holds the mutants of [`MutationOptions::excluded`], so an
/// exclusion never brings back a mutant that repeats an excluded one. A run
/// with one operator keeps each [`SkipReason::LiteralTruth`] mutant, so that
/// the operator reports each of its edits.
fn skip_reason(
    candidate: &collect::Candidate,
    kept_flips: &rustc_hash::FxHashSet<collect::TruthFlip>,
    options: &MutationOptions,
) -> Option<SkipReason> {
    let repeated = candidate
        .repeats
        .is_some_and(|flip| kept_flips.contains(&flip));
    let reason = candidate
        .skip
        .or_else(|| repeated.then_some(SkipReason::LiteralTruth))?;
    let alone = options
        .operators
        .iter()
        .all(|&operator| operator == candidate.operator);
    (reason != SkipReason::LiteralTruth || !alone).then_some(reason)
}

/// The emitted form and the reported form of one kept candidate of `site`.
fn site_mutant(
    source: &str,
    line_starts: &[u32],
    site: &collect::Site,
    candidate: collect::Candidate,
    id: MutantId,
) -> (emit::EmitMutant, Mutant) {
    let (line, column) = line_column(line_starts, candidate.region.0);
    let emit_mutant = emit::EmitMutant {
        id: id.0.clone(),
        region: candidate.region,
        replacement: candidate.replacement.clone(),
        truthy: candidate.operator == Operator::NegateCondition,
    };
    let mutant = Mutant {
        id,
        operator: candidate.operator,
        span: candidate.region,
        line,
        column,
        original: slice(source, candidate.region).to_owned(),
        replacement: candidate.replacement,
        enclosing_function: site.function.clone(),
        change: candidate.change,
        in_logger_call: candidate.in_logger_call,
    };
    (emit_mutant, mutant)
}

/// The argument recording wraps of the exported functions that hold a mutant.
fn record_insertions(
    program: &oxc_ast::ast::Program<'_>,
    path: &str,
    mutants: &[Mutant],
    sites: &[emit::EmitSite],
) -> Vec<emit::Insertion> {
    let mutant_spans: Vec<(u32, u32)> = mutants.iter().map(|mutant| mutant.span).collect();
    let site_spans: Vec<(u32, u32)> = sites.iter().map(|site| site.span).collect();
    record::record_insertions(
        program,
        &record::RecordInput {
            path,
            mutants: &mutant_spans,
            sites: &site_spans,
        },
    )
}

/// The [`Operator::RevertedChange`] facts of one text.
#[derive(Default)]
struct RevertFacts {
    skipped: Vec<RevertSkip>,
    /// The base function span of each candidate, by head region.
    base_spans: std::collections::BTreeMap<(u32, u32), (u32, u32)>,
}

impl RevertFacts {
    /// The base function span of each `reverted-change` mutant of `mutants`.
    fn bases_of(&self, mutants: &[Mutant]) -> std::collections::BTreeMap<MutantId, (u32, u32)> {
        mutants
            .iter()
            .filter(|mutant| mutant.operator == Operator::RevertedChange)
            .filter_map(|mutant| {
                let base = self.base_spans.get(&mutant.span)?;
                Some((mutant.id.clone(), *base))
            })
            .collect()
    }
}

/// Adds the [`Operator::RevertedChange`] candidates of a whole file to
/// `collected`. A candidate whose base body makes the head file fail to
/// parse or fail the syntax checks, for example a private name that the head
/// class no longer declares, becomes a skip.
fn add_reverts(
    input: &TextInput<'_>,
    options: &MutationOptions,
    program: &oxc_ast::ast::Program<'_>,
    collected: &mut collect::Collected,
) -> RevertFacts {
    let Some(base) = options.base_source.as_deref() else {
        return RevertFacts::default();
    };
    if input.role.is_some() || !options.operators.contains(&Operator::RevertedChange) {
        return RevertFacts::default();
    }
    let allocator = oxc_allocator::Allocator::default();
    let base_input = TextInput {
        source: base,
        path: input.path,
        kind: input.kind,
        role: None,
        prelude: false,
        probe: None,
    };
    // A base text that does not parse, or that declares a prelude name,
    // gives no candidate: its body cannot run in the instrumented file.
    let Ok(base_parsed) = parse_input(&allocator, &base_input) else {
        return RevertFacts::default();
    };
    let found = revert::reverts(
        program,
        input.source,
        &base_parsed.program,
        base,
        &mut collected.owners,
    );
    let mut skipped = found.skipped;
    let mut facts = RevertFacts::default();
    for revert in found.candidates {
        let candidate = collect::Candidate::new(
            input.source,
            Operator::RevertedChange,
            revert.region,
            revert.edit,
            MutantChange::new(MutantChange::FUNCTION_BODY, MutantChange::BASE_BODY),
        );
        if !fits(input, revert.region, &candidate.replacement) {
            skipped.push((revert.function, RevertSkipReason::BaseDoesNotFit));
            continue;
        }
        facts.base_spans.insert(revert.region, revert.base_span);
        collected.add_external(
            revert.region,
            revert.statement,
            revert.function,
            revert.owner,
            candidate,
        );
    }
    skipped.sort_by_key(|(function, _)| function.span);
    let line_starts = line_starts(input.source);
    facts.skipped = skipped
        .into_iter()
        .map(|(function, reason)| RevertSkip {
            line: line_column(&line_starts, function.span.0).0,
            function,
            reason,
        })
        .collect();
    facts
}

/// True when the head text with `region` replaced by `replacement` parses
/// and passes the semantic syntax checks.
fn fits(input: &TextInput<'_>, region: (u32, u32), replacement: &str) -> bool {
    let mutated = format!(
        "{}{}{}",
        slice(input.source, (0, region.0)),
        replacement,
        slice(input.source, (region.1, input.source.len() as u32)),
    );
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, &mutated, input.kind.source_type()).parse();
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        return false;
    }
    let semantic = oxc_semantic::SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&parsed.program);
    !semantic.diagnostics.has_errors()
}

struct SelectionInput<'a, 'p> {
    program: &'p oxc_ast::ast::Program<'a>,
    text: &'p TextInput<'p>,
    options: &'p MutationOptions,
    line_starts: &'p [u32],
}

/// The host of `edit` (see `authored::choose`), or `None` when the edit has
/// no host or the patched source does not parse.
fn patched_host(
    input: &SelectionInput<'_, '_>,
    hosts: &[authored::Host],
    edit: &AuthoredEdit,
) -> Option<authored::Host> {
    let (start, end) = (edit.region.0 as usize, edit.region.1 as usize);
    let source = input.text.source;
    let patched = format!(
        "{}{}{}",
        source.get(..start)?,
        edit.replacement,
        source.get(end..)?
    );
    let allocator = oxc_allocator::Allocator::default();
    let parsed = parse_text(&allocator, &patched, input.text.kind);
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        return None;
    }
    let patched_hosts = authored::hosts(&parsed.program)
        .into_iter()
        .map(|host| (host.span, host.statement))
        .collect();
    let delta = i64::try_from(edit.replacement.len()).ok()? - i64::try_from(end - start).ok()?;
    authored::choose(hosts, &patched_hosts, edit.region, delta)
}

/// Adds a mutant and a switch for each authored edit of `input` that has a
/// host node. A host that crosses an operator site gets no switch, because
/// the emitter needs sites that nest or are disjoint. A host with the span of
/// an operator site joins that site.
fn add_authored(
    input: &SelectionInput<'_, '_>,
    table: &mut id::IdTable,
    mutants: &mut Vec<Mutant>,
    emit_sites: &mut Vec<emit::EmitSite>,
) -> Result<(), MutationError> {
    // A script block ignores the edits: their regions are whole-file offsets.
    if input.text.role.is_some() || input.options.authored.is_empty() {
        return Ok(());
    }
    let mut authored = rustc_hash::FxHashMap::default();
    let hosts = authored::hosts(input.program);
    for edit in &input.options.authored {
        let Some(host) = patched_host(input, &hosts, edit) else {
            continue;
        };
        let Some(original) = input
            .text
            .source
            .get(edit.region.0 as usize..edit.region.1 as usize)
        else {
            continue;
        };
        let hash = authored::authored_hash(input.text.path, &edit.key, original, edit);
        if authored.insert(hash, edit) == Some(edit) {
            continue;
        }
        table.register(hash, edit.region, Operator::Authored)?;
        let id = MutantId(format!("{hash:016x}"));
        if input.options.excluded.contains(&id) {
            continue;
        }
        let crosses = emit_sites.iter().any(|site| {
            let (a, b) = (site.span, host.span);
            let disjoint = a.1 <= b.0 || b.1 <= a.0;
            let nested = (a.0 <= b.0 && b.1 <= a.1) || (b.0 <= a.0 && a.1 <= b.1);
            !disjoint && !nested
        });
        if crosses {
            continue;
        }
        let emit_mutant = emit::EmitMutant {
            id: id.0.clone(),
            region: edit.region,
            replacement: edit.replacement.clone(),
            truthy: false,
        };
        match emit_sites
            .iter_mut()
            .find(|site| site.span == host.span && site.statement == host.statement)
        {
            Some(site) => site.mutants.push(emit_mutant),
            None => emit_sites.push(emit::EmitSite {
                span: host.span,
                statement: host.statement,
                mutants: vec![emit_mutant],
                observer: None,
            }),
        }
        let (line, column) = line_column(input.line_starts, edit.region.0);
        mutants.push(Mutant {
            id,
            operator: Operator::Authored,
            span: edit.region,
            line,
            column,
            original: original.to_owned(),
            replacement: edit.replacement.clone(),
            enclosing_function: host.function,
            change: MutantChange::new(MutantChange::AUTHORED, MutantChange::AUTHORED),
            in_logger_call: false,
        });
    }
    // The emitter needs the order of the collector: by start, then outer
    // first, then a statement site outside an expression site.
    emit_sites.sort_by_key(|site| (site.span.0, std::cmp::Reverse(site.span.1), !site.statement));
    Ok(())
}

/// Parses the text of `input`. A text that is too large or that does not
/// parse, and a text that declares a name of the prelude, give an error.
fn parse_input<'a>(
    allocator: &'a oxc_allocator::Allocator,
    input: &TextInput<'a>,
) -> Result<oxc_parser::ParserReturn<'a>, MutationError> {
    let source = input.source;
    if u32::try_from(source.len()).is_err() {
        return Err(MutationError::TooLarge);
    }
    let parsed = parse_text(allocator, source, input.kind);
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        let messages = parsed.diagnostics.iter().map(ToString::to_string).collect();
        return Err(MutationError::Parse { messages });
    }
    if let Some(name) = reserved_binding(&parsed.program, input.probe) {
        return Err(MutationError::ReservedName { name });
    }
    Ok(parsed)
}

/// The first binding in `program` with the name of a prelude function.
fn reserved_binding(program: &oxc_ast::ast::Program<'_>, probe: Option<&str>) -> Option<String> {
    use oxc_ast_visit::Visit;

    struct Finder {
        found: Option<String>,
        probe_names: [String; 4],
    }
    impl<'a> Visit<'a> for Finder {
        fn visit_binding_identifier(&mut self, it: &oxc_ast::ast::BindingIdentifier<'a>) {
            let name = it.name.as_str();
            if self.found.is_none()
                && (name == ACTIVE_FUNCTION
                    || name == HIT_FUNCTION
                    || name == RECORD_FUNCTION
                    || name == OBSERVE_FUNCTION
                    || self.probe_names.iter().any(|probe| probe == name))
            {
                self.found = Some(name.to_owned());
            }
        }
    }

    let probe_names = probe.map_or_else(Default::default, |key| {
        [
            PROBE_FUNCTION.to_owned(),
            reach::probe_report(key),
            reach::probe_skip(key),
            reach::probe_slots(key),
        ]
    });
    let mut finder = Finder {
        found: None,
        probe_names,
    };
    finder.visit_program(program);
    finder.found
}

/// The prelude: two function declarations that call the runtime.
///
/// The prelude uses hoisted function declarations, not a `const`. In a module
/// cycle, another module can call a hoisted function of this module before
/// the prelude line runs. A `const` binding is then in its temporal dead
/// zone and throws a `ReferenceError`. A function declaration exists from
/// the start of the module, and each call reads the runtime object again.
/// Two classic scripts can also declare the same functions without a
/// redeclaration error.
const PRELUDE: &str = "function __fallow_m_a(id) { const m = globalThis.__fallowMutation; return m ? m.a(id) : false; } function __fallow_m_c(id) { const m = globalThis.__fallowMutation; if (m) m.c(id); }";

/// The prelude part of the argument recording wraps (see `record.rs`). It
/// follows [`PRELUDE`] only when the options record exports.
/// The prelude function of the argument recording wraps.
const RECORD_FUNCTION: &str = "__fallow_m_w";

const RECORD_PRELUDE: &str = " function __fallow_m_w(k, f) { const m = globalThis.__fallowMutation; return m && m.w ? m.w(k, f) : f; }";

/// The prelude part of the observers (see `observe.rs`). It follows
/// [`PRELUDE`] only in an observe plan.
const OBSERVE_PRELUDE: &str = " function __fallow_m_o(v, p, ...r) { const m = globalThis.__fallowMutation; return m && m.o ? m.o(v, p, r) : v; }";

const TS_NOCHECK: &str = "// @ts-nocheck";

/// The `// @ts-nocheck` comment goes after the hashbang and the leading
/// comments, so that pragmas such as `@jsxImportSource` stay before the first
/// token. The prelude goes after the directive prologue, so that
/// `"use strict"` and `"use client"` stay the first statements.
///
/// A directive can share a line with the last leading comment. The line
/// comment then ends with a newline, or the directive and the prelude become
/// comment text.
///
/// A script block without the prelude gets only the comment.
fn header_insertions(
    program: &oxc_ast::ast::Program<'_>,
    source: &str,
    header: Header,
    probe_prelude: &str,
) -> Vec<emit::Insertion> {
    let prelude_text = match header {
        Header::Comment => String::new(),
        Header::ProbesOnly => probe_prelude.to_owned(),
        Header::Prelude(wraps) => {
            let record = if wraps.record { RECORD_PRELUDE } else { "" };
            let observe = if wraps.observe { OBSERVE_PRELUDE } else { "" };
            format!("{PRELUDE}{record}{observe}{probe_prelude}")
        }
    };
    let offset = leading_end(program, source);
    let line_break_follows = source
        .get(offset as usize..)
        .is_some_and(|rest| rest.starts_with(['\n', '\r', '\u{2028}', '\u{2029}']));
    let nocheck = if offset == 0 {
        format!("{TS_NOCHECK}\n")
    } else if program.directives.is_empty() || line_break_follows {
        format!("\n{TS_NOCHECK}")
    } else {
        format!("\n{TS_NOCHECK}\n")
    };
    if matches!(header, Header::Comment) {
        return vec![emit::Insertion {
            offset,
            text: nocheck,
        }];
    }
    let Some(last) = program.directives.last() else {
        let text = if offset == 0 {
            format!("{nocheck}{prelude_text}\n")
        } else {
            format!("{nocheck}\n{prelude_text}")
        };
        return vec![emit::Insertion { offset, text }];
    };
    let end = last.span.end;
    let terminated = source
        .get(..end as usize)
        .is_some_and(|text| text.ends_with(';'));
    let separator = if terminated { "" } else { ";" };
    vec![
        emit::Insertion {
            offset,
            text: nocheck,
        },
        emit::Insertion {
            offset: end,
            text: format!("{separator}{prelude_text}"),
        },
    ]
}

/// The header insertions of `input`: the comment, the prelude with the
/// optional parts of `wraps`, and the probe prelude of `probed`.
///
/// A probed text with no mutant site (`no_sites`) and no wrap calls no
/// mutant prelude function. Each worker compiles each probed copy that it
/// loads, so the copy leaves them out.
fn text_header(
    program: &oxc_ast::ast::Program<'_>,
    input: &TextInput<'_>,
    probed: Option<&((Vec<reach::Probe>, Outline), &str)>,
    wraps: Wraps,
    no_sites: bool,
) -> Vec<emit::Insertion> {
    let header = match (input.prelude, probed.is_some() && no_sites && !wraps.record) {
        (false, _) => Header::Comment,
        (true, true) => Header::ProbesOnly,
        (true, false) => Header::Prelude(wraps),
    };
    // The probe prelude follows the other prelude functions on the prelude
    // line, so the first source line keeps its columns.
    let probe_prelude = probed.map_or_else(String::new, |((_, outline), key)| {
        reach::probe_prelude(key, outline.bodies.len())
    });
    header_insertions(program, input.source, header, &probe_prelude)
}

/// The header of an instrumented text.
#[derive(Debug, Clone, Copy)]
enum Header {
    /// Only the `// @ts-nocheck` comment.
    Comment,
    /// The comment and the probe prelude, with no mutant prelude functions.
    ProbesOnly,
    /// The comment and the prelude functions, with the optional parts of
    /// `Wraps`.
    Prelude(Wraps),
}

/// The optional prelude functions of a text.
#[derive(Debug, Clone, Copy)]
struct Wraps {
    /// The record wrap of the exported functions.
    record: bool,
    /// The observer function of an observe plan.
    observe: bool,
}

/// The end of the hashbang and of the comments before the first token.
fn leading_end(program: &oxc_ast::ast::Program<'_>, source: &str) -> u32 {
    use oxc_span::GetSpan;
    let first_token = program
        .directives
        .first()
        .map(|directive| directive.span.start)
        .or_else(|| program.body.first().map(|statement| statement.span().start))
        .unwrap_or(source.len() as u32);
    let hashbang_end = program
        .hashbang
        .as_ref()
        .map_or(0, |hashbang| hashbang.span.end);
    program
        .comments
        .iter()
        .take_while(|comment| comment.span.end <= first_token)
        .map(|comment| comment.span.end)
        .last()
        .map_or(hashbang_end, |end| end.max(hashbang_end))
}

fn slice(source: &str, span: (u32, u32)) -> &str {
    source
        .get(span.0 as usize..span.1 as usize)
        .unwrap_or_default()
}

/// Applies the operator and range options, then drops candidates that give
/// the original text or the same text as an earlier candidate of the site.
fn select_candidates(
    source: &str,
    site: &mut collect::Site,
    ids: &[u64],
    statement_starts: &std::collections::BTreeSet<u32>,
    options: &MutationOptions,
) -> Vec<(collect::Candidate, u64)> {
    let multiple = site.candidates.len() > 1;
    let mut texts = std::collections::BTreeSet::new();
    let mut kept = Vec::new();
    for (candidate, &id) in site.candidates.drain(..).zip(ids) {
        if !options.operators.contains(&candidate.operator) {
            continue;
        }
        let (start, end) = candidate.region;
        // A `reverted-change` candidate exists only for a function whose text
        // differs from the base text, which is its own scope. A change that
        // only removes lines adds no line to the ranges.
        let in_range = candidate.operator == Operator::RevertedChange
            || options
                .ranges
                .as_ref()
                .is_none_or(|ranges| ranges.iter().any(|&(from, to)| start < to && from < end));
        if !in_range {
            continue;
        }
        let replacement = guard_statement_start(
            source,
            statement_starts,
            candidate.region,
            candidate.replacement,
        );
        if replacement == slice(source, candidate.region) {
            continue;
        }
        // Only competing edits need the full site text. A revert always
        // reports its own result, even if another operator emits that text.
        if multiple && candidate.operator != Operator::RevertedChange {
            let mutated = format!(
                "{}{}{}",
                slice(source, (site.span.0, start)),
                replacement,
                slice(source, (end, site.span.1)),
            );
            if !texts.insert(mutated) {
                continue;
            }
        }
        kept.push((
            collect::Candidate {
                replacement,
                ..candidate
            },
            id,
        ));
    }
    kept
}

/// Sites are in source order. Deleting either tilde in `~~x` gives `~x`.
/// Remember each selected deletion, including duplicates in longer runs,
/// so that excluding the first mutant cannot bring back a duplicate.
fn duplicate_unary_deletion(
    source: &str,
    candidate: &collect::Candidate,
    previous: &mut Option<(u32, u32)>,
) -> bool {
    if candidate.operator != Operator::UnaryOperator || !candidate.replacement.is_empty() {
        return false;
    }
    let region = candidate.region;
    previous
        .replace(region)
        .is_some_and(|last| last.1 == region.0 && slice(source, last) == slice(source, region))
}

/// Characters that continue the previous line when a statement starts with
/// them and that line has no semicolon.
const ASI_HAZARDS: [char; 6] = ['(', '[', '`', '+', '-', '/'];

/// True when a statement that starts with `text` can join the line before it.
/// A prefix `++` or `--` cannot, because the postfix forms forbid a line
/// break before the operator.
fn starts_with_asi_hazard(text: &str) -> bool {
    let hazard = text.starts_with(ASI_HAZARDS);
    hazard && !text.starts_with("++") && !text.starts_with("--")
}

/// Prefixes `void 0,` to a replacement that starts an expression statement
/// with an ASI hazard, so that the original source with the replacement
/// applied keeps the statement boundary. When the original also starts with a
/// hazard, the line before it already ends the statement, and no prefix is
/// needed.
///
/// The comma has the lowest precedence, so the rest of the statement keeps
/// its grouping: `f() ** 2` becomes `void 0, (void 0) ** 2`, and
/// `!x ? a() : b()` becomes `void 0, (x) ? a() : b()`. A `void` prefix alone
/// would bind to the replacement only, which is a syntax error before `**`
/// and makes the test of `? :` always `undefined`.
fn guard_statement_start(
    source: &str,
    statement_starts: &std::collections::BTreeSet<u32>,
    (start, end): (u32, u32),
    replacement: String,
) -> String {
    let guarded = statement_starts.contains(&start)
        && starts_with_asi_hazard(&replacement)
        && !starts_with_asi_hazard(slice(source, (start, end)));
    if !guarded {
        return replacement;
    }
    // `do!f()` has no space after the keyword; `dovoid` would be a name.
    let joins = source
        .as_bytes()
        .get((start as usize).wrapping_sub(1))
        .is_some_and(|&byte| is_identifier_byte(byte));
    let prefix = if joins { " void 0, " } else { "void 0, " };
    format!("{prefix}{replacement}")
}

fn line_starts(source: &str) -> Vec<u32> {
    std::iter::once(0)
        .chain(
            source
                .match_indices('\n')
                .map(|(index, _)| index as u32 + 1),
        )
        .collect()
}

fn line_column(line_starts: &[u32], offset: u32) -> (u32, u32) {
    let index = line_starts
        .partition_point(|&start| start <= offset)
        .saturating_sub(1);
    let start = line_starts.get(index).copied().unwrap_or(0);
    (index as u32 + 1, offset - start)
}
