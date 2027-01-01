//! Projects one finding to its v4 wire JSON row without a `Value` tree.
//!
//! The finding serializes once, as compact JSON, into a reused buffer. One
//! scan of those bytes finds the fields that [`crate::wire`] needs for the
//! rule, the location, the severity and the `finding_id`. The scan is not
//! generic, so a new finding type adds only its own serializer.

use std::borrow::Cow;
use std::io::Write;
use std::ops::Range;

use memchr::{memchr, memchr2};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::json_writer::{JsonOut, write_compact};
use crate::wire::{
    ExplicitFindingId, NAME_KEYS, PATH_KEYS, SITE_ARRAY_KEYS, complexity_rule_code,
    resolve_wire_severity, styling_rule_code, write_wire_finding_id,
};

/// Callback for patching a finding's `actions` array when harmonization,
/// config-fixable duplication, or lean stripping is active.
pub type ActionPatchFn = fn(&mut Value, Option<&str>, bool, Option<&Map<String, Value>>);

/// Reusable buffers shared across all findings of a streamed report.
pub struct RowScratch {
    row: JsonOut<'static>,
    /// The `actions` array of the previous row. Most rows of one rule repeat
    /// it, and then the scan skips it with one comparison.
    last_actions: Vec<u8>,
    finding_id: String,
    cached_unused_file_actions: Option<(String, Vec<u8>)>,
    cached_caveats: Option<(
        Vec<fallow_types::output_dead_code::ReachabilityCaveat>,
        Vec<u8>,
    )>,
}

impl RowScratch {
    pub(crate) fn new() -> Self {
        Self {
            row: JsonOut::memory(1024),
            last_actions: Vec::new(),
            finding_id: String::with_capacity(64),
            cached_unused_file_actions: None,
            cached_caveats: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Compile-time key sync checks with crate::wire
// ---------------------------------------------------------------------------

const fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

const fn table_matches(keys: &[&str], expected: &[&[u8]]) -> bool {
    if keys.len() != expected.len() {
        return false;
    }
    let mut i = 0;
    while i < keys.len() {
        if !bytes_eq(keys[i].as_bytes(), expected[i]) {
            return false;
        }
        i += 1;
    }
    true
}

const _: () = assert!(table_matches(
    PATH_KEYS,
    &[
        b"path",
        b"file",
        b"package_json",
        b"package_json_path",
        b"source",
        b"from",
        b"manifest",
        b"from_path",
    ]
));

const _: () = assert!(table_matches(
    NAME_KEYS,
    &[
        b"name",
        b"symbol",
        b"value",
        b"export_name",
        b"dependency",
        b"prop",
        b"prop_name",
    ]
));

const _: () = assert!(table_matches(
    SITE_ARRAY_KEYS,
    &[
        b"instances",
        b"locations",
        b"edges",
        b"import_sites",
        b"declarations",
        b"imported_from",
        b"used_in",
        b"hops",
    ]
));

// ---------------------------------------------------------------------------
// Scan of one compact JSON row
// ---------------------------------------------------------------------------

/// Most keys and many values end within this length. A plain loop finds their
/// end with fewer instructions than a call of `memchr2`.
const SHORT_STRING_BYTES: usize = 16;

/// The index after the string that starts at `start`.
fn string_end(json: &[u8], start: usize) -> usize {
    let mut at = start + 1;
    let short_end = json.len().min(at + SHORT_STRING_BYTES);
    while at < short_end {
        match json[at] {
            b'"' => return at + 1,
            b'\\' => break,
            _ => at += 1,
        }
    }
    while let Some(next) = memchr2(b'"', b'\\', &json[at..]) {
        at += next + 1;
        if json[at - 1] == b'"' {
            return at;
        }
        at += 1;
    }
    json.len()
}

/// The index after the value that starts at `start`.
fn value_end(json: &[u8], start: usize) -> usize {
    match json.get(start) {
        Some(b'"') => string_end(json, start),
        Some(b'{' | b'[') => container_end(json, start),
        _ => {
            let mut at = start;
            while at < json.len() {
                if matches!(json[at], b',' | b'}' | b']') {
                    return at;
                }
                at += 1;
            }
            json.len()
        }
    }
}

/// The index after the object or the array that starts at `start`.
fn container_end(json: &[u8], start: usize) -> usize {
    let mut depth = 0_usize;
    let mut at = start;
    while let Some(&byte) = json.get(at) {
        match byte {
            b'"' => {
                at = string_end(json, at);
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' if depth == 1 => return at + 1,
            b'}' | b']' => depth -= 1,
            _ => {}
        }
        at += 1;
    }
    at
}

/// One member of an object: the range of the whole member, its key without
/// quotes, the range of its value, and whether its value matched the cached
/// `known` array slice.
struct Member<'a> {
    range: Range<usize>,
    key: &'a [u8],
    value: Range<usize>,
    matched_known: bool,
}

/// The members of the object that starts at `start`. No members for another
/// kind of value.
fn members(json: &[u8], start: usize) -> impl Iterator<Item = Member<'_>> {
    members_with_known_array(json, start, &[])
}

/// The members of the object that starts at `start`. The scan does not read
/// the content of a value that equals `known`, which is empty or a complete
/// JSON array.
fn members_with_known_array<'a>(
    json: &'a [u8],
    start: usize,
    known: &[u8],
) -> impl Iterator<Item = Member<'a>> {
    let mut at = if json.get(start) == Some(&b'{') {
        start + 1
    } else {
        json.len()
    };
    std::iter::from_fn(move || {
        if json.get(at) != Some(&b'"') {
            return None;
        }
        let key_end = string_end(json, at);
        let value = key_end + 1;
        let matched_known =
            !known.is_empty() && json.get(value) == Some(&b'[') && json[value..].starts_with(known);
        let end = if matched_known {
            value + known.len()
        } else {
            value_end(json, value)
        };
        let member = Member {
            range: at..end,
            key: &json[at + 1..key_end - 1],
            value: value..end,
            matched_known,
        };
        at = if json.get(end) == Some(&b',') {
            end + 1
        } else {
            json.len()
        };
        Some(member)
    })
}

