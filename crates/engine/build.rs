use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProtocolManifest {
    schema_version: u32,
    wire_protocol_version: u32,
    semantic_schema_version: u32,
    analysis_operation: String,
    status_operation: String,
    mutant_typecheck_operation: String,
    call_evidence_operation: String,
    query_operations: Vec<String>,
    session_envelope_types: Vec<String>,
    backend: Backend,
    experimental_backends: Vec<Backend>,
    sidecar: Sidecar,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Backend {
    family: String,
    package: String,
    version: String,
    supported_ranges: Vec<VersionRange>,
}

/// A half-open `major.minor.patch` range: `minimum_version` is inclusive and
/// `below_version` is the first unsupported version.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionRange {
    minimum_version: String,
    below_version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sidecar {
    package: String,
    version_source: String,
}

fn rust_string(value: &str) -> String {
    format!("{value:?}")
}

fn rust_string_slice(values: &[String]) -> String {
    values
        .iter()
        .map(|value| rust_string(value))
        .collect::<Vec<_>>()
        .join(", ")
}

fn invalid_manifest(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Validates the backend entries: unique families, non-empty names, and
/// ascending, disjoint `supported_ranges` that contain the tested version.
fn validate_backends(backends: &[&Backend]) -> io::Result<()> {
    let mut families: Vec<&str> = backends.iter().map(|b| b.family.as_str()).collect();
    families.sort_unstable();
    families.dedup();
    if families.len() != backends.len() {
        return Err(invalid_manifest("backend families must be unique"));
    }
    if backends
        .iter()
        .any(|b| b.package.is_empty() || b.version.is_empty())
    {
        return Err(invalid_manifest(
            "backend package and version must not be empty",
        ));
    }
    if backends.iter().any(|b| {
        b.supported_ranges.is_empty()
            || b.supported_ranges.iter().any(|range| {
                !is_version_core(&range.minimum_version) || !is_version_core(&range.below_version)
            })
    }) {
        return Err(invalid_manifest(
            "backend supported_ranges must be a non-empty list of major.minor.patch bounds",
        ));
    }
    if backends.iter().any(|b| {
        let ranges: Vec<_> = b
            .supported_ranges
            .iter()
            .map(|range| {
                (
                    version_core(&range.minimum_version),
                    version_core(&range.below_version),
                )
            })
            .collect();
        let ascending = ranges.iter().all(|(minimum, below)| minimum < below)
            && ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0);
        let tested = version_core(&b.version);
        !ascending
            || !ranges
                .iter()
                .any(|(minimum, below)| (minimum..below).contains(&&tested))
    }) {
        return Err(invalid_manifest(
            "backend supported_ranges must be ascending and disjoint, and version must be in one of them",
        ));
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const MANIFEST_PATH: &str = "type-aware-protocol.json";
    println!("cargo:rerun-if-changed={MANIFEST_PATH}");

    let source = fs::read_to_string(MANIFEST_PATH)?;
    let manifest: ProtocolManifest = serde_json::from_str(&source)?;
    if manifest.schema_version != 1 {
        return Err(invalid_manifest("unsupported manifest schema").into());
    }
    if manifest.wire_protocol_version == 0 || manifest.semantic_schema_version == 0 {
        return Err(
            invalid_manifest("protocol and semantic schema versions must be positive").into(),
        );
    }
    if manifest.query_operations.is_empty() {
        return Err(invalid_manifest("query operations must not be empty").into());
    }
    let backends: Vec<&Backend> = std::iter::once(&manifest.backend)
        .chain(&manifest.experimental_backends)
        .collect();
    validate_backends(&backends)?;
    if manifest.sidecar.version_source != "workspace-package" {
        return Err(invalid_manifest("unsupported sidecar version source").into());
    }

    let generated = format!(
        "// Generated from crates/engine/type-aware-protocol.json. Do not edit.\n\
         pub const WIRE_PROTOCOL_VERSION: u32 = {};\n\
         pub const SEMANTIC_SCHEMA_VERSION: u32 = {};\n\
         pub const ANALYSIS_OPERATION: &str = {};\n\
         pub const STATUS_OPERATION: &str = {};\n\
         #[cfg(feature = \"mutation\")]\n\
         pub const MUTANT_TYPECHECK_OPERATION: &str = {};\n\
         pub const CALL_EVIDENCE_OPERATION: &str = {};\n\
         pub const QUERY_OPERATIONS: &[&str] = &[{}];\n\
         pub const SESSION_ENVELOPE_TYPES: &[&str] = &[{}];\n\
         pub const BACKEND_FAMILY: &str = {};\n\
         pub const BACKEND_VERSION: &str = {};\n\
         pub const BACKENDS: &[BackendSpec] = &[{}];\n\
         pub const SIDECAR_PACKAGE: &str = {};\n",
        manifest.wire_protocol_version,
        manifest.semantic_schema_version,
        rust_string(&manifest.analysis_operation),
        rust_string(&manifest.status_operation),
        rust_string(&manifest.mutant_typecheck_operation),
        rust_string(&manifest.call_evidence_operation),
        rust_string_slice(&manifest.query_operations),
        rust_string_slice(&manifest.session_envelope_types),
        rust_string(&manifest.backend.family),
        rust_string(&manifest.backend.version),
        backends
            .iter()
            .map(|b| format!(
                "BackendSpec {{ family: {}, package: {}, version: {}, supported_ranges: &[{}] }}",
                rust_string(&b.family),
                rust_string(&b.package),
                rust_string(&b.version),
                b.supported_ranges
                    .iter()
                    .map(|range| format!(
                        "({}, {})",
                        rust_string(&range.minimum_version),
                        rust_string(&range.below_version)
                    ))
                    .collect::<Vec<_>>()
                    .join(", "),
            ))
            .collect::<Vec<_>>()
            .join(", "),
        rust_string(&manifest.sidecar.package),
    );
    let output = PathBuf::from(
        env::var_os("OUT_DIR")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "OUT_DIR is not set"))?,
    );
    fs::write(output.join("type_aware_protocol.rs"), generated)?;
    Ok(())
}

fn is_version_core(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// `major.minor.patch` of a version, with any prerelease or build tag cut off.
/// An unparsable part becomes 0. The manifest check above validates the
/// range ends, and `version` must still land inside them.
fn version_core(version: &str) -> (u64, u64, u64) {
    let end = version.find(['-', '+']).unwrap_or(version.len());
    let mut parts = version[..end]
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}
