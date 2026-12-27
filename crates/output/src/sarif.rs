use std::borrow::Cow;
use std::path::{Path, PathBuf};

use fallow_types::identity::IdentifiedFinding;
use rustc_hash::FxHashMap;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::codeclimate::codeclimate_fingerprint_hash;
use crate::json_paths::{decode_sarif_uri, normalize_uri};
use crate::sarif_document::{SarifDocument, SarifResultSink};

/// Fingerprint key used in SARIF partialFingerprints and other CI formats.
pub const SARIF_FINGERPRINT_KEY: &str = "tools.fallow.fingerprint/v1";

/// Conventional SARIF key consumed by GitHub Code Scanning.
pub const GHAS_SARIF_FINGERPRINT_KEY: &str = "primaryLocationLineHash/v1";

/// `partialFingerprints` key that holds the stable dead-code `finding_id`.
///
/// Unlike the two location-based keys, the value does not depend on the line,
/// the column or the source text. The uniqueness pass never rewrites it.
pub const SARIF_FINDING_ID_KEY: &str = "fallowFinding/v1";

/// Fields needed to build one SARIF result object.
#[derive(Debug, Clone, Copy)]
pub struct SarifResultInput<'a> {
    /// SARIF rule id the result references, e.g. `fallow/unused-file`.
    pub rule_id: &'a str,
    /// SARIF level: `error`, `warning`, or `note`.
    pub level: &'a str,
    /// Human-readable result message text.
    pub message: &'a str,
    /// Artifact URI relative to the analysed root.
    pub uri: &'a str,
    /// 1-based `(start_line, start_byte_column)` region, when known.
    ///
    /// The SARIF `startColumn` counts UTF-16 code units. The builder converts
    /// the byte column with `snippet` when the snippet is present.
    pub region: Option<(u32, u32)>,
    /// Full source text of the region line. It feeds the stable fingerprint
    /// and converts the byte column to UTF-16 code units.
    pub snippet: Option<&'a str>,
}

/// Normalized finding input for output-owned SARIF result assembly.
#[derive(Debug, Clone)]
pub struct SarifFindingInput<'a> {
    /// SARIF rule id the result references.
    pub rule_id: &'a str,
    /// SARIF level: `error`, `warning`, or `note`.
    pub level: &'a str,
    /// Human-readable result message text.
    pub message: &'a str,
    /// Artifact URI relative to the analysed root.
    pub uri: &'a str,
    /// 1-based `(start_line, start_byte_column)` region, when known.
    ///
    /// The SARIF `startColumn` counts UTF-16 code units. The builder converts
    /// the byte column with `snippet` when the snippet is present.
    pub region: Option<(u32, u32)>,
    /// Full source text of the region line. It feeds the stable fingerprint
    /// and converts the byte column to UTF-16 code units.
    pub snippet: Option<&'a str>,
    /// Omit `startColumn` when `snippet` does not confirm the byte column.
    /// `false` writes the 1-based byte column instead.
    pub omit_unconfirmed_column: bool,
    /// The fingerprint of the result, when the location does not identify it.
    pub fingerprint: Option<String>,
    /// Extra `properties` bag copied onto the SARIF result verbatim.
    pub properties: Option<Value>,
    /// Stable dead-code `finding_id`, written under [`SARIF_FINDING_ID_KEY`].
    /// `None` omits the key.
    pub finding_id: Option<&'a str>,
    /// The `relatedLocations` of the result. `None` omits the key.
    pub related_locations: Option<Vec<SarifRelatedLocation<'a>>>,
}

impl<'a> SarifFindingInput<'a> {
    /// A result with a location and no optional fields.
    #[must_use]
    pub const fn new(
        rule_id: &'a str,
        level: &'a str,
        message: &'a str,
        uri: &'a str,
        region: Option<(u32, u32)>,
        snippet: Option<&'a str>,
    ) -> Self {
        Self {
            rule_id,
            level,
            message,
            uri,
            region,
            snippet,
            omit_unconfirmed_column: false,
            fingerprint: None,
            properties: None,
            finding_id: None,
            related_locations: None,
        }
    }

    /// Set one key of the `properties` bag. A new key goes last, and an
    /// existing key keeps its position.
    pub(crate) fn set_property(&mut self, key: &str, value: impl Into<Value>) {
        if let Some(properties) = self
            .properties
            .get_or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
        {
            properties.insert(key.to_owned(), value.into());
        }
    }
}

/// One entry of the `relatedLocations` of a SARIF result.
#[derive(Debug, Clone)]
pub struct SarifRelatedLocation<'a> {
    /// The `id` of the entry.
    pub id: usize,
    /// The message text of the entry.
    pub message: Cow<'a, str>,
    /// Artifact URI relative to the analysed root.
    pub uri: String,
    /// 1-based start line.
    pub start_line: u32,
    /// 1-based start column. `None` omits the key.
    pub start_column: Option<u32>,
}