/// The range of the first element of the array at `array`.
fn first_element(json: &[u8], array: &Range<usize>) -> Option<Range<usize>> {
    let start = array.start + 1;
    (json[array.start] == b'[' && json[start] != b']').then(|| start..value_end(json, start))
}

/// A JSON string in the row, with its quotes.
#[derive(Clone, Copy)]
struct Text {
    start: usize,
    end: usize,
}

impl Text {
    fn at(json: &[u8], value: &Range<usize>) -> Option<Self> {
        (json[value.start] == b'"').then_some(Self {
            start: value.start,
            end: value.end,
        })
    }

    fn read(self, json: &[u8]) -> Cow<'_, str> {
        let quoted = &json[self.start..self.end];
        let content = &quoted[1..quoted.len() - 1];
        if memchr(b'\\', content).is_none()
            && let Ok(text) = std::str::from_utf8(content)
        {
            return Cow::Borrowed(text);
        }
        Cow::Owned(serde_json::from_slice(quoted).unwrap_or_default())
    }
}

/// A JSON unsigned integer in the row with its parsed value and byte range.
#[derive(Clone, Copy)]
struct Unsigned {
    value: u64,
    start: usize,
    end: usize,
}

/// Parse a JSON number without a sign, a fraction or an exponent.
fn unsigned(json: &[u8], value: &Range<usize>) -> Option<Unsigned> {
    let bytes = &json[value.clone()];
    if bytes.is_empty() {
        return None;
    }
    let mut number = 0_u64;
    for &byte in bytes {
        let digit = byte.is_ascii_digit().then(|| u64::from(byte - b'0'))?;
        number = number.checked_mul(10)?.checked_add(digit)?;
    }
    Some(Unsigned {
        value: number,
        start: value.start,
        end: value.end,
    })
}

