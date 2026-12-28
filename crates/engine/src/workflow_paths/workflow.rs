//! Reads the path filters of a GitHub Actions workflow file.

use fallow_config::yaml::{self, YamlNode};
use fallow_output::WorkflowFilterSkipReason;

use super::filter::{FilterKind, PathFilter};

/// The events that read a path filter.
const FILTERED_EVENTS: [&str; 3] = ["push", "pull_request", "pull_request_target"];

/// The kind that a suppression comment names.
const SUPPRESSION_KIND: &str = "workflow-path-gap";

/// One path filter of a workflow. Events with equal patterns share it.
#[derive(Debug)]
pub(super) struct WorkflowFilter {
    /// The events, in source order.
    pub(super) events: Vec<String>,
    /// The 1-based line of the filter key of the first event.
    pub(super) line: u32,
    /// The compiled filter, or the reason that fallow cannot check it.
    pub(super) filter: Result<PathFilter, WorkflowFilterSkipReason>,
    kind: FilterKind,
    patterns: Vec<String>,
    /// Whether a comment accepts the filter of one of the events.
    suppressed: bool,
}

/// The path filters of the workflow in `source`. `None` when the file is not
/// valid YAML.
pub(super) fn workflow_filters(source: &str) -> Option<Vec<WorkflowFilter>> {
    let document = yaml::parse_with_locations(source).ok()?;
    let mut filters: Vec<WorkflowFilter> = Vec::new();
    let Some(on) = document.root().get("on") else {
        return Some(filters);
    };
    let events = on.as_mapping().into_iter().flat_map(|events| events.iter());
    for (event, config) in events {
        let Some(event) = event.as_str().filter(|name| FILTERED_EVENTS.contains(name)) else {
            continue;
        };
        let Some(config) = config.as_mapping() else {
            continue;
        };
        let has_key = |names: [&str; 2]| {
            config
                .iter()
                .any(|(key, _)| key.as_str().is_some_and(|key| names.contains(&key)))
        };
        // Without a branch filter, a tag filter stops every branch push, and
        // GitHub does not read path filters for a push of a tag.
        let tags_only = event == "push"
            && has_key(["tags", "tags-ignore"])
            && !has_key(["branches", "branches-ignore"]);
        let keys: Vec<(FilterKind, YamlNode<'_>, YamlNode<'_>)> = config
            .iter()
            .filter_map(|(key, value)| {
                let kind = match key.as_str()? {
                    "paths" => FilterKind::Include,
                    "paths-ignore" => FilterKind::Ignore,
                    _ => return None,
                };
                Some((kind, key, value))
            })
            .collect();
        let Some(&(kind, key, value)) = keys.first() else {
            continue;
        };
        let line = key
            .byte_range()
            .map_or(1, |range| line_at(source, range.start));
        let patterns = pattern_list(value);
        let suppressed = is_suppressed(source, line);
        let filter = if keys.len() > 1 {
            Err(WorkflowFilterSkipReason::InvalidFilter)
        } else if tags_only {
            Err(WorkflowFilterSkipReason::TagsOnly)
        } else {
            compile(kind, patterns.as_deref())
        };
        let patterns = patterns.unwrap_or_default();
        let same = filters.iter_mut().find(|known| {
            known.kind == kind
                && known.patterns == patterns
                && known.filter.as_ref().err() == filter.as_ref().err()
        });
        if let Some(known) = same {
            known.events.push(event.to_owned());
            known.suppressed |= suppressed;
        } else {
            filters.push(WorkflowFilter {
                events: vec![event.to_owned()],
                line,
                filter,
                kind,
                patterns,
                suppressed,
            });
        }
    }
    for filter in &mut filters {
        if filter.suppressed {
            filter.filter = Err(WorkflowFilterSkipReason::Suppressed);
        }
    }
    Some(filters)
}

/// The patterns of a filter value: a list of strings, or one string.
fn pattern_list(value: YamlNode<'_>) -> Option<Vec<String>> {
    if let Some(items) = value.as_sequence() {
        return items
            .map(|item| item.scalar_text().map(str::to_owned))
            .collect();
    }
    value.scalar_text().map(|text| vec![text.to_owned()])
}

fn compile(
    kind: FilterKind,
    patterns: Option<&[String]>,
) -> Result<PathFilter, WorkflowFilterSkipReason> {
    let patterns = patterns.ok_or(WorkflowFilterSkipReason::InvalidFilter)?;
    // GitHub needs one pattern without `!` in a `paths` list.
    if patterns.iter().all(|pattern| pattern.starts_with('!')) {
        return Err(WorkflowFilterSkipReason::InvalidFilter);
    }
    PathFilter::new(kind, patterns).map_err(|_| WorkflowFilterSkipReason::UnsupportedPattern)
}

