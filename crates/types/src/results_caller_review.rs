//! Findings that list the inspected callers: the opt-in
//! `absent-component-prop` and `constant-parameter` rules.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::envelope::AuditIntroduced;
use crate::extract::LiteralValue;
use crate::output::{FindingAction, FixActionType};
use crate::output_dead_code::{
    EffectiveSeverity, GatedFinding, deserialize_effective_severity, manual_framework_fix,
    suppress_line,
};
use crate::serde_path;

/// One inspected reachable component invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ComponentPropCallSite {
    /// Caller source path.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// 1-based opening-tag line.
    pub line: u32,
    /// 0-based original-source byte column.
    pub col: u32,
}

/// A used optional input that no inspected reachable caller supplies.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AbsentComponentProp {
    /// Source path of the input declaration.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Semantic declaration name, or SFC filename stem.
    pub component_name: String,
    /// Public framework token.
    pub framework: String,
    /// Public optional input name.
    pub prop_name: String,
    /// 1-based declaration line.
    pub line: u32,
    /// 0-based declaration byte column.
    pub col: u32,
    /// Whether omission has a declared default.
    pub has_default: bool,
    /// Every inspected reachable caller, deterministically ordered.
    pub inspected_call_sites: Vec<ComponentPropCallSite>,
    /// Manual-review meaning and limits of static evidence.
    pub explanation: String,
}

/// Wire-shape envelope for an [`AbsentComponentProp`] finding. There is no safe
/// auto-fix: removing a declared prop is judgement-bearing (the prop may be part
/// of a deliberately-stable public component API). Actions are manual
/// remediation guidance plus a line-level suppress at the prop declaration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AbsentComponentPropFinding {
    /// The underlying finding.
    #[serde(flatten)]
    pub prop: AbsentComponentProp,
    /// Stable id of this finding: `dc1:<rule>:<16 hex digits>`, with a
    /// `~<k>` suffix when several findings of one type share an identity.
    /// Line and column are not inputs, so the id survives line shifts,
    /// reformats and reorders. A rename of the file or the symbol gives a
    /// new id. Absent in output from older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Suggested next steps. Always emitted (possibly empty for
    /// forward-compat).
    pub actions: Vec<FindingAction>,
    /// Set by the audit pass when this finding is introduced relative to
    /// the merge-base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Gate severity of this finding after `rules` and `overrides[].rules`
    /// resolve for its path. CI formats read it for the annotation, SARIF
    /// and CodeClimate level. Absent in output from older versions. Not
    /// part of the finding identity, baseline keys or fingerprints.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_effective_severity"
    )]
    pub effective_severity: Option<EffectiveSeverity>,
}

impl AbsentComponentPropFinding {
    /// Build the wrapper from a raw [`AbsentComponentProp`]. Emits a manual
    /// fix action plus a line-level suppress.
    #[must_use]
    pub fn with_actions(prop: AbsentComponentProp) -> Self {
        let actions = vec![
            manual_framework_fix(
                FixActionType::ReviewComponentProp,
                "Review inspected callers, defaults and API intent",
                "Retain or suppress intentional stable props, or update the component manually; static analysis does not prove runtime unreachability.",
            ),
            suppress_line("// fallow-ignore-next-line absent-component-prop"),
        ];
        Self {
            finding_id: None,
            prop,
            actions,
            introduced: None,
            effective_severity: None,
        }
    }
}

/// One `<slot>` tag of a finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ComponentSlotOutletSite {
    /// 1-based line of the `<slot>` tag.
    pub line: u32,
    /// 0-based byte column of the `<slot>` tag.
    pub col: u32,
    /// Whether the tag has fallback content. Each inspected caller renders it.
    pub has_fallback: bool,
}

/// A named slot of a Vue component that no inspected reachable caller fills.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AbsentComponentSlot {
    /// Source path of the component.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Filename stem of the component.
    pub component_name: String,
    /// Slot name as the template spells it.
    pub slot_name: String,
    /// 1-based line of the first `<slot>` tag with this name.
    pub line: u32,
    /// 0-based byte column of the first `<slot>` tag with this name.
    pub col: u32,
    /// Every `<slot>` tag with this name, in source order.
    pub outlets: Vec<ComponentSlotOutletSite>,
    /// Every inspected reachable caller, sorted by position.
    pub inspected_call_sites: Vec<ComponentPropCallSite>,
    /// What the finding means, and the limits of the static evidence.
    pub explanation: String,
}

const SLOT_EXPLANATION: &str = "No inspected reachable caller fills this named slot. Review the API intent before you change the component; static analysis does not prove that no other caller exists.";

