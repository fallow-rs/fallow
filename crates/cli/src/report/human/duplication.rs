use super::HumanFlags;
use crate::report::sink::outln;
use fallow_engine::duplication::EngineCloneMetadata;
use std::path::Path;
use std::time::Duration;

use crate::report::colorize::Colorize;
use fallow_engine::duplication::CloneFingerprintSet;
use fallow_output::duplication_output::{
    AttributedCloneGroupFinding, AttributedInstance, DuplicationGroup, DuplicationGrouping,
};
use fallow_types::duplication::{
    CloneFamily, CloneGroup, CloneInstance, CloneLocation, DuplicationReport,
};

use super::{
    MAX_FLAT_ITEMS, format_path, plural, print_explain_tip_if_tty, push_docs_footer,
    split_dir_filename, thousands,
};

/// Docs base URL for duplication explanations.
pub(super) const DOCS_DUPLICATION: &str = "https://fallow.tools/docs/explanations/duplication/";

/// Maximum clone groups shown in duplication output. Shared with the audit
/// explain view so its demoted-group block truncates like the listing it
/// annotates.
pub const MAX_CLONE_GROUPS: usize = 10;

/// The final status line of a report without a clone group. A failed
/// `parse-error` gate fails the run, so the line then names the gate.
fn no_clones_line(subject: &str, elapsed: Duration, failed_parse_files: usize) -> String {
    if failed_parse_files > 0 {
        return super::failed_parse_line("clone groups", elapsed, failed_parse_files);
    }
    format!(
        "\u{2713} No {subject} found ({:.2}s)",
        elapsed.as_secs_f64()
    )
    .green()
    .bold()
    .to_string()
}

pub(in crate::report) fn print_duplication_human(
    report: &DuplicationReport,
    root: &Path,
    elapsed: Duration,
    failed_parse_files: usize,
    options: HumanFlags,
) {
    let flags = options;
    let quiet = flags.contains(HumanFlags::QUIET);
    let show_explain_tip = flags.contains(HumanFlags::SHOW_EXPLAIN_TIP);
    let explain = flags.contains(HumanFlags::EXPLAIN);
    let run_fails = flags.contains(HumanFlags::RUN_FAILS);
    if !quiet {
        errln!();
    }

    for line in super::duplication_range_markers::range_marker_problem_lines(
        &report.range_marker_problems,
        root,
    ) {
        outln!("{line}");
    }
    for line in
        super::duplication_range_markers::stale_marker_lines(&report.stale_suppressions, root)
    {
        outln!("{line}");
    }

    // The clean state is a property of the measured corpus, not of the array
    // a display cap left behind. `--top 0` empties `clone_groups[]` while
    // `stats.clone_groups` still counts every group the run found, and testing
    // the array printed "no duplication" over a report that had just measured
    // dozens of clone groups.
    let has_test_harness_clones = report
        .test_harness_profile
        .as_ref()
        .is_some_and(|p| !p.clone_groups.is_empty() || !p.near_clone_groups.is_empty());
    if report.clone_groups_total() == 0
        && report.near_clone_groups.is_empty()
        && !has_test_harness_clones
    {
        if !quiet {
            errln!(
                "{}",
                no_clones_line("code duplication", elapsed, failed_parse_files)
            );
        }
        return;
    }

    print_explain_tip_if_tty(show_explain_tip && !report.clone_groups.is_empty(), quiet);

    let lines = if explain {
        build_duplication_human_lines_with_explain(report, root, true)
    } else {
        build_duplication_human_lines(report, root)
    };
    for line in lines {
        outln!("{}", super::report_line(&line));
    }

    if !quiet {
        print_duplication_stats(report, elapsed, run_fails);
    }
}

/// Prints the duplication stats line and the high-rate mirrored-dir note.
fn print_duplication_stats(report: &DuplicationReport, elapsed: Duration, run_fails: bool) {
    let stats = &report.stats;
    errln!(
        "{}",
        super::findings_status_line(
            &format!(
                "{} lines ({:.1}%) duplicated across {} file{} ({:.2}s)",
                thousands(stats.duplicated_lines),
                stats.duplication_percentage,
                stats.files_with_clones,
                if stats.files_with_clones == 1 {
                    ""
                } else {
                    "s"
                },
                elapsed.as_secs_f64(),
            ),
            run_fails,
        )
    );
    if stats.duplication_percentage > 80.0 {
        errln!(
            "  {}",
            "Note: rates above 80% often indicate mirrored or generated directories.".dimmed()
        );
        errln!("  {}", "Consider ignorePatterns for them.".dimmed());
    }
}

/// Build human-readable output lines for duplication report.
fn build_duplication_human_lines(report: &DuplicationReport, root: &Path) -> Vec<String> {
    build_duplication_human_lines_with_explain(report, root, false)
}

fn build_duplication_human_lines_with_explain(
    report: &DuplicationReport,
    root: &Path,
    explain: bool,
) -> Vec<String> {
    DuplicationHumanBuilder {
        lines: Vec::new(),
        report,
        root,
        explain,
    }
    .build()
}

struct DuplicationHumanBuilder<'a> {
    lines: Vec<String>,
    report: &'a DuplicationReport,
    root: &'a Path,
    explain: bool,
}

