### Added

- **Shared language-neutral finding and fingerprint types in `fallow-report-protocol`.** The protocol crate now exports `Finding`, `Location`, `Action`, `TextEdit`, `Severity`, `AnalysisKind`, `Language`, `ReportHeader`, `IdScheme`, `fnv1a64_parts`, `fnv1a64_parts_hex`, and `fnv1a64_hex` alongside `REPORT_PROTOCOL_VERSION`. `fallow-types` delegates its FNV-1a 64 hashing and dead-code identifier formatting to `fallow-report-protocol` so all analyzers share one implementation.