/// Intermediate fields extracted from one finding for SARIF result construction.
#[derive(Debug, Clone)]
pub struct SarifFindingFields {
    /// SARIF rule id the result references.
    pub rule_id: &'static str,
    /// SARIF level: `error`, `warning`, or `note`.
    pub level: &'static str,
    /// Human-readable result message text.
    pub message: String,
    /// Artifact URI relative to the analysed root.
    pub uri: String,
    /// 1-based `(start_line, start_byte_column)` region, when known.
    pub region: Option<(u32, u32)>,
    /// Absolute source path used to load the fingerprint snippet.
    pub source_path: Option<PathBuf>,
    /// Extra `properties` bag copied onto the SARIF result verbatim.
    pub properties: Option<Value>,
}

/// Fields needed to build one SARIF rule object.
#[derive(Debug, Clone, Copy)]
pub struct SarifRuleInput<'a> {
    /// SARIF rule id, e.g. `fallow/unused-file`.
    pub id: &'a str,
    /// One-line rule description shown in SARIF viewers.
    pub short_description: &'a str,
    /// Default SARIF level for the rule's `defaultConfiguration`.
    pub level: &'a str,
    /// Longer rule description, when the rule has one.
    pub full_description: Option<&'a str>,
    /// Public documentation URL for the rule.
    pub help_uri: Option<&'a str>,
}

/// Fields needed to build a SARIF document envelope.
#[derive(Debug, Clone)]
pub struct SarifDocumentInput<'a> {
    /// Pre-built tool-driver rule objects for the single run.
    pub rules: Vec<Value>,
    /// Fallow version reported as the SARIF tool driver version.
    pub tool_version: &'a str,
}

/// Normalize a source snippet before it contributes to stable SARIF identity.
#[must_use]
pub fn normalize_sarif_snippet(snippet: &str) -> Cow<'_, str> {
    if !snippet.contains('\n') {
        return Cow::Borrowed(snippet.trim());
    }
    Cow::Owned(
        snippet
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Stable SARIF fingerprint for a finding with source snippet evidence.
///
/// `col` is the 1-based start column the finding reports, and is what separates
/// two findings of the same rule that share a source line.
#[must_use]
pub fn sarif_finding_fingerprint(rule_id: &str, path: &str, snippet: &str, col: u32) -> String {
    let normalized = normalize_sarif_snippet(snippet);
    codeclimate_fingerprint_hash(&[rule_id, path, &normalized, &col.to_string()])
}

const BYTE_ORDER_MARK: char = '\u{feff}';

/// Convert a 0-based byte column on the 1-based source `line` to a 1-based
/// SARIF column.
///
/// A SARIF run without `columnKind` counts columns in UTF-16 code units
/// (SARIF 2.1.0, section 3.14.17), but Fallow findings carry byte columns.
/// Fallow columns on line 1 start after a byte order mark, so the mark is not
/// counted. Returns `None` when `byte_col` is past the end of the line or is
/// not on a character boundary, because then the line text does not match
/// the finding.
pub fn sarif_utf16_column(line: u32, line_text: &str, byte_col: u32) -> Option<u32> {
    let text = if line == 1 {
        line_text.strip_prefix(BYTE_ORDER_MARK).unwrap_or(line_text)
    } else {
        line_text
    };
    let prefix = text.get(..usize::try_from(byte_col).ok()?)?;
    u32::try_from(prefix.encode_utf16().count() + 1).ok()
}

/// Like [`sarif_utf16_column`], but when the line text is unknown or does not
/// match the column, return the 1-based byte column. That is the closest
/// known position.
fn sarif_column(line: u32, line_text: Option<&str>, byte_col: u32) -> u32 {
    line_text
        .and_then(|text| sarif_utf16_column(line, text, byte_col))
        .unwrap_or_else(|| byte_col.saturating_add(1))
}

/// Lazily reads source files so SARIF result builders can attach stable line snippets.
#[derive(Debug, Default)]
pub struct SarifSourceSnippetCache {
    root: Option<PathBuf>,
    files: FxHashMap<PathBuf, SourceLines>,
}

/// The text of one source file and the byte offset of each line start.
#[derive(Debug, Default)]
struct SourceLines {
    text: String,
    starts: Vec<usize>,
}

impl SourceLines {
    fn new(text: String) -> Self {
        let starts = text
            .split_inclusive('\n')
            .scan(0, |next, line| {
                let start = *next;
                *next += line.len();
                Some(start)
            })
            .collect();
        Self { text, starts }
    }

    /// The 0-based line `index` without its line ending, as [`str::lines`]
    /// gives it.
    fn get(&self, index: usize) -> Option<&str> {
        let start = *self.starts.get(index)?;
        let end = self
            .starts
            .get(index + 1)
            .copied()
            .unwrap_or(self.text.len());
        self.text.get(start..end)?.lines().next()
    }
}

impl SarifSourceSnippetCache {
    /// Create a snippet cache that resolves relative finding paths against the
    /// analyzed project root.
    #[must_use]
    pub fn with_root(root: &Path) -> Self {
        Self {
            root: Some(root.to_path_buf()),
            files: FxHashMap::default(),
        }
    }

    /// Return the 1-based source line from a file, caching the file contents.
    pub fn line(&mut self, path: &Path, line: u32) -> Option<String> {
        self.line_text(path, line).map(str::to_owned)
    }

    pub(crate) fn line_text(&mut self, path: &Path, line: u32) -> Option<&str> {
        if line == 0 {
            return None;
        }
        let resolved = match self.root.as_deref() {
            Some(root) if path.is_relative() => Cow::Owned(root.join(path)),
            _ => Cow::Borrowed(path),
        };
        if !self.files.contains_key(resolved.as_ref()) {
            let max = fallow_io::read_guard::DEFAULT_MAX_READ_BYTES;
            // With a root, a file that resolves outside it gives no snippet.
            let source = match self.root.as_deref() {
                Some(root) => fallow_io::read_guard::read_to_string_inside(root, &resolved, max),
                None => fallow_io::read_guard::read_to_string_bounded(&resolved, max),
            };
            let lines = source.map(SourceLines::new).unwrap_or_default();
            self.files.insert(resolved.clone().into_owned(), lines);
        }
        self.files
            .get(resolved.as_ref())?
            .get(line.saturating_sub(1) as usize)
    }

    /// Return the 1-based SARIF `startColumn`, in UTF-16 code units, of a
    /// 0-based byte column on a 1-based source line.
    ///
    /// When the file or the line cannot be read, or the column does not fit
    /// the line, the result is the 1-based byte column.
    pub fn start_column(&mut self, path: &Path, line: u32, byte_col: u32) -> u32 {
        let text = self.line_text(path, line);
        sarif_column(line, text, byte_col)
    }
}

/// A SARIF result in its wire shape. The field order is the key order of the
/// document.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifResultRow<'a> {
    rule_id: &'a str,
    level: &'a str,
    message: SarifText<'a>,
    locations: &'a [SarifLocation<'a>],
    partial_fingerprints: SarifPartialFingerprints<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    properties: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    related_locations: Option<Vec<SarifRelatedLocationRow<'a>>>,
}

