//! Single-pass streaming serializer for v4 wire JSON findings.
//!
//! Serializes a finding struct once into reusable `details` and `actions` byte
//! buffers while capturing only the scalar fields required by the shared wire
//! rules in [`crate::wire`] (`resolve_wire_severity`, `write_wire_finding_id`,
//! `complexity_rule_code`, `styling_rule_code`). Avoids building intermediate
//! `serde_json::Value` DOM trees on the compact JSON hot path.

use std::fmt;
use std::io::Write;

use serde::ser::{
    self, Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant, Serializer,
};
use serde_json::{Map, Value};

use crate::json_writer::JsonOut;
use crate::wire::{
    ExplicitFindingId, NAME_KEYS, PATH_KEYS, SITE_ARRAY_KEYS, complexity_rule_code,
    resolve_wire_severity, styling_rule_code, write_wire_finding_id,
};

/// Callback for patching a finding's `actions` array when harmonization,
/// config-fixable duplication, or lean stripping is active.
pub type ActionPatchFn = fn(&mut Value, Option<&str>, bool, Option<&Map<String, Value>>);

/// Reusable scratch buffers shared across all findings of a streamed report.
pub struct RowScratch {
    details_buf: Vec<u8>,
    actions_buf: Vec<u8>,
    id_buf: String,
    meta: RowMeta,
    cached_unused_file_actions: Option<(String, Vec<u8>)>,
    cached_caveats: Option<(
        Vec<fallow_types::output_dead_code::ReachabilityCaveat>,
        Vec<u8>,
    )>,
}

impl RowScratch {
    pub(crate) fn new() -> Self {
        Self {
            details_buf: Vec::with_capacity(1024),
            actions_buf: Vec::with_capacity(256),
            id_buf: String::with_capacity(64),
            meta: RowMeta::default(),
            cached_unused_file_actions: None,
            cached_caveats: None,
        }
    }

    fn reset(&mut self) {
        self.details_buf.clear();
        self.actions_buf.clear();
        self.id_buf.clear();
        self.meta.reset();
    }
}

#[derive(Default)]
struct SiteCapture {
    present: bool,
    paths_mask: u8,
    paths: [Option<String>; 8],
    str_val: Option<String>,
    line: Option<u64>,
    start_line: Option<u64>,
    col: Option<u64>,
    start_col: Option<u64>,
}

impl SiteCapture {
    fn reset(&mut self) {
        self.present = false;
        let mut mask = self.paths_mask;
        while mask != 0 {
            let idx = mask.trailing_zeros() as usize;
            self.paths[idx] = None;
            mask &= mask - 1;
        }
        self.paths_mask = 0;
        self.str_val = None;
        self.line = None;
        self.start_line = None;
        self.col = None;
        self.start_col = None;
    }

    fn record_str(&mut self, key: &str, v: &str) {
        if let Some(idx) = PATH_KEYS.iter().position(|&k| k == key) {
            self.paths[idx] = Some(v.to_owned());
            self.paths_mask |= 1u8 << idx;
        }
    }

    const fn record_u64(&mut self, key: &str, v: u64) {
        match key.as_bytes() {
            b"line" => self.line = Some(v),
            b"start_line" => self.start_line = Some(v),
            b"col" => self.col = Some(v),
            b"start_col" => self.start_col = Some(v),
            _ => {}
        }
    }

    #[expect(
        clippy::unused_self,
        clippy::needless_pass_by_ref_mut,
        reason = "matches impl_scalar_tee macro signature"
    )]
    const fn record_bool(&mut self, _key: &str, _v: bool) {}
}

#[derive(Default)]
enum CapturedFindingId {
    #[default]
    Absent,
    Blank,
    Present(String),
}

impl CapturedFindingId {
    fn as_explicit(&self) -> ExplicitFindingId<'_> {
        match self {
            Self::Absent => ExplicitFindingId::Absent,
            Self::Blank => ExplicitFindingId::Blank,
            Self::Present(id) => ExplicitFindingId::Present(id.as_str()),
        }
    }
}

#[derive(Default)]
struct RowMeta {
    root_site: SiteCapture,
    sites_mask: u8,
    sites: [SiteCapture; 8],
    chain_hop_touched: bool,
    chain_hop: SiteCapture,
    files_0: Option<String>,
    names_mask: u8,
    names: [Option<String>; 7],
    effective_severity: Option<String>,
    severity: Option<String>,
    finding_id: CapturedFindingId,
    fingerprint: Option<String>,
    problem: Option<String>,
    token: Option<String>,
    exceeded: Option<String>,
    code: Option<String>,
    missing_reason: bool,
}

impl RowMeta {
    fn reset(&mut self) {
        self.root_site.reset();
        let mut sm = self.sites_mask;
        while sm != 0 {
            let idx = sm.trailing_zeros() as usize;
            self.sites[idx].reset();
            sm &= sm - 1;
        }
        self.sites_mask = 0;
        if self.chain_hop_touched {
            self.chain_hop.reset();
            self.chain_hop_touched = false;
        }
        self.files_0 = None;
        let mut nm = self.names_mask;
        while nm != 0 {
            let idx = nm.trailing_zeros() as usize;
            self.names[idx] = None;
            nm &= nm - 1;
        }
        self.names_mask = 0;
        self.effective_severity = None;
        self.severity = None;
        self.finding_id = CapturedFindingId::Absent;
        self.fingerprint = None;
        self.problem = None;
        self.token = None;
        self.exceeded = None;
        self.code = None;
        self.missing_reason = false;
    }

    fn record_root_str(&mut self, key: &str, v: &str) {
        self.root_site.record_str(key, v);
        if let Some(idx) = NAME_KEYS.iter().position(|&k| k == key) {
            self.names[idx] = Some(v.to_owned());
            self.names_mask |= 1u8 << idx;
        }
        match key {
            "effective_severity" => self.effective_severity = Some(v.to_owned()),
            "severity" => self.severity = Some(v.to_owned()),
            "finding_id" => {
                self.finding_id = if v.is_empty() {
                    CapturedFindingId::Blank
                } else {
                    CapturedFindingId::Present(v.to_owned())
                };
            }
            "fingerprint" => self.fingerprint = Some(v.to_owned()),
            "problem" => self.problem = Some(v.to_owned()),
            "token" => self.token = Some(v.to_owned()),
            "exceeded" => self.exceeded = Some(v.to_owned()),
            "code" => self.code = Some(v.to_owned()),
            _ => {}
        }
    }