impl DuplicationHumanBuilder<'_> {
    fn build(mut self) -> Vec<String> {
        // Corpus counts, not array lengths: a report whose arrays a display cap
        // emptied still has a header and a footer to render, and returning no
        // lines at all is what let `--top 0` reach the clean-state branch.
        let has_test_harness_clones = self
            .report
            .test_harness_profile
            .as_ref()
            .is_some_and(|p| !p.clone_groups.is_empty() || !p.near_clone_groups.is_empty());
        if self.report.clone_groups_total() == 0
            && self.report.clone_families_total() == 0
            && self.report.near_clone_groups.is_empty()
            && !has_test_harness_clones
        {
            return self.lines;
        }

        let sorted_groups: Vec<&CloneGroup> = self.report.clone_groups.iter().collect();
        let fingerprints = CloneFingerprintSet::from_groups(&self.report.clone_groups);

        let corpus_groups = self.report.clone_groups_total();
        if corpus_groups > 0 {
            self.push_clone_header(corpus_groups);
            self.push_clone_groups(&sorted_groups, &fingerprints);
            self.push_clone_footer(sorted_groups.len(), corpus_groups);
        }
        let near = &self.report.near_clone_groups;
        if !near.is_empty() {
            self.lines.push(format!(
                "Near matches ({}, excluded from duplication percentage)",
                near.len()
            ));
            self.push_clone_groups(
                &near.iter().collect::<Vec<_>>(),
                &CloneFingerprintSet::from_groups(near),
            );
        }
        if let Some(profile) = &self.report.test_harness_profile {
            if !profile.clone_groups.is_empty() {
                self.lines.push(format!(
                    "Test harness duplication ({} clone group{}, {:.1}%, report-only, non-gating)",
                    profile.stats.clone_groups,
                    plural(profile.stats.clone_groups),
                    profile.stats.duplication_percentage,
                ));
                self.push_clone_groups(
                    &profile.clone_groups.iter().collect::<Vec<_>>(),
                    &CloneFingerprintSet::from_groups(&profile.clone_groups),
                );
            }
            if !profile.near_clone_groups.is_empty() {
                self.lines.push(format!(
                    "Test harness near matches ({}, report-only, non-gating)",
                    profile.near_clone_groups.len()
                ));
                self.push_clone_groups(
                    &profile.near_clone_groups.iter().collect::<Vec<_>>(),
                    &CloneFingerprintSet::from_groups(&profile.near_clone_groups),
                );
            }
        }

        let (mirrored, non_mirrored) = detect_mirrored_families(
            &self.report.mirrored_directories,
            &self.report.clone_families,
            self.root,
        );
        self.push_mirrored_families(&mirrored);
        self.push_multi_group_families(&non_mirrored);

        self.lines
    }

    /// The header names the measured corpus, not the rendered slice. `--top N`
    /// truncates `clone_groups` before this runs, so counting the vector here
    /// printed the cap as the project total.
    fn push_clone_header(&mut self, corpus_groups: usize) {
        self.lines.push(format!(
            "{} {}",
            "\u{25cf}".cyan(),
            format!(
                "Duplication ({corpus_groups} clone group{})",
                plural(corpus_groups)
            )
            .cyan()
            .bold()
        ));
        if self.explain
            && let Some(rule) = crate::explain::rule_by_id("fallow/code-duplication")
        {
            self.lines.push(format!(
                "  {}",
                format!("Description: {}", rule.full).dimmed()
            ));
        }
        self.lines.push(String::new());
    }

    fn push_clone_groups(&mut self, groups: &[&CloneGroup], fingerprints: &CloneFingerprintSet) {
        for group in &groups[..groups.len().min(MAX_CLONE_GROUPS)] {
            self.push_clone_group(group, fingerprints);
        }
    }

    fn push_clone_group(&mut self, group: &CloneGroup, fingerprints: &CloneFingerprintSet) {
        let instance_count = group.instances.len();
        let spread = group.spread();
        let spread_label = if spread > 0 {
            format!("  spread {spread}").dimmed().to_string()
        } else {
            String::new()
        };
        let similarity_label = group.similarity.map_or_default(|similarity| {
            format!("  {:.0}% similar", similarity * 100.0)
                .dimmed()
                .to_string()
        });
        let drift_label = if group.drifted {
            match group.drift_score {
                Some(score) => format!("  drifted ({:.0}%)", score * 100.0)
                    .yellow()
                    .to_string(),
                None => "  drifted".yellow().to_string(),
            }
        } else {
            String::new()
        };
        let lc = group.line_count;
        let lc_str = format!("{:>5}", thousands(lc));
        let lc_colored = if lc > 1000 {
            lc_str.red().bold().to_string()
        } else if lc > 100 {
            lc_str.yellow().to_string()
        } else {
            lc_str.dimmed().to_string()
        };

        self.lines.push(format!(
            "  {} lines  {} instance{}{}{}{}{}  {}",
            lc_colored,
            instance_count,
            plural(instance_count),
            spread_label,
            similarity_label,
            drift_label,
            location_label(group.location),
            fingerprints.fingerprint_for_group(group).dimmed(),
        ));

        for instance in &group.instances {
            let path_str = crate::report::format_display_path(&instance.file, self.root);
            let (dir, filename) = split_dir_filename(&path_str);
            self.lines.push(format!(
                "    {}{}:{}-{}{}",
                dir.dimmed(),
                filename,
                instance.start_line,
                instance.end_line,
                symlink_tag(instance),
            ));
        }
        self.lines.push(String::new());
    }

    /// Discloses everything the reader is not seeing, naming each axis' OWN
    /// limit.
    ///
    /// The two counters answer different questions and are withheld by
    /// different mechanisms, so neither line may claim the other's limit. The
    /// group figure is the corpus minus what this listing rendered, which the
    /// `MAX_CLONE_GROUPS` cap narrows even without `--top`. The family figure
    /// is what `--top` withheld when it rebuilt the families from the groups
    /// that survived; the render cap never touches it. Both count "of the
    /// corpus" rather than "beyond what you see", so the wording holds at
    /// `--top 0`, where nothing was rendered and "and N more" would have no
    /// antecedent.
    fn push_clone_footer(&mut self, shown_groups: usize, corpus_groups: usize) {
        let rendered = shown_groups.min(MAX_CLONE_GROUPS);
        let groups_withheld = corpus_groups.saturating_sub(rendered);
        if groups_withheld > 0 {
            self.lines.push(format!(
                "  {}",
                format!(
                    "... {groups_withheld} of {corpus_groups} clone group{} withheld by a display limit",
                    plural(corpus_groups)
                )
                .dimmed()
            ));
        }
        let families_omitted = self.report.clone_families_omitted();
        if families_omitted > 0 {
            self.lines.push(format!(
                "  {}",
                format!(
                    "... {families_omitted} of {} clone {} withheld by --top",
                    self.report.clone_families_total(),
                    if self.report.clone_families_total() == 1 {
                        "family"
                    } else {
                        "families"
                    }
                )
                .dimmed()
            ));
        }
        push_docs_footer(
            &mut self.lines,
            "Duplicate code blocks",
            &format!("{DOCS_DUPLICATION}#clone-groups"),
        );
        self.lines.push(String::new());
    }

    fn push_mirrored_families(&mut self, mirrored: &[MirroredDirs]) {
        if mirrored.is_empty() {
            return;
        }
        for mirror in &mirrored[..mirrored.len().min(MAX_FLAT_ITEMS)] {
            self.push_mirror(mirror);
        }
        if mirrored.len() > MAX_FLAT_ITEMS {
            self.lines.push(format!(
                "  {}",
                format!(
                    "... and {} more mirrored pairs",
                    mirrored.len() - MAX_FLAT_ITEMS
                )
                .dimmed()
            ));
            self.lines.push(String::new());
        }
        push_docs_footer(
            &mut self.lines,
            "Directories whose same-named files are mostly copies",
            &format!("{DOCS_DUPLICATION}#clone-families"),
        );
        self.lines.push(String::new());
    }

    fn push_mirror(&mut self, mirror: &MirroredDirs) {
        self.lines.push(format!(
            "{} {}",
            "\u{25cf}".yellow(),
            format!(
                "Mirrored: {} \u{2194} {} ({} files, {} lines)",
                mirror.dir_a,
                mirror.dir_b,
                mirror.file_count,
                thousands(mirror.total_lines),
            )
            .yellow()
            .bold()
        ));

        for filename in &mirror.files[..mirror.files.len().min(MAX_FLAT_ITEMS)] {
            self.lines.push(format!("  {}", filename.dimmed()));
        }
        if mirror.files.len() > MAX_FLAT_ITEMS {
            self.lines.push(format!(
                "  {}",
                format!("... and {} more", mirror.files.len() - MAX_FLAT_ITEMS).dimmed()
            ));
        }
        self.lines.push(String::new());
    }

    fn push_multi_group_families(&mut self, non_mirrored: &[&CloneFamily]) {
        let multi_group_families: Vec<_> =
            non_mirrored.iter().filter(|f| f.groups.len() > 1).collect();

        if multi_group_families.is_empty() {
            return;
        }

        self.lines.push(format!(
            "{} {}",
            "\u{25cf}".yellow(),
            format!(
                "Clone families ({} with multiple groups)",
                multi_group_families.len()
            )
            .yellow()
            .bold()
        ));
        self.lines.push(String::new());

        for family in &multi_group_families[..multi_group_families.len().min(MAX_FLAT_ITEMS)] {
            self.push_multi_group_family(family);
        }

        if multi_group_families.len() > MAX_FLAT_ITEMS {
            self.lines.push(format!(
                "  {}",
                format!(
                    "... and {} more families",
                    multi_group_families.len() - MAX_FLAT_ITEMS
                )
                .dimmed()
            ));
            self.lines.push(String::new());
        }
        push_docs_footer(
            &mut self.lines,
            "Groups of related clones across the same files",
            &format!("{DOCS_DUPLICATION}#clone-families"),
        );
        self.lines.push(String::new());
    }

    fn push_multi_group_family(&mut self, family: &CloneFamily) {
        let file_names: Vec<_> = family
            .files
            .iter()
            .map(|f| {
                let path_str = crate::report::format_display_path(f, self.root);
                format_path(&path_str)
            })
            .collect();

        self.lines.push(format!(
            "  {} groups, {} lines across {}",
            family.groups.len().to_string().bold(),
            thousands(family.total_duplicated_lines).bold(),
            file_names.join(", "),
        ));

        for suggestion in &family.suggestions {
            self.lines.push(format!(
                "    {} {}",
                "\u{2192}".yellow(),
                suggestion.description.dimmed(),
            ));
        }
        self.lines.push(String::new());
    }
}

