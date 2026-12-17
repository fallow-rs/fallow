//! Single-pass streaming serializer for v4 `ReportRow` findings.
//!
//! Serializes any typed finding directly into reused byte scratch buffers while
//! extracting `location`, `severity`, `finding_id`, `actions`, and dynamic rule
//! discriminators, avoiding intermediate `serde_json::Value` allocations.

use std::io::{self, Write};

use fallow_types::identity::fnv1a64_parts;
use fallow_types::rules::Rule;
use serde::Serialize;
use serde::ser::{
    self, Impossible, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant, Serializer,
};
use serde_json::ser::{CompactFormatter, Formatter};

use crate::json_paths::{RootPrefix, VERBATIM_KEY, strip_root_prefix_str};
use crate::json_paths_stream::relative;

/// Pretty JSON formatter starting at a fixed indentation depth so nested
/// pre-serialized objects and arrays align identically to `serde_json::to_string_pretty`.
pub struct BasePrettyFormatter {
    current_indent: usize,
    has_value: bool,
}

impl BasePrettyFormatter {
    pub const fn new(base_depth: usize) -> Self {
        Self {
            current_indent: base_depth,
            has_value: false,
        }
    }
}

fn write_indent<W: Write + ?Sized>(writer: &mut W, n: usize) -> io::Result<()> {
    const SPACES: &[u8] = b"                                ";
    let mut rem = n * 2;
    while rem > 0 {
        let chunk = rem.min(SPACES.len());
        writer.write_all(&SPACES[..chunk])?;
        rem -= chunk;
    }
    Ok(())
}

impl Formatter for BasePrettyFormatter {
    #[inline]
    fn begin_array<W: Write + ?Sized>(&mut self, writer: &mut W) -> io::Result<()> {
        self.current_indent += 1;
        self.has_value = false;
        writer.write_all(b"[")
    }

    #[inline]
    fn end_array<W: Write + ?Sized>(&mut self, writer: &mut W) -> io::Result<()> {
        self.current_indent -= 1;
        if self.has_value {
            writer.write_all(b"\n")?;
            write_indent(writer, self.current_indent)?;
        }
        writer.write_all(b"]")
    }

    #[inline]
    fn begin_array_value<W: Write + ?Sized>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        writer.write_all(if first { b"\n" } else { b",\n" })?;
        write_indent(writer, self.current_indent)
    }

    #[inline]
    fn end_array_value<W: Write + ?Sized>(&mut self, _writer: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }

    #[inline]
    fn begin_object<W: Write + ?Sized>(&mut self, writer: &mut W) -> io::Result<()> {
        self.current_indent += 1;
        self.has_value = false;
        writer.write_all(b"{")
    }

    #[inline]
    fn end_object<W: Write + ?Sized>(&mut self, writer: &mut W) -> io::Result<()> {
        self.current_indent -= 1;
        if self.has_value {
            writer.write_all(b"\n")?;
            write_indent(writer, self.current_indent)?;
        }
        writer.write_all(b"}")
    }

    #[inline]
    fn begin_object_key<W: Write + ?Sized>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        writer.write_all(if first { b"\n" } else { b",\n" })?;
        write_indent(writer, self.current_indent)
    }

    #[inline]
    fn begin_object_value<W: Write + ?Sized>(&mut self, writer: &mut W) -> io::Result<()> {
        writer.write_all(b": ")
    }

    #[inline]
    fn end_object_value<W: Write + ?Sized>(&mut self, _writer: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}

/// Write any `Serialize` value to `writer` using compact or base-indented pretty JSON.
pub fn write_json_at_depth<W: Write, T: Serialize + ?Sized>(
    writer: &mut W,
    value: &T,
    pretty_depth: Option<usize>,
) -> Result<(), serde_json::Error> {
    match pretty_depth {
        Some(depth) => {
            let mut ser =
                serde_json::Serializer::with_formatter(writer, BasePrettyFormatter::new(depth));
            value.serialize(&mut ser)
        }
        None => {
            let mut ser = serde_json::Serializer::with_formatter(writer, CompactFormatter);
            value.serialize(&mut ser)
        }
    }
}

/// Write a JSON-escaped string directly into a byte buffer.
#[inline]
fn write_json_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    // Fast path: pure printable ASCII without quotes or backslashes.
    if bytes.iter().all(|&b| b >= 0x20 && b != b'"' && b != b'\\') {
        buf.push(b'"');
        buf.extend_from_slice(bytes);
        buf.push(b'"');
        return;
    }
    let _ = serde_json::to_writer(buf, s);
}

/// Path and position fields captured from a finding or its primary site object.
/// Every `String` retains its heap capacity across rows.
#[derive(Default)]
struct AnchorFields {
    paths: [String; 8],
    path_mask: u8,
    as_str: String,
    has_as_str: bool,
    line: Option<u64>,
    start_line: Option<u64>,
    col: Option<u64>,
    start_col: Option<u64>,
}

impl AnchorFields {
    #[inline]
    fn clear(&mut self) {
        self.path_mask = 0;
        self.has_as_str = false;
        self.line = None;
        self.start_line = None;
        self.col = None;
        self.start_col = None;
    }

    #[inline]
    fn record_str(&mut self, key: &str, value: &str) {
        let idx = match key {
            "path" => 0,
            "file" => 1,
            "package_json" => 2,
            "package_json_path" => 3,
            "source" => 4,
            "from" => 5,
            "manifest" => 6,
            "from_path" => 7,
            _ => return,
        };
        let slot = &mut self.paths[idx];
        slot.clear();
        slot.push_str(value);
        self.path_mask |= 1 << idx;
    }

