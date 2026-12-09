//! The similar-code definitions that `fallow-schema-emit` derives.

use fallow_output::{
    SimilarCodeCacheClearOutput, SimilarCodeInspectOutput, SimilarCodeOutput,
    SimilarCodeReviewOutput, SimilarCodeStatusOutput, SimilarCodeVerdictInput,
};

/// Register the independent similar-code candidate, inspect, and review contracts.
pub fn register_similar_code_definitions(generator: &mut schemars::SchemaGenerator) {
    let _ = generator.subschema_for::<SimilarCodeOutput>();
    let _ = generator.subschema_for::<SimilarCodeInspectOutput>();
    let _ = generator.subschema_for::<SimilarCodeReviewOutput>();
    let _ = generator.subschema_for::<SimilarCodeVerdictInput>();
    let _ = generator.subschema_for::<SimilarCodeStatusOutput>();
    let _ = generator.subschema_for::<SimilarCodeCacheClearOutput>();
}