    const fn record_root_u64(&mut self, key: &str, v: u64) {
        self.root_site.record_u64(key, v);
    }

    const fn record_root_bool(&mut self, key: &str, v: bool) {
        if matches!(key.as_bytes(), b"missing_reason") {
            self.missing_reason = v;
        }
    }

    fn active_site(&self) -> &SiteCapture {
        for site in &self.sites {
            if site.present {
                return site;
            }
        }
        if self.chain_hop.present {
            return &self.chain_hop;
        }
        &self.root_site
    }

    fn resolve_location(&self) -> (&str, Option<u64>, Option<u64>) {
        let site = self.active_site();
        let path = (0..PATH_KEYS.len())
            .find_map(|i| {
                site.paths[i]
                    .as_deref()
                    .or(self.root_site.paths[i].as_deref())
            })
            .or(self.files_0.as_deref())
            .or(site.str_val.as_deref())
            .unwrap_or(".");
        let line = site.line.or(site.start_line);
        let col = site.col.or(site.start_col);
        (path, line, col)
    }

    fn resolve_name(&self) -> &str {
        self.names
            .iter()
            .find_map(Option::as_deref)
            .unwrap_or_default()
    }
}

/// Emit one compact v4 wire JSON finding directly to `writer` using the
/// shared rules in [`crate::wire`] and zero intermediate `Value` DOMs.
#[expect(
    clippy::too_many_arguments,
    reason = "threads kind, rule key, scratch buffers, and optional action overlays directly"
)]
pub fn write_compact_wire_row<T: Serialize>(
    writer: &mut JsonOut<'_>,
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
    scratch.reset();
    item.serialize(RootRowSerializer { scratch })?;

    let rule = match (kind, key) {
        ("health", "findings") => scratch
            .meta
            .exceeded
            .as_deref()
            .and_then(complexity_rule_code)
            .unwrap_or(default_rule),
        ("health", "styling_findings") => scratch
            .meta
            .code
            .as_deref()
            .and_then(styling_rule_code)
            .unwrap_or(default_rule),
        (_, "stale_suppressions") if scratch.meta.missing_reason => "missing-suppression-reason",
        _ => default_rule,
    };

    let (path, line, col) = scratch.meta.resolve_location();
    let severity = resolve_wire_severity(
        kind,
        rule,
        scratch.meta.effective_severity.as_deref(),
        scratch.meta.severity.as_deref(),
    );
    write_wire_finding_id(
        &mut scratch.id_buf,
        rule,
        path,
        scratch.meta.resolve_name(),
        line,
        col,
        scratch.meta.finding_id.as_explicit(),
        scratch.meta.fingerprint.as_deref(),
        scratch.meta.problem.as_deref(),
        scratch.meta.token.as_deref(),
    );

    writer
        .write_all(b"{\"rule\":")
        .map_err(serde_json::Error::io)?;
    serde_json::to_writer(&mut *writer, rule)?;
    writer
        .write_all(b",\"finding_id\":")
        .map_err(serde_json::Error::io)?;
    serde_json::to_writer(&mut *writer, scratch.id_buf.as_str())?;
    writer
        .write_all(b",\"severity\":")
        .map_err(serde_json::Error::io)?;
    serde_json::to_writer(&mut *writer, severity)?;
    writer
        .write_all(b",\"location\":{\"path\":")
        .map_err(serde_json::Error::io)?;
    serde_json::to_writer(&mut *writer, path)?;
    if let Some(l) = line {
        writer
            .write_all(b",\"line\":")
            .map_err(serde_json::Error::io)?;
        write_u64_ascii(writer, l).map_err(serde_json::Error::io)?;
    }
    if let Some(c) = col {
        writer
            .write_all(b",\"col\":")
            .map_err(serde_json::Error::io)?;
        write_u64_ascii(writer, c).map_err(serde_json::Error::io)?;
    }
    writer
        .write_all(b"},\"actions\":")
        .map_err(serde_json::Error::io)?;
    if scratch.actions_buf.is_empty() {
        writer.write_all(b"[]").map_err(serde_json::Error::io)?;
    } else if harmonized_comment.is_some()
        || config_fixable_dup
        || lean_shared.is_some_and(|s| !s.is_empty())
    {
        let mut actions_val: Value = serde_json::from_slice(&scratch.actions_buf)?;
        patch_actions(
            &mut actions_val,
            harmonized_comment,
            config_fixable_dup,
            lean_shared,
        );
        serde_json::to_writer(&mut *writer, &actions_val)?;
    } else {
        writer
            .write_all(&scratch.actions_buf)
            .map_err(serde_json::Error::io)?;
    }
    writer
        .write_all(b",\"details\":")
        .map_err(serde_json::Error::io)?;
    writer
        .write_all(&scratch.details_buf)
        .map_err(serde_json::Error::io)?;
    writer.write_all(b"}").map_err(serde_json::Error::io)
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
            return writer
                .write_all(cached_bytes)
                .map_err(serde_json::Error::io);
        }
        let bytes = serde_json::to_vec(&crate::json_paths_stream::relative(actions, prefix))?;
        writer.write_all(&bytes).map_err(serde_json::Error::io)?;
        scratch.cached_unused_file_actions = Some((note.to_owned(), bytes));
        Ok(())
    } else {
        serde_json::to_writer(writer, &crate::json_paths_stream::relative(actions, prefix))
    }
}

fn write_json_str(writer: &mut JsonOut<'_>, s: &str) -> Result<(), serde_json::Error> {
    if s.bytes().any(|b| b < 0x20 || b == b'"' || b == b'\\') {
        serde_json::to_writer(writer, s)
    } else {
        writer.write_all(b"\"").map_err(serde_json::Error::io)?;
        writer
            .write_all(s.as_bytes())
            .map_err(serde_json::Error::io)?;
        writer.write_all(b"\"").map_err(serde_json::Error::io)
    }
}