    #[inline]
    fn set_as_str(&mut self, value: &str) {
        self.as_str.clear();
        self.as_str.push_str(value);
        self.has_as_str = true;
    }

    #[inline]
    fn path_at(&self, idx: usize) -> Option<&str> {
        ((self.path_mask & (1 << idx)) != 0).then_some(self.paths[idx].as_str())
    }

    #[inline]
    fn record_u64(&mut self, key: &str, value: u64) {
        match key {
            "line" => self.line = Some(value),
            "start_line" => self.start_line = Some(value),
            "col" => self.col = Some(value),
            "start_col" => self.start_col = Some(value),
            _ => {}
        }
    }
}

/// Metadata extracted during single-pass serialization of one finding row.
/// All strings retain capacity across rows to avoid per-finding heap allocations.
#[derive(Default)]
struct RowMeta {
    best_site_rank: u8,
    site: AnchorFields,
    row: AnchorFields,
    files_0: String,
    has_files_0: bool,
    effective_severity: String,
    severity: String,
    finding_id: String,
    fingerprint: String,
    names: [String; 7],
    name_mask: u8,
    problem: String,
    token: String,
    code: String,
    exceeded: String,
    missing_reason: bool,
    has_actions_array: bool,
    tmp_buf: String,
}

impl RowMeta {
    #[inline]
    fn clear(&mut self) {
        self.best_site_rank = 9;
        self.site.clear();
        self.row.clear();
        self.has_files_0 = false;
        self.effective_severity.clear();
        self.severity.clear();
        self.finding_id.clear();
        self.fingerprint.clear();
        self.name_mask = 0;
        self.problem.clear();
        self.token.clear();
        self.code.clear();
        self.exceeded.clear();
        self.missing_reason = false;
        self.has_actions_array = false;
    }

    #[inline]
    fn record_top_str(&mut self, key: &str, value: &str) {
        self.row.record_str(key, value);
        match key {
            "effective_severity" => {
                self.effective_severity.clear();
                self.effective_severity.push_str(value);
            }
            "severity" => {
                self.severity.clear();
                self.severity.push_str(value);
            }
            "fingerprint" => {
                self.fingerprint.clear();
                self.fingerprint.push_str(value);
            }
            "name" => self.set_name(0, value),
            "symbol" => self.set_name(1, value),
            "value" => self.set_name(2, value),
            "export_name" => self.set_name(3, value),
            "dependency" => self.set_name(4, value),
            "prop" => self.set_name(5, value),
            "prop_name" => self.set_name(6, value),
            "problem" => {
                self.problem.clear();
                self.problem.push_str(value);
            }
            "token" => {
                self.token.clear();
                self.token.push_str(value);
            }
            "code" => {
                self.code.clear();
                self.code.push_str(value);
            }
            "exceeded" => {
                self.exceeded.clear();
                self.exceeded.push_str(value);
            }
            _ => {}
        }
    }

    #[inline]
    fn set_name(&mut self, idx: usize, value: &str) {
        self.names[idx].clear();
        self.names[idx].push_str(value);
        self.name_mask |= 1 << idx;
    }

    #[inline]
    fn record_top_u64(&mut self, key: &str, value: u64) {
        self.row.record_u64(key, value);
    }

    #[inline]
    fn record_top_bool(&mut self, key: &str, value: bool) {
        if key == "missing_reason" {
            self.missing_reason = value;
        }
    }

    #[inline]
    fn resolve_location(&self) -> (&str, Option<u64>, Option<u64>) {
        let use_site = self.best_site_rank < 9;
        let site = if use_site { &self.site } else { &self.row };
        let mut path: Option<&str> = None;
        for i in 0..8 {
            if let Some(p) = site.path_at(i).or_else(|| self.row.path_at(i)) {
                path = Some(p);
                break;
            }
        }
        let path = path
            .or_else(|| self.has_files_0.then_some(self.files_0.as_str()))
            .or_else(|| site.has_as_str.then_some(site.as_str.as_str()))
            .unwrap_or(".");
        let line = site.line.or(site.start_line);
        let col = site.col.or(site.start_col);
        (path, line, col)
    }

    #[inline]
    fn resolve_rule<'a>(&'a self, key: &str, default_rule: &'a str) -> &'a str {
        match key {
            "styling_findings" => {
                let id = self.code.as_str();
                if id.starts_with("css-") && Rule::from_code(id).is_some() {
                    id
                } else {
                    default_rule
                }
            }
            "stale_suppressions" if self.missing_reason => "missing-suppression-reason",
            "findings" => match self.exceeded.as_str() {
                "cyclomatic" | "both" => "high-cyclomatic-complexity",
                "cognitive" => "high-cognitive-complexity",
                "crap" | "cyclomatic_crap" | "cognitive_crap" | "all" => "high-crap-score",
                "file_lines" => "long-file",
                _ => default_rule,
            },
            _ => default_rule,
        }
    }

    #[inline]
    fn resolve_severity(&self, kind: &str, rule: &str) -> &str {
        let is_check = matches!(
            kind,
            "dead-code" | "architecture" | "dead-code-grouped" | "architecture-grouped"
        );
        for candidate in [self.effective_severity.as_str(), self.severity.as_str()] {
            if !candidate.is_empty() && (!is_check || matches!(candidate, "error" | "warn")) {
                return candidate;
            }
        }
        if is_check
            && Rule::from_code(rule).is_some_and(|r| {
                fallow_config::default_severity_for_kind(r) == fallow_config::Severity::Error
            })
        {
            "error"
        } else {
            "warn"
        }
    }