/// A mirrored directory pair: two directories with at least 3 same-named
/// files that are mostly copies of each other (e.g., `src/` and `deno/lib/`).
struct MirroredDirs {
    dir_a: String,
    dir_b: String,
    files: Vec<String>,
    file_count: usize,
    total_lines: usize,
}

/// Split the clone families into the mirrored directory pairs of the report
/// and the families that no pair holds.
///
/// The engine selects the pairs (`report.mirrored_directories`), so the human
/// output and the JSON output report the same pairs. A family belongs to a
/// pair when its 2 files are the same shared file in both directories.
fn detect_mirrored_families<'a>(
    mirrors: &[fallow_types::duplication::MirroredDirectory],
    families: &'a [fallow_types::duplication::CloneFamily],
    root: &Path,
) -> (
    Vec<MirroredDirs>,
    Vec<&'a fallow_types::duplication::CloneFamily>,
) {
    let mirrored_paths: rustc_hash::FxHashSet<(String, String)> = mirrors
        .iter()
        .flat_map(|mirror| {
            mirror.shared_files.iter().flat_map(|file| {
                let path_a = format!("{}{file}", mirror.dir_a);
                let path_b = format!("{}{file}", mirror.dir_b);
                [(path_a.clone(), path_b.clone()), (path_b, path_a)]
            })
        })
        .collect();

    let non_mirrored = families
        .iter()
        .filter(|family| {
            let [file_a, file_b] = family.files.as_slice() else {
                return true;
            };
            let key = (
                crate::report::format_display_path(file_a, root),
                crate::report::format_display_path(file_b, root),
            );
            !mirrored_paths.contains(&key)
        })
        .collect();

    let mirrored = mirrors
        .iter()
        .map(|mirror| MirroredDirs {
            dir_a: mirror.dir_a.clone(),
            dir_b: mirror.dir_b.clone(),
            files: mirror.shared_files.clone(),
            file_count: mirror.shared_files.len(),
            total_lines: mirror.total_lines,
        })
        .collect();

    (mirrored, non_mirrored)
}

