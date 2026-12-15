use serde::Serialize;
use serde_json::Value;

/// Envelope emitted by `fallow --format codeclimate` and
/// `fallow --format gitlab-codequality`. GitLab Code Quality consumes the
/// same shape. The wire form is a bare JSON array, not an object.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(title = "fallow --format codeclimate / gitlab-codequality")
)]
#[serde(transparent)]
pub struct CodeClimateOutput(pub Vec<CodeClimateFinding>);

/// Single CodeClimate-compatible finding inside [`CodeClimateOutput`].
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CodeClimateFinding {
    /// CodeClimate `type` discriminator; always `issue`.
    #[serde(rename = "type")]
    pub kind: CodeClimateFindingKind,
    /// Fallow rule identifier, e.g. `fallow/unused-file`.
    pub check_name: String,
    /// Human-readable finding description.
    pub description: String,
    /// CodeClimate category labels, e.g. `Clarity` or `Duplication`.
    pub categories: Vec<String>,
    /// CodeClimate severity mapped from the configured rule severity.
    pub severity: CodeClimateSeverity,
    /// Stable finding fingerprint GitLab uses to track findings across pushes.
    pub fingerprint: String,
    /// File and inclusive line range of the finding.
    pub location: CodeClimateLocation,
    /// Other source locations that provide evidence for the finding. GitLab's
    /// Code Quality widget ignores this standard CodeClimate field, but Fallow
    /// preserves it for review-comment rendering.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_locations: Vec<CodeClimateLocation>,
    /// Optional owner attribution used by grouped dead-code output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Optional grouping attribution used by grouped health and duplication
    /// output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The fingerprint an older Fallow version gave this finding, when it is
    /// different from `fingerprint`. Never serialized: the CodeClimate wire
    /// shape does not change. The review layer uses it for one release to
    /// match review threads that carry the older marker.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub legacy_fingerprint: Option<String>,
    /// Audit facts that an inline review comment shows. Never serialized:
    /// the CodeClimate wire shape does not change.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub audit: Option<crate::AuditReviewContext>,
}

/// Discriminator value for [`CodeClimateFinding::kind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum CodeClimateFindingKind {
    /// The only valid CodeClimate type today.
    #[serde(rename = "issue")]
    Finding,
}

/// CodeClimate severity scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum CodeClimateSeverity {
    /// Informational. An advisory finding, or a finding that does not count
    /// for the verdict, for example the old copy of an audit clone group.
    Info,
    /// Minor finding.
    Minor,
    /// Major finding.
    Major,
    /// Critical finding.
    Critical,
    /// Blocker (highest severity). Reserved for future severity
    /// mappings; not produced by the current runtime path.
    Blocker,
}

/// Location block inside [`CodeClimateFinding::location`].
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CodeClimateLocation {
    /// File path relative to the analysed root.
    pub path: String,
    /// Wrapper carrying the line range so the schema lines up with
    /// CodeClimate's spec.
    pub lines: CodeClimateLines,
}

/// Inclusive line range for [`CodeClimateLocation`].
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CodeClimateLines {
    /// 1-based start line.
    pub begin: u32,
    /// Inclusive 1-based end line. Omitted for point findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u32>,
}

/// Fields needed to build one CodeClimate finding.
///
/// Callers decide what should be reported. This crate owns how that decision is
/// shaped into the stable CodeClimate / GitLab Code Quality wire contract.
#[derive(Debug, Clone, Copy)]
pub struct CodeClimateFindingInput<'a> {
    /// Fallow rule identifier for the finding's `check_name`.
    pub check_name: &'a str,
    /// Human-readable finding description.
    pub description: &'a str,
    /// CodeClimate severity to report.
    pub severity: CodeClimateSeverity,
    /// Single CodeClimate category label; wrapped into `categories`.
    pub category: &'a str,
    /// File path relative to the analysed root.
    pub path: &'a str,
    /// 1-based begin line; defaults to line 1 when absent.
    pub begin_line: Option<u32>,
    /// Stable finding fingerprint.
    pub fingerprint: &'a str,
}

/// Optional grouped CodeClimate annotation field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeClimateAnnotationField {
    /// Dead-code grouped output uses the top-level `owner` property.
    Owner,
    /// Health and duplication grouped output use the top-level `group`
    /// property.
    Group,
}

/// Compute a deterministic fingerprint hash from key fields.
///
/// Delegates to [`fallow_types::identity::fnv1a64_parts`], the one FNV-1a 64
/// implementation that fingerprints and finding ids share.
#[must_use]
pub fn codeclimate_fingerprint_hash(parts: &[&str]) -> String {
    fallow_types::identity::fnv1a64_parts(parts)
}

/// Build a single CodeClimate finding from a stable contract descriptor.
#[must_use]
pub fn build_codeclimate_finding(input: CodeClimateFindingInput<'_>) -> CodeClimateFinding {
    CodeClimateFinding {
        kind: CodeClimateFindingKind::Finding,
        check_name: input.check_name.to_string(),
        description: input.description.to_string(),
        categories: vec![input.category.to_string()],
        severity: input.severity,
        fingerprint: input.fingerprint.to_string(),
        location: CodeClimateLocation {
            path: input.path.to_string(),
            lines: CodeClimateLines {
                begin: input.begin_line.unwrap_or(1),
                end: None,
            },
        },
        other_locations: Vec::new(),
        owner: None,
        group: None,
        legacy_fingerprint: None,
        audit: None,
    }
}