/// The fields that can anchor a finding to a source position.
#[derive(Clone, Copy, Default)]
struct Site {
    paths: [Option<Text>; 8],
    /// The site itself is a string.
    text: Option<Text>,
    line: Option<Unsigned>,
    start_line: Option<Unsigned>,
    col: Option<Unsigned>,
    start_col: Option<Unsigned>,
}

impl Site {
    fn read(json: &[u8], value: &Range<usize>) -> Self {
        let mut site = Self {
            text: Text::at(json, value),
            ..Self::default()
        };
        for member in members(json, value.start) {
            site.record(json, &member);
        }
        site
    }

    fn record(&mut self, json: &[u8], member: &Member<'_>) {
        let value = &member.value;
        match member.key {
            b"line" => self.line = unsigned(json, value),
            b"start_line" => self.start_line = unsigned(json, value),
            b"col" => self.col = unsigned(json, value),
            b"start_col" => self.start_col = unsigned(json, value),
            b"path" => self.paths[0] = Text::at(json, value),
            b"file" => self.paths[1] = Text::at(json, value),
            b"package_json" => self.paths[2] = Text::at(json, value),
            b"package_json_path" => self.paths[3] = Text::at(json, value),
            b"source" => self.paths[4] = Text::at(json, value),
            b"from" => self.paths[5] = Text::at(json, value),
            b"manifest" => self.paths[6] = Text::at(json, value),
            b"from_path" => self.paths[7] = Text::at(json, value),
            _ => {}
        }
    }
}

/// The `finding_id` of the row.
#[derive(Clone, Copy, Default)]
enum OwnId {
    #[default]
    Absent,
    NotText,
    Text(Text),
}

/// The fields of a row that the wire rules read.
#[derive(Default)]
struct RowFields {
    root: Site,
    /// The first element of the site array with the lowest rank.
    site: Option<(usize, Site)>,
    first_file: Option<Text>,
    names: [Option<Text>; 7],
    effective_severity: Option<Text>,
    severity: Option<Text>,
    fingerprint: Option<Text>,
    problem: Option<Text>,
    token: Option<Text>,
    exceeded: Option<Text>,
    code: Option<Text>,
    missing_reason: bool,
    finding_id: OwnId,
    actions: Option<Range<usize>>,
    actions_matched_last: bool,
    /// The members of `details`: the row without `actions` and `finding_id`,
    /// which leaves at most three runs.
    details: [Range<usize>; 3],
}

/// The `hops` of a `chain` object rank after every site array of the row.
const CHAIN_RANK: usize = SITE_ARRAY_KEYS.len();

impl RowFields {
    fn read(json: &[u8], last_actions: &[u8]) -> Self {
        let mut fields = Self::default();
        let mut run = 0;
        for member in members_with_known_array(json, 0, last_actions) {
            match member.key {
                b"actions" => {
                    fields.actions_matched_last = member.matched_known;
                    fields.actions = (json[member.value.start] == b'[').then_some(member.value);
                }
                b"finding_id" => {
                    fields.finding_id =
                        Text::at(json, &member.value).map_or(OwnId::NotText, OwnId::Text);
                }
                _ => {
                    let details = &mut fields.details[run];
                    if details.end == 0 {
                        details.start = member.range.start;
                    }
                    details.end = member.range.end;
                    fields.record(json, &member);
                    continue;
                }
            }
            if fields.details[run].end != 0 {
                run += 1;
            }
        }
        fields
    }

    fn record_chain(&mut self, json: &[u8], value: &Range<usize>) {
        if let Some(hops) = members(json, value.start).find(|hops| hops.key == b"hops") {
            self.record_site(json, CHAIN_RANK, &hops.value);
        }
    }