/// Print a concise duplication summary showing only aggregate counts.
///
/// The clean state tests the measured corpus for the same reason
/// `print_duplication_human` does: `--top 0` empties the array without changing
/// what the run found, and an array-length test turned that into a green
/// "no duplication" over a non-zero `stats.clone_groups`.
pub(in crate::report) fn print_duplication_summary(
    report: &DuplicationReport,
    elapsed: Duration,
    quiet: bool,
    heading: bool,
    run_fails: bool,
    failed_parse_files: usize,
) {
    if report.clone_groups_total() == 0 {
        if !quiet {
            errln!(
                "{}",
                no_clones_line("duplication", elapsed, failed_parse_files)
            );
        }
        return;
    }

    let stats = &report.stats;

    if heading {
        outln!("{}", "Duplication Summary".bold());
        outln!();
    }
    outln!("  {:>6}  Clone families", report.clone_families_shown());
    outln!("  {:>6}  Clone groups", report.clone_groups_shown());
    outln!(
        "  {:>6}  Duplicated lines",
        thousands(stats.duplicated_lines)
    );
    outln!("  {:>5.1}%  Duplication rate", stats.duplication_percentage);
    print_duplication_summary_scope_note(report);

    if !quiet {
        errln!(
            "{}",
            super::findings_status_line(
                &format!(
                    "{:.1}% duplication ({:.2}s)",
                    stats.duplication_percentage,
                    elapsed.as_secs_f64()
                ),
                run_fails,
            )
        );
    }
}

/// Name every axis a presentation cap narrowed, and the scope the measured
/// numbers describe.
///
/// `Clone families` and `Clone groups` count the rendered vectors while
/// `Duplicated lines` and `Duplication rate` describe the whole corpus, so
/// without this the block reads as four numbers from one scope when it is two.
fn print_duplication_summary_scope_note(report: &DuplicationReport) {
    let groups_omitted = report.clone_groups_omitted();
    let families_omitted = report.clone_families_omitted();
    if groups_omitted == 0 && families_omitted == 0 {
        return;
    }

    let mut withheld: Vec<String> = Vec::with_capacity(2);
    if groups_omitted > 0 {
        withheld.push(format!(
            "{groups_omitted} more clone group{}",
            plural(groups_omitted)
        ));
    }
    if families_omitted > 0 {
        withheld.push(format!(
            "{families_omitted} more clone {}",
            if families_omitted == 1 {
                "family"
            } else {
                "families"
            }
        ));
    }

    outln!(
        "  {}",
        format!(
            "... and {} withheld by a display limit",
            withheld.join(" and ")
        )
        .dimmed()
    );
    outln!(
        "  {}",
        format!(
            "Corpus totals: {} clone group{}, {} clone {}; duplicated lines and rate cover all of it",
            report.clone_groups_total(),
            plural(report.clone_groups_total()),
            report.clone_families_total(),
            if report.clone_families_total() == 1 { "family" } else { "families" },
        )
        .dimmed()
    );
}

/// Print a per-group duplication report alongside the project-level totals.
///
/// Renders one block per resolver bucket (sorted most clone groups first,
/// `(unowned)` pinned last). Each block shows the bucket's clone group count
/// and dedup-aware stats (duplicated LOC, percentage, files-with-clones).
/// The project-level totals follow as a footer so consumers always see the
/// project headline even when consuming grouped output.
pub(in crate::report) fn print_grouped_duplication_human(
    report: &DuplicationReport,
    grouping: &DuplicationGrouping<EngineCloneMetadata>,
    root: &Path,
    elapsed: Duration,
    failed_parse_files: usize,
    options: HumanFlags,
) {
    let quiet = options.contains(HumanFlags::QUIET);
    let run_fails = options.contains(HumanFlags::RUN_FAILS);
    if !quiet {
        errln!();
    }

    if print_empty_grouped_duplication(grouping, elapsed, quiet, failed_parse_files) {
        return;
    }

    print_grouped_duplication_header(grouping);
    for bucket in &grouping.groups {
        print_grouped_duplication_bucket(bucket, root);
    }
    print_grouped_duplication_footer(report, grouping, elapsed, quiet, run_fails);
}

fn print_empty_grouped_duplication(
    grouping: &DuplicationGrouping<EngineCloneMetadata>,
    elapsed: Duration,
    quiet: bool,
    failed_parse_files: usize,
) -> bool {
    if !grouping.groups.is_empty() {
        return false;
    }
    if !quiet {
        errln!(
            "{}",
            no_clones_line("code duplication", elapsed, failed_parse_files)
        );
    }
    true
}

fn print_grouped_duplication_header(grouping: &DuplicationGrouping<EngineCloneMetadata>) {
    outln!(
        "{} {}",
        "\u{25cf}".cyan(),
        format!("Per-{} duplication", grouping.mode).cyan().bold()
    );
    outln!();
}