fn write_confidence(
    writer: &mut JsonOut<'_>,
    item: &fallow_types::output_dead_code::UnusedFileFinding,
) -> Result<(), serde_json::Error> {
    if let Some(confidence) = item.confidence {
        writer
            .write_all(b",\"confidence\":")
            .map_err(serde_json::Error::io)?;
        serde_json::to_writer(&mut *writer, &confidence)?;
    }
    if !item.confidence_reasons.is_empty() {
        writer
            .write_all(b",\"confidence_reasons\":")
            .map_err(serde_json::Error::io)?;
        serde_json::to_writer(&mut *writer, &item.confidence_reasons)?;
    }
    Ok(())
}

/// Emit one compact v4 wire JSON row for an `UnusedFileFinding` directly to
/// `writer` without running `RowCaptureSerializer` or double-buffering.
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

    scratch.id_buf.clear();
    write_wire_finding_id(
        &mut scratch.id_buf,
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

    writer
        .write_all(b"{\"rule\":\"unused-file\",\"finding_id\":")
        .map_err(serde_json::Error::io)?;
    write_json_str(writer, scratch.id_buf.as_str())?;
    writer
        .write_all(b",\"severity\":\"")
        .map_err(serde_json::Error::io)?;
    writer
        .write_all(severity.as_bytes())
        .map_err(serde_json::Error::io)?;
    writer
        .write_all(b"\",\"location\":{\"path\":")
        .map_err(serde_json::Error::io)?;
    write_json_str(writer, rel_path)?;
    writer
        .write_all(b"},\"actions\":")
        .map_err(serde_json::Error::io)?;
    write_unused_file_actions(writer, scratch, &item.actions, prefix)?;
    writer
        .write_all(b",\"details\":{\"path\":")
        .map_err(serde_json::Error::io)?;
    write_json_str(writer, rel_path)?;
    if let Some(introduced) = item.introduced {
        writer
            .write_all(b",\"introduced\":")
            .map_err(serde_json::Error::io)?;
        serde_json::to_writer(&mut *writer, &introduced)?;
    }
    if let Some(sev) = eff_sev {
        writer
            .write_all(b",\"effective_severity\":\"")
            .map_err(serde_json::Error::io)?;
        writer
            .write_all(sev.as_bytes())
            .map_err(serde_json::Error::io)?;
        writer.write_all(b"\"").map_err(serde_json::Error::io)?;
    }
    if !item.reachability_caveats.is_empty() {
        writer
            .write_all(b",\"reachability_caveats\":")
            .map_err(serde_json::Error::io)?;
        if let Some((cached_caveats, cached_bytes)) = &scratch.cached_caveats
            && cached_caveats.as_slice() == item.reachability_caveats.as_slice()
        {
            writer
                .write_all(cached_bytes)
                .map_err(serde_json::Error::io)?;
        } else {
            let bytes = serde_json::to_vec(&crate::json_paths_stream::relative(
                &item.reachability_caveats,
                prefix,
            ))?;
            writer.write_all(&bytes).map_err(serde_json::Error::io)?;
            scratch.cached_caveats = Some((item.reachability_caveats.clone(), bytes));
        }
    }
    write_confidence(writer, item)?;
    writer.write_all(b"}}").map_err(serde_json::Error::io)
}

fn write_u64_ascii(writer: &mut JsonOut<'_>, mut value: u64) -> std::io::Result<()> {
    let mut buf = [0_u8; 20];
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    writer.write_all(&buf[pos..])
}

// ---------------------------------------------------------------------------
// Forwarding macros for compact JSON tee serializers
// ---------------------------------------------------------------------------

macro_rules! forward_prim_to_json {
    () => {
        fn serialize_bool(self, v: bool) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_i8(self, v: i8) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_i16(self, v: i16) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_i32(self, v: i32) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_i64(self, v: i64) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_u8(self, v: u8) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_u16(self, v: u16) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_u32(self, v: u32) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_u64(self, v: u64) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_f32(self, v: f32) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &f64::from(v))
        }
        fn serialize_f64(self, v: f64) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_bytes(self, v: &[u8]) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, v)
        }
        fn serialize_none(self) -> Result<(), Self::Error> {
            self.buf.extend_from_slice(b"null");
            Ok(())
        }
        fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), Self::Error> {
            value.serialize(self)
        }
        fn serialize_unit(self) -> Result<(), Self::Error> {
            self.buf.extend_from_slice(b"null");
            Ok(())
        }
        fn serialize_unit_struct(self, _name: &'static str) -> Result<(), Self::Error> {
            self.buf.extend_from_slice(b"null");
            Ok(())
        }
        fn serialize_newtype_struct<T: ?Sized + Serialize>(
            self,
            _name: &'static str,
            value: &T,
        ) -> Result<(), Self::Error> {
            value.serialize(self)
        }
        fn serialize_newtype_variant<T: ?Sized + Serialize>(
            self,
            _name: &'static str,
            _idx: u32,
            variant: &'static str,
            value: &T,
        ) -> Result<(), Self::Error> {
            self.buf.push(b'{');
            serde_json::to_writer(&mut *self.buf, variant)?;
            self.buf.push(b':');
            let mut ser = serde_json::Serializer::new(&mut *self.buf);
            value.serialize(&mut ser)?;
            self.buf.push(b'}');
            Ok(())
        }
    };
}

macro_rules! forward_str_to_json {
    () => {
        fn serialize_char(self, v: char) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, &v)
        }
        fn serialize_str(self, v: &str) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, v)
        }
        fn serialize_unit_variant(
            self,
            _name: &'static str,
            _idx: u32,
            variant: &'static str,
        ) -> Result<(), Self::Error> {
            serde_json::to_writer(&mut *self.buf, variant)
        }
    };
}