    fn resolve_finding_id_into(
        &self,
        out: &mut String,
        rule: &str,
        path: &str,
        line: Option<u64>,
        col: Option<u64>,
    ) {
        out.clear();
        if !self.finding_id.is_empty() {
            out.push_str(&self.finding_id);
            return;
        }
        if !self.fingerprint.is_empty() {
            out.push_str(&self.fingerprint);
            return;
        }
        use std::fmt::Write as _;
        let marker;
        let name = if matches!(
            rule,
            "invalid-suppression-marker" | "invalid-threshold-override"
        ) {
            marker = format!("{}:{}", self.problem, self.token);
            marker.as_str()
        } else {
            let mut found = "";
            for i in 0..7 {
                if (self.name_mask & (1 << i)) != 0 {
                    found = self.names[i].as_str();
                    break;
                }
            }
            found
        };
        let mut line_buf = [0_u8; 20];
        let mut col_buf = [0_u8; 20];
        let line_str = fmt_u64(line.unwrap_or_default(), &mut line_buf);
        let col_str = fmt_u64(col.unwrap_or_default(), &mut col_buf);
        let hash = fnv1a64_parts(&[rule, path, name, line_str, col_str]);
        let _ = write!(out, "f1:{rule}:{hash}");
    }
}

#[inline]
fn fmt_u64(mut n: u64, buf: &mut [u8; 20]) -> &str {
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    std::str::from_utf8(&buf[pos..]).unwrap_or("0")
}

/// Reusable scratch buffers for streaming `ReportRow` serialization.
pub struct RowScratch {
    details_buf: Vec<u8>,
    actions_buf: Vec<u8>,
    row_buf: Vec<u8>,
    key_buf: String,
    finding_id_out: String,
    meta: RowMeta,
}

impl RowScratch {
    pub fn new() -> Self {
        Self {
            details_buf: Vec::with_capacity(4096),
            actions_buf: Vec::with_capacity(1024),
            row_buf: Vec::with_capacity(4096),
            key_buf: String::with_capacity(64),
            finding_id_out: String::with_capacity(64),
            meta: RowMeta::default(),
        }
    }

    #[inline]
    fn clear(&mut self) {
        self.details_buf.clear();
        self.actions_buf.clear();
        self.row_buf.clear();
        self.key_buf.clear();
        self.finding_id_out.clear();
        self.meta.clear();
    }
}

/// Site pointer priority rank matching `wire::anchor`.
#[inline]
fn site_array_rank(key: &str) -> Option<u8> {
    match key {
        "instances" => Some(0),
        "locations" => Some(1),
        "edges" => Some(2),
        "import_sites" => Some(3),
        "declarations" => Some(4),
        "imported_from" => Some(5),
        "used_in" => Some(6),
        "hops" => Some(7),
        _ => None,
    }
}

/// Whether a top-level finding field needs metadata tapping.
/// Fields outside this set stream directly through `relative(...)` with zero tap overhead.
#[inline]
fn needs_tap(key: &str) -> bool {
    matches!(
        key,
        "path"
            | "file"
            | "package_json"
            | "package_json_path"
            | "source"
            | "from"
            | "manifest"
            | "from_path"
            | "line"
            | "start_line"
            | "col"
            | "start_col"
            | "effective_severity"
            | "severity"
            | "fingerprint"
            | "name"
            | "symbol"
            | "value"
            | "export_name"
            | "dependency"
            | "prop"
            | "prop_name"
            | "problem"
            | "token"
            | "code"
            | "exceeded"
            | "missing_reason"
            | "files"
            | "chain"
            | "instances"
            | "locations"
            | "edges"
            | "import_sites"
            | "declarations"
            | "imported_from"
            | "used_in"
            | "hops"
    )
}

/// Serialize one finding as a v4 `ReportRow` directly into `writer`.
#[expect(
    clippy::too_many_arguments,
    reason = "internal streaming helper avoids allocating a wrapper struct per row"
)]
pub fn write_wire_row<W: Write, T: Serialize>(
    writer: &mut W,
    scratch: &mut RowScratch,
    kind: &str,
    family_key: &str,
    default_rule: &str,
    row: &T,
    prefix: &RootPrefix<'_>,
    actions_override: Option<&serde_json::Value>,
    pretty_row_depth: Option<usize>,
) -> Result<(), serde_json::Error> {
    scratch.clear();
    let nested_depth = pretty_row_depth.map(|d| d + 1);
    capture_row(
        scratch,
        row,
        prefix,
        actions_override.is_some(),
        nested_depth,
    )?;

    if let Some(actions) = actions_override
        && actions.is_array()
    {
        scratch.meta.has_actions_array = true;
        write_json_at_depth(&mut scratch.actions_buf, actions, nested_depth)?;
    }

    let (path, line, col) = scratch.meta.resolve_location();
    let rule = scratch.meta.resolve_rule(family_key, default_rule);
    scratch
        .meta
        .resolve_finding_id_into(&mut scratch.finding_id_out, rule, path, line, col);
    let severity = scratch.meta.resolve_severity(kind, rule);
    let actions_bytes: &[u8] = if scratch.meta.has_actions_array {
        &scratch.actions_buf
    } else {
        b"[]"
    };

    if let Some(depth) = pretty_row_depth {
        write_pretty_row(
            &mut scratch.row_buf,
            depth,
            rule,
            &scratch.finding_id_out,
            severity,
            (path, line, col),
            actions_bytes,
            &scratch.details_buf,
        )?;
    } else {
        write_compact_row(
            &mut scratch.row_buf,
            rule,
            &scratch.finding_id_out,
            severity,
            (path, line, col),
            actions_bytes,
            &scratch.details_buf,
        );
    }
    scratch.row_buf.push(b'}');
    writer
        .write_all(&scratch.row_buf)
        .map_err(serde_json::Error::io)
}

