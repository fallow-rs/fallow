//! Parsers for CI test timing reports (Vitest/Jest JSON, JUnit XML, and generic JSON).

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

/// One normalized test file timing entry extracted from a CI report.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ParsedTestTiming {
    pub(super) test_file: String,
    pub(super) duration_ms: f64,
    pub(super) test_count: Option<u64>,
    pub(super) reached_production_functions: Option<Vec<String>>,
}

/// Parsed CI test timings plus any JUnit entries that lacked a resolvable file path.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ParsedTimings {
    pub(super) entries: Vec<ParsedTestTiming>,
    pub(super) unresolved_junit_entries: usize,
}

/// Read and parse a CI test timing file, normalizing all test file paths to
/// repo-relative forward-slash paths.
pub(super) fn parse_timings_file(
    path: &Path,
    root: &Path,
    known_files: &FxHashSet<String>,
) -> Result<ParsedTimings, String> {
    let content = std::fs::read_to_string(path)
        .map_err(|err| format!("failed to read timings file {}: {err}", path.display()))?;
    parse_timings_str(&content, root, known_files)
}

/// Parse CI test timings from raw text (Vitest/Jest JSON, JUnit XML, or
/// generic JSON) and normalize paths relative to `root`.
fn parse_timings_str(
    content: &str,
    root: &Path,
    known_files: &FxHashSet<String>,
) -> Result<ParsedTimings, String> {
    let trimmed = content.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("timings file is empty".to_owned());
    }
    let (raw_entries, unresolved_junit_entries) = if trimmed.starts_with('<') {
        parse_junit_xml(trimmed, root, known_files)?
    } else {
        (parse_json_timings(trimmed, root)?, 0)
    };
    Ok(ParsedTimings {
        entries: aggregate_entries(raw_entries),
        unresolved_junit_entries,
    })
}

fn aggregate_entries(entries: Vec<ParsedTestTiming>) -> Vec<ParsedTestTiming> {
    let mut merged: FxHashMap<String, ParsedTestTiming> = FxHashMap::default();
    for entry in entries {
        if entry.test_file.is_empty() {
            continue;
        }
        match merged.get_mut(&entry.test_file) {
            Some(existing) => merge_entry(existing, entry),
            None => {
                merged.insert(entry.test_file.clone(), entry);
            }
        }
    }
    let mut out: Vec<ParsedTestTiming> = merged
        .into_values()
        .map(|mut item| {
            if let Some(funcs) = item.reached_production_functions.as_mut() {
                funcs.sort();
                funcs.dedup();
            }
            item
        })
        .collect();
    out.sort_by(|a, b| a.test_file.cmp(&b.test_file));
    out
}

fn merge_entry(existing: &mut ParsedTestTiming, incoming: ParsedTestTiming) {
    existing.duration_ms += incoming.duration_ms;
    existing.test_count = match (existing.test_count, incoming.test_count) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    if let Some(funcs) = incoming.reached_production_functions {
        existing
            .reached_production_functions
            .get_or_insert_with(Vec::new)
            .extend(funcs);
    }
}

fn parse_json_timings(content: &str, root: &Path) -> Result<Vec<ParsedTestTiming>, String> {
    let value: Value = serde_json::from_str(content)
        .map_err(|err| format!("failed to parse timings JSON: {err}"))?;
    if let Some(arr) = value.as_array() {
        return parse_generic_array(arr, root);
    }
    if let Some(obj) = value.as_object() {
        if let Some(results) = obj.get("testResults").and_then(Value::as_array) {
            return parse_vitest_jest_results(results, root);
        }
        if let Some(tests) = obj.get("tests").and_then(Value::as_array) {
            return parse_generic_array(tests, root);
        }
    }
    Err(
        "unrecognized timings JSON shape: expected Vitest/Jest JSON (`testResults[]`), \
         generic JSON (`[{ testFile, durationMs }]` or `{ tests: [...] }`), or JUnit XML"
            .to_owned(),
    )
}