fn print_grouped_duplication_bucket(bucket: &DuplicationGroup<EngineCloneMetadata>, root: &Path) {
    let total_groups = bucket.clone_groups.len();
    let dup_lines = bucket.stats.duplicated_lines;
    outln!(
        "{} {} ({} clone group{}, {} LOC duplicated)",
        "\u{25cf}".cyan(),
        bucket.key.clone().cyan().bold(),
        total_groups,
        plural(total_groups),
        thousands(dup_lines),
    );
    outln!();

    let shown = total_groups.min(MAX_CLONE_GROUPS);
    for finding in &bucket.clone_groups[..shown] {
        print_grouped_duplication_finding(bucket, root, finding);
    }
    print_grouped_duplication_bucket_overflow(total_groups);
    print_grouped_duplication_bucket_stats(bucket, dup_lines);
    outln!();
}

fn print_grouped_duplication_finding(
    bucket: &DuplicationGroup<EngineCloneMetadata>,
    root: &Path,
    finding: &AttributedCloneGroupFinding<EngineCloneMetadata>,
) {
    let cg = &finding.group;
    let spread_label = format!("  spread {}", finding.spread).dimmed().to_string();
    let similarity_label = cg.similarity.map_or_default(|similarity| {
        format!("  {:.0}% similar", similarity * 100.0)
            .dimmed()
            .to_string()
    });
    outln!(
        "  {} lines  {} instance{}{}{}{}",
        colored_clone_line_count(cg.line_count),
        cg.instances.len(),
        plural(cg.instances.len()),
        spread_label,
        similarity_label,
        location_label(cg.location),
    );
    for inst in &cg.instances {
        let path_str = crate::report::format_display_path(&inst.instance.file, root);
        let (dir, filename) = split_dir_filename(&path_str);
        let owner_tag = grouped_duplication_owner_tag(bucket, inst);
        outln!(
            "    {}{}:{}-{}{}{}",
            dir.dimmed(),
            format_path(filename),
            inst.instance.start_line,
            inst.instance.end_line,
            symlink_tag(&inst.instance),
            owner_tag,
        );
    }
    outln!();
}

/// A dimmed `  test` or `  mixed` label for a clone group with an instance
/// in a test file. A `source` group has no label.
fn location_label(location: CloneLocation) -> String {
    match location {
        CloneLocation::Source => String::new(),
        location @ (CloneLocation::Test | CloneLocation::Mixed) => {
            format!("  {}", location.as_str()).dimmed().to_string()
        }
    }
}

/// A dimmed ` (symlink)` marker for an instance whose path is a symlink.
fn symlink_tag(instance: &CloneInstance) -> String {
    if instance.is_symlink {
        format!(" {}", "(symlink)".dimmed())
    } else {
        String::new()
    }
}

fn colored_clone_line_count(line_count: usize) -> String {
    let line_count_label = format!("{:>5}", thousands(line_count));
    if line_count > 1000 {
        line_count_label.red().bold().to_string()
    } else if line_count > 100 {
        line_count_label.yellow().to_string()
    } else {
        line_count_label.dimmed().to_string()
    }
}

fn grouped_duplication_owner_tag(
    bucket: &DuplicationGroup<EngineCloneMetadata>,
    inst: &AttributedInstance,
) -> String {
    if inst.owner == bucket.key {
        String::new()
    } else {
        format!("  [{}]", inst.owner).dimmed().to_string()
    }
}

fn print_grouped_duplication_bucket_overflow(total_groups: usize) {
    if total_groups > MAX_CLONE_GROUPS {
        outln!(
            "  {}",
            format!(
                "... and {} more clone group{}",
                total_groups - MAX_CLONE_GROUPS,
                plural(total_groups - MAX_CLONE_GROUPS)
            )
            .dimmed()
        );
    }
}

fn print_grouped_duplication_bucket_stats(
    bucket: &DuplicationGroup<EngineCloneMetadata>,
    dup_lines: usize,
) {
    outln!(
        "  {}",
        format!(
            "{} duplicated lines ({:.1}%) across {} file{}",
            thousands(dup_lines),
            bucket.stats.duplication_percentage,
            bucket.stats.files_with_clones,
            plural(bucket.stats.files_with_clones),
        )
        .dimmed()
    );
}

fn print_grouped_duplication_footer(
    report: &DuplicationReport,
    grouping: &DuplicationGrouping<EngineCloneMetadata>,
    elapsed: Duration,
    quiet: bool,
    run_fails: bool,
) {
    let stats = &report.stats;
    if !quiet {
        errln!(
            "{}",
            super::findings_status_line(
                &format!(
                    "{} lines ({:.1}%) duplicated across {} file{} ({:.2}s)",
                    thousands(stats.duplicated_lines),
                    stats.duplication_percentage,
                    stats.files_with_clones,
                    plural(stats.files_with_clones),
                    elapsed.as_secs_f64(),
                ),
                run_fails,
            )
        );
        for line in grouped_duplication_notes(grouping.mode) {
            errln!("{line}");
        }
    }
}

/// The notes under a grouped duplication report. Only `--group-by owner` has
/// an attribution rule; every mode explains the per-bucket file count.
fn grouped_duplication_notes(mode: &str) -> Vec<String> {
    let mut lines = Vec::new();
    if mode == "owner" {
        push_docs_footer(
            &mut lines,
            "Group attribution rule: largest owner (most instances; alphabetical tiebreak)",
            &format!("{DOCS_DUPLICATION}#grouping"),
        );
    }
    lines.push(format!(
        "  {}",
        "Per-bucket file counts are local; the project total counts each file once.".dimmed()
    ));
    lines
}

