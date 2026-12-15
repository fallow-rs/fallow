//! The run's verdicts, restated in the tool result an agent actually reads.
//!
//! Every CLI-backed tool spawns the CLI with `--format json --quiet`, which
//! removes the stderr line a gate prints, and `non_success_result` converts
//! exit 1 into a success so the findings still reach the caller. Both are
//! deliberate. The cost is that a gated run and an ungated one arrive
//! identically: the agent is handed a report and nothing that says the CLI
//! judged it and said no (#2676, #2682).
//!
//! The envelope has carried the facts since `gate_outcomes` shipped, so this
//! module adds no verdict of its own. It restates three things the envelope
//! already decided, as plain strings on the root `warnings` array:
//! `baseline_staleness`, every `gate_outcomes` entry that reported `fail` or
//! `warn`, and whether `workspace_diagnostics` degraded the analysis.
//!
//! # Why the `warnings` array and not a text line
//!
//! The result's single content block is the CLI's stdout, and
//! `captured_output_result` substitutes `"{}"` for an empty one precisely so
//! the block always parses. A prepended prose line would make
//! `JSON.parse(result.content[0].text)` throw for every CLI-backed tool. The
//! house pattern for adding a fact to that block is to parse, mutate and
//! re-serialize, which is what `super::ensure_top_level_warnings` already does.
//!
//! # Every route, not only the subprocess
//!
//! The three sources are envelope members, not process state, so the typed
//! `fallow-engine` route reads them too and is annotated at its one exit point.
//! Without that a tool would answer differently depending on whether a
//! parameter happened to force the CLI fallback, and an agent reading an empty
//! `warnings` array on the typed route would conclude the run was clean.
//!
//! # What is deliberately not done
//!
//! Nothing here moves an existing member, so a consumer already reading
//! `gate_outcomes`, `baseline_staleness` or `workspace_diagnostics` sees the
//! same values in the same places. A response with nothing to state is not
//! re-serialized at all and comes back byte for byte as the CLI wrote it.
//! And no result changes its `isError`: an exit-1 gate stays a success
//! carrying findings, and an exit 8 security gate stays an error, now carrying
//! a sentence that says which gate produced it.
//!
//! One accounting note: `max_output_bytes` bounds what the CLI wrote, not what
//! the tool returns, so an annotated body is the handful of bytes these
//! sentences cost larger than the cap that admitted it. Code Mode's two checks
//! measure different bodies for the same reason: the pre-read comparison
//! admits the raw file, while the host call is charged the annotated body,
//! because that is what the snippet reads. A call landing in the last few
//! hundred bytes of its budget can therefore be refused after the analysis
//! ran, which is the correct side to err on: the alternative is charging an
//! agent less than what enters its context.

use std::collections::{BTreeMap, BTreeSet};

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value};

/// Re-render one tool result with this run's verdicts appended to the
/// envelope's root `warnings` array.
///
/// Returns the result untouched when the body is not a JSON object, when the
/// run reported no verdict worth stating, or when `warnings` is present and is
/// not an array. `is_error` and every other member of the result are
/// preserved, because whether a run failed is decided by the exit code the
/// caller already translated, never by what a gate says here.
pub(super) fn annotate_gate_verdicts(mut result: CallToolResult) -> CallToolResult {
    let Some(ContentBlock::Text(text)) = result.content.first_mut() else {
        return result;
    };
    let Some(annotated) = annotate_envelope(&text.text) else {
        return result;
    };
    // Replace the text, not the block and not the vector: annotations, `_meta`
    // and any sibling block belong to whoever put them there.
    text.text = annotated;
    result
}

/// [`annotate_gate_verdicts`] for callers that hold the body as a string:
/// Code Mode normalizes its subprocess output before any result exists, and
/// must read the same warnings a direct tool call does.
///
/// `None` means "nothing to add", which the caller reads as "pass the original
/// bytes through" rather than as a failure.
pub(super) fn annotate_envelope(text: &str) -> Option<String> {
    // Parsing is the expensive part and most tools can never carry any of
    // these members, so rule those out on the raw bytes first: a key that is
    // absent from the text cannot be present in the parse.
    if !CARRIER_KEYS.iter().any(|key| text.contains(key)) {
        return None;
    }
    let mut value = serde_json::from_str::<Value>(text).ok()?;
    if !annotate_in_place(&mut value) {
        return None;
    }
    serde_json::to_string(&value).ok()
}

/// [`annotate_envelope`] for the typed route, which already holds the parsed
/// envelope and must not pay for a round trip through text to reach it.
///
/// This one copies, because the route owns the value it is rendering and can
/// only lend it out. The copy is paid only on a run that has something to say,
/// which is why the check comes first.
pub(super) fn annotate_value(value: &Value) -> Option<String> {
    let warnings = verdict_warnings(value.as_object()?);
    if warnings.is_empty() {
        return None;
    }
    let mut annotated = value.clone();
    append_warnings(annotated.as_object_mut()?, warnings)?;
    serde_json::to_string(&annotated).ok()
}

/// Append this run's verdicts to an owned envelope, reporting whether any were
/// added. The text route parses into a value it owns, so it mutates that
/// rather than copying it.
fn annotate_in_place(value: &mut Value) -> bool {
    let Some(root) = value.as_object() else {
        return false;
    };
    let warnings = verdict_warnings(root);
    if warnings.is_empty() {
        return false;
    }
    let Some(root) = value.as_object_mut() else {
        return false;
    };
    append_warnings(root, warnings).is_some()
}

/// Add the sentences to the root `warnings` array, creating it when absent.
///
/// `None` when `warnings` is present and is not an array, which leaves the
/// envelope untouched: nothing was inserted, because the entry only fills an
/// absent key.
fn append_warnings(root: &mut Map<String, Value>, warnings: Vec<String>) -> Option<()> {
    let existing = root
        .entry("warnings".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    existing
        .as_array_mut()?
        .extend(warnings.into_iter().map(Value::String));
    Some(())
}

/// The members that make an envelope worth parsing. Any absent from the raw
/// text means this module has nothing to say about that response.
const CARRIER_KEYS: &[&str] = &[
    "gate_outcomes",
    "misplaced_dependencies_hidden",
    "baseline_staleness",
    "workspace_diagnostics",
    "request_outcomes",
];

/// Every verdict this envelope states, in a fixed order so two identical runs
/// produce identical responses.
///
/// The baseline sites are the shared list, because the pull-request comment
/// advisory reads the same envelopes and a site only one surface knows about
/// is a baseline only one surface reports. `audit` resolves its baselines from
/// config as well as from parameters, which is why the sites are keyed on the
/// envelope rather than on what the caller passed.
fn verdict_warnings(root: &Map<String, Value>) -> Vec<String> {
    let noun = noun(root);
    let gate_runs = stale_baseline_gate_runs(root);
    let mut warnings: Vec<String> = fallow_types::envelope_sites::baseline_staleness_objects(root)
        .filter_map(|(staleness, analysis)| baseline_warning(staleness, analysis, noun, gate_runs))
        .collect();
    let baseline_reported = !warnings.is_empty();
    warnings.extend(gate_warnings(root, baseline_reported));
    warnings.extend(degraded_analysis_warning(root));
    warnings.extend(requested_rule_off_warning(root));
    if let Some(hidden) = root
        .get("misplaced_dependencies_hidden")
        .and_then(Value::as_u64)
        && hidden > 0
    {
        warnings.push(format!(
            "unused-deps excluded {hidden} misplaced dependency findings before baselines. Add misplaced-deps to issue_types to keep the v3 selection."
        ));
    }
    warnings.extend(inert_flag_warning(root));
    warnings.extend(no_client_roots_warning(root));
    warnings.extend(unapplied_request_warning(root));
    warnings.extend(empty_scope_request_warning(root));
    warnings
}

/// Where a run publishes the diagnostics that say it was degraded, in the
/// order they are looked for.
///
/// The single-analysis and combined envelopes carry them at the root; `audit`
/// carries the run notices at the root and the diagnostics of each walk
/// inside its sub-analysis sections. The degraded sentence reads every site
/// and counts a `(path, kind)` that an earlier site holds once, because a
/// combined envelope repeats a section diagnostic at the root and adding up
/// two views of the same walk would report every kind twice.
const DIAGNOSTIC_SITES: &[&[&str]] = &[
    &["workspace_diagnostics"],
    &["dead_code", "workspace_diagnostics"],
    &["duplication", "workspace_diagnostics"],
    &["complexity", "workspace_diagnostics"],
];

/// What this command calls the things a baseline entry describes, matching the
/// noun its own CLI advisory uses. Read from the envelope's `kind`, so a
/// multi-section run keeps the generic noun rather than borrowing one
/// section's; the entry names the analysis separately.
fn noun(root: &Map<String, Value>) -> &'static str {
    match root.get("kind").and_then(Value::as_str) {
        Some("dead-code" | "dead-code-grouped" | "architecture" | "architecture-grouped") => {
            "issue"
        }
        Some("duplication") => "clone group",
        _ => "finding",
    }
}