#[derive(Serialize)]
struct SarifText<'a> {
    text: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifLocation<'a> {
    physical_location: SarifPhysicalLocation<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifPhysicalLocation<'a> {
    artifact_location: SarifArtifactLocation<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<SarifRegion>,
}

#[derive(Serialize)]
struct SarifArtifactLocation<'a> {
    uri: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRegion {
    start_line: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_column: Option<u32>,
}

/// The keys are [`SARIF_FINGERPRINT_KEY`], [`GHAS_SARIF_FINGERPRINT_KEY`] and
/// [`SARIF_FINDING_ID_KEY`].
#[derive(Serialize)]
struct SarifPartialFingerprints<'a> {
    #[serde(rename = "tools.fallow.fingerprint/v1")]
    fallow: &'a str,
    #[serde(rename = "primaryLocationLineHash/v1")]
    code_scanning: &'a str,
    #[serde(rename = "fallowFinding/v1", skip_serializing_if = "Option::is_none")]
    finding_id: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRelatedLocationRow<'a> {
    id: usize,
    message: SarifText<'a>,
    physical_location: SarifPhysicalLocation<'a>,
}

/// The fingerprint of one result before the uniqueness pass.
///
/// The hash reads the path with only its brackets escaped, as the 3.x releases
/// did. `input.uri` also escapes spaces, `#`, `%` and non-ASCII characters, and
/// its hash would open a new alert for each such path.
fn finding_fingerprint(input: &SarifFindingInput<'_>) -> String {
    path_fingerprint(input, &normalize_uri(&decode_sarif_uri(input.uri)))
}

/// The fingerprint of `input` with `path` as the hashed path.
fn path_fingerprint(input: &SarifFindingInput<'_>, path: &str) -> String {
    let line = input
        .region
        .map_or_else(String::new, |(line, _)| line.to_string());
    let col = input
        .region
        .map_or_else(String::new, |(_, col)| col.to_string());
    let normalized_snippet = input
        .snippet
        .map(normalize_sarif_snippet)
        .filter(|snippet| !snippet.is_empty());
    // The fingerprint hashes the byte column, not the UTF-16 `startColumn`.
    // Both separate two findings on one line, and the byte column keeps the
    // identity of each alert that code scanning opened before #4405.
    //
    // The snippet replaces the LINE, which moves under any edit above it, and
    // not the COLUMN, which is as stable as the snippet itself: two findings on
    // one line are two alerts, and GitHub code scanning treats one
    // `partialFingerprints` value as one alert identity. Dropping the column
    // here collapsed every re-export in a one-line barrel, every member of a
    // one-line enum, and every dependency in a compact `package.json` into a
    // single alert.
    normalized_snippet.as_deref().map_or_else(
        || codeclimate_fingerprint_hash(&[input.rule_id, path, &line, &col]),
        |snippet| codeclimate_fingerprint_hash(&[input.rule_id, path, snippet, &col]),
    )
}