impl AbsentComponentSlot {
    /// Build the raw finding. `outlets` holds at least one tag, and the first
    /// tag gives the position of the finding.
    #[must_use]
    pub fn new(
        path: PathBuf,
        component_name: String,
        slot_name: String,
        outlets: Vec<ComponentSlotOutletSite>,
        inspected_call_sites: Vec<ComponentPropCallSite>,
    ) -> Self {
        let (line, col) = outlets
            .first()
            .map_or((1, 0), |outlet| (outlet.line, outlet.col));
        Self {
            path,
            component_name,
            slot_name,
            line,
            col,
            outlets,
            inspected_call_sites,
            explanation: SLOT_EXPLANATION.to_string(),
        }
    }

    /// Whether a tag of this slot has fallback content.
    #[must_use]
    pub fn has_fallback(&self) -> bool {
        self.outlets.iter().any(|outlet| outlet.has_fallback)
    }

    /// Explain the finding for a reader of the source file.
    #[must_use]
    pub fn message(&self) -> String {
        format!(
            "No inspected caller of '{}' fills the slot '{}'. {}",
            self.component_name,
            self.slot_name,
            if self.has_fallback() {
                "Each caller renders the fallback content."
            } else {
                "The slot has no fallback content."
            }
        )
    }
}

/// Wire-shape envelope for an [`AbsentComponentSlot`] finding. There is no
/// automatic fix: a removed outlet also removes the fallback content that
/// each caller renders.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AbsentComponentSlotFinding {
    /// The slot, its tags and its callers.
    #[serde(flatten)]
    pub slot: AbsentComponentSlot,
    /// Stable identity of the file, component and slot name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Manual review and line suppression.
    pub actions: Vec<FindingAction>,
    /// Audit evidence for a new finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Severity after file overrides.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_effective_severity"
    )]
    pub effective_severity: Option<EffectiveSeverity>,
}

impl AbsentComponentSlotFinding {
    /// Offer manual review, and suppression in a markup comment above the tag.
    #[must_use]
    pub fn with_actions(slot: AbsentComponentSlot) -> Self {
        let (description, note) = if slot.has_fallback() {
            (
                "Replace the slot with its fallback content",
                "Each inspected caller renders the fallback content. Keep that content when you remove the `<slot>` tag. Suppress a slot that is an intentional extension point.",
            )
        } else {
            (
                "Remove the empty slot",
                "Remove each `<slot>` tag of this name, and the `$slots` checks, wrapper markup and `defineSlots` entry that only serve it. Suppress a slot that is an intentional extension point.",
            )
        };
        Self {
            actions: vec![
                manual_framework_fix(FixActionType::ReviewAbsentComponentSlot, description, note),
                suppress_line("<!-- fallow-ignore-next-line absent-component-slot -->"),
            ],
            slot,
            finding_id: None,
            introduced: None,
            effective_severity: None,
        }
    }
}

impl GatedFinding for AbsentComponentSlotFinding {
    fn effective_severity(&self) -> Option<EffectiveSeverity> {
        self.effective_severity
    }

    fn set_effective_severity(&mut self, severity: Option<EffectiveSeverity>) {
        self.effective_severity = severity;
    }
}

/// An event that a Vue component emits and that no inspected reachable caller
/// listens to.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AbsentComponentListener {
    /// Source path of the component.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Filename stem of the component.
    pub component_name: String,
    /// Public framework token. Always `vue`.
    pub framework: String,
    /// Event name as the component declares it.
    pub emit_name: String,
    /// 1-based line of the event declaration.
    pub line: u32,
    /// 0-based byte column of the event declaration.
    pub col: u32,
    /// Every inspected reachable caller, sorted by position.
    pub inspected_call_sites: Vec<ComponentPropCallSite>,
    /// What the finding means, and the limits of the static evidence.
    pub explanation: String,
}

const LISTENER_EXPLANATION: &str = "The component emits this event, but no inspected reachable caller listens to it. A caller can miss a handler, or the event is obsolete. Static analysis does not prove that no other listener exists.";

impl AbsentComponentListener {
    /// Build the raw finding. `position` is the line and the column of the
    /// event declaration.
    #[must_use]
    pub fn new(
        path: PathBuf,
        component_name: String,
        emit_name: String,
        (line, col): (u32, u32),
        inspected_call_sites: Vec<ComponentPropCallSite>,
    ) -> Self {
        Self {
            path,
            component_name,
            framework: "vue".to_string(),
            emit_name,
            line,
            col,
            inspected_call_sites,
            explanation: LISTENER_EXPLANATION.to_string(),
        }
    }