fn capture_row<T: Serialize>(
    scratch: &mut RowScratch,
    row: &T,
    prefix: &RootPrefix<'_>,
    override_actions: bool,
    nested_depth: Option<usize>,
) -> Result<(), serde_json::Error> {
    match nested_depth {
        Some(depth) => {
            let mut details_ser = serde_json::Serializer::with_formatter(
                &mut scratch.details_buf,
                BasePrettyFormatter::new(depth),
            );
            row.serialize(TopRowSerializer {
                details: &mut details_ser,
                actions_buf: &mut scratch.actions_buf,
                key_buf: &mut scratch.key_buf,
                meta: &mut scratch.meta,
                prefix,
                override_actions,
                nested_depth: Some(depth),
            })
        }
        None => {
            let mut details_ser =
                serde_json::Serializer::with_formatter(&mut scratch.details_buf, CompactFormatter);
            row.serialize(TopRowSerializer {
                details: &mut details_ser,
                actions_buf: &mut scratch.actions_buf,
                key_buf: &mut scratch.key_buf,
                meta: &mut scratch.meta,
                prefix,
                override_actions,
                nested_depth: None,
            })
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal formatter helper avoids allocating a temporary row struct"
)]
fn write_pretty_row(
    buf: &mut Vec<u8>,
    depth: usize,
    rule: &str,
    finding_id: &str,
    severity: &str,
    location: (&str, Option<u64>, Option<u64>),
    actions_bytes: &[u8],
    details_bytes: &[u8],
) -> Result<(), serde_json::Error> {
    let field_depth = depth + 1;
    buf.extend_from_slice(b"{\n");
    write_pretty_kv(buf, field_depth, "rule", rule, false)?;
    write_pretty_kv(buf, field_depth, "finding_id", finding_id, true)?;
    write_pretty_kv(buf, field_depth, "severity", severity, true)?;
    buf.extend_from_slice(b",\n");
    write_indent(buf, field_depth).map_err(serde_json::Error::io)?;
    buf.extend_from_slice(b"\"location\": ");
    write_location(buf, location.0, location.1, location.2, Some(field_depth))?;
    buf.extend_from_slice(b",\n");
    write_indent(buf, field_depth).map_err(serde_json::Error::io)?;
    buf.extend_from_slice(b"\"actions\": ");
    buf.extend_from_slice(actions_bytes);
    buf.extend_from_slice(b",\n");
    write_indent(buf, field_depth).map_err(serde_json::Error::io)?;
    buf.extend_from_slice(b"\"details\": ");
    buf.extend_from_slice(details_bytes);
    buf.push(b'\n');
    write_indent(buf, depth).map_err(serde_json::Error::io)
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal formatter helper avoids allocating a temporary row struct"
)]
fn write_compact_row(
    buf: &mut Vec<u8>,
    rule: &str,
    finding_id: &str,
    severity: &str,
    location: (&str, Option<u64>, Option<u64>),
    actions_bytes: &[u8],
    details_bytes: &[u8],
) {
    buf.extend_from_slice(b"{\"rule\":");
    write_json_str(buf, rule);
    buf.extend_from_slice(b",\"finding_id\":");
    write_json_str(buf, finding_id);
    buf.extend_from_slice(b",\"severity\":");
    write_json_str(buf, severity);
    buf.extend_from_slice(b",\"location\":{\"path\":");
    write_json_str(buf, location.0);
    if let Some(line) = location.1 {
        buf.extend_from_slice(b",\"line\":");
        let mut ib = [0_u8; 20];
        buf.extend_from_slice(fmt_u64(line, &mut ib).as_bytes());
    }
    if let Some(col) = location.2 {
        buf.extend_from_slice(b",\"col\":");
        let mut ib = [0_u8; 20];
        buf.extend_from_slice(fmt_u64(col, &mut ib).as_bytes());
    }
    buf.extend_from_slice(b"},\"actions\":");
    buf.extend_from_slice(actions_bytes);
    buf.extend_from_slice(b",\"details\":");
    buf.extend_from_slice(details_bytes);
}

fn write_pretty_kv(
    buf: &mut Vec<u8>,
    depth: usize,
    key: &str,
    value: &str,
    comma: bool,
) -> Result<(), serde_json::Error> {
    if comma {
        buf.extend_from_slice(b",\n");
    }
    write_indent(buf, depth).map_err(serde_json::Error::io)?;
    buf.push(b'"');
    buf.extend_from_slice(key.as_bytes());
    buf.extend_from_slice(b"\": ");
    write_json_str(buf, value);
    Ok(())
}

fn write_location<W: Write>(
    writer: &mut W,
    path: &str,
    line: Option<u64>,
    col: Option<u64>,
    pretty_depth: Option<usize>,
) -> Result<(), serde_json::Error> {
    #[derive(Serialize)]
    struct Loc<'a> {
        path: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        col: Option<u64>,
    }
    write_json_at_depth(writer, &Loc { path, line, col }, pretty_depth)
}

// ---------------------------------------------------------------------------
// Top-level row serializer (expects a struct or map)
// ---------------------------------------------------------------------------