/// One sentence for a loaded baseline that matched less than it was saved
/// with, mirroring the CLI's two advisory messages and its gate message, for
/// one this run was too narrow to judge at all, or for a file that is not this
/// command's baseline.
///
/// A file written by another command is read from `unrecognised_format` rather
/// than from `baseline_entries == 0`, which is also what a baseline saved on a
/// project with nothing to record carries.
///
/// The remedy names the parameter rather than a path because the envelope
/// carries no baseline path, and because `audit` resolves its three baselines
/// from config, where there was never a parameter to echo back.
///
/// `gate_runs` decides whether the sentence carries the gate clause. The gate
/// rule is a fact about the baseline. What `--fail-on-stale-baseline` does with it
/// is a fact about the command. `fallow audit` rejects that flag, and its
/// `stale-baseline` entry stands down for every baseline it loads.
fn baseline_warning(
    staleness: &Value,
    analysis: Option<&str>,
    noun: &'static str,
    gate_runs: bool,
) -> Option<String> {
    let verdict = fallow_output::read_baseline_verdict(staleness);
    let advisory = verdict.warning.as_str();
    let gate_trips = verdict.gate_trips;
    let total = entries(verdict.baseline_entries);
    let stale = verdict.stale_entries;
    let subject = analysis.map_or_else(
        || "the loaded baseline".to_string(),
        |analysis| format!("the {analysis} baseline"),
    );
    if verdict.unrecognised_format {
        let mut message = verdict.saved_by.as_deref().map_or_else(
            || {
                format!(
                    "Baseline staleness: {subject} has no entries this command recognises. It \
                     may be a baseline saved by another command, or an empty file. Either way it \
                     suppresses nothing."
                )
            },
            |writer| {
                format!(
                    "Baseline staleness: `fallow {writer}` saved {subject}, so this command \
                     reads nothing from it and it suppresses nothing."
                )
            },
        );
        // The gate rule holds on such a file, so the clause belongs here too:
        // without it an agent reads a sentence about a harmless empty file while
        // the same run would fail a repository that armed the gate.
        if gate_trips && gate_runs {
            message.push_str(" --fail-on-stale-baseline fails a run in this state.");
        }
        return Some(message);
    }
    if advisory == "none" && !gate_trips {
        return unjudged_baseline_warning(&verdict, &subject, &total);
    }

    let tightenable = verdict.tightenable_entries;
    let mut message = match advisory {
        "zero-overlap" => format!(
            "Baseline staleness: {subject} has {total} but matched 0 current {noun}s. \
             Paths may have changed, or the baseline was saved on a different machine."
        ),
        "partial" => format!(
            "Baseline staleness: {stale} of {total} in {subject} matched no current {noun}, \
             so it protects less than what was saved."
        ),
        _ if stale == 0 && tightenable > 0 => format!(
            "Baseline staleness: {tightenable} of {total} in {subject} can be tightened to a \
             lower severity."
        ),
        _ if stale > 0 && tightenable > 0 => format!(
            "Baseline staleness: {stale} of {total} in {subject} matched no current {noun}, and \
             {tightenable} can be tightened to a lower severity."
        ),
        _ => format!(
            "Baseline staleness: {stale} of {total} in {subject} matched no current {noun}."
        ),
    };
    if gate_trips && gate_runs {
        message.push_str(" --fail-on-stale-baseline fails a run in this state.");
    }
    message.push_str(" Re-save it with the save_baseline parameter (CLI --save-baseline).");
    Some(message)
}

/// Whether the command that produced this envelope runs the stale-baseline gate
/// at all.
///
/// False when the envelope says the gate stood down for every baseline it
/// loaded, and for every audit envelope. `fallow audit` is change-scoped, the
/// gate is inert by design, and the flag is rejected. The typed `audit` route
/// writes no `gate_outcomes`, so the kind decides there. Another envelope
/// with no entry predates `gate_outcomes` or armed no gate, and there the
/// clause is correct.
fn stale_baseline_gate_runs(root: &Map<String, Value>) -> bool {
    if root.get("kind").and_then(Value::as_str) == Some("audit") {
        return false;
    }
    root.get("gate_outcomes")
        .and_then(Value::as_object)
        .and_then(|gates| gates.get("stale-baseline"))
        .and_then(|outcome| outcome.get("status"))
        .and_then(Value::as_str)
        != Some("skipped")
}

/// One sentence for a baseline this run could not judge at all, which neither
/// advisory covers.
///
/// Reached only with a non-empty baseline; a zero-entry one is reported by its
/// own sentence before this, because "nothing was judged" and "there was
/// nothing to judge" are different problems with different remedies.
///
/// A change-scoped run compares a whole-project baseline against a slice of
/// it, so the advisory and the gate both stand down by construction and a
/// rotting baseline stays silent for as long as every run is narrowed. The
/// parenthetical names `scope_reasons`; an envelope from a version that
/// predates that member drops the clause rather than guessing.
fn unjudged_baseline_warning(
    verdict: &fallow_output::BaselineVerdict,
    subject: &str,
    total: &str,
) -> Option<String> {
    if verdict.baseline_entries == 0 || !verdict.change_scoped {
        return None;
    }
    let reasons = verdict.scope_reasons.join(", ");
    let scope = if reasons.is_empty() {
        "only part of the project".to_string()
    } else {
        format!("only part of the project ({reasons})")
    };
    let package_map = if verdict
        .scope_reasons
        .iter()
        .any(|reason| reason == "package-baselines")
    {
        " Under a workspaces.changedSince map, set no_package_baselines to analyze every package."
    } else {
        ""
    };
    Some(format!(
        "Baseline staleness: {subject} has {total} and was not judged on this run, which \
         analyzed {scope}. Run the command over the whole project to judge it.{package_map}"
    ))
}