macro_rules! forward_seq_to_json {
    () => {
        fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
            self.buf.push(b'[');
            Ok(JsonSeqForward {
                buf: self.buf,
                first: true,
            })
        }
        fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> {
            self.buf.push(b'[');
            Ok(JsonSeqForward {
                buf: self.buf,
                first: true,
            })
        }
    };
}

macro_rules! forward_map_to_json {
    () => {
        fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
            self.buf.push(b'{');
            Ok(JsonMapForward {
                buf: self.buf,
                first: true,
            })
        }
        fn serialize_struct(
            self,
            _name: &'static str,
            _len: usize,
        ) -> Result<Self::SerializeStruct, Self::Error> {
            self.buf.push(b'{');
            Ok(JsonMapForward {
                buf: self.buf,
                first: true,
            })
        }
    };
}

macro_rules! forward_variants_to_json {
    () => {
        fn serialize_tuple_struct(
            self,
            _name: &'static str,
            _len: usize,
        ) -> Result<Self::SerializeTupleStruct, Self::Error> {
            self.buf.push(b'[');
            Ok(JsonSeqForward {
                buf: self.buf,
                first: true,
            })
        }
        fn serialize_tuple_variant(
            self,
            _name: &'static str,
            _idx: u32,
            variant: &'static str,
            _len: usize,
        ) -> Result<Self::SerializeTupleVariant, Self::Error> {
            self.buf.push(b'{');
            serde_json::to_writer(&mut *self.buf, variant)?;
            self.buf.extend_from_slice(b":[");
            Ok(JsonVariantSeqForward {
                buf: self.buf,
                first: true,
            })
        }
        fn serialize_struct_variant(
            self,
            _name: &'static str,
            _idx: u32,
            variant: &'static str,
            _len: usize,
        ) -> Result<Self::SerializeStructVariant, Self::Error> {
            self.buf.push(b'{');
            serde_json::to_writer(&mut *self.buf, variant)?;
            self.buf.extend_from_slice(b":{");
            Ok(JsonVariantMapForward {
                buf: self.buf,
                first: true,
            })
        }
    };
}