#[cfg(test)]
mod tests {
    use super::super::{assert_docs_footer_layout, plain};
    use super::*;
    use fallow_types::duplication::{
        CloneFamily, CloneGroup, CloneInstance, DuplicationStats, MirroredDirectory,
        RefactoringKind, RefactoringSuggestion,
    };
    use std::path::PathBuf;

    fn truncated_group(index: usize) -> CloneGroup {
        CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("/project").join(format!("src/a{index}.ts")),
                    start_line: 1,
                    end_line: 10,
                    start_col: 0,
                    end_col: 0,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: PathBuf::from("/project").join(format!("src/b{index}.ts")),
                    start_line: 1,
                    end_line: 10,
                    start_col: 0,
                    end_col: 0,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                },
            ],
            token_count: 50,
            line_count: 10,
            similarity: None,
            ..Default::default()
        }
    }

    /// A cap such as `--top 3` truncates `clone_groups` before rendering, so
    /// counting the vector printed the cap as the project total and dropped
    /// the omission footer that an uncapped run shows.
    #[test]
    fn grouped_duplication_notes_fit_eighty_columns() {
        let url = format!("{DOCS_DUPLICATION}#grouping");
        assert_docs_footer_layout(&grouped_duplication_notes("owner"), &url);
        for mode in ["owner", "directory", "package", "section"] {
            let text = plain(&grouped_duplication_notes(mode));
            assert_eq!(text.contains(&url), mode == "owner", "{text}");
            assert!(text.contains("Per-bucket file counts are local"), "{text}");
            for line in text.lines().filter(|line| line.trim() != url) {
                assert!(
                    line.chars().count() <= 80,
                    "wider than 80 columns: {line:?}"
                );
            }
        }
    }

    #[test]
    fn duplication_header_and_footer_name_the_corpus_under_a_display_cap() {
        let root = PathBuf::from("/project");
        let report = DuplicationReport {
            clone_groups: (0..3).map(truncated_group).collect(),
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![CloneFamily {
                files: vec![root.join("src/a0.ts"), root.join("src/b0.ts")],
                groups: vec![truncated_group(0)],
                total_duplicated_lines: 10,
                total_duplicated_tokens: 50,
                suggestions: vec![],
            }],
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats {
                clone_groups: 251,
                clone_families: 163,
                ..DuplicationStats::default()
            },
        };

        let text = plain(&build_duplication_human_lines(&report, &root));

        assert!(
            text.contains("Duplication (251 clone groups)"),
            "the header must name the measured corpus: {text}"
        );
        assert!(
            text.contains("... 248 of 251 clone groups withheld by a display limit"),
            "the footer must name the groups the cap withheld: {text}"
        );
        assert!(
            text.contains("... 162 of 163 clone families withheld by --top"),
            "the footer must name the families the cap withheld: {text}"
        );
        assert!(
            !text.contains("the same display limit"),
            "the two axes are narrowed by different limits and must not claim one: {text}"
        );
    }

    /// `--top 0` empties both arrays while `stats` still counts the corpus.
    /// The listing has nothing to render, so it must say so with the measured
    /// numbers rather than fall through to the clean state.
    #[test]
    fn duplication_footer_holds_when_the_cap_rendered_nothing() {
        let root = PathBuf::from("/project");
        let report = DuplicationReport {
            clone_groups: vec![],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![],
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats {
                clone_groups: 37,
                clone_families: 12,
                ..DuplicationStats::default()
            },
        };

        let text = plain(&build_duplication_human_lines(&report, &root));

        assert!(
            text.contains("Duplication (37 clone groups)"),
            "a fully capped listing still names the corpus it measured: {text}"
        );
        assert!(
            text.contains("... 37 of 37 clone groups withheld by a display limit"),
            "every group was withheld and the footer must say so: {text}"
        );
        assert!(
            text.contains("... 12 of 12 clone families withheld by --top"),
            "every family was withheld and the footer must say so: {text}"
        );
    }

    /// Without a cap the header equals the rendered count and only the
    /// rendering limit withholds anything, so no family line appears.
    #[test]
    fn duplication_footer_counts_only_the_rendering_limit_without_a_cap() {
        let root = PathBuf::from("/project");
        let groups: Vec<CloneGroup> = (0..MAX_CLONE_GROUPS + 2).map(truncated_group).collect();
        let report = DuplicationReport {
            clone_groups: groups,
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![],
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats {
                clone_groups: MAX_CLONE_GROUPS + 2,
                clone_families: 0,
                ..DuplicationStats::default()
            },
        };

        let text = plain(&build_duplication_human_lines(&report, &root));

        assert!(
            text.contains(&format!(
                "Duplication ({} clone groups)",
                MAX_CLONE_GROUPS + 2
            )),
            "the header must name every measured group: {text}"
        );
        assert!(
            text.contains(&format!(
                "... 2 of {} clone groups withheld by a display limit",
                MAX_CLONE_GROUPS + 2
            )),
            "the footer must name what the rendering limit hid: {text}"
        );
        assert!(
            !text.contains("clone families withheld"),
            "no cap withheld a family, so the family line must stay away: {text}"
        );
    }

    #[test]
    fn duplication_empty_report_produces_no_output() {
        let root = PathBuf::from("/project");
        let report = DuplicationReport::default();
        let lines = build_duplication_human_lines(&report, &root);
        assert!(lines.is_empty(), "Empty report should produce no lines");
    }

    #[test]
    fn duplication_groups_show_instances_with_line_count() {
        let root = PathBuf::from("/project");
        let report = DuplicationReport {
            clone_groups: vec![CloneGroup {
                instances: vec![
                    CloneInstance {
                        is_symlink: false,
                        file: root.join("src/a.ts"),
                        start_line: 1,
                        end_line: 10,
                        start_col: 0,
                        end_col: 0,
                        fragment: String::new(),
                        added: None,
                        token_end: None,
                    },
                    CloneInstance {
                        is_symlink: false,
                        file: root.join("src/b.ts"),
                        start_line: 5,
                        end_line: 14,
                        start_col: 0,
                        end_col: 0,
                        fragment: String::new(),
                        added: None,
                        token_end: None,
                    },
                ],
                token_count: 50,
                line_count: 10,
                similarity: None,
                ..Default::default()
            }],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![],
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats {
                clone_groups: 1,
                clone_instances: 2,
                ..Default::default()
            },
        };
        let lines = build_duplication_human_lines(&report, &root);
        let text = plain(&lines);
        assert!(text.contains("10"));
        assert!(text.contains("lines"));
        assert!(text.contains("2 instances"));
        assert!(text.contains("a.ts:1-10"));
        assert!(text.contains("b.ts:5-14"));
        assert!(!text.contains("\u{251c}\u{2500}"));
        assert!(!text.contains("\u{2514}\u{2500}"));
    }

    #[test]
    fn duplication_single_instance_no_plural() {
        let root = PathBuf::from("/project");
        let report = DuplicationReport {
            clone_groups: vec![CloneGroup {
                instances: vec![CloneInstance {
                    is_symlink: false,
                    file: root.join("src/a.ts"),
                    start_line: 1,
                    end_line: 10,
                    start_col: 0,
                    end_col: 0,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                }],
                token_count: 50,
                line_count: 10,
                similarity: None,
                ..Default::default()
            }],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![],
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };
        let lines = build_duplication_human_lines(&report, &root);
        let text = plain(&lines);
        assert!(text.contains("1 instance"));
        assert!(!text.contains("1 instances"));
        assert!(text.contains("Duplication (1 clone group)"), "{text}");
    }

    #[test]
    fn duplication_families_show_suggestions() {
        let root = PathBuf::from("/project");
        let dummy_group = CloneGroup {
            instances: vec![],
            token_count: 30,
            line_count: 5,
            similarity: None,
            ..Default::default()
        };
        let report = DuplicationReport {
            clone_groups: vec![CloneGroup {
                instances: vec![CloneInstance {
                    is_symlink: false,
                    file: root.join("src/a.ts"),
                    start_line: 1,
                    end_line: 5,
                    start_col: 0,
                    end_col: 0,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                }],
                token_count: 30,
                line_count: 5,
                similarity: None,
                ..Default::default()
            }],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![CloneFamily {
                files: vec![root.join("src/a.ts"), root.join("src/b.ts")],
                groups: vec![dummy_group.clone(), dummy_group],
                total_duplicated_lines: 20,
                total_duplicated_tokens: 100,
                suggestions: vec![RefactoringSuggestion {
                    kind: RefactoringKind::ExtractFunction,
                    description: "Extract shared utility function".to_string(),
                    estimated_savings: 15,
                }],
            }],
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };
        let lines = build_duplication_human_lines(&report, &root);
        let text = plain(&lines);
        assert!(text.contains("Clone families"));
        assert!(text.contains("Extract shared utility function"));
        assert!(!text.contains("lines saved"));
    }

    #[test]
    fn duplication_single_group_family_is_suppressed() {
        let root = PathBuf::from("/project");
        let report = DuplicationReport {
            clone_groups: vec![CloneGroup {
                instances: vec![CloneInstance {
                    is_symlink: false,
                    file: root.join("src/a.ts"),
                    start_line: 1,
                    end_line: 5,
                    start_col: 0,
                    end_col: 0,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                }],
                token_count: 30,
                line_count: 5,
                similarity: None,
                ..Default::default()
            }],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![CloneFamily {
                files: vec![root.join("src/a.ts")],
                groups: vec![CloneGroup {
                    instances: vec![],
                    token_count: 30,
                    line_count: 5,
                    similarity: None,
                    ..Default::default()
                }],
                total_duplicated_lines: 5,
                total_duplicated_tokens: 30,
                suggestions: vec![],
            }],
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };
        let lines = build_duplication_human_lines(&report, &root);
        let text = plain(&lines);
        assert!(!text.contains("Clone families"));
    }

    #[test]
    fn duplication_multiple_groups_plural() {
        let root = PathBuf::from("/project");
        let dummy_group = CloneGroup {
            instances: vec![],
            token_count: 30,
            line_count: 5,
            similarity: None,
            ..Default::default()
        };
        let report = DuplicationReport {
            clone_groups: vec![CloneGroup {
                instances: vec![CloneInstance {
                    is_symlink: false,
                    file: root.join("src/a.ts"),
                    start_line: 1,
                    end_line: 5,
                    start_col: 0,
                    end_col: 0,
                    fragment: String::new(),
                    added: None,
                    token_end: None,
                }],
                token_count: 30,
                line_count: 5,
                similarity: None,
                ..Default::default()
            }],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![CloneFamily {
                files: vec![root.join("src/a.ts")],
                groups: vec![dummy_group.clone(), dummy_group],
                total_duplicated_lines: 10,
                total_duplicated_tokens: 60,
                suggestions: vec![],
            }],
            mirrored_directories: vec![],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };
        let lines = build_duplication_human_lines(&report, &root);
        let text = plain(&lines);
        assert!(text.contains("2 groups,"));
    }

    #[test]
    fn duplication_human_output_uses_spread_ranking() {
        let root = PathBuf::from("/project");
        let instance = |path: &str| CloneInstance {
            is_symlink: false,
            file: root.join(path),
            start_line: 1,
            end_line: 10,
            start_col: 0,
            end_col: 0,
            fragment: String::new(),
            added: None,
            token_end: None,
        };
        let mut report = DuplicationReport {
            clone_groups: vec![
                CloneGroup {
                    instances: vec![instance("src/a.ts"), instance("src/b.ts")],
                    token_count: 100,
                    line_count: 10,
                    similarity: None,
                    ..Default::default()
                },
                CloneGroup {
                    instances: vec![instance("packages/a/a.ts"), instance("packages/b/b.ts")],
                    token_count: 100,
                    line_count: 10,
                    similarity: None,
                    ..Default::default()
                },
            ],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };
        report.sort();

        let text = plain(&build_duplication_human_lines(&report, &root));
        let distant = text.find("packages/a/a.ts").unwrap();
        let local = text.find("src/a.ts").unwrap();
        assert!(distant < local);
    }

    #[test]
    fn duplication_output_truncates_groups_and_shows_mirrors() {
        let root = PathBuf::from("/project");
        let group = |idx: usize, line_count: usize| CloneGroup {
            instances: vec![CloneInstance {
                is_symlink: false,
                file: root.join(format!("src/{idx}.ts")),
                start_line: 1,
                end_line: line_count,
                start_col: 0,
                end_col: 0,
                fragment: String::new(),
                added: None,
                token_end: None,
            }],
            token_count: line_count * 5,
            line_count,
            similarity: None,
            ..Default::default()
        };
        let mirror_family = |name: &str| CloneFamily {
            files: vec![
                root.join(format!("src/{name}")),
                root.join(format!("deno/lib/{name}")),
            ],
            groups: vec![group(99, 10)],
            total_duplicated_lines: 10,
            total_duplicated_tokens: 50,
            suggestions: Vec::new(),
        };
        let report = DuplicationReport {
            clone_groups: (0..12)
                .map(|idx| group(idx, if idx == 0 { 1_500 } else { 150 }))
                .collect(),
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![
                mirror_family("a.ts"),
                mirror_family("b.ts"),
                mirror_family("c.ts"),
            ],
            mirrored_directories: vec![MirroredDirectory {
                dir_a: "deno/lib/".to_owned(),
                dir_b: "src/".to_owned(),
                shared_files: vec!["a.ts".to_owned(), "b.ts".to_owned(), "c.ts".to_owned()],
                total_lines: 30,
            }],
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats::default(),
        };

        let lines = build_duplication_human_lines(&report, &root);
        let text = plain(&lines);

        assert!(text.contains("... 2 of 12 clone groups withheld by a display limit"));
        assert!(text.contains("Mirrored: deno/lib/"));
        assert!(text.contains("src/"));
        assert!(text.contains("3 files, 30 lines"));
        assert!(text.contains("Directories whose same-named files are mostly copies"));
    }

    fn two_file_family(root: &Path, dir_a: &str, dir_b: &str, name: &str) -> CloneFamily {
        CloneFamily {
            files: vec![
                root.join(format!("{dir_a}{name}")),
                root.join(format!("{dir_b}{name}")),
            ],
            groups: vec![],
            total_duplicated_lines: 50,
            total_duplicated_tokens: 100,
            suggestions: vec![],
        }
    }

    #[test]
    fn mirrored_dirs_follow_the_engine_pairs() {
        let root = PathBuf::from("/project");
        let families: Vec<CloneFamily> = ["a.ts", "b.ts", "c.ts", "d.ts"]
            .into_iter()
            .map(|name| two_file_family(&root, "src/", "deno/lib/", name))
            .collect();
        let mirrors = vec![MirroredDirectory {
            dir_a: "deno/lib/".to_owned(),
            dir_b: "src/".to_owned(),
            shared_files: vec!["a.ts".to_owned(), "b.ts".to_owned(), "c.ts".to_owned()],
            total_lines: 150,
        }];

        let (mirrored, non_mirrored) = detect_mirrored_families(&mirrors, &families, &root);

        assert_eq!(mirrored.len(), 1);
        assert_eq!(mirrored[0].file_count, 3);
        assert_eq!(mirrored[0].total_lines, 150);
        assert_eq!(non_mirrored.len(), 1);
        assert_eq!(non_mirrored[0].files[0], root.join("src/d.ts"));
    }

    /// When the engine reports no pair, for example because the shared files
    /// are only partly duplicated, the human output reports no pair either.
    #[test]
    fn mirrored_dirs_not_detected_without_engine_pairs() {
        let root = PathBuf::from("/project");
        let families: Vec<CloneFamily> = ["a.ts", "b.ts", "c.ts"]
            .into_iter()
            .map(|name| two_file_family(&root, "column/", "row/", name))
            .collect();

        let (mirrored, non_mirrored) = detect_mirrored_families(&[], &families, &root);

        assert!(mirrored.is_empty());
        assert_eq!(non_mirrored.len(), 3);
    }

    /// One directory can be a prefix of the other, so the file paths of a
    /// pair do not sort in the order of the directories.
    #[test]
    fn mirrored_dirs_match_when_one_directory_contains_the_other() {
        let root = PathBuf::from("/project");
        let families: Vec<CloneFamily> = ["a.ts", "z.ts", "m.ts"]
            .into_iter()
            .map(|name| two_file_family(&root, "src/", "src/lib/", name))
            .collect();
        let mirrors = vec![MirroredDirectory {
            dir_a: "src/".to_owned(),
            dir_b: "src/lib/".to_owned(),
            shared_files: vec!["a.ts".to_owned(), "m.ts".to_owned(), "z.ts".to_owned()],
            total_lines: 150,
        }];

        let (_, non_mirrored) = detect_mirrored_families(&mirrors, &families, &root);

        assert!(non_mirrored.is_empty());
    }
}
