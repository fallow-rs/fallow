//! Markdown output for duplication results.

use super::*;

const NEAR_MATCH_LABEL: &str = "Near match";

/// Name what a display limit withheld from the listing below, so the corpus
/// counts in the heading and summary are not read as the size of the listing.
///
/// Emits nothing on an untruncated run, which keeps the default document
/// byte-identical.
fn write_duplication_omission_note(out: &mut String, report: &DuplicationReport) {
    let groups_omitted = report.clone_groups_omitted();
    let families_omitted = report.clone_families_omitted();
    if groups_omitted == 0 && families_omitted == 0 {
        return;
    }

    let mut withheld: Vec<String> = Vec::with_capacity(2);
    if groups_omitted > 0 {
        withheld.push(format!(
            "{} more clone group{}",
            groups_omitted,
            plural(groups_omitted)
        ));
    }
    if families_omitted > 0 {
        withheld.push(format!(
            "{} more clone famil{}",
            families_omitted,
            if families_omitted == 1 { "y" } else { "ies" }
        ));
    }

    let _ = write!(
        out,
        "_Listing {} of them; {} withheld by a display limit._\n\n",
        report.clone_groups_shown(),
        withheld.join(" and "),
    );
}

/// Build markdown output for duplication results.
#[must_use]
pub fn build_duplication_markdown(report: &DuplicationReport, root: &Path) -> String {
    let mut out = String::new();

    if report.clone_groups.is_empty() {
        let count = report.near_clone_groups.len();
        if count == 0 {
            out.push_str("## Fallow: no code duplication found\n");
        } else {
            let _ = write!(
                out,
                "## Fallow: {count} near match{} found\n\n\
                 _With `--top`, the heading counts only the near matches shown._\n\n",
                if count == 1 { "" } else { "es" },
            );
            write_near_matches(&mut out, report, root);
        }
        write_test_harness_profile(&mut out, report, root);
        write_duplication_markers(&mut out, report, root);
        return out;
    }

    let stats = &report.stats;
    // The heading and the duplication rate beside it must describe one scope.
    // `--top` narrows the listing below, never the corpus the run measured, so
    // the heading counts the corpus and a separate note names what a display
    // limit withheld.
    let corpus_groups = report.clone_groups_total();
    let _ = write!(
        out,
        "## Fallow: {} clone group{} found ({:.1}% duplication)\n\n",
        corpus_groups,
        plural(corpus_groups),
        stats.duplication_percentage,
    );
    write_duplication_omission_note(&mut out, report);

    write_duplication_groups(&mut out, report, root);
    write_duplication_families(&mut out, report, root);
    write_near_matches(&mut out, report, root);
    write_test_harness_profile(&mut out, report, root);
    write_duplication_markers(&mut out, report, root);

    let _ = writeln!(
        out,
        "**Summary:** {} duplicated lines ({:.1}%) across {} file{}",
        stats.duplicated_lines,
        stats.duplication_percentage,
        stats.files_with_clones,
        plural(stats.files_with_clones),
    );

    out
}

/// List invalid and stale range markers even when there are no clones.
fn write_duplication_markers(out: &mut String, report: &DuplicationReport, root: &Path) {
    let rel = |p: &Path| normalize_uri(&relative_path(p, root).display().to_string());
    if !report.range_marker_problems.is_empty() {
        out.push_str("\n### Invalid suppression markers\n\n");
        for row in &report.range_marker_problems {
            let location = format!("{}:{}", rel(&row.path), row.problem.line);
            let _ = writeln!(
                out,
                "- {} {}",
                markdown_code_span(&location),
                row.problem.kind.description()
            );
        }
        out.push('\n');
    }
    if !report.stale_suppressions.is_empty() {
        out.push('\n');
        push_markdown_suppression_sections(out, &report.stale_suppressions, &rel);
    }
}

/// Write the clone-groups subsection of the duplication markdown.
fn write_duplication_groups(out: &mut String, report: &DuplicationReport, root: &Path) {
    let rel = |p: &Path| normalize_uri(&relative_path(p, root).display().to_string());
    out.push_str("### Duplication\n\n");
    for (i, group) in report.clone_groups.iter().enumerate() {
        let instance_count = group.instances.len();
        let location = match group.location {
            fallow_types::duplication::CloneLocation::Source => "",
            fallow_types::duplication::CloneLocation::Test => ", test",
            fallow_types::duplication::CloneLocation::Mixed => ", mixed",
        };
        let drifted = if group.drifted { ", drifted" } else { "" };
        let _ = write!(
            out,
            "**Clone group {}** ({} lines, {instance_count} instance{}{drifted}{location})\n\n",
            i + 1,
            group.line_count,
            plural(instance_count)
        );
        for instance in &group.instances {
            let relative = rel(&instance.file);
            let location = format!("{relative}:{}-{}", instance.start_line, instance.end_line);
            let _ = writeln!(out, "- {}", markdown_code_span(&location));
        }
        out.push('\n');
    }
}

