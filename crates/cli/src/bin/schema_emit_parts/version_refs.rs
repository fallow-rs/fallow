//! The version type that the `schema_version` field of each envelope and
//! embedded section references.

/// Each envelope or embedded section and the version type that its
/// `schema_version` field references.
pub(super) const ENVELOPE_VERSION_REFS: &[(&str, &str)] = &[
    ("AuditOutput", "AuditSchemaVersion"),
    ("CheckGroupedOutput", "CheckSchemaVersion"),
    ("CheckOutput", "CheckSchemaVersion"),
    ("ArchitectureGroupedOutput", "ArchitectureSchemaVersion"),
    ("ArchitectureOutput", "ArchitectureSchemaVersion"),
    ("CombinedOutput", "CombinedSchemaVersion"),
    ("CoverageAnalyzeOutput", "CoverageAnalyzeSchemaVersion"),
    ("CrossRepoImpactReport", "CrossRepoImpactSchemaVersion"),
    ("DupesOutput", "DupesSchemaVersion"),
    ("FeatureFlagsOutput", "FeatureFlagsSchemaVersion"),
    ("HealthOutput", "HealthSchemaVersion"),
    ("ImpactReport", "ImpactReportSchemaVersion"),
    ("ReviewBriefWireOutput", "ReviewBriefSchemaVersion"),
    ("SecurityOutput", "SecuritySchemaVersion"),
    ("SecuritySummaryOutput", "SecuritySchemaVersion"),
    ("DoctorOutput", "DoctorSchemaVersion"),
    ("TypeAwareStatusOutput", "TypeAwareStatusSchemaVersion"),
    ("CombinedDupesSection", "DupesSectionSchemaVersion"),
    ("HealthReportSection", "HealthSchemaVersion"),
];