fn parse_vitest_jest_results(
    results: &[Value],
    root: &Path,
) -> Result<Vec<ParsedTestTiming>, String> {
    let mut out = Vec::with_capacity(results.len());
    for (idx, item) in results.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| format!("testResults[{idx}] is not a JSON object"))?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("testResults[{idx}] is missing string field `name`"))?;
        let test_file = normalize_test_path(name, root);
        if test_file.is_empty() {
            return Err(format!("testResults[{idx}].name must not be empty"));
        }
        let duration_ms = extract_vitest_jest_duration(obj, idx)?;
        let test_count = obj
            .get("assertionResults")
            .and_then(Value::as_array)
            .map(|arr| arr.len() as u64);
        out.push(ParsedTestTiming {
            test_file,
            duration_ms,
            test_count,
            reached_production_functions: None,
        });
    }
    Ok(out)
}

fn extract_vitest_jest_duration(
    obj: &serde_json::Map<String, Value>,
    idx: usize,
) -> Result<f64, String> {
    if let Some(span) = extract_start_end_duration(obj, idx)? {
        return Ok(span);
    }
    if let Some(runtime) = obj
        .get("perfStats")
        .and_then(|stats| stats.get("runtime"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Ok(runtime);
    }
    Ok(sum_assertion_durations(obj).unwrap_or(0.0))
}

fn extract_start_end_duration(
    obj: &serde_json::Map<String, Value>,
    idx: usize,
) -> Result<Option<f64>, String> {
    let Some(start) = obj.get("startTime").and_then(Value::as_f64) else {
        return Ok(None);
    };
    let Some(end) = obj.get("endTime").and_then(Value::as_f64) else {
        return Ok(None);
    };
    if !start.is_finite() || !end.is_finite() || end < start {
        return Err(format!(
            "testResults[{idx}] has reversed or non-finite timestamps: startTime={start}, endTime={end}"
        ));
    }
    Ok(Some(end - start))
}

fn sum_assertion_durations(obj: &serde_json::Map<String, Value>) -> Option<f64> {
    let assertions = obj.get("assertionResults").and_then(Value::as_array)?;
    let mut sum = 0.0;
    let mut saw_any = false;
    for assertion in assertions {
        if let Some(dur) = assertion
            .get("duration")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0)
        {
            sum += dur;
            saw_any = true;
        }
    }
    saw_any.then_some(sum)
}

fn parse_generic_array(items: &[Value], root: &Path) -> Result<Vec<ParsedTestTiming>, String> {
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| format!("tests[{idx}] is not a JSON object"))?;
        let raw_file = obj
            .get("testFile")
            .or_else(|| obj.get("test_file"))
            .and_then(Value::as_str)
            .ok_or_else(|| format!("tests[{idx}] is missing string field `testFile`"))?;
        let test_file = normalize_test_path(raw_file, root);
        if test_file.is_empty() {
            return Err(format!("tests[{idx}].testFile must not be empty"));
        }
        let duration_ms = obj
            .get("durationMs")
            .or_else(|| obj.get("duration_ms"))
            .and_then(Value::as_f64)
            .ok_or_else(|| format!("tests[{idx}] is missing numeric field `durationMs`"))?;
        if !duration_ms.is_finite() || duration_ms < 0.0 {
            return Err(format!(
                "tests[{idx}].durationMs must be a finite non-negative number, got {duration_ms}"
            ));
        }
        let test_count = parse_optional_u64(
            obj.get("testCount").or_else(|| obj.get("test_count")),
            &format!("tests[{idx}].testCount"),
        )?;
        let reached_production_functions = parse_optional_string_array(
            obj.get("reachedProductionFunctions")
                .or_else(|| obj.get("reached_production_functions")),
            &format!("tests[{idx}].reachedProductionFunctions"),
        )?;
        out.push(ParsedTestTiming {
            test_file,
            duration_ms,
            test_count,
            reached_production_functions,
        });
    }
    Ok(out)
}

fn parse_optional_u64(val: Option<&Value>, label: &str) -> Result<Option<u64>, String> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("{label} must be a non-negative integer")),
    }
}

fn parse_optional_string_array(
    val: Option<&Value>,
    label: &str,
) -> Result<Option<Vec<String>>, String> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item
                    .as_str()
                    .ok_or_else(|| format!("{label} entries must be strings"))?;
                out.push(s.to_owned());
            }
            Ok(Some(out))
        }
        Some(_) => Err(format!("{label} must be an array of strings")),
    }
}

/// Whether a `<testsuite>` can fall back to its suite-level `time` attribute
/// when none of its child `<testcase>` elements carry individual timings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum SuiteTimingFallback {
    #[default]
    Eligible,
    Suppressed,
}