macro_rules! impl_scalar_tee {
    ($name:ident, $target:ident, $target_ty:ty, $rec_str:ident, $rec_u64:ident, $rec_bool:ident) => {
        struct $name<'a> {
            buf: &'a mut Vec<u8>,
            key: &'a str,
            $target: &'a mut $target_ty,
        }

        impl<'a> Serializer for &'a mut $name<'_> {
            type Ok = ();
            type Error = serde_json::Error;
            type SerializeSeq = JsonSeqForward<'a>;
            type SerializeTuple = JsonSeqForward<'a>;
            type SerializeTupleStruct = JsonSeqForward<'a>;
            type SerializeTupleVariant = JsonVariantSeqForward<'a>;
            type SerializeMap = JsonMapForward<'a>;
            type SerializeStruct = JsonMapForward<'a>;
            type SerializeStructVariant = JsonVariantMapForward<'a>;

            forward_seq_to_json!();
            forward_map_to_json!();
            forward_variants_to_json!();

            fn serialize_bool(self, v: bool) -> Result<(), Self::Error> {
                self.$target.$rec_bool(self.key, v);
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_i8(self, v: i8) -> Result<(), Self::Error> {
                if let Ok(u) = u64::try_from(v) {
                    self.$target.$rec_u64(self.key, u);
                }
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_i16(self, v: i16) -> Result<(), Self::Error> {
                if let Ok(u) = u64::try_from(v) {
                    self.$target.$rec_u64(self.key, u);
                }
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_i32(self, v: i32) -> Result<(), Self::Error> {
                if let Ok(u) = u64::try_from(v) {
                    self.$target.$rec_u64(self.key, u);
                }
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_i64(self, v: i64) -> Result<(), Self::Error> {
                if let Ok(u) = u64::try_from(v) {
                    self.$target.$rec_u64(self.key, u);
                }
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_u8(self, v: u8) -> Result<(), Self::Error> {
                self.$target.$rec_u64(self.key, u64::from(v));
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_u16(self, v: u16) -> Result<(), Self::Error> {
                self.$target.$rec_u64(self.key, u64::from(v));
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_u32(self, v: u32) -> Result<(), Self::Error> {
                self.$target.$rec_u64(self.key, u64::from(v));
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_u64(self, v: u64) -> Result<(), Self::Error> {
                self.$target.$rec_u64(self.key, v);
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_f32(self, v: f32) -> Result<(), Self::Error> {
                serde_json::to_writer(&mut *self.buf, &f64::from(v))
            }
            fn serialize_f64(self, v: f64) -> Result<(), Self::Error> {
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_char(self, v: char) -> Result<(), Self::Error> {
                let mut b = [0_u8; 4];
                self.$target.$rec_str(self.key, v.encode_utf8(&mut b));
                serde_json::to_writer(&mut *self.buf, &v)
            }
            fn serialize_str(self, v: &str) -> Result<(), Self::Error> {
                self.$target.$rec_str(self.key, v);
                serde_json::to_writer(&mut *self.buf, v)
            }
            fn serialize_bytes(self, v: &[u8]) -> Result<(), Self::Error> {
                serde_json::to_writer(&mut *self.buf, v)
            }
            fn serialize_none(self) -> Result<(), Self::Error> {
                self.buf.extend_from_slice(b"null");
                Ok(())
            }
            fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), Self::Error> {
                value.serialize(self)
            }
            fn serialize_unit(self) -> Result<(), Self::Error> {
                self.buf.extend_from_slice(b"null");
                Ok(())
            }
            fn serialize_unit_struct(self, _name: &'static str) -> Result<(), Self::Error> {
                self.buf.extend_from_slice(b"null");
                Ok(())
            }
            fn serialize_unit_variant(
                self,
                _name: &'static str,
                _idx: u32,
                variant: &'static str,
            ) -> Result<(), Self::Error> {
                self.$target.$rec_str(self.key, variant);
                serde_json::to_writer(&mut *self.buf, variant)
            }
            fn serialize_newtype_struct<T: ?Sized + Serialize>(
                self,
                _name: &'static str,
                value: &T,
            ) -> Result<(), Self::Error> {
                value.serialize(self)
            }
            fn serialize_newtype_variant<T: ?Sized + Serialize>(
                self,
                _name: &'static str,
                _idx: u32,
                variant: &'static str,
                value: &T,
            ) -> Result<(), Self::Error> {
                self.buf.push(b'{');
                serde_json::to_writer(&mut *self.buf, variant)?;
                self.buf.push(b':');
                let mut ser = serde_json::Serializer::new(&mut *self.buf);
                value.serialize(&mut ser)?;
                self.buf.push(b'}');
                Ok(())
            }
            fn collect_str<T: ?Sized + fmt::Display>(self, value: &T) -> Result<(), Self::Error> {
                let s = value.to_string();
                self.serialize_str(&s)
            }
        }
    };
}

// ---------------------------------------------------------------------------
// Root object serializer (writes `details_buf`, routes `actions` & `finding_id`)
// ---------------------------------------------------------------------------

struct RootRowSerializer<'a> {
    scratch: &'a mut RowScratch,
}

macro_rules! err_expected_obj {
    ($($fn_name:ident ($($arg:ident : $ty:ty),*)),* $(,)?) => {
        $(fn $fn_name(self, $($arg: $ty),*) -> Result<(), Self::Error> {
            Err(ser::Error::custom("expected finding object"))
        })*
    };
}

impl<'a> Serializer for RootRowSerializer<'a> {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = ser::Impossible<(), serde_json::Error>;
    type SerializeTuple = ser::Impossible<(), serde_json::Error>;
    type SerializeTupleStruct = ser::Impossible<(), serde_json::Error>;
    type SerializeTupleVariant = ser::Impossible<(), serde_json::Error>;
    type SerializeMap = RootObjSerializer<'a>;
    type SerializeStruct = RootObjSerializer<'a>;
    type SerializeStructVariant = ser::Impossible<(), serde_json::Error>;

    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        self.scratch.details_buf.push(b'{');
        Ok(RootObjSerializer {
            scratch: self.scratch,
            first: true,
            pending_key: String::new(),
        })
    }

    fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        self.scratch.details_buf.push(b'{');
        Ok(RootObjSerializer {
            scratch: self.scratch,
            first: true,
            pending_key: String::new(),
        })
    }

    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), Self::Error> {
        value.serialize(self)
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        value.serialize(self)
    }

    err_expected_obj!(
        serialize_bool(_v: bool),
        serialize_i8(_v: i8),
        serialize_i16(_v: i16),
        serialize_i32(_v: i32),
        serialize_i64(_v: i64),
        serialize_u8(_v: u8),
        serialize_u16(_v: u16),
        serialize_u32(_v: u32),
        serialize_u64(_v: u64),
        serialize_f32(_v: f32),
        serialize_f64(_v: f64),
        serialize_char(_v: char),
        serialize_str(_v: &str),
        serialize_bytes(_v: &[u8]),
        serialize_none(),
        serialize_unit(),
        serialize_unit_struct(_name: &'static str),
        serialize_unit_variant(_name: &'static str, _idx: u32, _variant: &'static str),
    );

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _idx: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<(), Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _idx: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _idx: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(ser::Error::custom("expected finding object"))
    }
}

struct RootObjSerializer<'a> {
    scratch: &'a mut RowScratch,
    first: bool,
    pending_key: String,
}

impl RootObjSerializer<'_> {
    fn emit_field<T: ?Sized + Serialize>(
        &mut self,
        key: &str,
        value: &T,
    ) -> Result<(), serde_json::Error> {
        if key == "actions" {
            self.scratch.actions_buf.clear();
            let mut ser = serde_json::Serializer::new(&mut self.scratch.actions_buf);
            value.serialize(&mut ser)?;
            if self.scratch.actions_buf.first() != Some(&b'[') {
                self.scratch.actions_buf.clear();
            }
            return Ok(());
        }
        if key == "finding_id" {
            let mut cap = JsonStringCapture(None);
            let _ = value.serialize(&mut cap);
            self.scratch.meta.finding_id = match cap.0 {
                Some(id) if !id.is_empty() => CapturedFindingId::Present(id),
                _ => CapturedFindingId::Blank,
            };
            return Ok(());
        }
        if !self.first {
            self.scratch.details_buf.push(b',');
        }
        self.first = false;
        serde_json::to_writer(&mut self.scratch.details_buf, key)?;
        self.scratch.details_buf.push(b':');

        if let Some(site_idx) = SITE_ARRAY_KEYS.iter().position(|&k| k == key) {
            self.scratch.meta.sites_mask |= 1u8 << site_idx;
            let mut tee = SiteArrayTee {
                buf: &mut self.scratch.details_buf,
                site: &mut self.scratch.meta.sites[site_idx],
            };
            value.serialize(&mut tee)
        } else if key == "chain" {
            self.scratch.meta.chain_hop_touched = true;
            let mut tee = ChainTee {
                buf: &mut self.scratch.details_buf,
                hop: &mut self.scratch.meta.chain_hop,
            };
            value.serialize(&mut tee)
        } else if key == "files" {
            let mut tee = FirstStrArrayTee {
                buf: &mut self.scratch.details_buf,
                out: &mut self.scratch.meta.files_0,
            };
            value.serialize(&mut tee)
        } else if is_root_scalar_key(key) {
            let mut tee = RootScalarTee {
                buf: &mut self.scratch.details_buf,
                key,
                meta: &mut self.scratch.meta,
            };
            value.serialize(&mut tee)
        } else {
            let mut ser = serde_json::Serializer::new(&mut self.scratch.details_buf);
            value.serialize(&mut ser)
        }
    }
}

fn is_root_scalar_key(key: &str) -> bool {
    PATH_KEYS.contains(&key)
        || NAME_KEYS.contains(&key)
        || matches!(
            key,
            "line"
                | "start_line"
                | "col"
                | "start_col"
                | "effective_severity"
                | "severity"
                | "fingerprint"
                | "problem"
                | "token"
                | "exceeded"
                | "code"
                | "missing_reason"
        )
}

impl SerializeStruct for RootObjSerializer<'_> {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.emit_field(key, value)
    }

    fn end(self) -> Result<(), Self::Error> {
        self.scratch.details_buf.push(b'}');
        Ok(())
    }
}