/// The `region` of one result. `startColumn` counts UTF-16 code units of the
/// snippet line.
fn finding_region(input: &SarifFindingInput<'_>) -> Option<SarifRegion> {
    let (start_line, byte_col) = input.region?;
    let byte_col = byte_col.saturating_sub(1);
    let start_column = if input.omit_unconfirmed_column {
        input
            .snippet
            .and_then(|text| sarif_utf16_column(start_line, text, byte_col))
    } else {
        Some(sarif_column(start_line, input.snippet, byte_col))
    };
    Some(SarifRegion {
        start_line,
        start_column,
    })
}

/// One result with its final fingerprint.
pub struct FingerprintedFinding<'a> {
    input: &'a SarifFindingInput<'a>,
    fingerprint: String,
}

impl<'a> FingerprintedFinding<'a> {
    pub(crate) fn new(input: &'a SarifFindingInput<'a>) -> Self {
        let fingerprint = input
            .fingerprint
            .clone()
            .unwrap_or_else(|| finding_fingerprint(input));
        Self { input, fingerprint }
    }

    /// Give a repeated fingerprint of the run its own value.
    pub(crate) fn unique_in(mut self, occurrences: &mut FingerprintOccurrences) -> Self {
        if let Some(unique) = occurrences.unique(&self.fingerprint) {
            self.fingerprint = unique;
        }
        self
    }
}

impl Serialize for FingerprintedFinding<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let input = self.input;
        let location = SarifLocation {
            physical_location: SarifPhysicalLocation {
                artifact_location: SarifArtifactLocation { uri: input.uri },
                region: finding_region(input),
            },
        };
        let related_locations = input.related_locations.as_ref().map(|related| {
            related
                .iter()
                .map(|entry| SarifRelatedLocationRow {
                    id: entry.id,
                    message: SarifText {
                        text: &entry.message,
                    },
                    physical_location: SarifPhysicalLocation {
                        artifact_location: SarifArtifactLocation { uri: &entry.uri },
                        region: Some(SarifRegion {
                            start_line: entry.start_line,
                            start_column: entry.start_column,
                        }),
                    },
                })
                .collect()
        });
        SarifResultRow {
            rule_id: input.rule_id,
            level: input.level,
            message: SarifText {
                text: input.message,
            },
            locations: if input.uri.is_empty() {
                &[]
            } else {
                std::slice::from_ref(&location)
            },
            partial_fingerprints: SarifPartialFingerprints {
                fallow: &self.fingerprint,
                code_scanning: &self.fingerprint,
                finding_id: input.finding_id,
            },
            properties: input.properties.as_ref(),
            related_locations,
        }
        .serialize(serializer)
    }
}

/// Build a single SARIF result object.
///
/// When `region` is `Some((line, byte_col))`, a `region` block with 1-based
/// `startLine` and `startColumn` is included in the physical location. The
/// `startColumn` counts UTF-16 code units of the `snippet` line.
///
/// `input.uri` is a path without escapes. The location escapes it, and the
/// fingerprint hashes it as it is, brackets included, as the 3.x releases did.
#[must_use]
pub fn build_sarif_result(input: SarifResultInput<'_>) -> Value {
    let uri = crate::json_paths::encode_sarif_uri(input.uri);
    let mut finding = SarifFindingInput::new(
        input.rule_id,
        input.level,
        input.message,
        &uri,
        input.region,
        input.snippet,
    );
    finding.fingerprint = Some(path_fingerprint(&finding, input.uri));
    build_sarif_finding(&finding)
}

/// Build a SARIF result from a normalized finding.
///
/// # Panics
///
/// Does not panic in practice: a result holds only strings, integers, arrays
/// and JSON values.
#[must_use]
#[expect(
    clippy::expect_used,
    reason = "a SARIF result contains only infallibly serializable fields"
)]
fn build_sarif_finding(input: &SarifFindingInput<'_>) -> Value {
    serde_json::to_value(FingerprintedFinding::new(input))
        .expect("a SARIF result serializes infallibly")
}

/// Append SARIF findings by extracting normalized fields from typed findings.
///
/// Each item gives exactly one result, so the `finding_id` of the item becomes
/// the [`SARIF_FINDING_ID_KEY`] of its result.
pub fn append_sarif_findings<T: IdentifiedFinding>(
    sarif_results: &mut SarifResultSink<'_>,
    items: &[T],
    snippets: &mut SarifSourceSnippetCache,
    mut extract: impl FnMut(&T) -> SarifFindingFields,
) {
    for item in items {
        let fields = extract(item);
        let snippet = fields
            .source_path
            .as_deref()
            .zip(fields.region)
            .and_then(|(path, (line, _))| snippets.line_text(path, line));
        sarif_results.push(SarifFindingInput {
            properties: fields.properties,
            finding_id: item.finding_id(),
            ..SarifFindingInput::new(
                fields.rule_id,
                fields.level,
                &fields.message,
                &fields.uri,
                fields.region,
                snippet,
            )
        });
    }
}