struct TopRowSerializer<'a, S> {
    details: S,
    actions_buf: &'a mut Vec<u8>,
    key_buf: &'a mut String,
    meta: &'a mut RowMeta,
    prefix: &'a RootPrefix<'a>,
    override_actions: bool,
    nested_depth: Option<usize>,
}

impl<'a, S: Serializer<Ok = (), Error = serde_json::Error>> Serializer for TopRowSerializer<'a, S> {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = Impossible<(), serde_json::Error>;
    type SerializeTuple = Impossible<(), serde_json::Error>;
    type SerializeTupleStruct = Impossible<(), serde_json::Error>;
    type SerializeTupleVariant = Impossible<(), serde_json::Error>;
    type SerializeMap = TopRowMap<'a, S::SerializeMap>;
    type SerializeStruct = TopRowStruct<'a, S::SerializeStruct>;
    type SerializeStructVariant = Impossible<(), serde_json::Error>;

    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Ok(TopRowMap {
            inner: self.details.serialize_map(len)?,
            actions_buf: self.actions_buf,
            key_buf: self.key_buf,
            meta: self.meta,
            prefix: self.prefix,
            override_actions: self.override_actions,
            nested_depth: self.nested_depth,
            pending: PendingField::Normal,
        })
    }

    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Ok(TopRowStruct {
            inner: self.details.serialize_struct(name, len)?,
            actions_buf: self.actions_buf,
            meta: self.meta,
            prefix: self.prefix,
            override_actions: self.override_actions,
            nested_depth: self.nested_depth,
        })
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }

    fn serialize_bool(self, _: bool) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_i8(self, _: i8) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_i16(self, _: i16) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_i32(self, _: i32) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_i64(self, _: i64) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_u8(self, _: u8) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_u16(self, _: u16) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_u32(self, _: u32) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_u64(self, _: u64) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_f32(self, _: f32) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_f64(self, _: f64) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_char(self, _: char) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_str(self, _: &str) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_none(self) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<(), Self::Error> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
    ) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
}

#[derive(Clone, Copy)]
enum PendingField {
    Normal,
    Actions,
    FindingId,
}

struct TopRowMap<'a, M> {
    inner: M,
    actions_buf: &'a mut Vec<u8>,
    key_buf: &'a mut String,
    meta: &'a mut RowMeta,
    prefix: &'a RootPrefix<'a>,
    override_actions: bool,
    nested_depth: Option<usize>,
    pending: PendingField,
}

impl<M: SerializeMap<Ok = (), Error = serde_json::Error>> SerializeMap for TopRowMap<'_, M> {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Self::Error> {
        self.key_buf.clear();
        let _ = key.serialize(StringExtractor(self.key_buf));
        match self.key_buf.as_str() {
            "actions" => {
                self.pending = PendingField::Actions;
                Ok(())
            }
            "finding_id" => {
                self.pending = PendingField::FindingId;
                Ok(())
            }
            _ => {
                self.pending = PendingField::Normal;
                self.inner.serialize_key(key)
            }
        }
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        match self.pending {
            PendingField::Actions => {
                if !self.override_actions {
                    self.actions_buf.clear();
                    write_json_at_depth(
                        self.actions_buf,
                        &relative(value, self.prefix),
                        self.nested_depth,
                    )?;
                    self.meta.has_actions_array = self.actions_buf.first() == Some(&b'[');
                }
                Ok(())
            }
            PendingField::FindingId => {
                self.meta.tmp_buf.clear();
                if value
                    .serialize(StringExtractor(&mut self.meta.tmp_buf))
                    .is_ok()
                    && !self.meta.tmp_buf.is_empty()
                {
                    let stripped = strip_root_prefix_str(&self.meta.tmp_buf, self.prefix);
                    self.meta.finding_id.clear();
                    self.meta.finding_id.push_str(&stripped);
                }
                Ok(())
            }
            PendingField::Normal => {
                let key = self.key_buf.as_str();
                if !needs_tap(key) {
                    return self.inner.serialize_value(&relative(value, self.prefix));
                }
                self.inner.serialize_value(&FieldTap {
                    value,
                    key,
                    meta: std::cell::RefCell::new(&mut *self.meta),
                    prefix: self.prefix,
                    verbatim: key == VERBATIM_KEY,
                })
            }
        }
    }

    fn serialize_entry<K: Serialize + ?Sized, V: Serialize + ?Sized>(
        &mut self,
        key: &K,
        value: &V,
    ) -> Result<(), Self::Error> {
        self.serialize_key(key)?;
        self.serialize_value(value)
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct TopRowStruct<'a, S> {
    inner: S,
    actions_buf: &'a mut Vec<u8>,
    meta: &'a mut RowMeta,
    prefix: &'a RootPrefix<'a>,
    override_actions: bool,
    nested_depth: Option<usize>,
}