    /// Explain the finding for a reader of the source file.
    #[must_use]
    pub fn message(&self) -> String {
        format!(
            "'{}' emits '{}', but no inspected caller listens to it.",
            self.component_name, self.emit_name
        )
    }
}

/// Wire-shape envelope for an [`AbsentComponentListener`] finding. There is no
/// automatic fix: the finding can be a missing handler in a caller.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AbsentComponentListenerFinding {
    /// The event and the callers.
    #[serde(flatten)]
    pub listener: AbsentComponentListener,
    /// Stable identity of the file, component and event name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Manual review and line suppression.
    pub actions: Vec<FindingAction>,
    /// Audit evidence for a new finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Severity after file overrides.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_effective_severity"
    )]
    pub effective_severity: Option<EffectiveSeverity>,
}

impl AbsentComponentListenerFinding {
    /// Offer manual review and a line suppression above the declaration.
    #[must_use]
    pub fn with_actions(listener: AbsentComponentListener) -> Self {
        let note = if listener.emit_name.starts_with("update:") {
            "First check whether a caller misses a `v-model`. To remove the event, remove its declaration and each place that emits it. Keep argument expressions that have side effects."
        } else {
            "First check whether a caller must handle the event. To remove the event, remove its declaration and each place that emits it. Keep argument expressions that have side effects."
        };
        Self {
            actions: vec![
                manual_framework_fix(
                    FixActionType::ReviewAbsentComponentListener,
                    "Add the missing listener, or remove the event",
                    note,
                ),
                suppress_line("// fallow-ignore-next-line absent-component-listener"),
            ],
            listener,
            finding_id: None,
            introduced: None,
            effective_severity: None,
        }
    }
}

impl GatedFinding for AbsentComponentListenerFinding {
    fn effective_severity(&self) -> Option<EffectiveSeverity> {
        self.effective_severity
    }

    fn set_effective_severity(&mut self, severity: Option<EffectiveSeverity>) {
        self.effective_severity = severity;
    }
}

/// The most call sites that one finding lists. `call_site_count` holds the
/// full count.
pub const MAX_INSPECTED_CALL_SITES: usize = 20;

/// Why the rule reports a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ConstantParameterReason {
    /// Each call passes the same value for the parameter: the same literal,
    /// or the same immutable binding.
    IdenticalArgument,
    /// The parameter is optional or has a default, and each call omits it.
    /// For an option key: no call sets the key.
    NeverPassed,
    /// The parameter has a default, and each call passes a value that cannot
    /// be `undefined`, so the default never applies. Syntactic analysis reports
    /// this when each call passes a defined literal or object literal;
    /// type-aware mode also reports it when non-literal arguments have types
    /// that exclude `undefined`.
    UnusedDefault,
}

impl ConstantParameterReason {
    /// The kebab-case wire token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::IdenticalArgument => "identical-argument",
            Self::NeverPassed => "never-passed",
            Self::UnusedDefault => "unused-default",
        }
    }
}

const IDENTICAL_EXPLANATION: &str = "Each visible call passes the same value for this parameter. Review whether the parameter is needed; static analysis does not prove that no caller outside the project exists.";
const NEVER_SET_EXPLANATION: &str = "No visible call sets this option key, so it always has its default or is undefined. Review whether the option is needed; static analysis does not prove that no caller outside the project exists.";
const NEVER_PASSED_EXPLANATION: &str = "No visible call passes this optional parameter, so its default always applies. Review whether the parameter is needed; static analysis does not prove that no caller outside the project exists.";
const UNUSED_DEFAULT_EXPLANATION: &str = "Each visible call passes a defined value, so the default value of this parameter never applies. Review whether the default is needed; static analysis does not prove that no caller outside the project exists.";
const UNUSED_DEFAULT_TYPE_AWARE_EXPLANATION: &str = "Each visible call passes a value whose type excludes undefined, so the default value of this parameter never applies. Review whether the default is needed; static analysis does not prove that no caller outside the project exists.";
const TYPE_EVIDENCE_CAVEAT: &str = " The TypeScript checker gave the evidence, and a type does not prove a run-time value: an any value, a cast, or data from outside the program can break it.";

/// The explanation text of a [`ConstantParameter`] finding.
#[must_use]
pub fn constant_parameter_explanation(
    reason: ConstantParameterReason,
    option_key: bool,
    evidence: Option<ConstantParameterEvidence>,
) -> String {
    let base = match (reason, option_key, evidence) {
        (ConstantParameterReason::NeverPassed, true, _) => NEVER_SET_EXPLANATION,
        (ConstantParameterReason::NeverPassed, false, _) => NEVER_PASSED_EXPLANATION,
        (ConstantParameterReason::UnusedDefault, _, Some(ConstantParameterEvidence::TypeAware)) => {
            UNUSED_DEFAULT_TYPE_AWARE_EXPLANATION
        }
        (ConstantParameterReason::UnusedDefault, _, None) => UNUSED_DEFAULT_EXPLANATION,
        (ConstantParameterReason::IdenticalArgument, _, _) => IDENTICAL_EXPLANATION,
    };
    match evidence {
        Some(ConstantParameterEvidence::TypeAware) => format!("{base}{TYPE_EVIDENCE_CAVEAT}"),
        None => base.to_string(),
    }
}