fn entries(count: u64) -> String {
    if count == 1 {
        return "1 entry".to_string();
    }
    format!("{count} entries")
}

/// One sentence per gate that reported `fail` or `warn`.
///
/// `pass` and `skipped` are left out on purpose: an agent acting on a result
/// needs what stood in its way, and a gate that concluded nothing is still
/// readable in `gate_outcomes` for a caller that wants the full inventory.
///
/// `stale-baseline` is left out too when a baseline entry already spoke and
/// the gate was not armed, which is every MCP run that loads a baseline: no
/// tool passes `--fail-on-stale-baseline`, so the gate entry would add a
/// second sentence saying the verdict changed nothing, next to one that
/// carries the counts and the remedy. An armed gate still reports, because
/// "this run exited non-zero for it" is not in the baseline sentence.
fn gate_warnings(root: &Map<String, Value>, baseline_reported: bool) -> Vec<String> {
    fallow_output::read_gate_verdicts(root.get("gate_outcomes"))
        .iter()
        .filter(|gate| !(baseline_reported && gate.name == "stale-baseline" && !gate.enforced))
        .filter_map(gate_warning)
        .collect()
}

fn gate_warning(gate: &fallow_output::GateVerdict) -> Option<String> {
    let status = gate.status.as_str();
    let verdict = match status {
        "fail" => "failed",
        "warn" => "reported warn",
        _ => return None,
    };
    // An enforced failure is the sentence an agent is most likely to misread,
    // because the result it arrives in reports success. Say why both are true.
    let enforcement = match (status, gate.enforced) {
        ("fail", true) => {
            "enforced, so the CLI exited non-zero for it, and this result still \
                           carries the full report"
        }
        (_, true) => "armed, though a warn does not fail the run",
        _ => "not enforced on this run, so it did not change the exit code",
    };
    let measurement = gate_measurement(gate);
    Some(format!(
        "Gate {} {verdict}{measurement}; {enforcement}.",
        gate.name
    ))
}

/// The numbers the gate compared, when it compared any.
///
/// `threshold_label` is carried alongside `threshold` rather than instead of
/// it: on `regression` the number is the allowance in issues while the label
/// is the tolerance as the user spelled it, and dropping either loses half the
/// verdict. The number text comes from `fallow_output`, so the CLI line shows
/// the same numbers.
fn gate_measurement(gate: &fallow_output::GateVerdict) -> String {
    let mut parts = Vec::new();
    if let Some(observed) = gate.observed_text() {
        parts.push(format!("observed {observed}"));
    }
    match (
        gate.threshold_number_text(),
        gate.threshold_label.as_deref(),
    ) {
        (Some(threshold), Some(label)) => {
            parts.push(format!("threshold {threshold} spelled \"{label}\""));
        }
        (Some(threshold), None) => parts.push(format!("threshold {threshold}")),
        (None, Some(label)) => parts.push(format!("threshold \"{label}\"")),
        (None, None) => {}
    }
    if parts.is_empty() {
        return String::new();
    }
    format!(" ({})", parts.join(", "))
}

/// One sentence for every degrading diagnostic together, never one per kind.
///
/// A degraded run can record more than a dozen kinds, and an agent that has to
/// read thirteen near-identical lines learns less than one that reads a list.
/// The classification stays in Rust: this reads `degrades_analysis` rather
/// than matching a kind allowlist that a later release would silently outgrow.
fn degraded_analysis_warning(root: &Map<String, Value>) -> Option<String> {
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut union: Vec<Value> = Vec::new();
    for diagnostics in DIAGNOSTIC_SITES
        .iter()
        .filter_map(|path| fallow_types::envelope_sites::lookup(root, path)?.as_array())
    {
        union.extend(
            diagnostics
                .iter()
                .filter(|diagnostic| !seen.contains(&diagnostic_key(diagnostic)))
                .cloned(),
        );
        seen.extend(diagnostics.iter().map(diagnostic_key));
    }
    let counts = degrading_kinds(&union);
    if counts.is_empty() {
        return None;
    }
    let kinds = counts
        .iter()
        .map(|(kind, count)| format!("{kind} ({count})"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "Analysis was degraded: {kinds}. Findings may be incomplete; read \
         workspace_diagnostics for what each kind changes."
    ))
}

/// One sentence for every requested check whose rule is off, never one per
/// rule. An agent that reads a zero count and an empty `warnings` array
/// concludes that the check passed, but the check did not run. The kind is not
/// `degrades_analysis`, so the degraded sentence does not cover it.
fn requested_rule_off_warning(root: &Map<String, Value>) -> Option<String> {
    let rules = DIAGNOSTIC_SITES
        .iter()
        .filter_map(|path| fallow_types::envelope_sites::lookup(root, path)?.as_array())
        .map(|diagnostics| {
            diagnostics
                .iter()
                .filter(|diagnostic| {
                    diagnostic.get("kind").and_then(Value::as_str) == Some("requested-rule-off")
                })
                .filter_map(|diagnostic| {
                    let rule = diagnostic.get("rule")?.as_str()?;
                    let flag = diagnostic.get("flag")?.as_str()?;
                    Some(format!("{rule} ({flag})"))
                })
                .collect::<Vec<_>>()
        })
        .find(|rules| !rules.is_empty())?;
    Some(format!(
        "Requested checks did not run because their rules are off in config: {}. A zero count \
         for these rules measures nothing.",
        rules.join(", ")
    ))
}

/// One sentence for every flag that had no effect on the run, never one per
/// flag. The kind is not `degrades_analysis`, so the degraded sentence does
/// not cover it.
fn inert_flag_warning(root: &Map<String, Value>) -> Option<String> {
    let mut flags: Vec<String> = DIAGNOSTIC_SITES
        .iter()
        .filter_map(|path| fallow_types::envelope_sites::lookup(root, path)?.as_array())
        .flatten()
        .filter(|diagnostic| diagnostic.get("kind").and_then(Value::as_str) == Some("inert-flag"))
        .filter_map(|diagnostic| {
            let flag = diagnostic.get("flag")?.as_str()?;
            let analysis = diagnostic.get("analysis")?.as_str()?;
            Some(format!("{flag} ({analysis})"))
        })
        .collect();
    flags.sort();
    flags.dedup();
    (!flags.is_empty()).then(|| {
        format!(
            "Flags had no effect on this run: {}. Read workspace_diagnostics for the reason of \
             each.",
            flags.join(", ")
        )
    })
}

/// One sentence when `client-server-leak` was active but had no `"use client"`
/// file to start from. An agent that reads zero leak findings and an empty
/// `warnings` array concludes that no secret reaches client code, but the rule
/// checked nothing. The kind is not `degrades_analysis`, so the degraded
/// sentence does not cover it.
fn no_client_roots_warning(root: &Map<String, Value>) -> Option<String> {
    DIAGNOSTIC_SITES
        .iter()
        .filter_map(|path| fallow_types::envelope_sites::lookup(root, path)?.as_array())
        .flatten()
        .any(|diagnostic| {
            diagnostic.get("kind").and_then(Value::as_str)
                == Some("client-server-leak-no-client-roots")
        })
        .then(|| {
            "client-server-leak checked nothing: no file has a top-level \"use client\" \
             directive and no framework plugin supplies a client root, so a zero leak count does \
             not mean that no secret reaches client code."
                .to_owned()
        })
}