impl<S: SerializeStruct<Ok = (), Error = serde_json::Error>> SerializeStruct
    for TopRowStruct<'_, S>
{
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        match key {
            "actions" => {
                if !self.override_actions {
                    self.actions_buf.clear();
                    write_json_at_depth(
                        self.actions_buf,
                        &relative(value, self.prefix),
                        self.nested_depth,
                    )?;
                    self.meta.has_actions_array = self.actions_buf.first() == Some(&b'[');
                }
                Ok(())
            }
            "finding_id" => {
                self.meta.tmp_buf.clear();
                if value
                    .serialize(StringExtractor(&mut self.meta.tmp_buf))
                    .is_ok()
                    && !self.meta.tmp_buf.is_empty()
                {
                    let stripped = strip_root_prefix_str(&self.meta.tmp_buf, self.prefix);
                    self.meta.finding_id.clear();
                    self.meta.finding_id.push_str(&stripped);
                }
                Ok(())
            }
            _ => {
                if !needs_tap(key) {
                    return self
                        .inner
                        .serialize_field(key, &relative(value, self.prefix));
                }
                self.inner.serialize_field(
                    key,
                    &FieldTap {
                        value,
                        key,
                        meta: std::cell::RefCell::new(&mut *self.meta),
                        prefix: self.prefix,
                        verbatim: key == VERBATIM_KEY,
                    },
                )
            }
        }
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

// ---------------------------------------------------------------------------
// FieldTap: streams a field's stripped JSON while tapping metadata for RowMeta
// ---------------------------------------------------------------------------

struct FieldTap<'a, 'm, T: ?Sized> {
    value: &'a T,
    key: &'a str,
    meta: std::cell::RefCell<&'m mut RowMeta>,
    prefix: &'a RootPrefix<'a>,
    verbatim: bool,
}

impl<T: Serialize + ?Sized> Serialize for FieldTap<'_, '_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut meta = self.meta.borrow_mut();
        let mode = if self.key == "files" {
            TapMode::FilesArray
        } else if self.key == "chain" {
            TapMode::ChainObject
        } else if let Some(rank) = site_array_rank(self.key) {
            TapMode::SiteArray(rank)
        } else {
            TapMode::TopScalar(self.key)
        };
        self.value.serialize(TapSerializer {
            inner: serializer,
            meta: &mut meta,
            prefix: self.prefix,
            verbatim: self.verbatim,
            mode,
        })
    }
}

#[derive(Clone, Copy)]
enum TapMode<'a> {
    TopScalar(&'a str),
    FilesArray,
    SiteArray(u8),
    SiteObject,
    SiteField(&'a str),
    ChainObject,
    PassThrough,
}

struct TapSerializer<'a, 'm, S> {
    inner: S,
    meta: &'m mut RowMeta,
    prefix: &'a RootPrefix<'a>,
    verbatim: bool,
    mode: TapMode<'a>,
}

impl<'a, 'm, S: Serializer> Serializer for TapSerializer<'a, 'm, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = TapSeq<'a, 'm, S::SerializeSeq>;
    type SerializeTuple = PassSeq<'a, S::SerializeTuple>;
    type SerializeTupleStruct = PassTupleStruct<'a, S::SerializeTupleStruct>;
    type SerializeTupleVariant = PassTupleVariant<'a, S::SerializeTupleVariant>;
    type SerializeMap = TapMap<'a, 'm, S::SerializeMap>;
    type SerializeStruct = TapStruct<'a, 'm, S::SerializeStruct>;
    type SerializeStructVariant = PassStructVariant<'a, S::SerializeStructVariant>;

    fn serialize_bool(self, v: bool) -> Result<Self::Ok, Self::Error> {
        if let TapMode::TopScalar(k) = self.mode {
            self.meta.record_top_bool(k, v);
        }
        self.inner.serialize_bool(v)
    }

    fn serialize_i8(mut self, v: i8) -> Result<Self::Ok, Self::Error> {
        if let Ok(u) = u64::try_from(v) {
            self.record_u64(u);
        }
        self.inner.serialize_i8(v)
    }
    fn serialize_i16(mut self, v: i16) -> Result<Self::Ok, Self::Error> {
        if let Ok(u) = u64::try_from(v) {
            self.record_u64(u);
        }
        self.inner.serialize_i16(v)
    }
    fn serialize_i32(mut self, v: i32) -> Result<Self::Ok, Self::Error> {
        if let Ok(u) = u64::try_from(v) {
            self.record_u64(u);
        }
        self.inner.serialize_i32(v)
    }
    fn serialize_i64(mut self, v: i64) -> Result<Self::Ok, Self::Error> {
        if let Ok(u) = u64::try_from(v) {
            self.record_u64(u);
        }
        self.inner.serialize_i64(v)
    }
    fn serialize_u8(mut self, v: u8) -> Result<Self::Ok, Self::Error> {
        self.record_u64(u64::from(v));
        self.inner.serialize_u8(v)
    }
    fn serialize_u16(mut self, v: u16) -> Result<Self::Ok, Self::Error> {
        self.record_u64(u64::from(v));
        self.inner.serialize_u16(v)
    }
    fn serialize_u32(mut self, v: u32) -> Result<Self::Ok, Self::Error> {
        self.record_u64(u64::from(v));
        self.inner.serialize_u32(v)
    }
    fn serialize_u64(mut self, v: u64) -> Result<Self::Ok, Self::Error> {
        self.record_u64(v);
        self.inner.serialize_u64(v)
    }
    fn serialize_f32(self, v: f32) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_f64(f64::from(v))
    }
    fn serialize_f64(self, v: f64) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_f64(v)
    }
    fn serialize_char(self, v: char) -> Result<Self::Ok, Self::Error> {
        let mut buf = [0_u8; 4];
        self.serialize_str(v.encode_utf8(&mut buf))
    }

    fn serialize_str(self, v: &str) -> Result<Self::Ok, Self::Error> {
        let stripped = if self.verbatim {
            std::borrow::Cow::Borrowed(v)
        } else {
            strip_root_prefix_str(v, self.prefix)
        };
        match self.mode {
            TapMode::TopScalar(k) => self.meta.record_top_str(k, &stripped),
            TapMode::SiteField(k) => self.meta.site.record_str(k, &stripped),
            TapMode::SiteObject => self.meta.site.set_as_str(&stripped),
            _ => {}
        }
        self.inner.serialize_str(&stripped)
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_bytes(v)
    }
    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_none()
    }
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_some(&TapValue {
            value,
            meta: std::cell::RefCell::new(self.meta),
            prefix: self.prefix,
            verbatim: self.verbatim,
            mode: self.mode,
        })
    }
    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_unit()
    }
    fn serialize_unit_struct(self, name: &'static str) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_unit_struct(name)
    }
    fn serialize_unit_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        let stripped = if self.verbatim {
            std::borrow::Cow::Borrowed(variant)
        } else {
            strip_root_prefix_str(variant, self.prefix)
        };
        match self.mode {
            TapMode::TopScalar(k) => self.meta.record_top_str(k, &stripped),
            TapMode::SiteField(k) => self.meta.site.record_str(k, &stripped),
            TapMode::SiteObject => self.meta.site.set_as_str(&stripped),
            _ => {}
        }
        if stripped.as_ref() == variant {
            self.inner
                .serialize_unit_variant(name, variant_index, variant)
        } else {
            self.inner.serialize_str(&stripped)
        }
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_newtype_struct(
            name,
            &TapValue {
                value,
                meta: std::cell::RefCell::new(self.meta),
                prefix: self.prefix,
                verbatim: self.verbatim,
                mode: self.mode,
            },
        )
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        self.inner.serialize_newtype_variant(
            name,
            variant_index,
            variant,
            &relative(value, self.prefix),
        )
    }
    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Ok(TapSeq {
            inner: self.inner.serialize_seq(len)?,
            meta: self.meta,
            prefix: self.prefix,
            verbatim: self.verbatim,
            mode: self.mode,
            index: 0,
        })
    }
    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Ok(PassSeq {
            inner: self.inner.serialize_tuple(len)?,
            prefix: self.prefix,
        })
    }
    fn serialize_tuple_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Ok(PassTupleStruct {
            inner: self.inner.serialize_tuple_struct(name, len)?,
            prefix: self.prefix,
        })
    }
    fn serialize_tuple_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Ok(PassTupleVariant {
            inner: self
                .inner
                .serialize_tuple_variant(name, variant_index, variant, len)?,
            prefix: self.prefix,
        })
    }
    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Ok(TapMap {
            inner: self.inner.serialize_map(len)?,
            meta: self.meta,
            prefix: self.prefix,
            verbatim: self.verbatim,
            mode: self.mode,
            key_buf: String::new(),
        })
    }
    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Ok(TapStruct {
            inner: self.inner.serialize_struct(name, len)?,
            meta: self.meta,
            prefix: self.prefix,
            verbatim: self.verbatim,
            mode: self.mode,
        })
    }
    fn serialize_struct_variant(
        self,
        name: &'static str,
        variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Ok(PassStructVariant {
            inner: self
                .inner
                .serialize_struct_variant(name, variant_index, variant, len)?,
            prefix: self.prefix,
        })
    }
}

