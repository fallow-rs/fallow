//! Only a reference to a Fallow step in the same job can change. Read scalar
//! spans from the YAML parser to leave comments and unrelated jobs intact.
use super::invocation_files::{Note, line_of};
use super::support;
use support::yaml::YamlNode;

/// Whether an Action or template ref is a commit. Its name does not tell its
/// version.
pub(super) fn is_commit(reference: &str) -> bool {
    reference.len() >= 7 && reference.chars().all(|ch| ch.is_ascii_hexdigit())
}

/// The version ref of a Fallow step. For a commit with a comment such as
/// `# v3.59.1`, this is the version of the comment. Dependabot and Renovate
/// keep that comment in step with the commit.
pub(super) fn step_version<'a>(source: &'a str, uses: YamlNode<'a>) -> Option<&'a str> {
    let pin = uses.as_str()?.strip_prefix("fallow-rs/fallow@")?;
    if !is_commit(pin) {
        return Some(pin);
    }
    let comment = uses
        .byte_range()
        .and_then(|span| source[span.end..].lines().next())
        .and_then(|rest| rest.trim_start().strip_prefix('#'))
        .and_then(|comment| comment.split_whitespace().next())
        .filter(|word| is_full_version(word));
    Some(comment.unwrap_or(pin))
}

/// Whether the text is a complete version, such as `v3.59.1`. A commit with
/// the comment `# v3` can be older than 3.59.
fn is_full_version(text: &str) -> bool {
    let version = text.strip_prefix('v').unwrap_or(text);
    let numbers = version
        .split_once('-')
        .map_or(version, |(numbers, _)| numbers);
    let mut parts = numbers.split('.');
    (0..3).all(|_| parts.next().is_some_and(|part| part.parse::<u32>().is_ok()))
        && parts.next().is_none()
}

/// Whether the version is older than 3.59, which is the first version with the
/// v4 names. The version of a commit is not known, so its step gets notes.
pub(super) fn old_pin(reference: &str) -> bool {
    if is_commit(reference) {
        return false;
    }
    let mut parts = reference.trim_start_matches('v').split('.');
    match parts.next().and_then(|part| part.parse::<u32>().ok()) {
        Some(3) => parts
            .next()
            .and_then(|minor| minor.parse::<u32>().ok())
            .is_some_and(|minor| minor < 59),
        Some(major) => major < 3,
        None => false,
    }
}

pub(super) fn is_v3_action_ref(reference: &str) -> bool {
    reference == "v3" || reference.starts_with("v3.")
}

fn is_v3_version_pin(version: &str) -> bool {
    let trimmed = version.strip_prefix('v').unwrap_or(version);
    trimmed == "3" || trimmed.starts_with("3.")
}

/// Emit manual notices for GitHub Action steps that reference `fallow-rs/fallow@v3`
/// (or `@v3.*`) or pin a v3 `version:` input.
pub(super) fn version_notes(source: &str, root: YamlNode<'_>) -> Vec<Note> {
    let mut notes = Vec::new();
    for job in root
        .get("jobs")
        .and_then(|jobs| jobs.as_mapping())
        .into_iter()
        .flat_map(|jobs| jobs.values())
    {
        for step in job
            .get("steps")
            .and_then(|steps| steps.as_sequence())
            .into_iter()
            .flatten()
        {
            let Some(uses) = step.get("uses") else {
                continue;
            };
            let Some(pin) = uses
                .as_str()
                .and_then(|name| name.strip_prefix("fallow-rs/fallow@"))
            else {
                continue;
            };
            let uses_line = uses
                .byte_range()
                .map_or(1, |span| line_of(source, span.start));
            let version = step_version(source, uses).unwrap_or(pin);
            if is_commit(version) {
                notes.push((
                    uses_line,
                    format!(
                        "The Action is pinned to the commit `{pin}`, and its version is not known. The migration did not change this step. Do the notes for the step and set the ref to `fallow-rs/fallow@v4` or to the commit of a v4 release. For automatic changes, add the version as a comment after the commit, such as `# v3.59.1`, then repeat the migration."
                    ),
                ));
            } else if !old_pin(version)
                && (is_v3_action_ref(version) || (is_commit(pin) && is_v3_version_pin(version)))
            {
                notes.push((
                    uses_line,
                    format!(
                        "Action uses `fallow-rs/fallow@{pin}`. Update the action ref to `fallow-rs/fallow@v4` when upgrading to v4."
                    ),
                ));
            }
            if let Some(version) = step.get("with").and_then(|inputs| inputs.get("version")) {
                let raw = version.as_str().or_else(|| {
                    version
                        .byte_range()
                        .map(|span| source[span].trim().trim_matches(['"', '\'']))
                });
                if let Some(ver) = raw.filter(|v| is_v3_version_pin(v)) {
                    let version_line = version
                        .byte_range()
                        .map_or(uses_line, |span| line_of(source, span.start));
                    notes.push((
                        version_line,
                        format!(
                            "Action pins `version: {ver}`. Update or remove the v3 `version:` pin for v4."
                        ),
                    ));
                }
            }
        }
    }
    notes
}

/// Collect byte offsets before any other edit changes the lengths of lines.
pub(super) fn collect(source: &str, job: YamlNode<'_>, ids: &[&str], edits: &mut Vec<usize>) {
    if ids.is_empty() {
        return;
    }
    let mut pending = vec![(job, false)];
    while let Some((node, condition)) = pending.pop() {
        if let Some(map) = node.as_mapping() {
            pending.extend(map.iter().map(|(key, value)| {
                (
                    value,
                    key.as_str() == Some("if")
                        && (map.contains_key("steps")
                            || map.contains_key("uses")
                            || map.contains_key("run")),
                )
            }));
        } else if let Some(items) = node.as_sequence() {
            pending.extend(items.map(|item| (item, false)));
        } else if let Some(span) = node.byte_range() {
            let text = &source[span.clone()];
            if !text.contains(".outputs.issues") {
                continue;
            }
            let quoted = text.starts_with('\'') && text.ends_with('\'');
            if condition && !text.contains("${{") {
                let offset = usize::from(quoted);
                references(&text[offset..], span.start + offset, ids, edits, quoted);
            } else {
                let mut from = 0;
                while let Some(open) = text[from..].find("${{") {
                    let start = from + open + 3;
                    let Some(close) = text[start..].find("}}") else {
                        break;
                    };
                    references(
                        &text[start..start + close],
                        span.start + start,
                        ids,
                        edits,
                        quoted,
                    );
                    from = start + close + 2;
                }
            }
        }
    }
}

fn references(text: &str, base: usize, ids: &[&str], edits: &mut Vec<usize>, quoted: bool) {
    let word = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-');
    for id in ids {
        let name = format!("steps.{id}.outputs.issues");
        for (start, _) in text.match_indices(&name) {
            let end = start + name.len();
            // Expressions use single quotes around literal strings. A single-quoted
            // YAML scalar encodes each of those quotes twice.
            let quotes = text[..start].matches('\'').count();
            let delimiters = if quoted { quotes / 2 } else { quotes };
            if delimiters % 2 == 1
                || text[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|ch| word(ch) || ch == '.')
                || text[end..].starts_with(word)
            {
                continue;
            }
            edits.push(base + end - "issues".len());
        }
    }
}