/// Give every result in one run its own `partialFingerprints` value.
///
/// GitHub code scanning treats that value as alert identity, so two results
/// sharing one are one alert and the second finding is never surfaced. Rule id,
/// URI, snippet, and column already separate findings that differ anywhere a
/// reader can see; what is left is a file that reports the same rule twice with
/// byte-identical evidence, such as the same declaration written twice. The
/// first occurrence keeps the value it computed, so an alert that already exists
/// is never disturbed, and each repeat mixes in its occurrence index.
pub fn ensure_unique_result_fingerprints(results: &mut [Value]) {
    let mut occurrences = FingerprintOccurrences::default();
    for result in results {
        let Some(unique) = result
            .get("partialFingerprints")
            .and_then(|prints| prints.get(SARIF_FINGERPRINT_KEY))
            .and_then(Value::as_str)
            .and_then(|fingerprint| occurrences.unique(fingerprint))
        else {
            continue;
        };
        result["partialFingerprints"][SARIF_FINGERPRINT_KEY] = Value::from(unique.clone());
        result["partialFingerprints"][GHAS_SARIF_FINGERPRINT_KEY] = Value::from(unique);
    }
}

/// The number of results per fingerprint in one run, for the rule of
/// [`ensure_unique_result_fingerprints`].
#[derive(Default)]
pub struct FingerprintOccurrences(FxHashMap<String, u32>);

impl FingerprintOccurrences {
    /// Count `fingerprint`. A repeat gives the value that replaces it.
    fn unique(&mut self, fingerprint: &str) -> Option<String> {
        let Some(count) = self.0.get_mut(fingerprint) else {
            self.0.insert(fingerprint.to_owned(), 1);
            return None;
        };
        let index = *count;
        *count += 1;
        Some(codeclimate_fingerprint_hash(&[
            fingerprint,
            &index.to_string(),
        ]))
    }
}

/// Build a SARIF rule object.
#[must_use]
pub fn build_sarif_rule(input: SarifRuleInput<'_>) -> Value {
    let mut rule = serde_json::Map::new();
    rule.insert("id".to_string(), serde_json::json!(input.id));
    rule.insert(
        "shortDescription".to_string(),
        serde_json::json!({ "text": input.short_description }),
    );
    if let Some(full_description) = input.full_description {
        rule.insert(
            "fullDescription".to_string(),
            serde_json::json!({ "text": full_description }),
        );
    }
    if let Some(help_uri) = input.help_uri {
        rule.insert("helpUri".to_string(), serde_json::json!(help_uri));
    }
    rule.insert(
        "defaultConfiguration".to_string(),
        serde_json::json!({ "level": input.level }),
    );
    Value::Object(rule)
}

/// Build a SARIF 2.1.0 document with one run.
///
/// `results` gives the results of the run to the sink, in document order. It
/// runs each time the document is serialized, so no list of results exists.
/// The document gives each result of the run its own fingerprint, as
/// [`ensure_unique_result_fingerprints`] does.
#[must_use]
pub fn build_sarif_document<'a>(
    input: SarifDocumentInput<'_>,
    results: impl Fn(&mut SarifResultSink<'_>) + 'a,
) -> SarifDocument<'a> {
    SarifDocument::single_run(
        serde_json::json!({
            "tool": {
                "driver": {
                    "name": "fallow",
                    "version": input.tool_version,
                    "informationUri": "https://github.com/fallow-rs/fallow",
                    "rules": Value::Array(input.rules)
                }
            },
            "results": []
        }),
        results,
    )
}

// GitHub code scanning reads `automationDetails.id` as `category/run-id`: the
// category is the text before the last `/`. Each id below ends with `/`, so
// the full id is the category and the runs of one document do not share one.

/// SARIF category of the dead-code run in the bare `fallow` document.
pub const SARIF_CATEGORY_DEAD_CODE: &str = "fallow/dead-code/";
/// SARIF category of the duplication run in the bare `fallow` document.
pub const SARIF_CATEGORY_DUPLICATION: &str = "fallow/duplication/";
/// SARIF category of the health run in the bare `fallow` document.
pub const SARIF_CATEGORY_HEALTH: &str = "fallow/health/";
/// SARIF category of the run of survived mutants.
pub const SARIF_CATEGORY_MUTATION: &str = "fallow/mutation/";
/// SARIF category of the dead-code run in the `fallow audit` document.
pub const SARIF_CATEGORY_AUDIT_DEAD_CODE: &str = "fallow/audit/dead-code/";
/// SARIF category of the duplication run in the `fallow audit` document.
pub const SARIF_CATEGORY_AUDIT_DUPLICATION: &str = "fallow/audit/duplication/";
/// SARIF category of the health run in the `fallow audit` document.
pub const SARIF_CATEGORY_AUDIT_HEALTH: &str = "fallow/audit/health/";
/// SARIF category of the diff-risk run in the `fallow audit` document.
pub const SARIF_CATEGORY_AUDIT_DIFF_RISK: &str = "fallow/audit/diff-risk/";