impl<S> TapSerializer<'_, '_, S> {
    fn record_u64(&mut self, value: u64) {
        match self.mode {
            TapMode::TopScalar(k) => self.meta.record_top_u64(k, value),
            TapMode::SiteField(k) => self.meta.site.record_u64(k, value),
            _ => {}
        }
    }
}

struct TapValue<'a, 'm, T: ?Sized> {
    value: &'a T,
    meta: std::cell::RefCell<&'m mut RowMeta>,
    prefix: &'a RootPrefix<'a>,
    verbatim: bool,
    mode: TapMode<'a>,
}

impl<T: Serialize + ?Sized> Serialize for TapValue<'_, '_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut meta = self.meta.borrow_mut();
        self.value.serialize(TapSerializer {
            inner: serializer,
            meta: &mut meta,
            prefix: self.prefix,
            verbatim: self.verbatim,
            mode: self.mode,
        })
    }
}

struct TapSeq<'a, 'm, S> {
    inner: S,
    meta: &'m mut RowMeta,
    prefix: &'a RootPrefix<'a>,
    verbatim: bool,
    mode: TapMode<'a>,
    index: usize,
}

impl<S: SerializeSeq> SerializeSeq for TapSeq<'_, '_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        let idx = self.index;
        self.index += 1;
        if idx == 0 {
            match self.mode {
                TapMode::SiteArray(rank) if rank < self.meta.best_site_rank => {
                    self.meta.best_site_rank = rank;
                    self.meta.site.clear();
                    return self.inner.serialize_element(&TapValue {
                        value,
                        meta: std::cell::RefCell::new(&mut *self.meta),
                        prefix: self.prefix,
                        verbatim: self.verbatim,
                        mode: TapMode::SiteObject,
                    });
                }
                TapMode::FilesArray => {
                    self.meta.tmp_buf.clear();
                    if value
                        .serialize(StringExtractor(&mut self.meta.tmp_buf))
                        .is_ok()
                    {
                        let stripped = strip_root_prefix_str(&self.meta.tmp_buf, self.prefix);
                        self.meta.files_0.clear();
                        self.meta.files_0.push_str(&stripped);
                        self.meta.has_files_0 = true;
                    }
                }
                _ => {}
            }
        }
        self.inner.serialize_element(&relative(value, self.prefix))
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct TapMap<'a, 'm, M> {
    inner: M,
    meta: &'m mut RowMeta,
    prefix: &'a RootPrefix<'a>,
    verbatim: bool,
    mode: TapMode<'a>,
    key_buf: String,
}