/// Active `<testsuite>` context while scanning JUnit XML.
#[derive(Debug, Default)]
struct JunitSuiteContext {
    file: Option<String>,
    file_is_explicit: bool,
    time_ms: Option<f64>,
    tests_count: Option<u64>,
    has_children: bool,
    timing_fallback: SuiteTimingFallback,
    child_files: FxHashSet<String>,
}

/// Mutable state for the streaming JUnit XML scanner.
struct JunitParserState<'a> {
    root: &'a Path,
    known_files: &'a FxHashSet<String>,
    suite_stack: Vec<JunitSuiteContext>,
    tag_stack: Vec<String>,
    entries: Vec<ParsedTestTiming>,
    unresolved_entries: usize,
    saw_junit_tag: bool,
    saw_testcase_or_suite: bool,
}

impl<'a> JunitParserState<'a> {
    fn new(root: &'a Path, known_files: &'a FxHashSet<String>) -> Self {
        Self {
            root,
            known_files,
            suite_stack: Vec::new(),
            tag_stack: Vec::new(),
            entries: Vec::new(),
            unresolved_entries: 0,
            saw_junit_tag: false,
            saw_testcase_or_suite: false,
        }
    }

    fn handle_tag(&mut self, raw_tag: &str) -> Result<(), String> {
        let trimmed = raw_tag.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        if let Some(close_name) = trimmed.strip_prefix('/') {
            let close_name = close_name.trim();
            if self.tag_stack.pop().as_deref() != Some(close_name) {
                return Err(format!(
                    "malformed JUnit XML: unexpected closing `</{close_name}>` tag"
                ));
            }
            if close_name == "testsuite"
                && let Some(suite) = self.suite_stack.pop()
            {
                self.flush_closed_suite(&suite);
            }
            return Ok(());
        }

        let self_closing = trimmed.ends_with('/');
        let body = trimmed.trim_end_matches('/').trim();
        let (name, attr_str) = split_tag_name(body);
        if !self_closing {
            self.tag_stack.push(name.to_owned());
        }
        match name {
            "testsuites" => self.saw_junit_tag = true,
            "testsuite" => self.handle_testsuite(attr_str, self_closing)?,
            "testcase" => self.handle_testcase(attr_str)?,
            _ => {}
        }
        Ok(())
    }

    fn handle_testsuite(&mut self, attr_str: &str, self_closing: bool) -> Result<(), String> {
        self.saw_junit_tag = true;
        self.saw_testcase_or_suite = true;
        let attrs = parse_xml_attributes(attr_str);
        let has_explicit_ancestor = self.suite_stack.iter().any(|s| s.file_is_explicit);
        let suite =
            build_suite_context(&attrs, self.root, self.known_files, has_explicit_ancestor)?;
        if self_closing {
            self.flush_closed_suite(&suite);
        } else {
            self.suite_stack.push(suite);
        }
        Ok(())
    }

    fn handle_testcase(&mut self, attr_str: &str) -> Result<(), String> {
        self.saw_junit_tag = true;
        self.saw_testcase_or_suite = true;
        let attrs = parse_xml_attributes(attr_str);
        for suite in &mut self.suite_stack {
            suite.has_children = true;
        }
        match build_testcase_entry(&attrs, &self.suite_stack, self.root, self.known_files)? {
            Some((entry, has_explicit_time)) => {
                for suite in &mut self.suite_stack {
                    if has_explicit_time {
                        suite.timing_fallback = SuiteTimingFallback::Suppressed;
                    }
                    suite.child_files.insert(entry.test_file.clone());
                }
                self.entries.push(entry);
            }
            None => {
                self.unresolved_entries += 1;
                for suite in &mut self.suite_stack {
                    suite.timing_fallback = SuiteTimingFallback::Suppressed;
                }
            }
        }
        Ok(())
    }