/// The evidence that a [`ConstantParameter`] finding needs beyond the
/// syntactic call facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ConstantParameterEvidence {
    /// The TypeScript checker gave the evidence: the calls of a class
    /// method, or the argument types of an `unused-default` finding. A type
    /// does not prove a run-time value: an `any` value, a cast, or data from
    /// outside the program can break it.
    TypeAware,
}

impl ConstantParameterEvidence {
    /// The kebab-case wire token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TypeAware => "type-aware",
        }
    }

    /// The short tag that human and CI output add to a finding.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::TypeAware => "type evidence",
        }
    }
}

/// The type of a [`ConstantParameterValue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ConstantParameterValueKind {
    /// `true` or `false`.
    Boolean,
    /// `null`.
    Null,
    /// `undefined`.
    Undefined,
    /// A number.
    Number,
    /// A string.
    String,
    /// An immutable binding: a `const` with a literal initializer, or an
    /// enum member. The text is the binding name in its declaring module,
    /// with the member: `DEFAULT_LIMIT` or `Mode.Grid`.
    Binding,
}

/// The value that each call passes: a literal, or an immutable binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConstantParameterValue {
    /// The type of the value.
    pub kind: ConstantParameterValueKind,
    /// The value as text. A number uses the JavaScript `String(n)` form,
    /// except that negative zero is `-0`. A string is the raw value with no
    /// quotes. `null`, `undefined`, `true` and `false` are the keyword. A
    /// binding is its name.
    pub text: String,
}

impl ConstantParameterValue {
    /// The wire value of a literal argument fact.
    #[must_use]
    pub fn from_literal(value: &LiteralValue) -> Self {
        let (kind, text) = match value {
            LiteralValue::Boolean(value) => {
                (ConstantParameterValueKind::Boolean, value.to_string())
            }
            LiteralValue::Null => (ConstantParameterValueKind::Null, "null".to_string()),
            LiteralValue::Undefined => (
                ConstantParameterValueKind::Undefined,
                "undefined".to_string(),
            ),
            LiteralValue::Number(bits) => (
                ConstantParameterValueKind::Number,
                js_number_text(f64::from_bits(*bits)),
            ),
            LiteralValue::String(value) => (ConstantParameterValueKind::String, value.to_string()),
        };
        Self { kind, text }
    }

    /// Whether a literal value is truthy in JavaScript: `false`, `null`,
    /// `undefined`, `0`, `-0`, `NaN` and `""` are falsy. `None` for a
    /// binding, because the text is its name, not its value.
    #[must_use]
    pub fn truthiness(&self) -> Option<bool> {
        match self.kind {
            ConstantParameterValueKind::Boolean => Some(self.text == "true"),
            ConstantParameterValueKind::Null | ConstantParameterValueKind::Undefined => Some(false),
            ConstantParameterValueKind::Number => {
                Some(!matches!(self.text.as_str(), "0" | "-0" | "NaN"))
            }
            ConstantParameterValueKind::String => Some(!self.text.is_empty()),
            ConstantParameterValueKind::Binding => None,
        }
    }
}