impl<M: SerializeMap> SerializeMap for TapMap<'_, '_, M> {
    type Ok = M::Ok;
    type Error = M::Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), Self::Error> {
        if matches!(self.mode, TapMode::SiteObject | TapMode::ChainObject) {
            self.key_buf.clear();
            let _ = key.serialize(StringExtractor(&mut self.key_buf));
        }
        self.inner.serialize_key(key)
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), Self::Error> {
        let child_mode = match self.mode {
            TapMode::SiteObject => TapMode::SiteField(self.key_buf.as_str()),
            TapMode::ChainObject if self.key_buf == "hops" => TapMode::SiteArray(8),
            _ => TapMode::PassThrough,
        };
        if matches!(child_mode, TapMode::PassThrough) {
            return self.inner.serialize_value(&relative(value, self.prefix));
        }
        self.inner.serialize_value(&TapValue {
            value,
            meta: std::cell::RefCell::new(&mut *self.meta),
            prefix: self.prefix,
            verbatim: self.verbatim,
            mode: child_mode,
        })
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct TapStruct<'a, 'm, S> {
    inner: S,
    meta: &'m mut RowMeta,
    prefix: &'a RootPrefix<'a>,
    verbatim: bool,
    mode: TapMode<'a>,
}

impl<S: SerializeStruct> SerializeStruct for TapStruct<'_, '_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        let child_mode = match self.mode {
            TapMode::SiteObject => TapMode::SiteField(key),
            TapMode::ChainObject if key == "hops" => TapMode::SiteArray(8),
            _ => TapMode::PassThrough,
        };
        if matches!(child_mode, TapMode::PassThrough) {
            return self
                .inner
                .serialize_field(key, &relative(value, self.prefix));
        }
        self.inner.serialize_field(
            key,
            &TapValue {
                value,
                meta: std::cell::RefCell::new(&mut *self.meta),
                prefix: self.prefix,
                verbatim: self.verbatim,
                mode: child_mode,
            },
        )
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct PassSeq<'a, S> {
    inner: S,
    prefix: &'a RootPrefix<'a>,
}
impl<S: SerializeTuple> SerializeTuple for PassSeq<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    fn serialize_element<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Self::Error> {
        self.inner.serialize_element(&relative(v, self.prefix))
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct PassTupleStruct<'a, S> {
    inner: S,
    prefix: &'a RootPrefix<'a>,
}
impl<S: SerializeTupleStruct> SerializeTupleStruct for PassTupleStruct<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Self::Error> {
        self.inner.serialize_field(&relative(v, self.prefix))
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct PassTupleVariant<'a, S> {
    inner: S,
    prefix: &'a RootPrefix<'a>,
}
impl<S: SerializeTupleVariant> SerializeTupleVariant for PassTupleVariant<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Self::Error> {
        self.inner.serialize_field(&relative(v, self.prefix))
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

struct PassStructVariant<'a, S> {
    inner: S,
    prefix: &'a RootPrefix<'a>,
}
impl<S: SerializeStructVariant> SerializeStructVariant for PassStructVariant<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        v: &T,
    ) -> Result<(), Self::Error> {
        self.inner.serialize_field(key, &relative(v, self.prefix))
    }
    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.inner.end()
    }
}

// ---------------------------------------------------------------------------
// Tiny scalar probe serializer (zero allocation)
// ---------------------------------------------------------------------------

struct StringExtractor<'a>(&'a mut String);

#[derive(Debug)]
struct NotString;
impl std::fmt::Display for NotString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not a string")
    }
}
impl std::error::Error for NotString {}
impl ser::Error for NotString {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Self
    }
}

impl Serializer for StringExtractor<'_> {
    type Ok = ();
    type Error = NotString;
    type SerializeSeq = Impossible<(), NotString>;
    type SerializeTuple = Impossible<(), NotString>;
    type SerializeTupleStruct = Impossible<(), NotString>;
    type SerializeTupleVariant = Impossible<(), NotString>;
    type SerializeMap = Impossible<(), NotString>;
    type SerializeStruct = Impossible<(), NotString>;
    type SerializeStructVariant = Impossible<(), NotString>;

    fn serialize_str(self, v: &str) -> Result<(), NotString> {
        self.0.push_str(v);
        Ok(())
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Result<(), NotString> {
        v.serialize(self)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        v: &T,
    ) -> Result<(), NotString> {
        v.serialize(self)
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        v: &'static str,
    ) -> Result<(), NotString> {
        self.0.push_str(v);
        Ok(())
    }
    fn serialize_bool(self, _: bool) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_i8(self, _: i8) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_i16(self, _: i16) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_i32(self, _: i32) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_i64(self, _: i64) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_u8(self, _: u8) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_u16(self, _: u16) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_u32(self, _: u32) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_u64(self, _: u64) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_f32(self, _: f32) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_f64(self, _: f64) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_char(self, v: char) -> Result<(), NotString> {
        self.0.push(v);
        Ok(())
    }
    fn serialize_bytes(self, _: &[u8]) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_none(self) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_unit(self) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_unit_struct(self, _: &'static str) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<(), NotString> {
        Err(NotString)
    }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, NotString> {
        Err(NotString)
    }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, NotString> {
        Err(NotString)
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleStruct, NotString> {
        Err(NotString)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeTupleVariant, NotString> {
        Err(NotString)
    }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, NotString> {
        Err(NotString)
    }
    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStruct, NotString> {
        Err(NotString)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Result<Self::SerializeStructVariant, NotString> {
        Err(NotString)
    }
}