    fn flush_closed_suite(&mut self, suite: &JunitSuiteContext) {
        if !suite.has_children {
            let Some(duration_ms) = suite.time_ms else {
                return;
            };
            let Some(file) = suite.file.as_deref() else {
                self.unresolved_entries += 1;
                for ancestor in &mut self.suite_stack {
                    ancestor.timing_fallback = SuiteTimingFallback::Suppressed;
                }
                return;
            };
            for ancestor in &mut self.suite_stack {
                ancestor.has_children = true;
                ancestor.timing_fallback = SuiteTimingFallback::Suppressed;
                ancestor.child_files.insert(file.to_owned());
            }
            self.entries.push(ParsedTestTiming {
                test_file: file.to_owned(),
                duration_ms,
                test_count: suite.tests_count,
                reached_production_functions: None,
            });
            return;
        }

        // When a single-file suite reports a suite-level `time` but none of its
        // child `<testcase>` elements carry individual `time` attributes or
        // failed file resolution, credit the suite duration once without
        // changing the test count.
        if suite.timing_fallback == SuiteTimingFallback::Eligible
            && let Some(duration_ms) = suite.time_ms
            && suite.child_files.len() == 1
            && let Some(file) = suite.child_files.iter().next()
        {
            for ancestor in &mut self.suite_stack {
                ancestor.timing_fallback = SuiteTimingFallback::Suppressed;
            }
            self.entries.push(ParsedTestTiming {
                test_file: file.clone(),
                duration_ms,
                test_count: None,
                reached_production_functions: None,
            });
        }
    }

    fn finish(self) -> Result<(Vec<ParsedTestTiming>, usize), String> {
        if let Some(unclosed) = self.tag_stack.last() {
            return Err(format!(
                "malformed JUnit XML: unclosed `<{unclosed}>` element at end of input"
            ));
        }
        if !self.saw_junit_tag {
            return Err(
                "XML timings file does not contain `<testsuites>`, `<testsuite>`, or `<testcase>` elements"
                    .to_owned(),
            );
        }
        if self.entries.is_empty() && self.saw_testcase_or_suite {
            return Err(
                "JUnit XML contains test suites or test cases without resolvable file paths \
                 (for example, `classname` holds test titles instead of file paths). \
                 Enable file attributes in your JUnit reporter (for `jest-junit`, set \
                 `addFileAttribute: \"true\"`) or pass Vitest/Jest JSON timings."
                    .to_owned(),
            );
        }
        Ok((self.entries, self.unresolved_entries))
    }
}

fn parse_junit_xml(
    content: &str,
    root: &Path,
    known_files: &FxHashSet<String>,
) -> Result<(Vec<ParsedTestTiming>, usize), String> {
    let mut state = JunitParserState::new(root, known_files);
    let mut pos = 0;

    while let Some(lt_rel) = content[pos..].find('<') {
        pos += lt_rel;
        if let Some(next_pos) = skip_xml_special(content, pos)? {
            pos = next_pos;
            continue;
        }
        let (tag_end, tag_inner) = read_xml_tag(content, pos)?;
        pos = tag_end;
        state.handle_tag(tag_inner)?;
    }

    state.finish()
}

fn skip_xml_special(content: &str, pos: usize) -> Result<Option<usize>, String> {
    let rest = &content[pos..];
    for (prefix, closing) in [
        ("<!--", "-->"),
        ("<![CDATA[", "]]>"),
        ("<?", "?>"),
        ("<!", ">"),
    ] {
        if rest.starts_with(prefix) {
            let end = rest
                .find(closing)
                .map(|i| pos + i + closing.len())
                .ok_or_else(|| format!("malformed JUnit XML: unterminated `{prefix}` section"))?;
            return Ok(Some(end));
        }
    }
    Ok(None)
}

fn read_xml_tag(content: &str, start: usize) -> Result<(usize, &str), String> {
    let mut quote: Option<u8> = None;
    let bytes = content.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Ok((i + 1, &content[start + 1..i])),
            Some(_) | None => {}
        }
        i += 1;
    }
    Err("malformed JUnit XML: unterminated tag".to_owned())
}

fn split_tag_name(body: &str) -> (&str, &str) {
    match body.find(|c: char| c.is_ascii_whitespace()) {
        Some(idx) => (&body[..idx], body[idx..].trim()),
        None => (body, ""),
    }
}

fn parse_xml_attributes(input: &str) -> FxHashMap<String, String> {
    let mut attrs = FxHashMap::default();
    let bytes = input.as_bytes();
    let mut pos = 0;

    while let Some((name, val, next_pos)) = read_next_xml_attribute(input, bytes, pos) {
        attrs.insert(name, decode_xml_entities(val));
        pos = next_pos;
    }
    attrs
}