/// The JavaScript `Number#toString()` text of a number, with `-0` for
/// negative zero.
#[must_use]
pub fn js_number_text(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.to_string();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    // `{:e}` gives the shortest digits that round-trip, as JavaScript does.
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .unwrap_or((scientific.as_str(), "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let exponent: i64 = exponent.parse().unwrap_or(0);
    let count = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    let point = exponent + 1;
    let body = if count <= point && point <= 21 {
        format!(
            "{digits}{}",
            "0".repeat(usize::try_from(point - count).unwrap_or(0))
        )
    } else if 0 < point && point <= 21 {
        let (head, tail) = digits.split_at(usize::try_from(point).unwrap_or(0));
        format!("{head}.{tail}")
    } else if -6 < point && point <= 0 {
        format!(
            "0.{}{digits}",
            "0".repeat(usize::try_from(-point).unwrap_or(0))
        )
    } else {
        let (head, tail) = digits.split_at(1);
        let fraction = if tail.is_empty() {
            String::new()
        } else {
            format!(".{tail}")
        };
        let exponent_sign = if point >= 1 { "+" } else { "-" };
        format!("{head}{fraction}e{exponent_sign}{}", (point - 1).abs())
    };
    format!("{sign}{body}")
}

/// One inspected call of the reported function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConstantParameterCallSite {
    /// Caller source path.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// 1-based line of the call.
    pub line: u32,
    /// 0-based byte column of the call.
    pub col: u32,
}

/// A parameter that each visible call of its function passes in one way.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConstantParameter {
    /// Source path of the function.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// The module-scope binding name of the function. For a method of an
    /// exported class, which only type-aware mode reports, `Class.method`.
    pub function_name: String,
    /// The parameter name. For an option key, the local binding of the key
    /// in the object pattern: `abort` for `{ signal: abort }`. For a key that
    /// the function reads as `options.tint`, the key: `tint`.
    pub parameter_name: String,
    /// 0-based index of the parameter. A TypeScript `this` parameter does
    /// not count.
    pub parameter_index: u32,
    /// The property key, when the finding is about one key of an options
    /// parameter: `retries` in `{ retries = 3 }`, or `tint` in
    /// `options.tint`. Absent for a plain parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_key: Option<String>,
    /// 1-based line of the parameter, of the key binding, or of the first
    /// read of the key.
    pub line: u32,
    /// 0-based byte column of the parameter, of the key binding, or of the
    /// key in its first read.
    pub col: u32,
    /// Why the rule reports the parameter.
    pub reason: ConstantParameterReason,
    /// The evidence that the finding needs beyond the syntactic call facts.
    /// Absent for a finding that the call facts prove alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<ConstantParameterEvidence>,
    /// The value that each call passes. Present if and only if `reason` is
    /// `identical-argument`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<ConstantParameterValue>,
    /// `true` when the parameter has the TypeScript `?` marker.
    pub optional: bool,
    /// `true` when the parameter, or the option key, has a default value.
    pub has_default: bool,
    /// The count of conditional tests in the function whose test is the
    /// parameter, `!parameter` or `!!parameter`: the test of an `if`, a
    /// `?:`, a `while`, a `do` or a `for`. Nested functions count. A
    /// comparison such as `parameter === true` and an operand of `&&` or
    /// `||` do not count.
    pub condition_reads: u32,
    /// The count of calls that the rule read for this parameter. A
    /// recursive call that passes the parameter on unchanged does not count.
    pub call_site_count: u32,
    /// The first calls in source order, at most 20. The list is never longer
    /// than `call_site_count`.
    pub inspected_call_sites: Vec<ConstantParameterCallSite>,
    /// What the finding means and what static analysis does not prove.
    pub explanation: String,
}

impl ConstantParameter {
    /// One clause that says how each call passes the parameter, for human
    /// and CI output: `every call passes true`. A finding with type evidence
    /// ends with the tag `(type evidence)`.
    #[must_use]
    pub fn summary(&self) -> String {
        let summary = self.base_summary();
        match self.evidence {
            Some(evidence) => format!("{summary} ({})", evidence.label()),
            None => summary,
        }
    }

    fn base_summary(&self) -> String {
        match (&self.reason, &self.value) {
            (ConstantParameterReason::IdenticalArgument, Some(value)) => {
                format!("every call passes {}", value.display())
            }
            (ConstantParameterReason::NeverPassed, _) if self.option_key.is_some() => {
                if self.has_default {
                    "no call sets this option, so the default always applies".to_string()
                } else {
                    "no call sets this option, so it is always undefined".to_string()
                }
            }
            (ConstantParameterReason::NeverPassed, _) if self.has_default => {
                "no call passes it, so the default always applies".to_string()
            }
            (ConstantParameterReason::NeverPassed, _) => {
                "no call passes it, so it is always undefined".to_string()
            }
            (ConstantParameterReason::IdenticalArgument, None) => {
                "every call passes the same value".to_string()
            }
            (ConstantParameterReason::UnusedDefault, _) => {
                "every call passes a value, so the default never applies".to_string()
            }
        }
    }
}

impl ConstantParameter {
    /// The parameter as the source names it: `compact`, or the key in
    /// pattern form, `{ retries }` or `{ signal: abort }`.
    #[must_use]
    pub fn label(&self) -> String {
        match &self.option_key {
            Some(key) if *key == self.parameter_name => format!("{{ {key} }}"),
            Some(key) => format!("{{ {key}: {} }}", self.parameter_name),
            None => self.parameter_name.clone(),
        }
    }
}