/// Write the clone-families subsection of the duplication markdown.
fn write_duplication_families(out: &mut String, report: &DuplicationReport, root: &Path) {
    if report.clone_families.is_empty() {
        return;
    }
    let rel = |p: &Path| normalize_uri(&relative_path(p, root).display().to_string());
    out.push_str("### Clone Families\n\n");
    for (i, family) in report.clone_families.iter().enumerate() {
        let file_names: Vec<_> = family.files.iter().map(|f| rel(f)).collect();
        let _ = write!(
            out,
            "**Family {}** ({} group{}, {} lines across {})\n\n",
            i + 1,
            family.groups.len(),
            plural(family.groups.len()),
            family.total_duplicated_lines,
            file_names
                .iter()
                .map(|s| markdown_code_span(s))
                .collect::<Vec<_>>()
                .join(", "),
        );
        for s in &family.suggestions {
            let savings = if s.estimated_savings > 0 {
                format!(" (~{} lines saved)", s.estimated_savings)
            } else {
                String::new()
            };
            let _ = writeln!(out, "- {}{savings}", escape_markdown_prose(&s.description));
        }
        out.push('\n');
    }
}

fn write_near_matches(out: &mut String, report: &DuplicationReport, root: &Path) {
    if report.near_clone_groups.is_empty() {
        return;
    }
    out.push_str("### Near matches\n\n");
    out.push_str("_Fallow excludes near matches from the duplication percentage._\n\n");
    for (i, group) in report.near_clone_groups.iter().enumerate() {
        write_advisory_group(out, NEAR_MATCH_LABEL, i + 1, group, root);
    }
}

/// Write the non-gating test-harness duplication profile subsection when present.
fn write_test_harness_profile(out: &mut String, report: &DuplicationReport, root: &Path) {
    let Some(profile) = &report.test_harness_profile else {
        return;
    };
    if profile.clone_groups.is_empty() && profile.near_clone_groups.is_empty() {
        return;
    }
    out.push_str("\n### Test Harness Duplication (report-only, non-gating)\n\n");
    if !profile.clone_groups.is_empty() {
        let _ = write!(
            out,
            "_{} test clone group{} ({:.1}% across {} test file{})_\n\n",
            profile.stats.clone_groups,
            plural(profile.stats.clone_groups),
            profile.stats.duplication_percentage,
            profile.stats.files_with_clones,
            plural(profile.stats.files_with_clones),
        );
        for (i, group) in profile.clone_groups.iter().enumerate() {
            write_advisory_group(out, "Test clone group", i + 1, group, root);
        }
    }
    if !profile.near_clone_groups.is_empty() {
        let count = profile.near_clone_groups.len();
        let _ = write!(
            out,
            "_{count} test near match{} (excluded from duplication percentage)_\n\n",
            if count == 1 { "" } else { "es" },
        );
        for (i, group) in profile.near_clone_groups.iter().enumerate() {
            write_advisory_group(out, "Test near match", i + 1, group, root);
        }
    }
}

fn write_advisory_group(
    out: &mut String,
    label: &str,
    ordinal: usize,
    group: &fallow_types::duplication::CloneGroup,
    root: &Path,
) {
    let instance_count = group.instances.len();
    let drifted = if group.drifted { ", drifted" } else { "" };
    let _ = write!(
        out,
        "**{label} {ordinal}** ({} lines, {instance_count} instance{}",
        group.line_count,
        plural(instance_count)
    );
    if let (NEAR_MATCH_LABEL, Some(similarity)) = (label, group.similarity) {
        let _ = write!(out, ", {:.0}% similar", similarity * 100.0);
    }
    let _ = write!(out, "{drifted})\n\n");
    for instance in &group.instances {
        let relative = normalize_uri(&relative_path(&instance.file, root).display().to_string());
        let location = format!("{relative}:{}-{}", instance.start_line, instance.end_line);
        let _ = writeln!(out, "- {}", markdown_code_span(&location));
    }
    out.push('\n');
}