    fn record(&mut self, json: &[u8], member: &Member<'_>) {
        let value = &member.value;
        match member.key {
            b"chain" => self.record_chain(json, value),
            b"files" => {
                self.first_file =
                    first_element(json, value).and_then(|first| Text::at(json, &first));
            }
            b"effective_severity" => self.effective_severity = Text::at(json, value),
            b"severity" => self.severity = Text::at(json, value),
            b"fingerprint" => self.fingerprint = Text::at(json, value),
            b"problem" => self.problem = Text::at(json, value),
            b"token" => self.token = Text::at(json, value),
            b"exceeded" => self.exceeded = Text::at(json, value),
            b"code" => self.code = Text::at(json, value),
            b"missing_reason" => self.missing_reason = json[value.start] == b't',
            // SITE_ARRAY_KEYS
            b"instances" => self.record_site(json, 0, value),
            b"locations" => self.record_site(json, 1, value),
            b"edges" => self.record_site(json, 2, value),
            b"import_sites" => self.record_site(json, 3, value),
            b"declarations" => self.record_site(json, 4, value),
            b"imported_from" => self.record_site(json, 5, value),
            b"used_in" => self.record_site(json, 6, value),
            b"hops" => self.record_site(json, 7, value),
            // NAME_KEYS
            b"name" => self.names[0] = Text::at(json, value),
            b"symbol" => self.names[1] = Text::at(json, value),
            b"value" => self.names[2] = Text::at(json, value),
            b"export_name" => self.names[3] = Text::at(json, value),
            b"dependency" => self.names[4] = Text::at(json, value),
            b"prop" => self.names[5] = Text::at(json, value),
            b"prop_name" => self.names[6] = Text::at(json, value),
            // Root site keys
            b"line" => self.root.line = unsigned(json, value),
            b"start_line" => self.root.start_line = unsigned(json, value),
            b"col" => self.root.col = unsigned(json, value),
            b"start_col" => self.root.start_col = unsigned(json, value),
            b"path" => self.root.paths[0] = Text::at(json, value),
            b"file" => self.root.paths[1] = Text::at(json, value),
            b"package_json" => self.root.paths[2] = Text::at(json, value),
            b"package_json_path" => self.root.paths[3] = Text::at(json, value),
            b"source" => self.root.paths[4] = Text::at(json, value),
            b"from" => self.root.paths[5] = Text::at(json, value),
            b"manifest" => self.root.paths[6] = Text::at(json, value),
            b"from_path" => self.root.paths[7] = Text::at(json, value),
            _ => {}
        }
    }

    fn record_site(&mut self, json: &[u8], rank: usize, array: &Range<usize>) {
        if self.site.as_ref().is_none_or(|(known, _)| rank < *known)
            && let Some(first) = first_element(json, array)
        {
            self.site = Some((rank, Site::read(json, &first)));
        }
    }

    fn location(&self) -> (Option<Text>, Option<Unsigned>, Option<Unsigned>) {
        let site = self.site.as_ref().map_or(&self.root, |(_, site)| site);
        let path = site
            .paths
            .iter()
            .zip(&self.root.paths)
            .find_map(|(own, root)| own.or(*root))
            .or(self.first_file)
            .or(site.text);
        (
            path,
            site.line.or(site.start_line),
            site.col.or(site.start_col),
        )
    }
}

// ---------------------------------------------------------------------------
// Row writers
// ---------------------------------------------------------------------------

fn put(out: &mut JsonOut<'_>, bytes: &[u8]) -> Result<(), serde_json::Error> {
    out.write_all(bytes).map_err(serde_json::Error::io)
}