impl ConstantParameterValue {
    /// The value as JavaScript source: a string gets quotes.
    #[must_use]
    pub fn display(&self) -> String {
        match self.kind {
            ConstantParameterValueKind::String => {
                serde_json::to_string(&self.text).unwrap_or_else(|_| self.text.clone())
            }
            _ => self.text.clone(),
        }
    }
}

/// Wire-shape envelope for a [`ConstantParameter`] finding. No action is
/// auto-fixable: a change of the function and each call is a refactor that
/// needs the tests, and a default that differs from the constant can change
/// behavior.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ConstantParameterFinding {
    /// The underlying finding.
    #[serde(flatten)]
    pub parameter: ConstantParameter,
    /// Stable id of this finding: `dc1:<rule>:<16 hex digits>`, with a
    /// `~<k>` suffix when several findings of one type share an identity.
    /// Line and column are not inputs, so the id survives line shifts,
    /// reformats and reorders. A rename of the file, the function or the
    /// parameter gives a new id. Absent in output from older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Suggested next steps. Always emitted.
    pub actions: Vec<FindingAction>,
    /// Set by the audit pass when this finding is introduced relative to
    /// the merge-base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Gate severity of this finding after `rules` and `overrides[].rules`
    /// resolve for its path. Not part of the finding identity, baseline keys
    /// or fingerprints.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_effective_severity"
    )]
    pub effective_severity: Option<EffectiveSeverity>,
}

impl ConstantParameterFinding {
    /// Build the wrapper with a manual review action and a line-level
    /// suppress.
    #[must_use]
    pub fn with_actions(parameter: ConstantParameter) -> Self {
        let actions = vec![
            manual_framework_fix(
                FixActionType::ReviewConstantParameter,
                "Review the calls, the default and the intent of the parameter",
                "Remove the parameter and move the value into the function, or keep or suppress the parameter when the flexibility is deliberate; static analysis does not prove that a caller outside the project does not exist.",
            ),
            suppress_line("// fallow-ignore-next-line constant-parameter"),
        ];
        Self {
            parameter,
            finding_id: None,
            actions,
            introduced: None,
            effective_severity: None,
        }
    }
}

/// A key that no visible caller reads from a returned object.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UnusedReturnKey {
    /// File of the function.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Local name of the function.
    pub function_name: String,
    /// Property name in the returned object.
    pub key_name: String,
    /// One-based line of the key.
    pub line: u32,
    /// Zero-based byte column of the key.
    pub col: u32,
}

impl UnusedReturnKey {
    /// Explain the finding for a reader of the source file.
    #[must_use]
    pub fn message(&self) -> String {
        format!(
            "No caller of '{}' reads the returned key '{}'.",
            self.function_name, self.key_name
        )
    }
}

/// A returned key needs manual review because its value can have side effects.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UnusedReturnKeyFinding {
    /// Source spelling for editor actions on escaped or numeric keys.
    #[serde(skip)]
    pub spelling: Option<Box<str>>,
    /// The key and its location.
    #[serde(flatten)]
    pub key: UnusedReturnKey,
    /// Stable identity of the file, function and key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Manual review and line suppression.
    pub actions: Vec<FindingAction>,
    /// Audit evidence for a new finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Severity after file overrides.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_effective_severity"
    )]
    pub effective_severity: Option<EffectiveSeverity>,
}

impl UnusedReturnKeyFinding {
    /// Offer manual review and suppression at the key.
    #[must_use]
    pub fn with_actions(key: UnusedReturnKey) -> Self {
        Self {
            spelling: None,
            key,
            finding_id: None,
            actions: vec![
                manual_framework_fix(
                    FixActionType::ReviewUnusedReturnKey,
                    "Review the returned key",
                    "Check the value for side effects before you remove the key.",
                ),
                suppress_line("// fallow-ignore-next-line unused-return-key"),
            ],
            introduced: None,
            effective_severity: None,
        }
    }
}

/// One object literal property that passes an unread key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ArgumentField {
    /// Caller source path.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// 1-based line of the property.
    pub line: u32,
    /// 0-based byte column of the property.
    pub col: u32,
}

/// A key that callers set in an object argument and that the function never
/// reads.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UnusedArgumentKey {
    /// File of the function.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// Local name of the function.
    pub function_name: String,
    /// Name of the object parameter. Absent when the function destructures
    /// the parameter in its parameter list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_name: Option<String>,
    /// 0-based index of the parameter. A TypeScript `this` parameter does not
    /// count.
    pub parameter_index: u32,
    /// Property name in the object argument.
    pub key_name: String,
    /// 1-based line of the property in the parameter type, or of the
    /// parameter when it has no type.
    pub line: u32,
    /// 0-based byte column of that position.
    pub col: u32,
    /// The count of calls that fallow read for this parameter.
    pub call_site_count: u32,
    /// The count of calls that pass the key.
    pub argument_field_count: u32,
    /// The first properties that pass the key, in path and source order, at
    /// most 20.
    pub argument_fields: Vec<ArgumentField>,
}