/// Copy the runs of `sarif` into `runs` and give each copied run the SARIF
/// category `category` (`automationDetails.id`).
///
/// GitHub code scanning rejects a SARIF file with two runs that have the same
/// tool and the same category. A multi-analysis document must therefore give
/// each analysis its own category. Pass one of the `SARIF_CATEGORY_*`
/// constants: each ends with `/`, because GitHub takes the category from the
/// text before the last `/`. A run that already has an id keeps it.
pub fn extend_sarif_runs_with_category(runs: &mut Vec<Value>, sarif: &Value, category: &str) {
    if let Some(source_runs) = sarif.get("runs").and_then(Value::as_array) {
        extend_with_category(runs, source_runs.iter().cloned(), category);
    }
}

/// [`extend_sarif_runs_with_category`] that moves the runs of `sarif`.
pub fn append_sarif_runs_with_category(runs: &mut Vec<Value>, mut sarif: Value, category: &str) {
    if let Some(source_runs) = sarif.get_mut("runs").and_then(Value::as_array_mut) {
        extend_with_category(runs, source_runs.drain(..), category);
    }
}

fn extend_with_category(
    runs: &mut Vec<Value>,
    source_runs: impl Iterator<Item = Value>,
    category: &str,
) {
    runs.extend(source_runs.map(|mut run| {
        set_default_sarif_category(&mut run, category);
        run
    }));
}