/// Emit one compact v4 wire JSON finding directly to `out` using the shared
/// rules in [`crate::wire`] and zero intermediate `Value` DOMs.
#[expect(
    clippy::too_many_arguments,
    reason = "threads kind, rule key, scratch buffers, and optional action overlays directly"
)]
pub fn write_compact_wire_row<T: Serialize>(
    out: &mut JsonOut<'_>,
    scratch: &mut RowScratch,
    kind: &str,
    key: &str,
    default_rule: &str,
    item: &T,
    harmonized_comment: Option<&str>,
    config_fixable_dup: bool,
    lean_shared: Option<&Map<String, Value>>,
    patch_actions: ActionPatchFn,
) -> Result<(), serde_json::Error> {
    scratch.row.clear();
    write_compact(&mut scratch.row, item)?;
    write_projected_row(
        out,
        scratch,
        kind,
        key,
        default_rule,
        harmonized_comment,
        config_fixable_dup,
        lean_shared,
        patch_actions,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "non-generic helper keeps row projection out of per-type monomorphizations"
)]
fn write_projected_row(
    out: &mut JsonOut<'_>,
    scratch: &mut RowScratch,
    kind: &str,
    key: &str,
    default_rule: &str,
    harmonized_comment: Option<&str>,
    config_fixable_dup: bool,
    lean_shared: Option<&Map<String, Value>>,
    patch_actions: ActionPatchFn,
) -> Result<(), serde_json::Error> {
    let json = scratch.row.bytes();
    let fields = RowFields::read(json, &scratch.last_actions);
    let rule = row_rule(json, &fields, kind, key, default_rule);
    write_row_head(out, &mut scratch.finding_id, json, &fields, kind, &rule)?;

    put(out, b",\"actions\":")?;
    match &fields.actions {
        None => put(out, b"[]")?,
        Some(actions)
            if harmonized_comment.is_some()
                || config_fixable_dup
                || lean_shared.is_some_and(|shared| !shared.is_empty()) =>
        {
            let mut actions: Value = serde_json::from_slice(&json[actions.clone()])?;
            patch_actions(
                &mut actions,
                harmonized_comment,
                config_fixable_dup,
                lean_shared,
            );
            write_compact(out, &actions)?;
        }
        Some(actions) => put(out, &json[actions.clone()])?,
    }
    put(out, b",\"details\":{")?;
    for (index, run) in fields.details.iter().enumerate() {
        if run.end == 0 {
            break;
        }
        if index > 0 {
            put(out, b",")?;
        }
        put(out, &json[run.clone()])?;
    }
    if !fields.actions_matched_last
        && let Some(actions) = &fields.actions
    {
        scratch.last_actions.clear();
        scratch
            .last_actions
            .extend_from_slice(&json[actions.clone()]);
    }
    put(out, b"}}")
}

/// The rule of a row whose family reports more than one rule.
fn row_rule<'a>(
    json: &'a [u8],
    fields: &RowFields,
    kind: &str,
    key: &str,
    default_rule: &'a str,
) -> Cow<'a, str> {
    match (kind, key) {
        ("health", "findings") => Cow::Borrowed(
            fields
                .exceeded
                .and_then(|text| complexity_rule_code(text.read(json).as_ref()))
                .unwrap_or(default_rule),
        ),
        ("health", "styling_findings") => match fields.code.map(|text| text.read(json)) {
            Some(code) if styling_rule_code(&code).is_some() => code,
            _ => Cow::Borrowed(default_rule),
        },
        (_, "stale_suppressions") if fields.missing_reason => {
            Cow::Borrowed("missing-suppression-reason")
        }
        _ => Cow::Borrowed(default_rule),
    }
}