impl SerializeMap for RootObjSerializer<'_> {
    type Ok = ();
    type Error = serde_json::Error;

    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        let mut cap = SingleStrCapture(None);
        key.serialize(&mut cap)?;
        self.pending_key = cap.0.unwrap_or_default();
        Ok(())
    }

    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        let key = std::mem::take(&mut self.pending_key);
        let res = self.emit_field(&key, value);
        self.pending_key = key;
        self.pending_key.clear();
        res
    }

    fn end(self) -> Result<(), Self::Error> {
        self.scratch.details_buf.push(b'}');
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Minimal tee serializers
// ---------------------------------------------------------------------------

struct JsonStringCapture(Option<String>);

macro_rules! ignore_non_string {
    ($($fn_name:ident ($($arg:ident : $ty:ty),*)),* $(,)?) => {
        $(fn $fn_name(self, $($arg: $ty),*) -> Result<(), Self::Error> { Ok(()) })*
    };
}

impl Serializer for &mut JsonStringCapture {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = ser::Impossible<(), serde_json::Error>;
    type SerializeTuple = ser::Impossible<(), serde_json::Error>;
    type SerializeTupleStruct = ser::Impossible<(), serde_json::Error>;
    type SerializeTupleVariant = ser::Impossible<(), serde_json::Error>;
    type SerializeMap = ser::Impossible<(), serde_json::Error>;
    type SerializeStruct = ser::Impossible<(), serde_json::Error>;
    type SerializeStructVariant = ser::Impossible<(), serde_json::Error>;

    fn serialize_str(self, v: &str) -> Result<(), Self::Error> {
        self.0 = Some(v.to_owned());
        Ok(())
    }
    fn serialize_char(self, v: char) -> Result<(), Self::Error> {
        self.0 = Some(v.to_string());
        Ok(())
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _idx: u32,
        variant: &'static str,
    ) -> Result<(), Self::Error> {
        self.0 = Some(variant.to_owned());
        Ok(())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), Self::Error> {
        value.serialize(self)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        value.serialize(self)
    }

    ignore_non_string!(
        serialize_none(),
        serialize_unit(),
        serialize_bool(_v: bool),
        serialize_i8(_v: i8),
        serialize_i16(_v: i16),
        serialize_i32(_v: i32),
        serialize_i64(_v: i64),
        serialize_u8(_v: u8),
        serialize_u16(_v: u16),
        serialize_u32(_v: u32),
        serialize_u64(_v: u64),
        serialize_f32(_v: f32),
        serialize_f64(_v: f64),
        serialize_bytes(_v: &[u8]),
        serialize_unit_struct(_name: &'static str),
    );

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _idx: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<(), Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _idx: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _idx: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
}

struct SingleStrCapture(Option<String>);

macro_rules! stringify_scalar_key {
    ($($fn_name:ident ($ty:ty)),* $(,)?) => {
        $(
            fn $fn_name(self, v: $ty) -> Result<(), Self::Error> {
                self.0 = Some(v.to_string());
                Ok(())
            }
        )*
    };
}

impl Serializer for &mut SingleStrCapture {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = ser::Impossible<(), serde_json::Error>;
    type SerializeTuple = ser::Impossible<(), serde_json::Error>;
    type SerializeTupleStruct = ser::Impossible<(), serde_json::Error>;
    type SerializeTupleVariant = ser::Impossible<(), serde_json::Error>;
    type SerializeMap = ser::Impossible<(), serde_json::Error>;
    type SerializeStruct = ser::Impossible<(), serde_json::Error>;
    type SerializeStructVariant = ser::Impossible<(), serde_json::Error>;

    fn serialize_str(self, v: &str) -> Result<(), Self::Error> {
        self.0 = Some(v.to_owned());
        Ok(())
    }
    fn serialize_char(self, v: char) -> Result<(), Self::Error> {
        self.0 = Some(v.to_string());
        Ok(())
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _idx: u32,
        variant: &'static str,
    ) -> Result<(), Self::Error> {
        self.0 = Some(variant.to_owned());
        Ok(())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> Result<(), Self::Error> {
        value.serialize(self)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        value.serialize(self)
    }

    stringify_scalar_key!(
        serialize_bool(bool),
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
    );

    fn serialize_f32(self, v: f32) -> Result<(), Self::Error> {
        self.serialize_f64(f64::from(v))
    }
    fn serialize_f64(self, v: f64) -> Result<(), Self::Error> {
        if !v.is_finite() {
            return Err(ser::Error::custom("key must be a string"));
        }
        self.0 = Some(serde_json::to_string(&v)?);
        Ok(())
    }
    fn serialize_none(self) -> Result<(), Self::Error> {
        Err(ser::Error::custom("key must be a string"))
    }
    fn serialize_unit(self) -> Result<(), Self::Error> {
        Err(ser::Error::custom("key must be a string"))
    }
    fn serialize_bytes(self, _v: &[u8]) -> Result<(), Self::Error> {
        Err(ser::Error::custom("key must be a string"))
    }
    fn serialize_unit_struct(self, _name: &'static str) -> Result<(), Self::Error> {
        Err(ser::Error::custom("key must be a string"))
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _idx: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<(), Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _idx: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _idx: u32,
        _variant: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Err(ser::Error::custom("not a string"))
    }
}

struct JsonSeqForward<'a> {
    buf: &'a mut Vec<u8>,
    first: bool,
}
impl SerializeSeq for JsonSeqForward<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        if !self.first {
            self.buf.push(b',');
        }
        self.first = false;
        let mut ser = serde_json::Serializer::new(&mut *self.buf);
        value.serialize(&mut ser)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.push(b']');
        Ok(())
    }
}
impl SerializeTuple for JsonSeqForward<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        SerializeSeq::end(self)
    }
}
impl SerializeTupleStruct for JsonSeqForward<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        SerializeSeq::end(self)
    }
}