/// Give `run` the SARIF category `category` when it has no id.
pub fn set_default_sarif_category(run: &mut Value, category: &str) {
    if let Some(object) = run.as_object_mut()
        && object
            .get("automationDetails")
            .and_then(|details| details.get("id"))
            .is_none()
    {
        object.insert(
            "automationDetails".to_string(),
            serde_json::json!({ "id": category }),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNLOCATED: SarifFindingInput<'static> =
        SarifFindingInput::new("", "", "", "", None, None);

    #[test]
    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn snippet_cache_gives_no_line_for_a_file_outside_the_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root).expect("mkdir");
        let outside = dir.path().join("other.ts");
        std::fs::write(&outside, "export const value = 1;\n").expect("write");
        std::os::unix::fs::symlink(&outside, root.join("linked.ts")).expect("link");
        std::fs::write(root.join("own.ts"), "export const own = 1;\n").expect("write");

        let mut cache = SarifSourceSnippetCache::with_root(&root);
        assert_eq!(cache.line(&outside, 1), None);
        assert_eq!(cache.line(Path::new("linked.ts"), 1), None);
        assert_eq!(
            cache.line(Path::new("own.ts"), 1).as_deref(),
            Some("export const own = 1;")
        );
    }

    #[test]
    fn extend_sarif_runs_with_category_sets_missing_ids_only() {
        let sarif = serde_json::json!({
            "runs": [
                { "results": [] },
                { "automationDetails": { "id": "kept" }, "results": [] },
            ]
        });
        let mut runs = Vec::new();
        extend_sarif_runs_with_category(&mut runs, &sarif, SARIF_CATEGORY_DEAD_CODE);

        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0]["automationDetails"]["id"], SARIF_CATEGORY_DEAD_CODE);
        assert_eq!(runs[1]["automationDetails"]["id"], "kept");
    }

    #[test]
    fn sarif_categories_differ_before_the_last_slash() {
        let ids = [
            SARIF_CATEGORY_DEAD_CODE,
            SARIF_CATEGORY_DUPLICATION,
            SARIF_CATEGORY_HEALTH,
            SARIF_CATEGORY_MUTATION,
            SARIF_CATEGORY_AUDIT_DEAD_CODE,
            SARIF_CATEGORY_AUDIT_DUPLICATION,
            SARIF_CATEGORY_AUDIT_HEALTH,
            SARIF_CATEGORY_AUDIT_DIFF_RISK,
        ];
        let mut categories: Vec<&str> = ids
            .iter()
            .map(|id| id.rsplit_once('/').map_or("", |(category, _)| category))
            .collect();
        categories.sort_unstable();
        categories.dedup();
        assert_eq!(categories.len(), ids.len(), "{ids:?}");
    }

    #[test]
    fn sarif_result_includes_location_and_fingerprints() {
        let result = build_sarif_result(SarifResultInput {
            rule_id: "fallow/test",
            level: "warning",
            message: "description",
            uri: "src/app.ts",
            region: Some((7, 3)),
            snippet: Some("  export const value = 1;  "),
        });

        assert_eq!(result["ruleId"], "fallow/test");
        assert_eq!(
            result["locations"][0]["physicalLocation"]["region"]["startLine"],
            7
        );
        assert!(result["partialFingerprints"][SARIF_FINGERPRINT_KEY].is_string());
        assert!(result["partialFingerprints"][GHAS_SARIF_FINGERPRINT_KEY].is_string());
    }

    fn fingerprint_of(result: &Value) -> &str {
        result["partialFingerprints"][SARIF_FINGERPRINT_KEY]
            .as_str()
            .expect("fingerprint")
    }

    /// A one-line re-export barrel, a one-line enum, and a compact
    /// `package.json` all put two findings of one rule on one source line, so
    /// the snippet is identical and only the column tells them apart. GitHub
    /// code scanning keys alert identity on this value, so a shared value is a
    /// lost alert.
    #[test]
    fn two_findings_on_one_line_get_different_fingerprints() {
        let at_column = |col: u32| {
            build_sarif_result(SarifResultInput {
                rule_id: "fallow/unused-export",
                level: "warning",
                message: "Re-export is never imported by other modules",
                uri: "src/barrel.ts",
                region: Some((1, col)),
                snippet: Some("export { alpha, beta } from './m';"),
            })
        };

        assert_ne!(
            fingerprint_of(&at_column(10)),
            fingerprint_of(&at_column(17))
        );
    }

    /// `fallow report --from` renders a report without typed findings from raw
    /// paths. The expected value is the output of fallow 3.59.1.
    #[test]
    fn a_raw_path_keeps_the_fingerprint_of_the_released_versions() {
        let result = build_sarif_result(SarifResultInput {
            rule_id: "fallow/unused-file",
            level: "error",
            message: "File is not reachable from any entry point",
            uri: "src/[id]/a b.ts",
            region: None,
            snippet: None,
        });

        assert_eq!(
            result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "src/%5Bid%5D/a%20b.ts"
        );
        assert_eq!(fingerprint_of(&result), "7620826d1b278dfb");
    }

    /// The column is the only position in the fingerprint: a snippet that
    /// survives an edit above it has to keep its identity, or every open alert
    /// on the file below the edit closes and reopens.
    #[test]
    fn moving_a_finding_to_another_line_keeps_its_fingerprint() {
        let at_line = |line: u32| {
            build_sarif_result(SarifResultInput {
                rule_id: "fallow/unused-export",
                level: "warning",
                message: "Export is never imported by other modules",
                uri: "src/lib.ts",
                region: Some((line, 14)),
                snippet: Some("export const alpha = 1;"),
            })
        };

        assert_eq!(fingerprint_of(&at_line(3)), fingerprint_of(&at_line(41)));
    }

    /// Two byte-identical declarations in one file leave the snippet and the
    /// column identical, so position alone cannot separate them.
    #[test]
    fn identical_results_are_separated_by_occurrence() {
        let result = || {
            build_sarif_result(SarifResultInput {
                rule_id: "fallow/duplicate-export",
                level: "warning",
                message: "Export 'Video' appears in multiple modules",
                uri: "src/types.ts",
                region: Some((309, 18)),
                snippet: Some("export type Video = {"),
            })
        };
        let mut results = vec![result(), result(), result()];
        let first_before = fingerprint_of(&results[0]).to_owned();

        ensure_unique_result_fingerprints(&mut results);

        assert_eq!(
            fingerprint_of(&results[0]),
            first_before,
            "the first occurrence keeps the identity an existing alert was opened under"
        );
        let unique: std::collections::BTreeSet<&str> = results.iter().map(fingerprint_of).collect();
        assert_eq!(unique.len(), 3, "{results:?}");
        for result in &results {
            assert_eq!(
                result["partialFingerprints"][SARIF_FINGERPRINT_KEY],
                result["partialFingerprints"][GHAS_SARIF_FINGERPRINT_KEY],
                "both keys name the same alert"
            );
        }
    }

    /// Finding ids are unique by construction, so the uniqueness pass rewrites
    /// only the two location-based keys and keeps each `finding_id` key.
    #[test]
    fn the_uniqueness_pass_keeps_the_finding_id_key() {
        let result = |finding_id: &str| {
            build_sarif_finding(&SarifFindingInput {
                rule_id: "fallow/unused-class-member",
                level: "warning",
                message: "Class member 'run' is never used",
                uri: "src/service.ts",
                region: Some((4, 3)),
                snippet: Some("run() {}"),
                finding_id: Some(finding_id),
                ..UNLOCATED
            })
        };
        let ids = [
            "dc1:unused-class-member:0123456789abcdef",
            "dc1:unused-class-member:0123456789abcdef~1",
        ];
        let mut results = ids.map(result).to_vec();

        ensure_unique_result_fingerprints(&mut results);

        assert_ne!(
            fingerprint_of(&results[0]),
            fingerprint_of(&results[1]),
            "the pass must still separate the location-based keys"
        );
        for (result, id) in results.iter().zip(ids) {
            assert_eq!(result["partialFingerprints"][SARIF_FINDING_ID_KEY], id);
        }
    }

    /// The `finding_id` key is additive: every other byte of the result stays
    /// the same, so GitHub code scanning keeps each existing alert.
    #[test]
    fn a_finding_id_adds_one_key_and_keeps_the_rest() {
        let result = |finding_id: Option<&str>| {
            build_sarif_finding(&SarifFindingInput {
                rule_id: "fallow/unused-export",
                level: "warning",
                message: "Export 'helper' is never imported by other modules",
                uri: "src/utils.ts",
                region: Some((3, 14)),
                snippet: Some("export const helper = 1;"),
                finding_id,
                ..UNLOCATED
            })
        };
        let without = result(None);
        let mut with = result(Some("dc1:unused-export:0123456789abcdef"));

        assert!(
            without["partialFingerprints"]
                .get(SARIF_FINDING_ID_KEY)
                .is_none()
        );
        let removed = with["partialFingerprints"]
            .as_object_mut()
            .and_then(|prints| prints.remove(SARIF_FINDING_ID_KEY));
        assert_eq!(
            removed,
            Some(Value::from("dc1:unused-export:0123456789abcdef"))
        );
        assert_eq!(with, without);
    }

    /// A run whose results already differ must come out byte-identical, so the
    /// pass never churns an alert that was already unique.
    #[test]
    fn distinct_results_are_left_alone() {
        let mut results = vec![
            build_sarif_result(SarifResultInput {
                rule_id: "fallow/unused-export",
                level: "warning",
                message: "Export 'alpha' is never imported by other modules",
                uri: "src/lib.ts",
                region: Some((1, 14)),
                snippet: Some("export const alpha = 1;"),
            }),
            build_sarif_result(SarifResultInput {
                rule_id: "fallow/unused-export",
                level: "warning",
                message: "Export 'beta' is never imported by other modules",
                uri: "src/lib.ts",
                region: Some((2, 14)),
                snippet: Some("export const beta = 2;"),
            }),
        ];
        let before = results.clone();

        ensure_unique_result_fingerprints(&mut results);

        assert_eq!(results, before);
    }

    #[test]
    fn sarif_finding_omits_empty_properties() {
        let finding = build_sarif_finding(&SarifFindingInput {
            rule_id: "fallow/unused-file",
            level: "error",
            message: "File is unreachable",
            uri: "src/unused.ts",
            region: None,
            snippet: None,
            finding_id: None,
            ..UNLOCATED
        });

        assert!(finding.get("properties").is_none());
    }

    #[test]
    fn append_sarif_findings_attaches_snippet_and_properties() {
        let temp = tempfile::tempdir().expect("tempdir");
        let source = temp.path().join("src.ts");
        std::fs::write(&source, "\nexport const unused = 1;\n").expect("write source");
        let mut snippets = SarifSourceSnippetCache::default();
        let mut results = Vec::new();
        let mut collect =
            |finding: SarifFindingInput<'_>| results.push(build_sarif_finding(&finding));
        let mut finding = fallow_types::output_dead_code::UnusedFileFinding::with_actions(
            fallow_types::results::UnusedFile { path: source },
        );
        finding.finding_id = Some("dc1:unused-file:0123456789abcdef".to_owned());

        append_sarif_findings(
            &mut SarifResultSink::new(&mut collect),
            std::slice::from_ref(&finding),
            &mut snippets,
            |finding| SarifFindingFields {
                rule_id: "fallow/unused-export",
                level: "warning",
                message: "Export is never imported".to_string(),
                uri: "src.ts".to_string(),
                region: Some((2, 1)),
                source_path: Some(finding.file.path.clone()),
                properties: Some(serde_json::json!({ "is_re_export": true })),
            },
        );

        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["ruleId"], "fallow/unused-export");
        assert_eq!(results[0]["properties"]["is_re_export"], true);
        assert!(results[0]["partialFingerprints"][SARIF_FINGERPRINT_KEY].is_string());
        assert_eq!(
            results[0]["partialFingerprints"][SARIF_FINDING_ID_KEY],
            "dc1:unused-file:0123456789abcdef"
        );
    }

    #[test]
    fn sarif_rule_omits_optional_docs_when_absent() {
        let rule = build_sarif_rule(SarifRuleInput {
            id: "fallow/test",
            short_description: "short",
            level: "warning",
            full_description: None,
            help_uri: None,
        });

        assert!(rule.get("fullDescription").is_none());
        assert!(rule.get("helpUri").is_none());
    }

    #[test]
    fn sarif_document_uses_supplied_version() {
        let document = build_sarif_document(
            SarifDocumentInput {
                rules: Vec::new(),
                tool_version: "1.2.3",
            },
            |_| {},
        )
        .to_value();

        assert_eq!(document["version"], "2.1.0");
        assert_eq!(document["runs"][0]["tool"]["driver"]["version"], "1.2.3");
    }
}