fn read_next_xml_attribute<'a>(
    input: &'a str,
    bytes: &[u8],
    mut i: usize,
) -> Option<(String, &'a str, usize)> {
    loop {
        i = skip_ascii_ws(bytes, i);
        if i >= bytes.len() {
            return None;
        }
        let name_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if name_start == i {
            return None;
        }
        let name = &input[name_start..i];
        i = skip_ascii_ws(bytes, i);
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i = skip_ascii_ws(bytes, i + 1);
        if i >= bytes.len() {
            return None;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        let (val, next) = read_quoted_value(input, bytes, i + 1, quote);
        return Some((name.to_owned(), val, next));
    }
}

fn skip_ascii_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn read_quoted_value<'a>(
    input: &'a str,
    bytes: &[u8],
    start: usize,
    quote: u8,
) -> (&'a str, usize) {
    let mut i = start;
    while i < bytes.len() && bytes[i] != quote {
        i += 1;
    }
    let val = &input[start..i];
    let next = if i < bytes.len() { i + 1 } else { i };
    (val, next)
}

fn decode_xml_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            rest = after;
            break;
        };
        let entity = &after[..semi];
        match decode_single_entity(entity) {
            Some(ch) => out.push(ch),
            None => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    out
}

fn decode_single_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
            u32::from_str_radix(&entity[2..], 16)
                .ok()
                .and_then(char::from_u32)
        }
        _ if entity.starts_with('#') => entity[1..].parse::<u32>().ok().and_then(char::from_u32),
        _ => None,
    }
}

fn build_suite_context(
    attrs: &FxHashMap<String, String>,
    root: &Path,
    known_files: &FxHashSet<String>,
    has_explicit_ancestor: bool,
) -> Result<JunitSuiteContext, String> {
    let explicit = attrs
        .get("file")
        .or_else(|| attrs.get("filepath"))
        .map(|raw| normalize_test_path(raw, root))
        .filter(|s| !s.is_empty());
    let (file, file_is_explicit) = match explicit {
        Some(path) => (Some(path), true),
        None if has_explicit_ancestor => (None, false),
        None => (
            attrs
                .get("name")
                .and_then(|raw| resolve_candidate_file_path(raw, root, known_files)),
            false,
        ),
    };
    let time_ms = parse_junit_time_ms(attrs.get("time"))?;
    let tests_count = attrs
        .get("tests")
        .and_then(|v| v.trim().parse::<u64>().ok());
    Ok(JunitSuiteContext {
        file,
        file_is_explicit,
        time_ms,
        tests_count,
        has_children: false,
        timing_fallback: SuiteTimingFallback::Eligible,
        child_files: FxHashSet::default(),
    })
}

fn build_testcase_entry(
    attrs: &FxHashMap<String, String>,
    suite_stack: &[JunitSuiteContext],
    root: &Path,
    known_files: &FxHashSet<String>,
) -> Result<Option<(ParsedTestTiming, bool)>, String> {
    let explicit = attrs
        .get("file")
        .or_else(|| attrs.get("filepath"))
        .map(|raw| normalize_test_path(raw, root))
        .filter(|s| !s.is_empty());
    let suite_file = suite_stack
        .iter()
        .rev()
        .find_map(|s| s.file.as_deref())
        .map(str::to_owned);
    let resolved_classname = attrs
        .get("classname")
        .and_then(|raw| resolve_candidate_file_path(raw, root, known_files));

    let Some(test_file) = explicit.or(suite_file).or(resolved_classname) else {
        return Ok(None);
    };
    let parsed_time = parse_junit_time_ms(attrs.get("time"))?;
    let has_explicit_time = parsed_time.is_some();
    let duration_ms = parsed_time.unwrap_or(0.0);
    Ok(Some((
        ParsedTestTiming {
            test_file,
            duration_ms,
            test_count: Some(1),
            reached_production_functions: None,
        },
        has_explicit_time,
    )))
}

/// Accept a JUnit `name` or `classname` as a file path only when it resolves to
/// a known module in the static graph or an existing file under `root`.
fn resolve_candidate_file_path(
    raw: &str,
    root: &Path,
    known_files: &FxHashSet<String>,
) -> Option<String> {
    let normalized = normalize_test_path(raw, root);
    if normalized.is_empty() {
        return None;
    }
    if known_files.contains(&normalized) || root.join(&normalized).is_file() {
        Some(normalized)
    } else {
        None
    }
}