impl UnusedArgumentKey {
    /// Explain the finding for a reader of the source file.
    #[must_use]
    pub fn message(&self) -> String {
        let parameter = self.parameter_name.as_ref().map_or_else(
            || format!("parameter {}", self.parameter_index.saturating_add(1)),
            |name| format!("parameter '{name}'"),
        );
        format!(
            "'{}' never reads the key '{}' of {parameter}, which {} of {} calls pass.",
            self.function_name, self.key_name, self.argument_field_count, self.call_site_count
        )
    }

    /// The key as the function would read it: `describe(input.source)`, or
    /// `describe({ source })` for a destructured parameter.
    #[must_use]
    pub fn label(&self) -> String {
        match &self.parameter_name {
            Some(name) => format!("{}({name}.{})", self.function_name, self.key_name),
            None => format!("{}({{ {} }})", self.function_name, self.key_name),
        }
    }
}

/// An unread argument key needs manual review because each value can have side
/// effects.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UnusedArgumentKeyFinding {
    /// The key, its location and the calls that pass it.
    #[serde(flatten)]
    pub key: UnusedArgumentKey,
    /// Stable identity of the file, function, parameter and key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding_id: Option<String>,
    /// Manual review and line suppression.
    pub actions: Vec<FindingAction>,
    /// Audit evidence for a new finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<AuditIntroduced>,
    /// Severity after file overrides.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_effective_severity"
    )]
    pub effective_severity: Option<EffectiveSeverity>,
}

impl UnusedArgumentKeyFinding {
    /// Offer manual review and suppression at the reported position.
    #[must_use]
    pub fn with_actions(key: UnusedArgumentKey) -> Self {
        Self {
            key,
            finding_id: None,
            actions: vec![
                manual_framework_fix(
                    FixActionType::ReviewUnusedArgumentKey,
                    "Review the argument key",
                    "Check each value for side effects. Then remove the key from the parameter type and from each call.",
                ),
                suppress_line("// fallow-ignore-next-line unused-argument-key"),
            ],
            introduced: None,
            effective_severity: None,
        }
    }
}

/// The candidates of the `constant-parameter` rule that need type evidence.
/// The static gate selects them; the type-aware pass checks them. Not part of
/// any output.
#[derive(Debug, Clone, Default)]
pub struct ConstantParameterCandidates {
    /// Parameters with a default where each call passes an argument, and at
    /// least one argument is not a literal.
    pub defaults: Vec<UnusedDefaultCandidate>,
    /// Exported classes whose module passes the closed-world gate.
    pub classes: Vec<MethodClassCandidate>,
    /// Each module of the project. The type-aware pass reads them to find a
    /// reference to a method name outside the program of the class.
    pub files: Vec<PathBuf>,
}

impl ConstantParameterCandidates {
    /// `true` when no candidate needs type evidence.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.defaults.is_empty() && self.classes.is_empty()
    }

    /// Add the candidates of another part of the same run.
    pub fn extend(&mut self, other: Self) {
        if other.files.is_empty() && other.is_empty() {
            return;
        }
        self.defaults.extend(other.defaults);
        self.classes.extend(other.classes);
        let mut seen: rustc_hash::FxHashSet<PathBuf> = self.files.iter().cloned().collect();
        for file in other.files {
            if seen.insert(file.clone()) {
                self.files.push(file);
            }
        }
    }
}

/// A parameter whose default never applies when no argument of
/// `arguments` can be `undefined`.
#[derive(Debug, Clone)]
pub struct UnusedDefaultCandidate {
    /// The finding to report when the evidence holds, with the reason
    /// `unused-default`.
    pub finding: ConstantParameter,
    /// The arguments that are not literals.
    pub arguments: Vec<CandidateArgument>,
}

/// One argument of one call.
#[derive(Debug, Clone)]
pub struct CandidateArgument {
    /// The file of the call.
    pub path: PathBuf,
    /// Start byte of the call expression.
    pub call_start: u32,
    /// 0-based index of the argument.
    pub index: u32,
}

/// An exported class whose methods the type-aware pass reads.
#[derive(Debug, Clone)]
pub struct MethodClassCandidate {
    /// The file that declares the class.
    pub path: PathBuf,
    /// The local name of the class in its module.
    pub class_name: String,
    /// The names of the methods without a decorator.
    pub methods: Vec<String>,
    /// The 1-based lines of the file where a `constant-parameter`
    /// suppression applies.
    pub suppressed_lines: Vec<u32>,
}

