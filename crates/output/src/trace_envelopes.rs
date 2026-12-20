//! Trace command output envelopes.

use crate::root_envelopes::{attach_telemetry_meta, render_model, serialize_named_json_output};
use crate::{GateName, GateOutcome, GateOutcomes};
use fallow_types::semantic::{SemanticCompleteness, SemanticSymbolImpact};
use fallow_types::trace::{ClassMemberTrace, ExportTrace};
use serde::Serialize;

/// A focused symbol query, with the final proof after reachability reconciliation.
#[derive(Clone, Copy, Serialize)]
#[serde(untagged)]
pub enum SymbolReport<'a> {
    /// References to an export.
    Export(&'a ExportTrace),
    /// References to a member.
    Member(&'a ClassMemberTrace),
    /// Exact-symbol impact and targeted tests.
    Impact(&'a SemanticSymbolImpact),
}

impl SymbolReport<'_> {
    fn status(self) -> Option<SemanticCompleteness> {
        match self {
            Self::Export(trace) => trace.semantic.as_ref().map(|proof| proof.status),
            Self::Member(trace) => trace.semantic.as_ref().map(|proof| proof.status),
            Self::Impact(impact) => Some(impact.status),
        }
    }

    /// Only a query with semantic evidence can evaluate the completeness gate.
    #[must_use]
    pub fn gate_outcomes(
        self,
        require: fallow_config::TypeAwareRequire,
        report_only: bool,
    ) -> Option<GateOutcomes> {
        let status = self.status()?;
        if require != fallow_config::TypeAwareRequire::Complete {
            return None;
        }
        let mut gates = GateOutcomes::new();
        gates.insert(
            GateName::TypeAwareRequire,
            GateOutcome::new(
                crate::exit_code::status_of(status != SemanticCompleteness::Complete),
                !report_only,
            ),
        );
        Some(gates)
    }

    /// Project the proof and gate verdicts together so the report derives its exit code.
    ///
    /// # Errors
    /// Returns a serialization error if the query or its gates cannot be encoded.
    pub fn to_json(
        self,
        gates: Option<&GateOutcomes>,
        explain: bool,
        analysis_run_id: Option<&str>,
    ) -> Result<serde_json::Value, serde_json::Error> {
        let mut value = match self {
            Self::Impact(impact) => render_model(impact, "impact")?,
            Self::Export(_) | Self::Member(_) => {
                let mut trace = render_model(self, "trace")?;
                attach_telemetry_meta(&mut trace, analysis_run_id);
                trace
            }
        };
        if self.status().is_some() {
            value["type_aware"] = serde_json::to_value(fallow_report_protocol::TypeAwareStatus {
                enabled: true,
                version: None,
            })?;
            crate::attach_semantic_explain_meta(&mut value, explain);
        }
        if let Some(gates) = gates {
            value["gate_outcomes"] = serde_json::to_value(gates)?;
        }
        Ok(crate::wire::into_report(value))
    }
}

/// Serialize the `fallow trace --format json` envelope.
///
/// # Errors
///
/// Returns a serde error when the trace output cannot be converted to JSON.
pub fn serialize_trace_json_output<T: Serialize>(
    output: T,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error> {
    let mut value = serialize_named_json_output(output, "trace")?;
    attach_telemetry_meta(&mut value, analysis_run_id);
    Ok(value)
}

/// Serialize the `fallow trace error --format json` envelope.
///
/// Its own root kind, separate from `trace`: the payload answers a different
/// question (which definitions a runtime stack trace's frames name) and
/// versions on its own cadence.
///
/// # Errors
///
/// Returns a serde error when the trace output cannot be converted to JSON.
pub fn serialize_trace_error_json_output<T: Serialize>(
    output: T,
    analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error> {
    let mut value = serialize_named_json_output(output, "trace-error")?;
    attach_telemetry_meta(&mut value, analysis_run_id);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn trace_json_output_uses_output_owned_root_contract() {
        let value = serialize_trace_json_output(
            json!({"file": "src/app.ts", "symbol": "run"}),
            Some("run-trace"),
        )
        .expect("trace output should serialize");

        assert_eq!(value["kind"], "trace");
        assert_eq!(value["_meta"]["telemetry"]["analysis_run_id"], "run-trace");
    }

    #[test]
    fn trace_error_json_output_uses_its_own_root_kind() {
        let value = serialize_trace_error_json_output(
            json!({"source": "stdin", "frames": []}),
            Some("run-trace-error"),
        )
        .expect("trace-error output should serialize");

        assert_eq!(value["kind"], "trace-error");
        assert_eq!(
            value["_meta"]["telemetry"]["analysis_run_id"],
            "run-trace-error"
        );
    }
}