struct JsonVariantSeqForward<'a> {
    buf: &'a mut Vec<u8>,
    first: bool,
}
impl SerializeTupleVariant for JsonVariantSeqForward<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        if !self.first {
            self.buf.push(b',');
        }
        self.first = false;
        let mut ser = serde_json::Serializer::new(&mut *self.buf);
        value.serialize(&mut ser)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.extend_from_slice(b"]}");
        Ok(())
    }
}

struct JsonMapForward<'a> {
    buf: &'a mut Vec<u8>,
    first: bool,
}
impl SerializeMap for JsonMapForward<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        if !self.first {
            self.buf.push(b',');
        }
        self.first = false;
        let mut ser = serde_json::Serializer::new(&mut *self.buf);
        key.serialize(&mut ser)?;
        self.buf.push(b':');
        Ok(())
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        let mut ser = serde_json::Serializer::new(&mut *self.buf);
        value.serialize(&mut ser)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.push(b'}');
        Ok(())
    }
}
impl SerializeStruct for JsonMapForward<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        if !self.first {
            self.buf.push(b',');
        }
        self.first = false;
        serde_json::to_writer(&mut *self.buf, key)?;
        self.buf.push(b':');
        let mut ser = serde_json::Serializer::new(&mut *self.buf);
        value.serialize(&mut ser)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.push(b'}');
        Ok(())
    }
}

struct JsonVariantMapForward<'a> {
    buf: &'a mut Vec<u8>,
    first: bool,
}
impl SerializeStructVariant for JsonVariantMapForward<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        if !self.first {
            self.buf.push(b',');
        }
        self.first = false;
        serde_json::to_writer(&mut *self.buf, key)?;
        self.buf.push(b':');
        let mut ser = serde_json::Serializer::new(&mut *self.buf);
        value.serialize(&mut ser)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.extend_from_slice(b"}}");
        Ok(())
    }
}

impl_scalar_tee!(
    RootScalarTee,
    meta,
    RowMeta,
    record_root_str,
    record_root_u64,
    record_root_bool
);
impl_scalar_tee!(
    SiteScalarTee,
    site,
    SiteCapture,
    record_str,
    record_u64,
    record_bool
);

struct SiteObjTee<'a> {
    buf: &'a mut Vec<u8>,
    site: &'a mut SiteCapture,
}

impl<'a> Serializer for &'a mut SiteObjTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = JsonSeqForward<'a>;
    type SerializeTuple = JsonSeqForward<'a>;
    type SerializeTupleStruct = JsonSeqForward<'a>;
    type SerializeTupleVariant = JsonVariantSeqForward<'a>;
    type SerializeMap = SiteObjMapTee<'a>;
    type SerializeStruct = SiteObjMapTee<'a>;
    type SerializeStructVariant = JsonVariantMapForward<'a>;

    forward_prim_to_json!();
    forward_seq_to_json!();
    forward_variants_to_json!();

    fn serialize_str(self, v: &str) -> Result<(), Self::Error> {
        self.site.str_val = Some(v.to_owned());
        serde_json::to_writer(&mut *self.buf, v)
    }
    fn serialize_char(self, v: char) -> Result<(), Self::Error> {
        let mut b = [0_u8; 4];
        self.site.str_val = Some(v.encode_utf8(&mut b).to_owned());
        serde_json::to_writer(&mut *self.buf, &v)
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _idx: u32,
        variant: &'static str,
    ) -> Result<(), Self::Error> {
        self.site.str_val = Some(variant.to_owned());
        serde_json::to_writer(&mut *self.buf, variant)
    }
    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        self.buf.push(b'{');
        Ok(SiteObjMapTee {
            buf: self.buf,
            site: self.site,
            first: true,
            pending_key: String::new(),
        })
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        self.buf.push(b'{');
        Ok(SiteObjMapTee {
            buf: self.buf,
            site: self.site,
            first: true,
            pending_key: String::new(),
        })
    }
}

struct SiteObjMapTee<'a> {
    buf: &'a mut Vec<u8>,
    site: &'a mut SiteCapture,
    first: bool,
    pending_key: String,
}

impl SiteObjMapTee<'_> {
    fn emit_field<T: ?Sized + Serialize>(
        &mut self,
        key: &str,
        value: &T,
    ) -> Result<(), serde_json::Error> {
        if !self.first {
            self.buf.push(b',');
        }
        self.first = false;
        serde_json::to_writer(&mut *self.buf, key)?;
        self.buf.push(b':');
        if PATH_KEYS.contains(&key) || matches!(key, "line" | "start_line" | "col" | "start_col") {
            let mut tee = SiteScalarTee {
                buf: self.buf,
                key,
                site: self.site,
            };
            value.serialize(&mut tee)
        } else {
            let mut ser = serde_json::Serializer::new(&mut *self.buf);
            value.serialize(&mut ser)
        }
    }
}

impl SerializeStruct for SiteObjMapTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.emit_field(key, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.push(b'}');
        Ok(())
    }
}

impl SerializeMap for SiteObjMapTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        let mut cap = SingleStrCapture(None);
        key.serialize(&mut cap)?;
        self.pending_key = cap.0.unwrap_or_default();
        Ok(())
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        let key = std::mem::take(&mut self.pending_key);
        let res = self.emit_field(&key, value);
        self.pending_key = key;
        self.pending_key.clear();
        res
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.push(b'}');
        Ok(())
    }
}

struct SiteArrayTee<'a> {
    buf: &'a mut Vec<u8>,
    site: &'a mut SiteCapture,
}

impl<'a> Serializer for &'a mut SiteArrayTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = SiteArraySeqTee<'a>;
    type SerializeTuple = SiteArraySeqTee<'a>;
    type SerializeTupleStruct = JsonSeqForward<'a>;
    type SerializeTupleVariant = JsonVariantSeqForward<'a>;
    type SerializeMap = JsonMapForward<'a>;
    type SerializeStruct = JsonMapForward<'a>;
    type SerializeStructVariant = JsonVariantMapForward<'a>;

    forward_prim_to_json!();
    forward_str_to_json!();
    forward_map_to_json!();
    forward_variants_to_json!();

    fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        self.buf.push(b'[');
        Ok(SiteArraySeqTee {
            buf: self.buf,
            site: self.site,
            index: 0,
        })
    }
    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        self.buf.push(b'[');
        Ok(SiteArraySeqTee {
            buf: self.buf,
            site: self.site,
            index: 0,
        })
    }
}