/// Serialize typed CodeClimate findings to the wire-shape JSON array.
///
/// Infallible: `CodeClimateFinding` contains only strings, integers, arrays, and
/// enums serialized as fixed strings.
///
/// # Panics
///
/// Does not panic in practice: every `CodeClimateFinding` field serializes
/// infallibly.
#[must_use]
#[expect(
    clippy::expect_used,
    reason = "CodeClimateFinding contains only infallibly serializable fields"
)]
pub fn codeclimate_findings_to_value(cc_rows: &[CodeClimateFinding]) -> Value {
    serde_json::to_value(cc_rows).expect("CodeClimateFinding serializes infallibly")
}

/// Add a top-level grouped property to each typed CodeClimate finding.
///
/// Grouped CLI outputs use this to attach `owner` or `group` while keeping the
/// finding array shape and path lookup contract in `fallow-output`.
pub fn annotate_codeclimate_findings(
    cc_rows: &mut [CodeClimateFinding],
    field: CodeClimateAnnotationField,
    mut value_for_path: impl FnMut(&str) -> String,
) {
    for cc_row in cc_rows {
        let value = value_for_path(&cc_row.location.path);
        match field {
            CodeClimateAnnotationField::Owner => cc_row.owner = Some(value),
            CodeClimateAnnotationField::Group => cc_row.group = Some(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codeclimate_finding_serializes_spec_shape() {
        let cc_row = build_codeclimate_finding(CodeClimateFindingInput {
            check_name: "fallow/test",
            description: "description",
            category: "Bug Risk",
            severity: CodeClimateSeverity::Major,
            fingerprint: "abc123",
            path: "src/app.ts",
            begin_line: Some(7),
        });

        let value = serde_json::to_value(cc_row).expect("CodeClimate finding serializes");
        assert_eq!(value["type"], "issue");
        assert_eq!(value["severity"], "major");
        assert_eq!(value["location"]["lines"]["begin"], 7);
        assert!(value["location"]["lines"].get("end").is_none());
        assert!(value.get("other_locations").is_none());
    }

    #[test]
    fn codeclimate_findings_to_value_serializes_bare_array() {
        let value = codeclimate_findings_to_value(&[]);
        assert!(value.is_array());
    }

    #[test]
    fn build_codeclimate_finding_defaults_missing_line_to_one() {
        let cc_row = build_codeclimate_finding(CodeClimateFindingInput {
            check_name: "fallow/test",
            description: "description",
            category: "Bug Risk",
            severity: CodeClimateSeverity::Minor,
            fingerprint: "abc123",
            path: "src/app.ts",
            begin_line: None,
        });

        assert_eq!(cc_row.location.lines.begin, 1);
    }

    /// Pins exact digests. CI review threads and CodeClimate consumers match on
    /// these values, so a change to the hash breaks every saved fingerprint.
    /// The expected values come from an independent FNV-1a 64 script.
    #[test]
    fn codeclimate_fingerprint_hash_golden_values() {
        assert_eq!(
            codeclimate_fingerprint_hash(&["src/index.ts", "FEATURE_X", "3"]),
            "2278c9d9bd9d2dd2"
        );
        assert_eq!(
            codeclimate_fingerprint_hash(&["fallow/unused-file", "src/orphan.ts"]),
            "c03b925ddb7d871a"
        );
        assert_eq!(codeclimate_fingerprint_hash(&[]), "cbf29ce484222325");
    }

    #[test]
    fn codeclimate_fingerprint_parts_are_separated() {
        assert_ne!(
            codeclimate_fingerprint_hash(&["ab", "c"]),
            codeclimate_fingerprint_hash(&["a", "bc"])
        );
    }

    #[test]
    fn annotate_codeclimate_findings_adds_owner_from_location_path() {
        let mut cc_rows = vec![build_codeclimate_finding(CodeClimateFindingInput {
            check_name: "fallow/test",
            description: "description",
            category: "Bug Risk",
            severity: CodeClimateSeverity::Minor,
            fingerprint: "abc123",
            path: "src/app.ts",
            begin_line: Some(3),
        })];

        annotate_codeclimate_findings(&mut cc_rows, CodeClimateAnnotationField::Owner, |path| {
            format!("team:{path}")
        });
        let value = codeclimate_findings_to_value(&cc_rows);

        assert_eq!(value[0]["owner"], "team:src/app.ts");
    }

    #[test]
    fn annotate_codeclimate_findings_adds_group_from_location_path() {
        let mut cc_rows = vec![build_codeclimate_finding(CodeClimateFindingInput {
            check_name: "fallow/test",
            description: "description",
            category: "Bug Risk",
            severity: CodeClimateSeverity::Minor,
            fingerprint: "abc123",
            path: "src/app.ts",
            begin_line: Some(3),
        })];

        annotate_codeclimate_findings(&mut cc_rows, CodeClimateAnnotationField::Group, |path| {
            format!("group:{path}")
        });
        let value = codeclimate_findings_to_value(&cc_rows);

        assert_eq!(value[0]["group"], "group:src/app.ts");
        assert!(value[0].get("owner").is_none());
    }
}