/// One sentence for every request the run could not apply, never one per
/// request.
///
/// Reads the envelope's own `request_outcomes`, so a request added in a later
/// release reports here without a change. Honoured requests are deliberately
/// silent: an agent acting on a result needs what stood in its way, and
/// "the filter applied" is readable in `request_outcomes` for a caller that
/// wants the full inventory.
///
/// This one matters more on the MCP route than anywhere else. Every CLI-backed
/// tool spawns the CLI with `--quiet`, which removes the stderr line that used
/// to be the ONLY trace of a stand-down, and the agent is then handed a
/// whole-project report in answer to a question about a change.
///
/// Grouped by the entry's `affects`, never by its name. The object also carries
/// requests that write a file beside the report, whose failure leaves the
/// report's scope untouched, and one sentence for both classes tells the agent
/// that an unwritten file widened the analysis. A class this build does not
/// recognise is reported without either claim rather than assumed to narrow.
fn unapplied_request_warning(root: &Map<String, Value>) -> Option<String> {
    let mut widened: Vec<String> = Vec::new();
    let mut withheld: Vec<String> = Vec::new();
    let mut unclassified: Vec<String> = Vec::new();
    for request in fallow_output::read_request_verdicts(root.get("request_outcomes")) {
        if request.applied() {
            continue;
        }
        let described = match request.reason.as_deref() {
            Some(reason) => format!("{} ({reason})", request.name),
            None => request.name.clone(),
        };
        if request.affects_scope() {
            widened.push(described);
        } else if request.withholds_artifact() {
            withheld.push(described);
        } else {
            unclassified.push(described);
        }
    }
    let mut sentences: Vec<String> = Vec::new();
    if !widened.is_empty() {
        sentences.push(format!(
            "Requests not applied: {}. The report below is complete and WIDER than what was \
             asked for; read request_outcomes for the remedy on each.",
            widened.join(", ")
        ));
    }
    if !withheld.is_empty() {
        sentences.push(format!(
            "Output not written: {}. The report below is unaffected, but anything reading \
             that file has nothing to read; read request_outcomes for the remedy on each.",
            withheld.join(", ")
        ));
    }
    if !unclassified.is_empty() {
        sentences.push(format!(
            "Requests not applied: {}. Read request_outcomes for what each one means.",
            unclassified.join(", ")
        ));
    }
    (!sentences.is_empty()).then(|| sentences.join(" "))
}

/// One sentence for a narrowing request the run DID apply over a scope it
/// measured as empty.
///
/// The opposite shape of [`unapplied_request_warning`], and the one a clean
/// report cannot state for itself: every finding filters out of an empty scope,
/// so the agent is handed a report with nothing in it for a run that analyzed
/// nothing. Keyed on `scope_size == 0` beside `status == "applied"`, so an
/// envelope from a binary that publishes no such member says nothing here.
///
/// Restricted to `affects == "scope"`: a request that writes a file beside the
/// report never narrows what was analyzed, so a size it measured says nothing
/// about the findings.
///
/// Only a change scope (`changed-since`, `diff-filter`) gets the advice to
/// check the diff or the ref. A group selector that matched no group has
/// neither, the same rule as the CLI line.
fn empty_scope_request_warning(root: &Map<String, Value>) -> Option<String> {
    let requests = fallow_output::read_request_verdicts(root.get("request_outcomes"));
    let empty = fallow_output::EmptyScope::of(&requests)?;
    let advice = if empty.change_scope_only {
        "check the diff or ref the run was given"
    } else {
        "check the value each request was given"
    };
    Some(format!(
        "Requests applied over an empty scope: {}. No finding can survive a scope that \
         measured nothing, so this report is clean because nothing in it was analyzable, not \
         because the code is clean; {advice}.",
        empty.names.join(", ")
    ))
}

/// The `(path, kind)` of one diagnostic, the key that one walk records once.
fn diagnostic_key(diagnostic: &Value) -> (&str, &str) {
    let text = |field| diagnostic.get(field).and_then(Value::as_str).unwrap_or("");
    (text("path"), text("kind"))
}

