//! Schema-side aliases for fallow's top-level JSON output contract.

#[cfg(test)]
use fallow_engine::duplication::EngineCloneMetadata;
#[cfg(test)]
use fallow_output::CombinedMeta;
#[cfg(test)]
use fallow_output::output_contracts::{CombinedOutput, FallowOutput};

#[cfg(test)]
fn serialize_root_output(
    output: FallowOutput<EngineCloneMetadata>,
    telemetry_run_id: Option<&str>,
) -> Result<serde_json::Value, serde_json::Error> {
    let mut value = serde_json::to_value(output)?;
    fallow_output::attach_telemetry_meta(&mut value, telemetry_run_id);
    Ok(value)
}
#[cfg(test)]
mod tests {
    use fallow_output::COMBINED_SCHEMA_VERSION;
    use fallow_types::envelope::{ElapsedMs, Meta, SchemaVersion, ToolVersion};

    use super::*;

    fn combined_output() -> CombinedOutput<EngineCloneMetadata> {
        CombinedOutput {
            package_baselines: Vec::new(),
            grouped_by: None,
            gate_outcomes: None,
            request_outcomes: None,
            schema_version: SchemaVersion(COMBINED_SCHEMA_VERSION),
            version: ToolVersion("test".to_string()),
            elapsed_ms: ElapsedMs(0),
            meta: None,
            check: None,
            duplication: None,
            health: None,
            workspace_diagnostics: Vec::new(),
            next_steps: Vec::new(),
            skipped: Vec::new(),
        }
    }

    #[test]
    fn root_output_serializes_kind_by_default() {
        let value = serialize_root_output(FallowOutput::Combined(combined_output()), None)
            .expect("combined root should serialize");

        assert_eq!(value["kind"], serde_json::Value::String("combined".into()));
        assert_eq!(value["schema_version"], COMBINED_SCHEMA_VERSION);
    }

    #[test]
    fn root_output_attaches_telemetry_meta() {
        let value = serialize_root_output(
            FallowOutput::Combined(combined_output()),
            Some("run_test123"),
        )
        .expect("combined root should serialize");

        assert_eq!(
            value["_meta"]["telemetry"]["analysis_run_id"].as_str(),
            Some("run_test123")
        );
    }

    #[test]
    fn telemetry_meta_preserves_existing_meta_sections() {
        let mut output = combined_output();
        output.meta = Some(CombinedMeta {
            check: Some(Meta {
                docs: Some("https://example.com/check".to_string()),
                ..Meta::default()
            }),
            duplication: None,
            health: None,
            telemetry: None,
        });

        let value = serialize_root_output(FallowOutput::Combined(output), Some("run_test123"))
            .expect("combined root should serialize");

        assert_eq!(
            value["_meta"]["check"]["docs"].as_str(),
            Some("https://example.com/check")
        );
        assert_eq!(
            value["_meta"]["telemetry"]["analysis_run_id"].as_str(),
            Some("run_test123")
        );
    }
}