/// Write `rule`, `finding_id`, `severity` and `location` at the start of a row.
fn write_row_head(
    out: &mut JsonOut<'_>,
    finding_id: &mut String,
    json: &[u8],
    fields: &RowFields,
    kind: &str,
    rule: &str,
) -> Result<(), serde_json::Error> {
    let read = |text: Option<Text>| text.map(|text| text.read(json));
    let (path, line, col) = fields.location();
    let effective_severity = read(fields.effective_severity);
    let own_severity = read(fields.severity);
    let severity = resolve_wire_severity(
        kind,
        rule,
        effective_severity.as_deref(),
        own_severity.as_deref(),
    );

    finding_id.clear();
    let own_id;
    let explicit_id = match fields.finding_id {
        OwnId::Absent => ExplicitFindingId::Absent,
        OwnId::NotText => ExplicitFindingId::Blank,
        OwnId::Text(text) => {
            own_id = text.read(json);
            ExplicitFindingId::Present(&own_id)
        }
    };
    write_wire_finding_id(
        finding_id,
        rule,
        &read(path).unwrap_or(Cow::Borrowed(".")),
        &read(fields.names.iter().find_map(|name| *name)).unwrap_or_default(),
        line.map(|n| n.value),
        col.map(|n| n.value),
        explicit_id,
        read(fields.fingerprint).as_deref(),
        read(fields.problem).as_deref(),
        read(fields.token).as_deref(),
    );

    put(out, b"{\"rule\":")?;
    write_json_str(out, rule)?;
    put(out, b",\"finding_id\":")?;
    write_json_str(out, finding_id)?;
    put(out, b",\"severity\":")?;
    write_json_str(out, severity)?;
    put(out, b",\"location\":{\"path\":")?;
    put(
        out,
        path.map_or(&b"\".\""[..], |path| &json[path.start..path.end]),
    )?;
    if let Some(line) = line {
        put(out, b",\"line\":")?;
        put(out, &json[line.start..line.end])?;
    }
    if let Some(col) = col {
        put(out, b",\"col\":")?;
        put(out, &json[col.start..col.end])?;
    }
    put(out, b"}")
}

fn compact_bytes<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, serde_json::Error> {
    let mut out = JsonOut::memory(256);
    write_compact(&mut out, value)?;
    Ok(out.into_bytes())
}

fn standard_unused_file_fix_note(actions: &[fallow_types::output::FindingAction]) -> Option<&str> {
    use fallow_types::output::{FindingAction, FixActionType, SuppressFileKind};
    match actions {
        [
            FindingAction::Fix(fix),
            FindingAction::SuppressFile(suppress),
        ] if fix.kind == FixActionType::DeleteFile
            && !fix.auto_fixable
            && fix.description == "Delete this file"
            && fix.available_in_catalogs.is_none()
            && fix.suggested_target.is_none()
            && suppress.kind == SuppressFileKind::SuppressFile
            && !suppress.auto_fixable
            && suppress.description
                == "Suppress with a file-level comment at the top of the file"
            && suppress.comment == "// fallow-ignore-file unused-file" =>
        {
            fix.note.as_deref()
        }
        _ => None,
    }
}

fn write_unused_file_actions(
    writer: &mut JsonOut<'_>,
    scratch: &mut RowScratch,
    actions: &[fallow_types::output::FindingAction],
    prefix: &crate::json_paths::RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    if let Some(note) = standard_unused_file_fix_note(actions) {
        if let Some((cached_note, cached_bytes)) = &scratch.cached_unused_file_actions
            && cached_note == note
        {
            return put(writer, cached_bytes);
        }
        let bytes = compact_bytes(&crate::json_paths_stream::relative(actions, prefix))?;
        put(writer, &bytes)?;
        scratch.cached_unused_file_actions = Some((note.to_owned(), bytes));
        Ok(())
    } else {
        write_compact(writer, &crate::json_paths_stream::relative(actions, prefix))
    }
}

fn write_json_str(writer: &mut JsonOut<'_>, s: &str) -> Result<(), serde_json::Error> {
    // `count` reads every byte, so the compiler can use vector instructions.
    let escapes = s
        .bytes()
        .filter(|byte| matches!(byte, 0..=0x1f | b'"' | b'\\'))
        .count();
    if escapes > 0 {
        write_compact(writer, s)
    } else {
        put(writer, b"\"")?;
        put(writer, s.as_bytes())?;
        put(writer, b"\"")
    }
}