fn line_at(source: &str, offset: usize) -> u32 {
    let newlines = memchr::memchr_iter(b'\n', &source.as_bytes()[..offset]).count();
    u32::try_from(newlines + 1).unwrap_or(u32::MAX)
}

/// Whether the line before `line` is a suppression comment for the filter:
/// `# fallow-ignore-next-line workflow-path-gap -- reason`.
fn is_suppressed(source: &str, line: u32) -> bool {
    let Some(index) = (line as usize).checked_sub(2) else {
        return false;
    };
    source
        .lines()
        .nth(index)
        .and_then(|comment| comment.trim_start().strip_prefix('#'))
        .and_then(|comment| comment.trim_start().strip_prefix("fallow-ignore-next-line"))
        .filter(|rest| rest.starts_with([' ', '\t']))
        .is_some_and(|rest| {
            let kinds = rest.split_once("--").map_or(rest, |(kinds, _)| kinds);
            kinds
                .split([',', ' ', '\t'])
                .any(|kind| kind == SUPPRESSION_KIND)
        })
}

#[cfg(test)]
mod tests {
    use fallow_output::WorkflowFilterSkipReason;

    use super::workflow_filters;

    /// The events, the line and the skip reason of each filter.
    fn read(source: &str) -> Vec<(Vec<String>, u32, Option<WorkflowFilterSkipReason>)> {
        workflow_filters(source)
            .expect("the workflow is valid YAML")
            .into_iter()
            .map(|filter| (filter.events, filter.line, filter.filter.err()))
            .collect()
    }

    #[test]
    fn events_with_equal_patterns_share_one_filter() {
        let source = "on:\n  push:\n    paths: &paths\n      - 'src/**'\n  pull_request:\n    paths: *paths\n  pull_request_target:\n    paths: ['lib/**']\n";
        assert_eq!(
            read(source),
            [
                (vec!["push".to_owned(), "pull_request".to_owned()], 3, None),
                (vec!["pull_request_target".to_owned()], 8, None),
            ]
        );
    }

    #[test]
    fn only_a_comment_on_the_line_before_the_filter_suppresses_it() {
        let workflow =
            |comment: &str| format!("on:\n  push:\n{comment}    paths:\n      - 'src/**'\n");
        let suppressed = Some(WorkflowFilterSkipReason::Suppressed);
        for (comment, expected) in [
            (
                "    # fallow-ignore-next-line workflow-path-gap\n",
                suppressed,
            ),
            (
                "    # fallow-ignore-next-line workflow-path-gap -- UI only\n",
                suppressed,
            ),
            ("    # fallow-ignore-next-line unused-file\n", None),
            ("    # fallow-ignore-next-lineworkflow-path-gap\n", None),
            (
                "    # fallow-ignore-next-line unused-file -- not workflow-path-gap\n",
                None,
            ),
            (
                "    # fallow-ignore-next-line workflow-path-gap\n    # UI only\n",
                None,
            ),
            ("", None),
        ] {
            assert_eq!(read(&workflow(comment))[0].2, expected, "{comment}");
        }
        // The events share one filter, so one comment accepts it for both.
        let shared = "on:\n  push:\n    paths: ['a']\n  pull_request:\n    # fallow-ignore-next-line workflow-path-gap\n    paths: ['a']\n";
        assert_eq!(
            read(shared),
            [(
                vec!["push".to_owned(), "pull_request".to_owned()],
                3,
                suppressed
            )]
        );
    }

    #[test]
    fn a_filter_that_github_rejects_has_no_verdict() {
        let invalid = Some(WorkflowFilterSkipReason::InvalidFilter);
        for (filter, expected) in [
            ("    paths: ['!src/**']\n", invalid),
            ("    paths: ['a']\n    paths-ignore: ['b']\n", invalid),
            ("    paths: {a: b}\n", invalid),
            (
                "    paths-ignore: ['a', '!b']\n",
                Some(WorkflowFilterSkipReason::UnsupportedPattern),
            ),
            ("    paths: ['a', '!b']\n", None),
            (
                "    tags: ['v*']\n    paths: ['a']\n",
                Some(WorkflowFilterSkipReason::TagsOnly),
            ),
            (
                "    tags: ['v*']\n    branches: [main]\n    paths: ['a']\n",
                None,
            ),
        ] {
            let source = format!("on:\n  push:\n{filter}");
            assert_eq!(read(&source)[0].2, expected, "{filter}");
        }
        assert!(workflow_filters("on: [push\n").is_none());
        assert!(read("on: [push]\n").is_empty());
    }
}