fn degrading_kinds(diagnostics: &[Value]) -> BTreeMap<&str, usize> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for diagnostic in diagnostics {
        if diagnostic.get("degrades_analysis").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let kind = diagnostic
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        *counts.entry(kind).or_default() += 1;
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn architecture_envelope_counts_issues_like_dead_code() {
        for (kind, expected) in [
            ("dead-code", "issue"),
            ("architecture", "issue"),
            ("dead-code-grouped", "issue"),
            ("architecture-grouped", "issue"),
            ("duplication", "clone group"),
            ("health", "finding"),
        ] {
            let root = serde_json::json!({ "kind": kind });
            let root = root.as_object().expect("object");
            assert_eq!(noun(root), expected, "{kind}");
        }
    }

    fn warnings_of(envelope: &Value) -> Vec<String> {
        // `None` means the run had nothing to state, which is a verdict of its
        // own and must read as an empty list rather than as a broken envelope.
        let Some(annotated) = annotate_envelope(&envelope.to_string()) else {
            return Vec::new();
        };
        let value: Value = serde_json::from_str(&annotated).expect("annotated body parses");
        value["warnings"]
            .as_array()
            .expect("warnings is an array")
            .iter()
            .map(|entry| entry.as_str().expect("warning is a string").to_string())
            .collect()
    }

    #[test]
    fn a_leak_rule_without_client_roots_is_one_sentence() {
        let warnings = warnings_of(&serde_json::json!({
            "workspace_diagnostics": [
                { "kind": "boundaries-not-configured" },
                { "kind": "client-server-leak-no-client-roots" },
            ],
        }));
        assert_eq!(
            warnings,
            vec![
                "client-server-leak checked nothing: no file has a top-level \"use client\" \
                 directive and no framework plugin supplies a client root, so a zero leak count \
                 does not mean that no secret reaches client code."
                    .to_owned()
            ]
        );
    }

    #[test]
    fn a_requested_rule_that_is_off_is_one_sentence() {
        let entry = |rule: &str, flag: &str| serde_json::json!({ "kind": "requested-rule-off", "rule": rule, "flag": flag });
        let entries = serde_json::json!([
            { "kind": "boundaries-not-configured" },
            entry("unused-dependencies", "--unused-deps"),
            entry("unused-dev-dependencies", "--unused-deps"),
        ]);
        let expected = vec![
            "Requested checks did not run because their rules are off in config: \
             unused-dependencies (--unused-deps), unused-dev-dependencies (--unused-deps). A \
             zero count for these rules measures nothing."
                .to_owned(),
        ];
        assert_eq!(
            warnings_of(&serde_json::json!({ "workspace_diagnostics": entries })),
            expected
        );
        assert_eq!(
            warnings_of(&serde_json::json!({ "dead_code": { "workspace_diagnostics": entries } })),
            expected,
            "the audit envelope keeps the entries under dead_code"
        );
    }

    fn staleness(advisory: &str, entries: u64, matched: u64, gate_trips: bool) -> Value {
        serde_json::json!({
            "baseline_entries": entries,
            "matched_entries": matched,
            "stale_entries": entries - matched,
            "current_findings": 2,
            "change_scoped": false,
            "stale": advisory != "none",
            "warning": advisory,
            "gate_trips": gate_trips,
            "moved_entries": 0,
        })
    }

    /// A narrowed run compares a whole-project baseline against a slice of it,
    /// so the advisory and the gate both stand down by construction. Without a
    /// third sentence such a baseline rots without a word for as long as every
    /// run is narrowed, which is every merge-request pipeline.
    #[test]
    fn a_baseline_no_run_could_judge_is_still_reported() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "baseline_staleness": {
                "baseline_entries": 8,
                "matched_entries": 0,
                "stale_entries": 8,
                "current_findings": 0,
                "change_scoped": true,
                "stale": false,
                "warning": "none",
                "gate_trips": false,
                "moved_entries": 0,
                "scope_reasons": ["changed-since", "production"],
            },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0],
            "Baseline staleness: the loaded baseline has 8 entries and was not judged on this \
             run, which analyzed only part of the project (changed-since, production). Run the \
             command over the whole project to judge it."
        );
    }

    /// An envelope from a version that predates `scope_reasons` still gets the
    /// sentence, minus the clause it cannot fill.
    #[test]
    fn an_unjudged_baseline_without_scope_reasons_drops_the_clause() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "duplication",
            "baseline_staleness": {
                "baseline_entries": 3,
                "matched_entries": 0,
                "stale_entries": 3,
                "current_findings": 0,
                "change_scoped": true,
                "stale": false,
                "warning": "none",
                "gate_trips": false,
                "moved_entries": 0,
            },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("analyzed only part of the project. Run the command"),
            "{warnings:?}"
        );
    }

    #[test]
    fn an_empty_baseline_on_a_narrowed_run_says_nothing_about_staleness() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "baseline_staleness": {
                "baseline_entries": 0,
                "matched_entries": 0,
                "stale_entries": 0,
                "current_findings": 0,
                "change_scoped": true,
                "stale": false,
                "warning": "none",
                "gate_trips": false,
                "moved_entries": 0,
                "scope_reasons": ["production"],
            },
        }));

        assert!(
            warnings
                .iter()
                .all(|warning| !warning.contains("was not judged")),
            "{warnings:?}"
        );
    }

    /// `saved_by` names the writer, and a value that is not a kebab-case token
    /// falls back to the hedged sentence.
    #[test]
    fn a_foreign_baseline_names_the_command_that_saved_it() {
        let mut unrecognised = staleness("none", 0, 0, true);
        unrecognised["unrecognised_format"] = serde_json::json!(true);
        unrecognised["saved_by"] = serde_json::json!("health");
        let warnings = warnings_of(&serde_json::json!({
            "kind": "duplication",
            "baseline_staleness": unrecognised,
        }));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0],
            "Baseline staleness: `fallow health` saved the loaded baseline, so this command reads \
             nothing from it and it suppresses nothing. --fail-on-stale-baseline fails a run in \
             this state."
        );

        let mut odd = staleness("none", 0, 0, false);
        odd["unrecognised_format"] = serde_json::json!(true);
        odd["saved_by"] = serde_json::json!("Not A Token");
        let warnings = warnings_of(&serde_json::json!({
            "kind": "duplication",
            "baseline_staleness": odd,
        }));
        assert!(
            warnings[0].contains("It may be a baseline saved by another command"),
            "{warnings:?}"
        );
    }

    /// A baseline written by another command earns every green verdict below
    /// honestly and would otherwise say nothing, so an agent handed the report
    /// cannot tell a working baseline from one saved by another command.
    #[test]
    fn a_baseline_with_no_recognised_entries_is_reported() {
        let mut unrecognised = staleness("none", 0, 0, false);
        unrecognised["unrecognised_format"] = serde_json::json!(true);
        let warnings = warnings_of(&serde_json::json!({
            "kind": "duplication",
            "baseline_staleness": unrecognised,
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0],
            "Baseline staleness: the loaded baseline has no entries this command recognises. It \
             may be a baseline saved by another command, or an empty file. Either way it \
             suppresses nothing."
        );
    }

    /// The gate rule holds on such a file, so the sentence carries the clause the
    /// count sentences carry. Without it an agent reads about a harmless empty
    /// file while the same run fails a repository that armed the gate.
    #[test]
    fn a_baseline_with_no_recognised_entries_says_the_gate_fails_on_it() {
        let mut unrecognised = staleness("none", 0, 0, true);
        unrecognised["unrecognised_format"] = serde_json::json!(true);
        let warnings = warnings_of(&serde_json::json!({
            "kind": "duplication",
            "baseline_staleness": unrecognised,
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].ends_with(" --fail-on-stale-baseline fails a run in this state."),
            "{warnings:?}"
        );
    }

    /// `fallow audit` reports the gate rule on a file it cannot read as the
    /// section's own. The same envelope reports the gate as stood down for every
    /// baseline, because every audit is change-scoped and the flag is rejected.
    /// The clause would name a flag that run never accepts.
    #[test]
    fn an_audit_baseline_says_nothing_about_a_gate_that_never_runs() {
        let mut unrecognised = staleness("none", 0, 0, true);
        unrecognised["unrecognised_format"] = serde_json::json!(true);
        unrecognised["change_scoped"] = serde_json::json!(true);
        let warnings = warnings_of(&serde_json::json!({
            "kind": "audit",
            "verdict": "pass",
            "complexity": { "summary": { "baseline_staleness": unrecognised } },
            "gate_outcomes": {
                "stale-baseline": { "status": "skipped", "enforced": false },
                "audit-verdict": { "status": "pass", "enforced": true },
            },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("no entries this command recognises"),
            "{warnings:?}"
        );
        assert!(
            !warnings[0].contains("--fail-on-stale-baseline"),
            "audit never runs that gate: {warnings:?}"
        );
    }

    /// The typed `audit` route writes no `gate_outcomes`. Its envelope still
    /// comes from an audit, so the clause stays out.
    #[test]
    fn a_typed_audit_without_gate_outcomes_says_nothing_about_the_gate() {
        let mut unrecognised = staleness("none", 0, 0, true);
        unrecognised["unrecognised_format"] = serde_json::json!(true);
        unrecognised["change_scoped"] = serde_json::json!(true);
        let warnings = warnings_of(&serde_json::json!({
            "kind": "audit",
            "verdict": "pass",
            "dead_code": { "baseline_staleness": unrecognised },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            !warnings[0].contains("--fail-on-stale-baseline"),
            "audit never runs that gate: {warnings:?}"
        );
    }

    /// A command that does run the gate keeps the clause. The suppression above
    /// therefore reads the published verdict, not the recognition member.
    #[test]
    fn a_standalone_run_whose_gate_reports_a_verdict_keeps_the_clause() {
        let mut unrecognised = staleness("none", 0, 0, true);
        unrecognised["unrecognised_format"] = serde_json::json!(true);
        let warnings = warnings_of(&serde_json::json!({
            "kind": "duplication",
            "baseline_staleness": unrecognised,
            "gate_outcomes": {
                "stale-baseline": { "status": "fail", "enforced": false },
            },
        }));

        assert!(
            warnings[0].ends_with(" --fail-on-stale-baseline fails a run in this state."),
            "{warnings:?}"
        );
    }

    /// The same numbers with the member absent describe a baseline saved on a
    /// project that had nothing to record, which is not a mistake and must not
    /// be reported as one.
    #[test]
    fn an_empty_baseline_of_this_command_is_not_reported() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "duplication",
            "baseline_staleness": staleness("none", 0, 0, false),
        }));

        assert!(warnings.is_empty(), "{warnings:?}");
    }

    /// The unrecognised sentence wins over the unjudged one: "this is not a
    /// baseline of mine" and "nothing judged it" are different problems with
    /// different remedies, and re-running unscoped would not fix the first.
    #[test]
    fn a_zero_entry_baseline_on_a_narrowed_run_reports_the_empty_baseline() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "health",
            "summary": {
                "baseline_staleness": {
                    "baseline_entries": 0,
                    "matched_entries": 0,
                    "stale_entries": 0,
                    "current_findings": 0,
                    "change_scoped": true,
                    "stale": false,
                    "warning": "none",
                    "gate_trips": false,
                    "moved_entries": 0,
                    "unrecognised_format": true,
                    "scope_reasons": ["production"],
                },
            },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("no entries this command recognises"),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_baseline_that_matched_nothing_names_the_advisory_and_the_remedy() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "baseline_staleness": staleness("zero-overlap", 2, 0, true),
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("has 2 entries but matched 0 current issues"));
        assert!(warnings[0].contains("--fail-on-stale-baseline fails a run in this state"));
        assert!(warnings[0].contains("save_baseline"));
    }

    #[test]
    fn a_one_entry_baseline_is_not_reported_as_entries() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "baseline_staleness": staleness("zero-overlap", 1, 0, true),
        }));

        assert!(warnings[0].contains("has 1 entry but"), "{warnings:?}");
    }

    #[test]
    fn a_partially_stale_baseline_reports_the_fraction_that_went_unmatched() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "baseline_staleness": staleness("partial", 8, 6, true),
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("2 of 8 entries in the loaded baseline matched no current issue"),
            "{warnings:?}"
        );
        assert!(warnings[0].contains("protects less than what was saved"));
    }

    /// The gate is stricter than the advisory: a rotted baseline on a cleaned
    /// project reports `warning: none` with `gate_trips: true`. That run is
    /// exactly what #2676 is about, so it must not stay silent.
    #[test]
    fn a_tripping_gate_with_no_advisory_still_produces_an_entry() {
        let warnings = warnings_of(&serde_json::json!({
            "baseline_staleness": staleness("none", 4, 1, true),
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0]
                .contains("3 of 4 entries in the loaded baseline matched no current finding"),
            "{warnings:?}"
        );
        assert!(warnings[0].contains("--fail-on-stale-baseline"));
    }

    /// No MCP tool passes `--fail-on-stale-baseline`, so the gate entry on a
    /// baselined run always reports an unarmed verdict the baseline sentence
    /// has already covered in more detail.
    #[test]
    fn an_unarmed_stale_baseline_gate_does_not_repeat_the_baseline_sentence() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "baseline_staleness": staleness("zero-overlap", 2, 0, true),
            "gate_outcomes": {
                "stale-baseline": { "status": "fail", "enforced": false },
            },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("Baseline staleness:"),
            "{warnings:?}"
        );
    }

    /// An armed one is kept: that it made the run exit non-zero is a fact the
    /// baseline sentence does not carry.
    #[test]
    fn an_armed_stale_baseline_gate_is_reported_beside_the_baseline_sentence() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "baseline_staleness": staleness("zero-overlap", 2, 0, true),
            "gate_outcomes": {
                "stale-baseline": { "status": "fail", "enforced": true },
            },
        }));

        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[1].starts_with("Gate stale-baseline failed"),
            "{warnings:?}"
        );
    }

    #[test]
    fn an_enforced_failing_gate_names_the_numbers_and_the_non_zero_exit() {
        let warnings = warnings_of(&serde_json::json!({
            "gate_outcomes": {
                "health-min-score": {
                    "status": "fail",
                    "enforced": true,
                    "observed": 86.7,
                    "threshold": 99.0,
                },
            },
        }));

        assert_eq!(
            warnings,
            vec![
                "Gate health-min-score failed (observed 86.7, threshold 99); enforced, so the CLI \
                 exited non-zero for it, and this result still carries the full report."
                    .to_string()
            ]
        );
    }

    #[test]
    fn an_unenforced_failing_gate_says_the_exit_code_did_not_move() {
        let warnings = warnings_of(&serde_json::json!({
            "gate_outcomes": {
                "duplication-threshold": { "status": "fail", "enforced": false },
            },
        }));

        assert_eq!(
            warnings,
            vec![
                "Gate duplication-threshold failed; not enforced on this run, so it did not \
                 change the exit code."
                    .to_string()
            ]
        );
    }

    /// A measured percentage reaches the envelope at full `f64` precision.
    /// The sentence carries the two digits that decide the verdict, and the
    /// envelope keeps the rest.
    #[test]
    fn a_measured_percentage_is_rounded_for_the_sentence() {
        let warnings = warnings_of(&serde_json::json!({
            "gate_outcomes": {
                "duplication-threshold": {
                    "status": "fail",
                    "enforced": true,
                    "observed": 97.826_086_956_521_72,
                    "threshold": 0.1,
                },
            },
        }));

        assert!(
            warnings[0].contains("observed 97.83, threshold 0.1"),
            "{warnings:?}"
        );
    }

    /// The mutation score shows one decimal, rounded down, the same as the CLI
    /// line: a score just below the minimum never shows as equal to it.
    #[test]
    fn the_mutation_score_is_rounded_down_to_one_decimal() {
        let warnings = warnings_of(&serde_json::json!({
            "gate_outcomes": {
                "mutation-min-score": {
                    "status": "fail",
                    "enforced": true,
                    "observed": 79.98,
                    "threshold": 80.0,
                },
            },
        }));

        assert!(
            warnings[0].contains("observed 79.9, threshold 80"),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_failing_gate_just_over_its_threshold_never_reads_as_equal_to_it() {
        let warnings = warnings_of(&serde_json::json!({
            "gate_outcomes": {
                "duplication-threshold": {
                    "status": "fail",
                    "enforced": true,
                    "observed": 5.004,
                    "threshold": 5.0,
                },
            },
        }));

        assert!(
            warnings[0].contains("observed 5.004, threshold 5"),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_warn_tier_gate_reports_its_tier_and_its_spelled_threshold() {
        let warnings = warnings_of(&serde_json::json!({
            "gate_outcomes": {
                "regression": {
                    "status": "warn",
                    "enforced": true,
                    "observed": 3.0,
                    "threshold": 2.0,
                    "threshold_label": "50%",
                },
            },
        }));

        assert_eq!(
            warnings,
            vec![
                "Gate regression reported warn (observed 3, threshold 2 spelled \"50%\"); armed, \
                 though a warn does not fail the run."
                    .to_string()
            ]
        );
    }

    #[test]
    fn passing_and_skipped_gates_say_nothing() {
        assert!(
            annotate_envelope(
                &serde_json::json!({
                    "gate_outcomes": {
                        "health-findings": { "status": "skipped", "enforced": false },
                        "stale-baseline": { "status": "pass", "enforced": true },
                    },
                })
                .to_string()
            )
            .is_none()
        );
    }

    #[test]
    fn degrading_diagnostics_aggregate_into_one_entry_with_counts() {
        let warnings = warnings_of(&serde_json::json!({
            "workspace_diagnostics": [
                { "kind": "node-modules-missing", "degrades_analysis": true },
                { "kind": "no-source-files-analyzed", "degrades_analysis": true },
                { "kind": "node-modules-missing", "degrades_analysis": true },
                { "kind": "boundaries-not-configured" },
            ],
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("no-source-files-analyzed (1), node-modules-missing (2)"),
            "{warnings:?}"
        );
        assert!(
            !warnings[0].contains("boundaries-not-configured"),
            "an advisory diagnostic is not a degraded run: {warnings:?}"
        );
    }

    /// A run notice sits at the root of an audit envelope, and the
    /// diagnostics of the walk sit in its sections. The sentence names both.
    #[test]
    fn degraded_warning_counts_root_and_section_kinds() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "audit",
            "workspace_diagnostics": [
                {
                    "kind": "env-value-ignored",
                    "path": ".",
                    "name": "FALLOW_PRODUCTION",
                    "degrades_analysis": true,
                },
            ],
            "dead_code": {
                "workspace_diagnostics": [
                    { "kind": "node-modules-missing", "path": "node_modules", "degrades_analysis": true },
                ],
            },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("env-value-ignored (1), node-modules-missing (1)"),
            "{warnings:?}"
        );
    }

    #[test]
    fn an_inert_flag_is_one_warning_and_not_a_degraded_run() {
        let entry = serde_json::json!({
            "kind": "inert-flag",
            "path": ".",
            "flag": "--duplication-baseline",
            "analysis": "duplication",
            "reason": "off-by-config",
            "key": "duplication.enabled",
        });
        let warnings = warnings_of(&serde_json::json!({
            "workspace_diagnostics": [entry],
            "dead_code": { "workspace_diagnostics": [entry] },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("--duplication-baseline (duplication)"),
            "{warnings:?}"
        );
    }

    /// The combined envelope repeats a section diagnostic at the root. One
    /// walk counts once.
    #[test]
    fn degraded_warning_counts_one_walk_once() {
        let entry = serde_json::json!({
            "kind": "node-modules-missing",
            "path": "node_modules",
            "degrades_analysis": true,
        });
        let warnings = warnings_of(&serde_json::json!({
            "workspace_diagnostics": [entry],
            "dead_code": { "workspace_diagnostics": [entry] },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("node-modules-missing (1)"),
            "{warnings:?}"
        );
    }

    /// The combined envelope carries one baseline per section, so the entry has
    /// to name which analysis rotted.
    #[test]
    fn a_combined_envelope_names_the_analysis_each_baseline_belongs_to() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "combined",
            "check": { "baseline_staleness": staleness("zero-overlap", 2, 0, true) },
            "health": { "summary": { "baseline_staleness": staleness("partial", 4, 3, true) } },
        }));

        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[0].contains("the dead-code baseline"),
            "{warnings:?}"
        );
        assert!(warnings[1].contains("the health baseline"), "{warnings:?}");
    }

    /// The shape below is the one `fallow audit --base <ref> --format json
    /// --quiet --health-baseline <file>` emits, measured against the binary:
    /// the diagnostics sit under `dead_code` and the only staleness object
    /// audit publishes sits under `complexity.summary`, with
    /// `change_scoped: true` because every audit is change-scoped. So a real
    /// audit reports its degraded run, and also reports the baseline no audit
    /// can judge. A change-scoped run cannot judge a whole-project baseline.
    /// Silence there is wrong: a baseline every run stands down on rots
    /// without a word, so it gets the unjudged sentence.
    #[test]
    fn an_audit_envelope_reports_its_degraded_run_and_its_unjudged_baseline() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "audit",
            "verdict": "pass",
            "dead_code": {
                "workspace_diagnostics": [
                    { "kind": "node-modules-missing", "degrades_analysis": true },
                ],
            },
            "complexity": {
                "summary": {
                    "baseline_staleness": {
                        "baseline_entries": 1,
                        "matched_entries": 1,
                        "stale_entries": 0,
                        "current_findings": 1,
                        "change_scoped": true,
                        "stale": false,
                        "warning": "none",
                        "gate_trips": false,
                        "moved_entries": 0,
                    },
                },
            },
        }));

        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[0].contains("the complexity baseline has 1 entry and was not judged"),
            "{warnings:?}"
        );
        assert!(
            warnings[1].contains("node-modules-missing (1)"),
            "{warnings:?}"
        );
    }

    /// Should a whole-project audit ever publish that object, the sentence has
    /// to name the section an agent can go and read, which is `complexity`.
    #[test]
    fn the_audit_complexity_baseline_is_named_by_its_section() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "audit",
            "complexity": {
                "summary": { "baseline_staleness": staleness("zero-overlap", 5, 0, true) },
            },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("the complexity baseline"),
            "{warnings:?}"
        );
    }

    /// Two sections reporting the same walk must not be added together.
    #[test]
    fn sectioned_diagnostics_are_read_once_rather_than_summed() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "audit",
            "dead_code": {
                "workspace_diagnostics": [
                    { "kind": "node-modules-missing", "degrades_analysis": true },
                ],
            },
            "duplication": {
                "workspace_diagnostics": [
                    { "kind": "node-modules-missing", "degrades_analysis": true },
                ],
            },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("node-modules-missing (1)"),
            "{warnings:?}"
        );
    }

    #[test]
    fn an_envelope_with_no_verdict_is_passed_through_unchanged() {
        let clean = serde_json::json!({
            "schema_version": 1,
            "total_issues": 0,
            "workspace_diagnostics": [{ "kind": "boundaries-not-configured" }],
        })
        .to_string();

        assert!(annotate_envelope(&clean).is_none());
    }

    /// An agent may be pointed at a pinned older binary whose envelope predates
    /// `gate_outcomes` and `degrades_analysis`. That is not an error, and it
    /// must not produce a fabricated verdict either.
    #[test]
    fn a_pre_gate_outcomes_envelope_produces_nothing() {
        let older = serde_json::json!({
            "schema_version": 1,
            "total_issues": 4,
            "regression": { "exceeded": true },
            "workspace_diagnostics": [{ "kind": "node-modules-missing" }],
        })
        .to_string();

        assert!(annotate_envelope(&older).is_none());
    }

    /// A body carrying none of the three members must not be parsed at all,
    /// which is what keeps the annotation off the tools that can never report
    /// a verdict.
    #[test]
    fn a_body_without_any_carrier_key_is_rejected_before_parsing() {
        let unrelated = serde_json::json!({ "file_count": 12, "entry_points": [] }).to_string();

        assert!(annotate_envelope(&unrelated).is_none());
    }

    #[test]
    fn an_existing_warnings_array_is_appended_to_rather_than_replaced() {
        let annotated = annotate_envelope(
            &serde_json::json!({
                "warnings": ["Package manager was not detected."],
                "gate_outcomes": { "security": { "status": "fail", "enforced": true } },
            })
            .to_string(),
        )
        .expect("envelope is annotated");
        let value: Value = serde_json::from_str(&annotated).expect("annotated body parses");

        let warnings = value["warnings"].as_array().expect("warnings is an array");
        assert_eq!(warnings.len(), 2, "{value}");
        assert_eq!(warnings[0], "Package manager was not detected.");
        assert!(
            warnings[1]
                .as_str()
                .is_some_and(|entry| entry.starts_with("Gate security failed")),
            "{value}"
        );
    }

    #[test]
    fn a_warnings_key_that_is_not_an_array_is_left_alone() {
        assert!(
            annotate_envelope(
                &serde_json::json!({
                    "warnings": "none",
                    "gate_outcomes": { "security": { "status": "fail", "enforced": true } },
                })
                .to_string()
            )
            .is_none()
        );
    }

    #[test]
    fn a_body_that_is_not_a_json_object_is_left_alone() {
        assert!(annotate_envelope("not json").is_none());
        assert!(annotate_envelope("[\"gate_outcomes\"]").is_none());
    }

    #[test]
    fn the_result_keeps_its_error_flag_and_gains_the_gate_sentence() {
        let body = serde_json::json!({
            "gate_outcomes": { "security": { "status": "fail", "enforced": true } },
        })
        .to_string();

        let result = annotate_gate_verdicts(CallToolResult::error(vec![ContentBlock::text(body)]));

        assert_eq!(result.is_error, Some(true));
        let ContentBlock::Text(text) = &result.content[0] else {
            panic!("expected a text block");
        };
        let value: Value = serde_json::from_str(&text.text).expect("annotated body parses");
        assert!(
            value["warnings"][0]
                .as_str()
                .is_some_and(|entry| entry.starts_with("Gate security failed")),
            "{value}"
        );
    }

    /// The typed route holds the envelope already parsed, and must reach the
    /// same sentences the subprocess route does.
    #[test]
    fn the_typed_route_reads_the_same_members_without_a_text_round_trip() {
        let envelope = serde_json::json!({
            "kind": "health",
            "summary": { "baseline_staleness": staleness("partial", 4, 3, true) },
        });

        let annotated = annotate_value(&envelope).expect("envelope is annotated");
        let value: Value = serde_json::from_str(&annotated).expect("annotated body parses");

        assert_eq!(
            value["warnings"].as_array().map(Vec::len),
            Some(1),
            "{value}"
        );
        assert!(
            value["summary"]["baseline_staleness"]["gate_trips"] == Value::Bool(true),
            "the envelope's own members must not move: {value}"
        );
    }

    /// Every CLI-backed tool spawns the CLI with `--quiet`, which removes the
    /// stderr line that is otherwise the only trace of a stand-down. Without
    /// this sentence an agent is handed a whole-project report in answer to a
    /// question about a change.
    #[test]
    fn a_request_the_run_could_not_apply_says_so_and_names_its_reason() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "request_outcomes": {
                "changed-since": {
                    "status": "not-applied",
                    "affects": "scope",
                    "requested": "origin/main",
                    "reason": "git-failed",
                    "message": "..."
                },
                "diff-filter": {
                    "status": "applied",
                    "affects": "scope",
                    "requested": "--diff-stdin"
                }
            },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("Requests not applied: changed-since (git-failed)."),
            "{warnings:?}"
        );
        assert!(warnings[0].contains("WIDER than what was"), "{warnings:?}");
        assert!(
            !warnings[0].contains("diff-filter"),
            "an honoured request needs no sentence: {warnings:?}"
        );
    }

    /// A run that applied everything it was asked adds nothing, so the object
    /// appearing on every scoped CI run cannot make every response noisy. A
    /// measured non-empty scope and an unmeasured one are both silent.
    #[test]
    fn a_run_that_applied_everything_it_was_asked_adds_no_warning() {
        let envelope = serde_json::json!({
            "kind": "dead-code",
            "request_outcomes": {
                "changed-since": {
                    "status": "applied",
                    "affects": "scope",
                    "requested": "origin/main"
                },
                "diff-filter": {
                    "status": "applied",
                    "affects": "scope",
                    "requested": "--diff-stdin",
                    "scope_size": 12
                }
            },
        });
        assert!(
            annotate_envelope(&envelope.to_string()).is_none(),
            "nothing to add must pass the original bytes through"
        );
    }

    /// The Action and the GitLab template warn on this shape, and MCP runs the
    /// CLI with `--quiet`, so without this sentence the agent is handed a clean
    /// report for a run that analyzed nothing.
    #[test]
    fn a_narrowing_request_applied_over_an_empty_scope_says_the_report_covered_nothing() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "request_outcomes": {
                "diff-filter": {
                    "status": "applied",
                    "affects": "scope",
                    "requested": "--diff-stdin",
                    "scope_size": 0
                },
                "sarif-file": {
                    "status": "applied",
                    "affects": "artifact",
                    "requested": "out.sarif",
                    "scope_size": 0
                }
            },
        }));

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("Requests applied over an empty scope: diff-filter."),
            "{warnings:?}"
        );
        assert!(
            !warnings[0].contains("sarif-file"),
            "a file written beside the report narrows nothing: {warnings:?}"
        );
        assert!(
            !warnings[0].contains("WIDER"),
            "the report is not wider than asked, it is empty: {warnings:?}"
        );
    }

    /// A ref that left no analyzed file in scope is the same shape as an empty
    /// diff: the envelope names `changed-since`, and the MCP caller gets the same
    /// sentence (issue #2800).
    #[test]
    fn a_changed_since_over_an_empty_scope_says_the_report_covered_nothing() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "request_outcomes": {
                "changed-since": {
                    "status": "applied",
                    "affects": "scope",
                    "requested": "HEAD~1",
                    "scope_size": 0
                }
            },
        }));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("Requests applied over an empty scope: changed-since."),
            "{warnings:?}"
        );
    }

    /// A group selector that matched no group is not a change scope, so the
    /// advice to check the diff or the ref does not apply. The sentence names
    /// the request, the same as the CLI line.
    #[test]
    fn a_group_filter_over_an_empty_scope_gives_no_diff_advice() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "request_outcomes": {
                "group-filter": {
                    "status": "applied",
                    "affects": "scope",
                    "requested": "--group web",
                    "scope_size": 0
                }
            },
        }));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("Requests applied over an empty scope: group-filter."),
            "{warnings:?}"
        );
        assert!(
            !warnings[0].contains("diff or ref"),
            "a group selector has no diff or ref: {warnings:?}"
        );
    }

    /// The status set is open: a value this build does not know must not be
    /// read as "the run did what it was asked".
    #[test]
    fn an_unrecognised_request_status_is_reported_rather_than_assumed_applied() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "request_outcomes": {
                "changed-since": {
                    "status": "partial",
                    "affects": "scope",
                    "requested": "origin/main"
                }
            },
        }));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("Requests not applied: changed-since."),
            "{warnings:?}"
        );
    }

    /// A request that writes a file beside the report narrows nothing, so the
    /// agent must not be told the report covers more than it asked for.
    #[test]
    fn an_output_file_that_was_not_written_does_not_claim_a_wider_report() {
        let warnings = warnings_of(&serde_json::json!({
            "kind": "dead-code",
            "request_outcomes": {
                "sarif-file": {
                    "status": "not-applied",
                    "affects": "artifact",
                    "requested": "out.sarif",
                    "reason": "write-failed",
                    "message": "..."
                }
            },
        }));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("Output not written: sarif-file (write-failed)."),
            "{warnings:?}"
        );
        assert!(!warnings[0].contains("WIDER"), "{warnings:?}");
    }

    #[test]
    fn a_tightenable_health_baseline_names_tightening_instead_of_zero_unmatched() {
        let mut object = staleness("none", 1, 1, true);
        object["tightenable_entries"] = serde_json::json!(1);
        let warnings = warnings_of(&serde_json::json!({
            "kind": "health",
            "summary": { "baseline_staleness": object },
        }));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("1 of 1 entry in the loaded baseline can be tightened"),
            "{warnings:?}"
        );
        assert!(!warnings[0].contains("matched no current"), "{warnings:?}");
    }
}