fn parse_junit_time_ms(raw: Option<&String>) -> Result<Option<f64>, String> {
    let Some(raw) = raw.map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let seconds: f64 = raw
        .parse()
        .map_err(|_| format!("invalid JUnit `time` attribute: {raw}"))?;
    if !seconds.is_finite() || seconds < 0.0 {
        return Err(format!("invalid JUnit `time` attribute: {raw}"));
    }
    Ok(Some(seconds * 1000.0))
}

/// Normalize a raw test file path to a repo-relative forward-slash path,
/// collapsing repeated slashes (`//` -> `/`) and stripping leading `./`.
pub(super) fn normalize_test_path(raw: &str, root: &Path) -> String {
    let posix = collapse_slashes(&raw.trim().replace('\\', "/"));
    let stripped = strip_root_prefix(&posix, root);
    let mut result = stripped.as_str();
    while let Some(next) = result.strip_prefix("./") {
        result = next;
    }
    result.to_owned()
}

fn collapse_slashes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_slash = false;
    for ch in input.chars() {
        if ch == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            out.push(ch);
            prev_slash = false;
        }
    }
    out
}

fn strip_root_prefix(posix_path: &str, root: &Path) -> String {
    let raw_root = collapse_slashes(&root.to_string_lossy().replace('\\', "/"));
    let raw_trimmed = raw_root.trim_end_matches('/');
    if let Some(rest) = strip_prefix_with_slash(posix_path, raw_trimmed) {
        return rest.to_owned();
    }
    if let Ok(canonical) = dunce::canonicalize(root) {
        let canon_str = collapse_slashes(&canonical.to_string_lossy().replace('\\', "/"));
        let canon_trimmed = canon_str.trim_end_matches('/');
        if let Some(rest) = strip_prefix_with_slash(posix_path, canon_trimmed) {
            return rest.to_owned();
        }
        if Path::new(posix_path).is_absolute()
            && let Ok(canonical_input) = dunce::canonicalize(posix_path)
        {
            let input_str = collapse_slashes(&canonical_input.to_string_lossy().replace('\\', "/"));
            if let Some(rest) = strip_prefix_with_slash(&input_str, canon_trimmed) {
                return rest.to_owned();
            }
        }
    }
    posix_path.to_owned()
}