struct SiteArraySeqTee<'a> {
    buf: &'a mut Vec<u8>,
    site: &'a mut SiteCapture,
    index: usize,
}

impl SerializeSeq for SiteArraySeqTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        if self.index > 0 {
            self.buf.push(b',');
        }
        let idx = self.index;
        self.index += 1;
        if idx == 0 {
            self.site.present = true;
            let mut tee = SiteObjTee {
                buf: self.buf,
                site: self.site,
            };
            value.serialize(&mut tee)
        } else {
            let mut ser = serde_json::Serializer::new(&mut *self.buf);
            value.serialize(&mut ser)
        }
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.push(b']');
        Ok(())
    }
}
impl SerializeTuple for SiteArraySeqTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        SerializeSeq::end(self)
    }
}

struct ChainTee<'a> {
    buf: &'a mut Vec<u8>,
    hop: &'a mut SiteCapture,
}

impl<'a> Serializer for &'a mut ChainTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = JsonSeqForward<'a>;
    type SerializeTuple = JsonSeqForward<'a>;
    type SerializeTupleStruct = JsonSeqForward<'a>;
    type SerializeTupleVariant = JsonVariantSeqForward<'a>;
    type SerializeMap = ChainMapTee<'a>;
    type SerializeStruct = ChainMapTee<'a>;
    type SerializeStructVariant = JsonVariantMapForward<'a>;

    forward_prim_to_json!();
    forward_str_to_json!();
    forward_seq_to_json!();
    forward_variants_to_json!();

    fn serialize_struct(
        self,
        _name: &'static str,
        _len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        self.buf.push(b'{');
        Ok(ChainMapTee {
            buf: self.buf,
            hop: self.hop,
            first: true,
            pending_key: String::new(),
        })
    }
    fn serialize_map(self, _len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        self.buf.push(b'{');
        Ok(ChainMapTee {
            buf: self.buf,
            hop: self.hop,
            first: true,
            pending_key: String::new(),
        })
    }
}

struct ChainMapTee<'a> {
    buf: &'a mut Vec<u8>,
    hop: &'a mut SiteCapture,
    first: bool,
    pending_key: String,
}

impl ChainMapTee<'_> {
    fn emit_field<T: ?Sized + Serialize>(
        &mut self,
        key: &str,
        value: &T,
    ) -> Result<(), serde_json::Error> {
        if !self.first {
            self.buf.push(b',');
        }
        self.first = false;
        serde_json::to_writer(&mut *self.buf, key)?;
        self.buf.push(b':');
        if key == "hops" {
            let mut tee = SiteArrayTee {
                buf: self.buf,
                site: self.hop,
            };
            value.serialize(&mut tee)
        } else {
            let mut ser = serde_json::Serializer::new(&mut *self.buf);
            value.serialize(&mut ser)
        }
    }
}

impl SerializeStruct for ChainMapTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.emit_field(key, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.push(b'}');
        Ok(())
    }
}

impl SerializeMap for ChainMapTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> Result<(), Self::Error> {
        let mut cap = SingleStrCapture(None);
        key.serialize(&mut cap)?;
        self.pending_key = cap.0.unwrap_or_default();
        Ok(())
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        let key = std::mem::take(&mut self.pending_key);
        let res = self.emit_field(&key, value);
        self.pending_key = key;
        self.pending_key.clear();
        res
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.push(b'}');
        Ok(())
    }
}

struct FirstStrArrayTee<'a> {
    buf: &'a mut Vec<u8>,
    out: &'a mut Option<String>,
}

impl<'a> Serializer for &'a mut FirstStrArrayTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    type SerializeSeq = FirstStrSeqTee<'a>;
    type SerializeTuple = FirstStrSeqTee<'a>;
    type SerializeTupleStruct = JsonSeqForward<'a>;
    type SerializeTupleVariant = JsonVariantSeqForward<'a>;
    type SerializeMap = JsonMapForward<'a>;
    type SerializeStruct = JsonMapForward<'a>;
    type SerializeStructVariant = JsonVariantMapForward<'a>;

    forward_prim_to_json!();
    forward_str_to_json!();
    forward_map_to_json!();
    forward_variants_to_json!();

    fn serialize_seq(self, _len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        self.buf.push(b'[');
        Ok(FirstStrSeqTee {
            buf: self.buf,
            out: self.out,
            index: 0,
        })
    }
    fn serialize_tuple(self, _len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        self.buf.push(b'[');
        Ok(FirstStrSeqTee {
            buf: self.buf,
            out: self.out,
            index: 0,
        })
    }
}

struct FirstStrSeqTee<'a> {
    buf: &'a mut Vec<u8>,
    out: &'a mut Option<String>,
    index: usize,
}

impl SerializeSeq for FirstStrSeqTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        if self.index > 0 {
            self.buf.push(b',');
        }
        let idx = self.index;
        self.index += 1;
        if idx == 0 {
            let mut site = SiteCapture::default();
            let mut tee = SiteObjTee {
                buf: self.buf,
                site: &mut site,
            };
            value.serialize(&mut tee)?;
            if let Some(s) = site.str_val {
                *self.out = Some(s);
            }
            Ok(())
        } else {
            let mut ser = serde_json::Serializer::new(&mut *self.buf);
            value.serialize(&mut ser)
        }
    }
    fn end(self) -> Result<(), Self::Error> {
        self.buf.push(b']');
        Ok(())
    }
}
impl SerializeTuple for FirstStrSeqTee<'_> {
    type Ok = ();
    type Error = serde_json::Error;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> Result<(), Self::Error> {
        SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> Result<(), Self::Error> {
        SerializeSeq::end(self)
    }
}