fn write_confidence(
    writer: &mut JsonOut<'_>,
    item: &fallow_types::output_dead_code::UnusedFileFinding,
) -> Result<(), serde_json::Error> {
    if let Some(confidence) = item.confidence {
        put(writer, b",\"confidence\":")?;
        write_compact(writer, &confidence)?;
    }
    if !item.confidence_reasons.is_empty() {
        put(writer, b",\"confidence_reasons\":")?;
        write_compact(writer, &item.confidence_reasons)?;
    }
    Ok(())
}

/// Emit one compact v4 wire JSON row for an `UnusedFileFinding` directly to
/// `writer` without the row buffer and its scan.
pub fn write_compact_unused_file_row(
    writer: &mut JsonOut<'_>,
    scratch: &mut RowScratch,
    kind: &str,
    item: &fallow_types::output_dead_code::UnusedFileFinding,
    prefix: &crate::json_paths::RootPrefix<'_>,
) -> Result<(), serde_json::Error> {
    let owned_norm;
    let norm_path: &str = match item.file.path.to_str() {
        Some(s) if !s.contains('\\') => s,
        _ => {
            owned_norm = item.file.path.to_string_lossy().replace('\\', "/");
            &owned_norm
        }
    };
    let rel_path_cow = crate::json_paths::strip_root_prefix_str(norm_path, prefix);
    let rel_path: &str = rel_path_cow.as_ref();
    let eff_sev = item.effective_severity.map(|s| match s {
        fallow_types::output_dead_code::EffectiveSeverity::Error => "error",
        fallow_types::output_dead_code::EffectiveSeverity::Warn => "warn",
    });
    let severity = resolve_wire_severity(kind, "unused-file", eff_sev, None);
    let stripped_id = item
        .finding_id
        .as_deref()
        .map(|id| crate::json_paths::strip_root_prefix_str(id, prefix));
    let explicit_id = match stripped_id.as_deref() {
        None => ExplicitFindingId::Absent,
        Some("") => ExplicitFindingId::Blank,
        Some(id) => ExplicitFindingId::Present(id),
    };

    scratch.finding_id.clear();
    write_wire_finding_id(
        &mut scratch.finding_id,
        "unused-file",
        rel_path,
        "",
        None,
        None,
        explicit_id,
        None,
        None,
        None,
    );

    put(writer, b"{\"rule\":\"unused-file\",\"finding_id\":")?;
    write_json_str(writer, scratch.finding_id.as_str())?;
    put(writer, b",\"severity\":\"")?;
    put(writer, severity.as_bytes())?;
    put(writer, b"\",\"location\":{\"path\":")?;
    write_json_str(writer, rel_path)?;
    put(writer, b"},\"actions\":")?;
    write_unused_file_actions(writer, scratch, &item.actions, prefix)?;
    put(writer, b",\"details\":{\"path\":")?;
    write_json_str(writer, rel_path)?;
    if let Some(introduced) = item.introduced {
        put(writer, b",\"introduced\":")?;
        write_compact(writer, &introduced)?;
    }
    if let Some(sev) = eff_sev {
        put(writer, b",\"effective_severity\":\"")?;
        put(writer, sev.as_bytes())?;
        put(writer, b"\"")?;
    }
    if !item.reachability_caveats.is_empty() {
        put(writer, b",\"reachability_caveats\":")?;
        if let Some((cached_caveats, cached_bytes)) = &scratch.cached_caveats
            && cached_caveats.as_slice() == item.reachability_caveats.as_slice()
        {
            put(writer, cached_bytes)?;
        } else {
            let bytes = compact_bytes(&crate::json_paths_stream::relative(
                &item.reachability_caveats,
                prefix,
            ))?;
            put(writer, &bytes)?;
            scratch.cached_caveats = Some((item.reachability_caveats.clone(), bytes));
        }
    }
    write_confidence(writer, item)?;
    put(writer, b"}}")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn written(scratch: &mut RowScratch, kind: &str, key: &str, row: &Value) -> Value {
        let mut out = JsonOut::memory(0);
        write_compact_wire_row(
            &mut out,
            scratch,
            kind,
            key,
            "some-rule",
            row,
            None,
            false,
            None,
            |_, _, _, _| {},
        )
        .expect("write row");
        serde_json::from_slice(out.bytes()).expect("valid JSON")
    }

    /// The scan reads the bytes of a row. The projection of the same row as a
    /// tree is the reference for each position and identity rule. All rows share
    /// one scratch, and each row follows itself, so the scan meets `actions`
    /// that equal those of the previous row and `actions` that differ.
    #[test]
    fn the_scan_finds_the_same_fields_as_the_tree() {
        let mut rows = vec![
            json!({"path": "a \"b\" \\ c/é.ts", "line": 3, "col": 0, "name": "x\ny"}),
            json!({"actions": [{"comment": "], \"path\": \"no\""}], "path": "a.ts"}),
            json!({"actions": [{"comment": "], \"path\": \"no\""}, {}], "path": "b.ts", "line": 2}),
            json!({"line": 1, "finding_id": "f1:own", "file": "b.ts", "actions": []}),
            json!({"file": "b.ts", "finding_id": "", "fingerprint": "ignored"}),
            json!({"file": "b.ts", "finding_id": null, "fingerprint": "ignored"}),
            json!({"file": "b.ts", "fingerprint": "fp1", "problem": "p", "token": "t"}),
            json!({"instances": [{"file": "i.ts", "start_line": 4, "start_col": 2}], "path": "r.ts"}),
            json!({"locations": ["s.ts"], "hops": [{"path": "h.ts"}]}),
            json!({"chain": {"hops": [{"path": "c.ts", "line": 9}]}, "files": ["f.ts"]}),
            json!({"files": ["f.ts"], "export_name": "E", "symbol": "S"}),
            json!({"path": "a.ts", "effective_severity": "warn", "severity": "error"}),
            json!({"path": "a.ts", "missing_reason": true}),
            json!({"path": "a.ts", "exceeded": "cognitive"}),
            json!({"code": "css-token-drift", "exceeded": "crap", "path": "a.ts"}),
            json!({}),
        ];
        // A quote and a backslash at each side of the limit of the plain loop.
        rows.extend(
            (SHORT_STRING_BYTES - 3..SHORT_STRING_BYTES + 3).flat_map(|length| {
                let text = "x".repeat(length);
                [
                    json!({"path": text, "line": 1}),
                    json!({"path": format!("{text}\"\\"), "line": 1}),
                    json!({&text: text, "path": "a.ts"}),
                ]
            }),
        );
        let families = [
            ("dead-code", "unused_exports"),
            ("dead-code", "stale_suppressions"),
            ("health", "findings"),
            ("health", "styling_findings"),
        ];
        let mut scratch = RowScratch::new();
        for (kind, key) in families {
            for row in rows.iter().flat_map(|row| [row, row]) {
                let expected = crate::wire::project_finding(
                    kind,
                    key,
                    "some-rule",
                    row.clone(),
                    &mut crate::wire::Counts::new(),
                );
                let actual = written(&mut scratch, kind, key, row);
                assert_eq!(
                    actual.to_string(),
                    expected.to_string(),
                    "{kind}.{key} {row}"
                );
            }
        }
    }

    #[test]
    fn actions_and_finding_id_leave_three_detail_runs() {
        let row = json!({
            "a": 1,
            "actions": [{"type": "fix"}],
            "b": 2,
            "finding_id": "f1:keep",
            "c": 3,
        });
        let expected = crate::wire::project_finding(
            "dead-code",
            "unused_exports",
            "some-rule",
            row.clone(),
            &mut crate::wire::Counts::new(),
        );
        let actual = written(&mut RowScratch::new(), "dead-code", "unused_exports", &row);
        assert_eq!(actual.to_string(), expected.to_string());
    }
}