/// Sort findings by path, line, column and reason, so two findings of one
/// parameter keep one order.
pub fn sort_constant_parameters(findings: &mut [ConstantParameterFinding]) {
    crate::sort_rows(findings, |a, b| {
        a.parameter
            .path
            .cmp(&b.parameter.path)
            .then(a.parameter.line.cmp(&b.parameter.line))
            .then(a.parameter.col.cmp(&b.parameter.col))
            .then(a.parameter.reason.as_str().cmp(b.parameter.reason.as_str()))
    });
}

impl GatedFinding for ConstantParameterFinding {
    fn effective_severity(&self) -> Option<EffectiveSeverity> {
        self.effective_severity
    }

    fn set_effective_severity(&mut self, severity: Option<EffectiveSeverity>) {
        self.effective_severity = severity;
    }
}

impl GatedFinding for UnusedReturnKeyFinding {
    fn effective_severity(&self) -> Option<EffectiveSeverity> {
        self.effective_severity
    }

    fn set_effective_severity(&mut self, severity: Option<EffectiveSeverity>) {
        self.effective_severity = severity;
    }
}

impl GatedFinding for UnusedArgumentKeyFinding {
    fn effective_severity(&self) -> Option<EffectiveSeverity> {
        self.effective_severity
    }

    fn set_effective_severity(&mut self, severity: Option<EffectiveSeverity>) {
        self.effective_severity = severity;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truthiness_follows_javascript() {
        let truthiness =
            |value: LiteralValue| ConstantParameterValue::from_literal(&value).truthiness();
        assert_eq!(truthiness(LiteralValue::Boolean(true)), Some(true));
        assert_eq!(truthiness(LiteralValue::Boolean(false)), Some(false));
        assert_eq!(truthiness(LiteralValue::Null), Some(false));
        assert_eq!(truthiness(LiteralValue::Undefined), Some(false));
        for falsy in [0.0, -0.0, f64::NAN] {
            assert_eq!(
                truthiness(LiteralValue::Number(falsy.to_bits())),
                Some(false),
                "{falsy}"
            );
        }
        assert_eq!(
            truthiness(LiteralValue::Number(1.5f64.to_bits())),
            Some(true)
        );
        assert_eq!(truthiness(LiteralValue::String("".into())), Some(false));
        assert_eq!(truthiness(LiteralValue::String("0".into())), Some(true));
        let binding = ConstantParameterValue {
            kind: ConstantParameterValueKind::Binding,
            text: "DEFAULT_LIMIT".to_owned(),
        };
        assert_eq!(binding.truthiness(), None);
    }

    #[test]
    fn number_text_follows_javascript() {
        let cases = [
            (1.0, "1"),
            (1.5, "1.5"),
            (-0.0, "-0"),
            (0.0, "0"),
            (-2.0, "-2"),
            (100.0, "100"),
            (0.1, "0.1"),
            (0.000_001, "0.000001"),
            (0.000_000_1, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (1e21, "1e+21"),
            (1.234_5e21, "1.2345e+21"),
            (123_456_789_012_345_680_000.0, "123456789012345680000"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
            (0.1 + 0.2, "0.30000000000000004"),
        ];
        for (value, text) in cases {
            assert_eq!(js_number_text(value), text, "{value:?}");
        }
    }

    #[test]
    fn literal_values_have_a_kind_and_a_text() {
        let cases = [
            (
                LiteralValue::Boolean(true),
                ConstantParameterValueKind::Boolean,
                "true",
            ),
            (LiteralValue::Null, ConstantParameterValueKind::Null, "null"),
            (
                LiteralValue::Undefined,
                ConstantParameterValueKind::Undefined,
                "undefined",
            ),
            (
                LiteralValue::Number(3.0f64.to_bits()),
                ConstantParameterValueKind::Number,
                "3",
            ),
            (
                LiteralValue::String("a \"b\"".into()),
                ConstantParameterValueKind::String,
                "a \"b\"",
            ),
        ];
        for (literal, kind, text) in cases {
            let value = ConstantParameterValue::from_literal(&literal);
            assert_eq!(value.kind, kind);
            assert_eq!(value.text, text);
        }
    }

    #[test]
    fn reason_tokens_match_the_wire() {
        for reason in [
            ConstantParameterReason::IdenticalArgument,
            ConstantParameterReason::NeverPassed,
            ConstantParameterReason::UnusedDefault,
        ] {
            let wire = serde_json::to_value(reason).expect("serialize");
            assert_eq!(wire, reason.as_str());
        }
    }
}