fn strip_prefix_with_slash<'a>(path: &'a str, root_prefix: &str) -> Option<&'a str> {
    if root_prefix.is_empty() {
        return None;
    }
    let rest = path.strip_prefix(root_prefix)?;
    rest.strip_prefix('/')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn known(paths: &[&str]) -> FxHashSet<String> {
        paths.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_vitest_jest_json_and_normalizes_paths() {
        let root = PathBuf::from("/workspace/repo");
        let raw = r#"{
            "testResults": [
                {
                    "name": "/workspace/repo/src//foo.test.ts",
                    "startTime": 1000,
                    "endTime": 2250.5,
                    "assertionResults": [{"title": "a"}, {"title": "b"}]
                },
                {
                    "name": "./src/bar.test.ts",
                    "perfStats": { "runtime": 420 },
                    "assertionResults": [{"title": "c"}]
                }
            ]
        }"#;
        let parsed = parse_timings_str(raw, &root, &FxHashSet::default())
            .expect("parse")
            .entries;
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].test_file, "src/bar.test.ts");
        assert!((parsed[0].duration_ms - 420.0).abs() < 1e-6);
        assert_eq!(parsed[0].test_count, Some(1));
        assert_eq!(parsed[1].test_file, "src/foo.test.ts");
        assert!((parsed[1].duration_ms - 1250.5).abs() < 1e-6);
        assert_eq!(parsed[1].test_count, Some(2));
    }

    #[test]
    fn parses_junit_xml_with_nested_suites_without_double_counting() {
        let root = PathBuf::from("/repo");
        let files = known(&["src/api.test.ts"]);
        // Models Bun / Jest nested describe suites: outer suite holds the file
        // and total time, inner suite has a route-like name "GET /users" that
        // must NOT override the outer suite's file, and outer suite must NOT
        // double-count the inner testcases.
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <testsuites>
            <testsuite name="src/api.test.ts" file="src/api.test.ts" tests="2" time="0.063">
                <testsuite name="GET /users" tests="2" time="0.054">
                    <testcase classname="GET /users" name="returns 200" time="0.030" />
                    <testcase classname="GET /users" name="filters query" time="0.024" />
                </testsuite>
            </testsuite>
        </testsuites>"#;
        let parsed = parse_timings_str(xml, &root, &files)
            .expect("parse nested junit")
            .entries;
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].test_file, "src/api.test.ts");
        assert!((parsed[0].duration_ms - 54.0).abs() < 1e-6);
        assert_eq!(parsed[0].test_count, Some(2));
    }

    #[test]
    fn rejects_jest_junit_title_only_output_without_file_attribute() {
        let root = PathBuf::from("/repo");
        let files = known(&["src/math.test.ts"]);
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
        <testsuites name="jest tests" tests="1" time="0.5">
            <testsuite name="math" tests="1" time="0.25">
                <testcase classname="math adds numbers" name="math adds numbers" time="0.25" />
            </testsuite>
        </testsuites>"#;
        let err = parse_timings_str(xml, &root, &files)
            .expect_err("title-only jest-junit must be rejected");
        assert!(
            err.contains("addFileAttribute"),
            "error should hint at addFileAttribute: {err}"
        );
    }

    #[test]
    fn accepts_junit_classname_when_it_resolves_to_a_known_file() {
        let root = PathBuf::from("/repo");
        let files = known(&["src/math.test.ts"]);
        let xml = r#"<testsuites>
            <testsuite name="math" tests="2" time="0.75">
                <testcase classname="src/math.test.ts" name="adds" time="0.25" />
                <testcase classname="src/math.test.ts" name="subtracts" time="0.50" />
            </testsuite>
        </testsuites>"#;
        let parsed = parse_timings_str(xml, &root, &files)
            .expect("parse")
            .entries;
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].test_file, "src/math.test.ts");
        assert!((parsed[0].duration_ms - 750.0).abs() < 1e-6);
        assert_eq!(parsed[0].test_count, Some(2));
    }

    #[test]
    fn prefers_ancestor_explicit_file_over_inner_suite_name_matching_production_file() {
        let root = PathBuf::from("/repo");
        let files = known(&["src/math.ts", "src/math.test.ts"]);
        let xml = r#"<testsuites>
            <testsuite file="src/math.test.ts" tests="1" time="0.20">
                <testsuite name="src/math.ts" tests="1" time="0.20">
                    <testcase classname="src/math.ts" name="computes" time="0.20" />
                </testsuite>
            </testsuite>
        </testsuites>"#;
        let parsed = parse_timings_str(xml, &root, &files).expect("parse");
        assert_eq!(parsed.unresolved_junit_entries, 0);
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.entries[0].test_file, "src/math.test.ts");
    }

    #[test]
    fn counts_unresolved_junit_entries_in_mixed_report() {
        let root = PathBuf::from("/repo");
        let files = known(&["src/math.test.ts"]);
        let xml = r#"<testsuites>
            <testsuite file="src/math.test.ts" tests="1" time="0.10">
                <testcase name="ok" time="0.10" />
            </testsuite>
            <testsuite name="unattributed suite" tests="1" time="0.20">
                <testcase classname="title only" name="missing file" time="0.20" />
            </testsuite>
            <testsuite name="empty unattributed" tests="1" time="0.30" />
        </testsuites>"#;
        let parsed = parse_timings_str(xml, &root, &files).expect("parse mixed junit");
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.entries[0].test_file, "src/math.test.ts");
        assert_eq!(parsed.unresolved_junit_entries, 2);
    }

    #[test]
    fn parses_generic_json_collapses_slashes_and_rejects_negative_duration_before_merge() {
        let root = PathBuf::from("/repo");
        let array_json = r#"[
            { "testFile": "src\\\\a.test.ts", "durationMs": 100.5, "testCount": 4 },
            { "testFile": "./src//a.test.ts", "durationMs": 49.5, "testCount": 2 }
        ]"#;
        let parsed = parse_timings_str(array_json, &root, &FxHashSet::default())
            .expect("parse")
            .entries;
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].test_file, "src/a.test.ts");
        assert!((parsed[0].duration_ms - 150.0).abs() < 1e-6);
        assert_eq!(parsed[0].test_count, Some(6));

        // Negative duration must be rejected before merging with a positive entry.
        let negative_merge = r#"[
            { "testFile": "src/a.test.ts", "durationMs": 100 },
            { "testFile": "src/a.test.ts", "durationMs": -10 }
        ]"#;
        assert!(parse_timings_str(negative_merge, &root, &FxHashSet::default()).is_err());
    }

    #[test]
    fn rejects_empty_or_unknown_timings_shape() {
        let root = PathBuf::from("/repo");
        let empty = FxHashSet::default();
        assert!(parse_timings_str("   ", &root, &empty).is_err());
        assert!(parse_timings_str(r#"{"unrelated": true}"#, &root, &empty).is_err());
        assert!(parse_timings_str("<other />", &root, &empty).is_err());
    }

    #[test]
    fn uses_junit_suite_time_once_when_testcases_omit_time() {
        let root = PathBuf::from("/repo");
        let files = known(&["src/math.test.ts"]);
        let xml = r#"<testsuite file="src/math.test.ts" tests="2" time="1.5">
            <testcase name="a"/>
            <testcase name="b"/>
        </testsuite>"#;
        let parsed = parse_timings_str(xml, &root, &files)
            .expect("parse untimed testcases")
            .entries;
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].test_file, "src/math.test.ts");
        assert!((parsed[0].duration_ms - 1500.0).abs() < 1e-6);
        assert_eq!(parsed[0].test_count, Some(2));
    }

    #[test]
    fn rejects_truncated_junit_xml_with_unclosed_tags() {
        let root = PathBuf::from("/repo");
        let files = known(&["src/math.test.ts"]);
        let unclosed_suite =
            r#"<testsuite file="src/math.test.ts" tests="2"><testcase name="a" time="1"/>"#;
        assert!(parse_timings_str(unclosed_suite, &root, &files).is_err());

        let unclosed_suites = r#"<testsuites><testsuite file="src/math.test.ts" tests="1"><testcase name="a" time="1"/></testsuite>"#;
        assert!(parse_timings_str(unclosed_suites, &root, &files).is_err());

        let crossed = r#"<testsuites><testsuite file="src/math.test.ts"><testcase name="a" time="1"/></testsuites></testsuite>"#;
        assert!(parse_timings_str(crossed, &root, &files).is_err());

        let unclosed_testcase =
            r#"<testsuite file="src/math.test.ts"><testcase name="a" time="1"></testsuite>"#;
        assert!(parse_timings_str(unclosed_testcase, &root, &files).is_err());
    }

    #[test]
    fn skips_suite_duration_fallback_when_any_child_testcase_is_unresolved() {
        let root = PathBuf::from("/repo");
        let files = known(&["src/math.test.ts"]);
        let xml = r#"<testsuite name="mixed" tests="2" time="9.0">
            <testcase file="src/math.test.ts" name="resolved" />
            <testcase classname="missing" name="unresolved" time="8.0" />
        </testsuite>"#;
        let parsed = parse_timings_str(xml, &root, &files).expect("parse mixed suite");
        assert_eq!(parsed.unresolved_junit_entries, 1);
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.entries[0].test_file, "src/math.test.ts");
        assert!((parsed.entries[0].duration_ms - 0.0).abs() < 1e-6);
    }

    #[test]
    fn rejects_reversed_vitest_jest_timestamps_and_empty_test_files() {
        let root = PathBuf::from("/repo");
        let empty = FxHashSet::default();
        let reversed =
            r#"{"testResults":[{"name":"src/math.test.ts","startTime":50,"endTime":5}]}"#;
        assert!(parse_timings_str(reversed, &root, &empty).is_err());

        let empty_generic =
            r#"[{"testFile":"src/math.test.ts","durationMs":10},{"testFile":"","durationMs":11}]"#;
        assert!(parse_timings_str(empty_generic, &root, &empty).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn normalizes_absolute_paths_through_symlinked_checkout_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real_root = dir.path().join("real");
        std::fs::create_dir_all(real_root.join("src")).expect("create src");
        std::fs::write(real_root.join("src/math.test.ts"), "export {};").expect("write test");
        let link_root = dir.path().join("via-link");
        std::os::unix::fs::symlink(&real_root, &link_root).expect("symlink");

        let linked_file = link_root.join("src/math.test.ts");
        assert_eq!(
            normalize_test_path(&linked_file.to_string_lossy(), &real_root),
            "src/math.test.ts"
        );
    }
}
