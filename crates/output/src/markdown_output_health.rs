use std::borrow::Cow;
use std::fmt::Write;
use std::path::Path;

use super::{markdown_relative_path, plural, relative_path};
use crate::{markdown_code_span, markdown_table_code_span, markdown_table_prose, normalize_uri};

#[path = "markdown_health_sections.rs"]
mod history_sections;
#[path = "markdown_runtime_summary.rs"]
mod runtime_summary;

fn format_window(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{seconds} s");
    }
    let minutes = seconds / 60;
    if minutes < 120 {
        return format!("{minutes} min");
    }
    let hours = minutes / 60;
    if hours < 48 {
        format!("{hours} h")
    } else {
        format!("{} d", hours / 24)
    }
}

fn display_complexity_entry_name(name: &str) -> Cow<'_, str> {
    match name {
        "<template>" => Cow::Borrowed("<template> (template complexity)"),
        "<component>" => Cow::Borrowed("<component> (component rollup)"),
        crate::FILE_LINES_FINDING_NAME => Cow::Borrowed("<file> (file length)"),
        name if fallow_types::extract::is_synthetic_template_unit(name) => {
            Cow::Owned(format!("{name} (snippet complexity)"))
        }
        _ => Cow::Borrowed(name),
    }
}

/// What a health report says about its complexity findings. Markdown and the
/// job summary build it from the report and use one rule, so the two
/// surfaces agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComplexityListing {
    /// The length of the finding list.
    pub listed: usize,
    /// `summary.functions_above_threshold`, which fallow counts before the
    /// baseline.
    pub above: usize,
    /// `Some(true)` when `sections` contains `complexity`, `Some(false)` when
    /// `sections` does not, and `None` for an older report without `sections`.
    pub complexity_section: Option<bool>,
    /// True when the report has no `vital_signs`, which only a score-only run
    /// omits. The rule reads it only when `complexity_section` is `None`.
    pub score_only: bool,
    /// True when the run loaded a baseline.
    pub baselined: bool,
    /// `summary.baseline_staleness.remaining_findings`: the functions above a
    /// threshold that the baseline does not accept. `None` without a baseline
    /// and in an older report.
    pub remaining: Option<usize>,
}

impl ComplexityListing {
    /// Tell if the complexity section gives the count of functions above a
    /// threshold instead of a clean result.
    ///
    /// A run that did not produce the `complexity` section does not list
    /// findings, so an empty list does not make it clean. A run that lists
    /// findings, with an empty list and a baseline, is clean: the baseline
    /// accepts every finding. A run that `--top 0` cut to an empty list is not
    /// clean: the functions that the baseline does not accept are above a
    /// threshold, and the findings gate fails on them.
    ///
    /// An older report without `sections` falls back to the earlier rule: a
    /// score-only run gives the count, and another run gives the count only
    /// without a baseline.
    #[must_use]
    pub const fn count_unlisted(&self) -> bool {
        if self.above == 0 {
            return false;
        }
        match self.complexity_section {
            Some(listed_section) => !listed_section || (self.listed == 0 && self.cut_by_top()),
            None => self.listed == 0 && (self.score_only || !self.baselined),
        }
    }

    /// Tell if a function above a threshold is missing from the list although
    /// no baseline accepts it. Only `--top` cuts such a function.
    const fn cut_by_top(&self) -> bool {
        match (self.baselined, self.remaining) {
            (false, _) => true,
            (true, Some(remaining)) => remaining > 0,
            (true, None) => false,
        }
    }

    /// The sentences after the count of functions that the run does not list.
    ///
    /// With a baseline, the note tells how many functions the baseline accepts
    /// and how many are new. An older report without `remaining_findings`
    /// says that the count includes the accepted functions.
    #[must_use]
    pub fn not_listed_note(&self) -> String {
        const NOT_LISTED: &str = "This run does not list the functions.";
        if !self.baselined {
            return format!("{NOT_LISTED} Run `fallow health --complexity` to list them.");
        }
        let Some(remaining) = self.remaining else {
            return format!(
                "{NOT_LISTED} The count includes the functions that the baseline accepts. \
                 Run `fallow health --complexity` with the same `--baseline` to list the \
                 functions that the baseline does not accept."
            );
        };
        let accepted = self.above.saturating_sub(remaining);
        let verb = if remaining == 1 { "is" } else { "are" };
        let mut note =
            format!("The baseline accepts {accepted}. {remaining} {verb} new. {NOT_LISTED}");
        if remaining > 0 {
            note.push_str(
                " Run `fallow health --complexity` with the same `--baseline` to list the \
                 new functions.",
            );
        }
        note
    }
}

/// The complexity listing facts of a typed health report.
fn complexity_listing(report: &crate::HealthReport) -> ComplexityListing {
    let staleness = report.summary.baseline_staleness.as_ref();
    ComplexityListing {
        listed: report.findings.len(),
        above: report.summary.functions_above_threshold,
        complexity_section: report
            .sections
            .as_ref()
            .map(|sections| sections.contains(&crate::HealthSection::Complexity)),
        score_only: report.vital_signs.is_none(),
        baselined: staleness.is_some(),
        remaining: staleness.and_then(|staleness| staleness.remaining_findings),
    }
}

fn write_complexity_not_listed(
    out: &mut String,
    summary: &crate::HealthSummary,
    listing: &ComplexityListing,
) {
    let above = summary.functions_above_threshold;
    let _ = writeln!(
        out,
        "## Fallow: {above} function{} exceed{} complexity thresholds\n\n\
         **{}** functions analyzed (max cyclomatic: {}, max cognitive: {}, max CRAP: {:.1}). {}",
        if above == 1 { "" } else { "s" },
        if above == 1 { "s" } else { "" },
        summary.functions_analyzed,
        summary.max_cyclomatic_threshold,
        summary.max_cognitive_threshold,
        summary.max_crap_threshold,
        listing.not_listed_note(),
    );
}

/// Build markdown output for health (complexity) results.
#[must_use]
pub fn build_health_markdown(report: &crate::HealthReport, root: &Path) -> String {
    let mut out = String::new();

    if let Some(ref hs) = report.health_score {
        let _ = writeln!(out, "## Health Score: {:.0} ({})\n", hs.score, hs.grade);
    }

    write_trend_section(&mut out, report);
    write_vital_signs_section(&mut out, report);

    if report.findings.is_empty()
        && report.file_scores.is_empty()
        && report.coverage_gaps.is_none()
        && report.hotspots.is_empty()
        && history_sections::is_empty(report)
        && report.targets.is_empty()
        && report.runtime_coverage.is_none()
        && report.coverage_intelligence.is_none()
        && report.threshold_overrides.is_empty()
        && report.inline_threshold_overrides.is_empty()
        && report.threshold_findings.is_empty()
        && report.css_analytics.is_none()
        && report.styling_findings.is_empty()
    {
        // Only a score-only run omits `vital_signs`. Another run that does not
        // list complexity findings has no complexity section, as in the human
        // output.
        let listing = complexity_listing(report);
        if report.vital_signs.is_none() && listing.count_unlisted() {
            write_complexity_not_listed(&mut out, &report.summary, &listing);
        } else if report.vital_signs.is_none() {
            let _ = write!(
                out,
                "## Fallow: no functions exceed complexity thresholds\n\n\
                 **{}** functions analyzed (max cyclomatic: {}, max cognitive: {}, max CRAP: {:.1})\n",
                report.summary.functions_analyzed,
                report.summary.max_cyclomatic_threshold,
                report.summary.max_cognitive_threshold,
                report.summary.max_crap_threshold,
            );
        }
        return out;
    }

    write_findings_section(&mut out, report, root);
    write_styling_findings_section(&mut out, report, root);
    crate::threshold_override_output::write_threshold_override_markdown(&mut out, report, root);
    write_runtime_coverage_section(&mut out, report, root);
    write_coverage_intelligence_section(&mut out, report, root);
    write_coverage_gaps_section(&mut out, report, root);
    write_file_scores_section(&mut out, report, root);
    write_hotspots_section(&mut out, report, root);
    history_sections::write_change_coupling_section(&mut out, report, root);
    history_sections::write_shallow_directories_section(&mut out, report);
    write_targets_section(&mut out, report, root);
    write_css_analytics_section(&mut out, report);
    write_metric_legend(&mut out, report);

    out
}

fn write_styling_findings_section(out: &mut String, report: &crate::HealthReport, root: &Path) {
    if report.styling_findings.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str("## Styling Findings\n\n");
    out.push_str("| File | Rule | Severity | Value |\n");
    out.push_str("|:-----|:-----|:---------|:------|\n");
    for finding in report.styling_findings.iter().take(20) {
        let path = markdown_relative_path(Path::new(&finding.path), root);
        let location = format!("{path}:{}", finding.line);
        let severity = match finding.effective_severity {
            crate::StylingFindingSeverity::Error => "error",
            crate::StylingFindingSeverity::Warn => "warn",
        };
        let _ = writeln!(
            out,
            "| {} | {} / {} | {severity} | {} |",
            markdown_table_code_span(&location),
            markdown_table_code_span(&finding.code),
            markdown_table_code_span(&finding.sub_kind),
            markdown_table_code_span(&finding.value),
        );
    }
    if report.styling_findings.len() > 20 {
        let more = report.styling_findings.len() - 20;
        let _ = writeln!(out, "\n... and {more} more styling findings.");
    }
    out.push('\n');
}

/// Render the opt-in `## CSS Health` section (only with `--css`): structural metrics,
/// value sprawl, candidate counts and a bounded list of located candidates.
fn write_css_analytics_section(out: &mut String, report: &crate::HealthReport) {
    let Some(ref css) = report.css_analytics else {
        return;
    };
    let s = &css.summary;
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str("## CSS Health\n\n");
    let important_pct = if s.total_declarations > 0 {
        f64::from(s.important_declarations) / f64::from(s.total_declarations) * 100.0
    } else {
        0.0
    };
    let _ = writeln!(
        out,
        "- Stylesheets: {} | Rules: {} | !important: {important_pct:.1}% | Empty rules: {} | Max nesting: {}",
        s.files_analyzed, s.total_rules, s.empty_rules, s.max_nesting_depth,
    );
    let _ = writeln!(
        out,
        "- Value sprawl: {} colors | {} font sizes | {} z-index | {} shadows | {} radii | {} line-heights",
        s.unique_colors,
        s.unique_font_sizes,
        s.unique_z_indexes,
        s.unique_box_shadows,
        s.unique_border_radii,
        s.unique_line_heights,
    );
    let unchecked_keyframes = crate::keyframes_unchecked_suffix(s);
    let _ = writeln!(
        out,
        "- Candidates: {} unreferenced + {} undefined @keyframes{unchecked_keyframes} | {} duplicate blocks | {} scoped-unused classes | {} Tailwind arbitrary values | {} unused @property | {} unused @layer | {} likely class typos | {} unreferenced classes | {} unused @font-face | {} unused @theme tokens",
        s.keyframes_unreferenced,
        s.keyframes_undefined,
        s.duplicate_declaration_blocks,
        s.scoped_unused_classes,
        s.tailwind_arbitrary_values,
        s.unused_property_registrations,
        s.unused_layers,
        s.unresolved_class_references,
        s.unreferenced_css_classes,
        s.unused_font_faces,
        s.unused_theme_tokens,
    );
    if let Some(note) = s.scoped_blocks_unchecked_note() {
        let _ = writeln!(out, "- {note}");
    }
    write_css_candidate_details(out, css);
    out.push('\n');
}

fn write_css_candidate_details(out: &mut String, css: &crate::CssAnalyticsReport) {
    write_css_keyframe_details(out, css);
    write_css_tailwind_details(out, css);
    write_css_class_candidate_details(out, css);
    write_css_font_candidate_details(out, css);
    write_css_font_size_mix_details(out, css);
}

fn write_css_keyframe_details(out: &mut String, css: &crate::CssAnalyticsReport) {
    if !css.undefined_keyframes.is_empty() {
        let named: Vec<String> = css
            .undefined_keyframes
            .iter()
            .take(5)
            .map(|kf| format!("{} ({})", markdown_code_span(&kf.name), kf.path))
            .collect();
        let _ = writeln!(
            out,
            "- Undefined @keyframes (candidates; likely typo or CSS-in-JS): {}",
            named.join(", "),
        );
    }
}

fn write_css_tailwind_details(out: &mut String, css: &crate::CssAnalyticsReport) {
    if !css.tailwind_arbitrary_values.is_empty() {
        let named: Vec<String> = css
            .tailwind_arbitrary_values
            .iter()
            .take(5)
            .map(|a| format!("{} ({}x)", markdown_code_span(&a.value), a.count))
            .collect();
        let _ = writeln!(out, "- Top Tailwind arbitrary values: {}", named.join(", "));
    }
}

fn write_css_class_candidate_details(out: &mut String, css: &crate::CssAnalyticsReport) {
    if !css.unresolved_class_references.is_empty() {
        let named: Vec<String> = css
            .unresolved_class_references
            .iter()
            .take(5)
            .map(|u| {
                format!(
                    "{} -> {} ({}:{})",
                    markdown_code_span(&u.class),
                    markdown_code_span(&u.suggestion),
                    u.path,
                    u.line
                )
            })
            .collect();
        let _ = writeln!(
            out,
            "- Likely class typos (candidates; verify, may be CSS-in-JS or external): {}",
            named.join(", "),
        );
    }
    if !css.unreferenced_css_classes.is_empty() {
        let named: Vec<String> = css
            .unreferenced_css_classes
            .iter()
            .take(5)
            .map(|u| {
                format!(
                    "{} ({}:{})",
                    markdown_code_span(&format!(".{}", u.class)),
                    u.path,
                    u.line
                )
            })
            .collect();
        let _ = writeln!(
            out,
            "- Unreferenced global classes (candidates; verify no email / server / CMS / Markdown applies them): {}",
            named.join(", "),
        );
    }
}

fn write_css_font_candidate_details(out: &mut String, css: &crate::CssAnalyticsReport) {
    if !css.unused_font_faces.is_empty() {
        let named: Vec<String> = css
            .unused_font_faces
            .iter()
            .take(5)
            .map(|u| format!("{} ({})", markdown_code_span(&u.family), u.path))
            .collect();
        let _ = writeln!(
            out,
            "- Unused @font-face (dead web-font; candidates, may be set from JS/inline): {}",
            named.join(", "),
        );
    }
    if !css.unused_theme_tokens.is_empty() {
        let named: Vec<String> = css
            .unused_theme_tokens
            .iter()
            .take(5)
            .map(|u| format!("{} ({}:{})", markdown_code_span(&u.token), u.path, u.line))
            .collect();
        let _ = writeln!(
            out,
            "- Unused @theme tokens (dead Tailwind v4 design tokens; candidates, may be consumed by a plugin or downstream repo): {}",
            named.join(", "),
        );
    }
}

fn write_css_font_size_mix_details(out: &mut String, css: &crate::CssAnalyticsReport) {
    if let Some(mix) = &css.font_size_unit_mix {
        let breakdown: Vec<String> = mix
            .notations
            .iter()
            .map(|n| format!("{} {}", n.count, n.notation))
            .collect();
        let _ = writeln!(
            out,
            "- Font sizes mix {} units (candidate, standardize unless intentional): {}",
            mix.notations.len(),
            breakdown.join(", "),
        );
    }
}

fn write_coverage_intelligence_section(
    out: &mut String,
    report: &crate::HealthReport,
    root: &Path,
) {
    let Some(ref intelligence) = report.coverage_intelligence else {
        return;
    };
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    let _ = writeln!(
        out,
        "## Coverage Intelligence\n\n- Verdict: {}\n- Findings: {}\n- Ambiguous matches skipped: {}\n",
        intelligence.verdict,
        intelligence.summary.findings,
        intelligence.summary.skipped_ambiguous_matches,
    );
    if intelligence.findings.is_empty() {
        if intelligence.summary.skipped_ambiguous_matches > 0 {
            let match_phrase = if intelligence.summary.skipped_ambiguous_matches == 1 {
                "evidence match was"
            } else {
                "evidence matches were"
            };
            let _ = writeln!(
                out,
                "No actionable findings were emitted because {} ambiguous {match_phrase} skipped.\n",
                intelligence.summary.skipped_ambiguous_matches,
            );
        }
        return;
    }
    out.push_str("| ID | Path | Identity | Verdict | Recommendation | Confidence | Signals |\n");
    out.push_str("|:---|:-----|:---------|:--------|:---------------|:-----------|:--------|\n");
    for finding in &intelligence.findings {
        write_coverage_intelligence_row(out, finding, root);
    }
    out.push('\n');
}

/// Write one coverage-intelligence finding row.
fn write_coverage_intelligence_row(
    out: &mut String,
    finding: &crate::CoverageIntelligenceFinding,
    root: &Path,
) {
    let path = normalize_uri(&relative_path(&finding.path, root).display().to_string());
    let identity = finding.identity.as_deref().unwrap_or("-");
    let signals = finding
        .signals
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(
        out,
        "| {} | {}:{} | {} | {} | {} | {} | {} |",
        markdown_table_code_span(&finding.id),
        markdown_table_code_span(&path),
        finding.line,
        markdown_table_code_span(identity),
        finding.verdict,
        finding.recommendation,
        finding.confidence,
        signals,
    );
}

fn write_runtime_coverage_section(out: &mut String, report: &crate::HealthReport, root: &Path) {
    let Some(ref production) = report.runtime_coverage else {
        return;
    };
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    runtime_summary::write_runtime_coverage_summary(out, production);
    write_runtime_coverage_findings(out, production, root);
    write_runtime_coverage_hot_paths(out, production, root);
}

/// Write the runtime-coverage per-finding table.
fn write_runtime_coverage_findings(
    out: &mut String,
    production: &crate::RuntimeCoverageReport,
    root: &Path,
) {
    if production.findings.is_empty() {
        return;
    }
    out.push_str("| ID | Path | Function | Verdict | Invocations | Confidence |\n");
    out.push_str("|:---|:-----|:---------|:--------|------------:|:-----------|\n");
    for finding in &production.findings {
        let invocations = finding
            .invocations
            .map_or_else(|| "-".to_owned(), |hits| hits.to_string());
        let path = normalize_uri(&relative_path(&finding.path, root).display().to_string());
        let _ = writeln!(
            out,
            "| {} | {}:{} | {} | {} | {} | {} |",
            markdown_table_code_span(&finding.id),
            markdown_table_code_span(&path),
            finding.line,
            markdown_table_code_span(&finding.function),
            finding.verdict,
            invocations,
            finding.confidence,
        );
    }
    out.push('\n');
}

/// Write the runtime-coverage hot-paths table.
fn write_runtime_coverage_hot_paths(
    out: &mut String,
    production: &crate::RuntimeCoverageReport,
    root: &Path,
) {
    if production.hot_paths.is_empty() {
        return;
    }
    out.push_str("| ID | Hot path | Function | Invocations | Percentile |\n");
    out.push_str("|:---|:---------|:---------|------------:|-----------:|\n");
    for entry in &production.hot_paths {
        let path = normalize_uri(&relative_path(&entry.path, root).display().to_string());
        let _ = writeln!(
            out,
            "| {} | {}:{} | {} | {} | {} |",
            markdown_table_code_span(&entry.id),
            markdown_table_code_span(&path),
            entry.line,
            markdown_table_code_span(&entry.function),
            entry.invocations,
            entry.percentile,
        );
    }
    out.push('\n');
}

/// Write the trend comparison table to the output.
fn write_trend_section(out: &mut String, report: &crate::HealthReport) {
    let Some(ref trend) = report.health_trend else {
        return;
    };
    let sha_str = trend
        .compared_to
        .git_sha
        .as_deref()
        .map_or(String::new(), |sha| format!(" ({sha})"));
    let _ = writeln!(
        out,
        "## Trend (vs {}{})\n",
        trend
            .compared_to
            .timestamp
            .get(..10)
            .unwrap_or(&trend.compared_to.timestamp),
        sha_str,
    );
    if let Some(current) = report.health_score.as_ref()
        && trend.compared_to.score.is_some()
        && !trend.metrics.iter().any(|metric| metric.name == "score")
        && let Some(note) = crate::health_score_comparison_note(
            trend.compared_to.score_formula_version,
            Some(current.formula_version),
        )
    {
        let _ = writeln!(out, "*{note}*\n");
    }
    out.push_str("| Metric | Previous | Current | Delta | Direction |\n");
    out.push_str("|:-------|:---------|:--------|:------|:----------|\n");
    for m in &trend.metrics {
        write_trend_metric_row(out, m);
    }
    let md_sha = trend
        .compared_to
        .git_sha
        .as_deref()
        .map_or(String::new(), |sha| format!(" ({sha})"));
    let _ = writeln!(
        out,
        "\n*vs {}{} · {} {} available*\n",
        trend
            .compared_to
            .timestamp
            .get(..10)
            .unwrap_or(&trend.compared_to.timestamp),
        md_sha,
        trend.snapshots_loaded,
        if trend.snapshots_loaded == 1 {
            "snapshot"
        } else {
            "snapshots"
        },
    );
}

/// Write one trend metric row with unit-aware value and delta formatting.
fn write_trend_metric_row(out: &mut String, m: &crate::TrendMetric) {
    let fmt_val = |v: f64| -> String {
        if m.unit == "%" {
            format!("{v:.1}%")
        } else if (v - v.round()).abs() < 0.05 {
            format!("{v:.0}")
        } else {
            format!("{v:.1}")
        }
    };
    let prev = fmt_val(m.previous);
    let cur = fmt_val(m.current);
    let delta = if m.unit == "%" {
        format!("{:+.1}%", m.delta)
    } else if (m.delta - m.delta.round()).abs() < 0.05 {
        format!("{:+.0}", m.delta)
    } else {
        format!("{:+.1}", m.delta)
    };
    let _ = writeln!(
        out,
        "| {} | {} | {} | {} | {} {} |",
        m.label,
        prev,
        cur,
        delta,
        m.direction.arrow(),
        m.direction.label(),
    );
}

/// Write the vital signs summary table to the output.
fn write_vital_signs_section(out: &mut String, report: &crate::HealthReport) {
    let Some(ref vs) = report.vital_signs else {
        return;
    };
    out.push_str("## Vital Signs\n\n");
    out.push_str("| Metric | Value |\n");
    out.push_str("|:-------|------:|\n");
    if vs.total_loc > 0 {
        let _ = writeln!(out, "| Total LOC | {} |", vs.total_loc);
    }
    let _ = writeln!(out, "| Avg Cyclomatic | {:.1} |", vs.avg_cyclomatic);
    let _ = writeln!(out, "| P90 Cyclomatic | {} |", vs.p90_cyclomatic);
    if let Some(population) = &vs.cyclomatic_population {
        let _ = writeln!(
            out,
            "| Cyclomatic units | Functions: {}, module scopes: {}, templates: {} |",
            population.functions.count, population.modules.count, population.templates.count
        );
        if let Some(max) = population.modules.max {
            let _ = writeln!(
                out,
                "| Module-scope max cyclomatic (aggregate only) | {max} |"
            );
        }
    }
    if let Some(v) = vs.dead_file_pct {
        let _ = writeln!(out, "| Dead Files | {v:.1}% |");
    }
    if let Some(v) = vs.dead_export_pct {
        let _ = writeln!(out, "| Dead Exports | {v:.1}% |");
    }
    if let Some(v) = vs.maintainability_avg {
        let _ = writeln!(out, "| Maintainability (avg) | {v:.1} |");
    }
    if let Some(v) = vs.hotspot_count {
        let label = report.hotspot_summary.as_ref().map_or_else(
            || "Hotspots".to_string(),
            |summary| format!("Hotspots (since {})", summary.since),
        );
        let _ = writeln!(out, "| {label} | {v} |");
    }
    if let Some(v) = vs.circular_dep_count {
        let _ = writeln!(out, "| Circular Deps | {v} |");
    }
    if let Some(v) = vs.unused_dep_count {
        let _ = writeln!(out, "| Unused Deps | {v} |");
    }
    out.push('\n');
}

/// Write the complexity findings table to the output.
fn write_findings_section(out: &mut String, report: &crate::HealthReport, root: &Path) {
    if report.findings.is_empty() {
        return;
    }

    let has_synthetic = report.findings.iter().any(|finding| {
        fallow_types::extract::is_synthetic_template_unit(&finding.name)
            || finding.name == "<component>"
            || finding.exceeded.is_file_lines()
    });
    let rows = crate::function_rows(&report.findings);
    write_findings_heading(out, report, rows.len(), has_synthetic);
    write_findings_table_header(out, has_synthetic);

    for row in &rows {
        write_findings_row(out, row, root);
    }

    let s = &report.summary;
    out.push_str("\n**!** marks the dimension that breached.\n");
    let _ = write!(
        out,
        "\n**{files}** files, **{funcs}** functions analyzed \
         (thresholds: cyclomatic > {cyc}, cognitive > {cog}, CRAP >= {crap:.1}{file_lines})\n",
        files = s.files_analyzed,
        funcs = s.functions_analyzed,
        cyc = s.max_cyclomatic_threshold,
        cog = s.max_cognitive_threshold,
        crap = s.max_crap_threshold,
        file_lines = s
            .max_file_lines_threshold
            .map_or_default(|max| format!(", file lines > {max}")),
    );
}

/// Write the heading line for the complexity findings section.
fn write_findings_heading(
    out: &mut String,
    report: &crate::HealthReport,
    shown: usize,
    has_synthetic: bool,
) {
    let count = report.summary.functions_above_threshold;
    let subject = if has_synthetic {
        "high complexity finding"
    } else {
        "high complexity function"
    };
    if shown < count {
        let _ = write!(
            out,
            "## Fallow: {count} {subject}{} ({shown} shown)\n\n",
            plural(count),
        );
    } else {
        let _ = write!(out, "## Fallow: {count} {subject}{}\n\n", plural(count));
    }
}

/// Write the table header row for the complexity findings section.
fn write_findings_table_header(out: &mut String, has_synthetic: bool) {
    let name_header = if has_synthetic { "Entry" } else { "Function" };
    let _ = writeln!(
        out,
        "| File | {name_header} | Severity | Cyclomatic | Cognitive | CRAP | Lines |"
    );
    out.push_str("|:-----|:---------|:---------|:-----------|:----------|:-----|:------|\n");
}

/// Write one complexity finding row, including threshold-breach markers.
fn write_findings_row(out: &mut String, finding: &crate::HealthFinding, root: &Path) {
    let file_str = normalize_uri(&relative_path(&finding.path, root).display().to_string());
    let location = format!("{file_str}:{}", finding.line);
    // Markers come from `exceeded`, the engine's own discriminant, rather than
    // a second re-comparison that could drift from it (issue #2163).
    let cyc_marker = if finding.exceeded.includes_cyclomatic() {
        " **!**"
    } else {
        ""
    };
    let cog_marker = if finding.exceeded.includes_cognitive() {
        " **!**"
    } else {
        ""
    };
    let severity_label = match finding.severity {
        crate::FindingSeverity::Critical => "critical",
        crate::FindingSeverity::High => "high",
        crate::FindingSeverity::Moderate => "moderate",
    };
    let crap_cell = match finding.crap {
        Some(crap) => {
            let marker = if finding.exceeded.includes_crap() {
                " **!**"
            } else {
                ""
            };
            format!("{crap:.1}{marker}")
        }
        None => "-".to_string(),
    };
    if let Some(max_file_lines) = finding.max_file_lines {
        // A file-length finding has no complexity values of its own.
        let _ = writeln!(
            out,
            "| {} | {} | {severity_label} | - | - | - | {lines} **!** (threshold: {max_file_lines}) |",
            markdown_table_code_span(&location),
            markdown_table_code_span(display_complexity_entry_name(&finding.name).as_ref()),
            lines = finding.line_count,
        );
        return;
    }
    let _ = writeln!(
        out,
        "| {} | {} | {severity_label} | {cyc}{cyc_marker} | {cog}{cog_marker} | {crap_cell} | {lines} |",
        markdown_table_code_span(&location),
        markdown_table_code_span(display_complexity_entry_name(&finding.name).as_ref()),
        cyc = finding.cyclomatic,
        cog = finding.cognitive,
        lines = finding.line_count,
    );
}

/// Write the file health scores table to the output.
fn write_file_scores_section(out: &mut String, report: &crate::HealthReport, root: &Path) {
    if report.file_scores.is_empty() {
        return;
    }

    let rel = |p: &Path| normalize_uri(&relative_path(p, root).display().to_string());

    out.push('\n');
    let count = report.file_scores.len();
    let _ = writeln!(
        out,
        "### File Health Scores ({count} file{})\n",
        plural(count),
    );
    out.push_str("| File | Maintainability | Fan-in | Fan-out | Dead Code | Density | Risk |\n");
    out.push_str("|:-----|:---------------|:-------|:--------|:----------|:--------|:-----|\n");

    for score in &report.file_scores {
        let file_str = rel(&score.path);
        let signal = crate::file_score_crap_signal(score, report.summary.max_crap_threshold);
        let suppression = if score.crap_suppressed > 0 {
            " (complexity suppression)"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "| {} | {mi:.1} | {fi} | {fan_out} | {dead:.0}% | {density:.2} | {crap:.1}{suppression} |",
            markdown_table_code_span(&file_str),
            mi = score.maintainability_index,
            fi = score.fan_in,
            fan_out = score.fan_out,
            dead = score.dead_code_ratio * 100.0,
            density = score.complexity_density,
            crap = signal.maximum,
        );
    }

    if let Some(avg) = report.summary.average_maintainability {
        let _ = write!(out, "\n**Average maintainability index:** {avg:.1}/100\n");
    }
}

fn write_coverage_gaps_section(out: &mut String, report: &crate::HealthReport, root: &Path) {
    let Some(ref gaps) = report.coverage_gaps else {
        return;
    };

    out.push('\n');
    let _ = writeln!(out, "### Coverage Gaps\n");
    let _ = writeln!(
        out,
        "*{} untested files · {} untested exports · {:.1}% file coverage*\n",
        gaps.summary.untested_files, gaps.summary.untested_exports, gaps.summary.file_coverage_pct,
    );

    if gaps.files.is_empty() && gaps.exports.is_empty() {
        out.push_str("_No coverage gaps found in scope._\n");
        return;
    }

    if !gaps.files.is_empty() {
        out.push_str("#### Files\n");
        for item in &gaps.files {
            let file_str =
                normalize_uri(&relative_path(&item.file.path, root).display().to_string());
            let _ = writeln!(
                out,
                "- {} ({count} value export{})",
                markdown_code_span(&file_str),
                if item.file.value_export_count == 1 {
                    ""
                } else {
                    "s"
                },
                count = item.file.value_export_count,
            );
        }
        out.push('\n');
    }

    if !gaps.exports.is_empty() {
        out.push_str("#### Exports\n");
        for item in &gaps.exports {
            let file_str =
                normalize_uri(&relative_path(&item.export.path, root).display().to_string());
            let _ = writeln!(
                out,
                "- {}:{} {}",
                markdown_code_span(&file_str),
                item.export.line,
                markdown_code_span(&item.export.export_name)
            );
        }
    }
}

/// Write the hotspots table to the output.
/// Render the four ownership table cells (bus, top contributor, declared
/// owner, notes) for the markdown hotspots table. Cells fall back to an
/// en-dash (U+2013) when ownership data is missing for an entry.
fn ownership_md_cells(
    ownership: Option<&crate::OwnershipMetrics>,
) -> (String, String, String, String) {
    let Some(o) = ownership else {
        let dash = "\u{2013}".to_string();
        return (dash.clone(), dash.clone(), dash.clone(), dash);
    };
    let bus = o.bus_factor.to_string();
    let top = format!(
        "{} ({:.0}%)",
        markdown_table_code_span(&o.top_contributor.identifier),
        o.top_contributor.share * 100.0,
    );
    let owner = o
        .declared_owner
        .as_deref()
        .map_or_else(|| "\u{2013}".to_string(), crate::markdown_table_text);
    let mut notes: Vec<&str> = Vec::new();
    if o.unowned == Some(true) {
        notes.push("**unowned**");
    }
    if o.ownership_state == crate::OwnershipState::DeclaredInactive {
        notes.push("declared owner inactive");
    }
    if o.drift {
        notes.push("drift");
    }
    let notes_str = if notes.is_empty() {
        "\u{2013}".to_string()
    } else {
        notes.join(", ")
    };
    (bus, top, owner, notes_str)
}

fn write_hotspots_section(out: &mut String, report: &crate::HealthReport, root: &Path) {
    if report.hotspots.is_empty() {
        return;
    }

    out.push('\n');
    let count = report.hotspots.len();
    let header = report.hotspot_summary.as_ref().map_or_else(
        || format!("### Hotspots ({count} file{})\n", plural(count)),
        |summary| {
            format!(
                "### Hotspots ({count} file{}, since {})\n",
                plural(count),
                crate::display_text(&summary.since),
            )
        },
    );
    let _ = writeln!(out, "{header}");
    let any_ownership = report.hotspots.iter().any(|e| e.ownership.is_some());
    write_hotspots_table_header(out, any_ownership);

    for entry in &report.hotspots {
        write_hotspots_row(out, entry, any_ownership, root);
    }

    if let Some(ref summary) = report.hotspot_summary
        && summary.files_excluded > 0
    {
        let _ = write!(
            out,
            "\n*{} file{} excluded (< {} commits)*\n",
            summary.files_excluded,
            plural(summary.files_excluded),
            summary.min_commits,
        );
    }
}

/// Write the hidden change-coupling pairs. Silent when the section is absent
/// or lists no pair.
/// Write the hotspots table header, widening with ownership columns when present.
fn write_hotspots_table_header(out: &mut String, any_ownership: bool) {
    if any_ownership {
        out.push_str(
            "| File | Score | Commits | Churn | Density | Fan-in | Trend | Bus | Top | Owner | Notes |\n"
        );
        out.push_str(
            "|:-----|:------|:--------|:------|:--------|:-------|:------|:----|:----|:------|:------|\n"
        );
    } else {
        out.push_str("| File | Score | Commits | Churn | Density | Fan-in | Trend |\n");
        out.push_str("|:-----|:------|:--------|:------|:--------|:-------|:------|\n");
    }
}

/// Write one hotspot row, including ownership cells when the table is widened.
fn write_hotspots_row(
    out: &mut String,
    entry: &crate::HotspotFinding,
    any_ownership: bool,
    root: &Path,
) {
    let file_str = normalize_uri(&relative_path(&entry.path, root).display().to_string());
    let file_span = markdown_table_code_span(&file_str);
    if any_ownership {
        let (bus, top, owner, notes) = ownership_md_cells(entry.ownership.as_ref());
        let _ = writeln!(
            out,
            "| {file_span} | {score:.1} | {commits} | {churn} | {density:.2} | {fi} | {trend} | {bus} | {top} | {owner} | {notes} |",
            score = entry.score,
            commits = entry.commits,
            churn = entry.lines_added + entry.lines_deleted,
            density = entry.complexity_density,
            fi = entry.fan_in,
            trend = entry.trend,
        );
    } else {
        let _ = writeln!(
            out,
            "| {file_span} | {score:.1} | {commits} | {churn} | {density:.2} | {fi} | {trend} |",
            score = entry.score,
            commits = entry.commits,
            churn = entry.lines_added + entry.lines_deleted,
            density = entry.complexity_density,
            fi = entry.fan_in,
            trend = entry.trend,
        );
    }
}

/// Write the refactoring targets table to the output.
fn write_targets_section(out: &mut String, report: &crate::HealthReport, root: &Path) {
    if report.targets.is_empty() {
        return;
    }
    let _ = write!(
        out,
        "\n### Refactoring Targets ({})\n\n",
        report.targets.len()
    );
    out.push_str("| Efficiency | Category | Effort / Confidence | File | Recommendation |\n");
    out.push_str("|:-----------|:---------|:--------------------|:-----|:---------------|\n");
    for target in &report.targets {
        let file_str = normalize_uri(&relative_path(&target.path, root).display().to_string());
        let category = target.category.label();
        let effort = target.effort.label();
        let confidence = target.confidence.label();
        let _ = writeln!(
            out,
            "| {:.1} | {category} | {effort} / {confidence} | {} | {} |",
            target.efficiency,
            markdown_table_code_span(&file_str),
            markdown_table_prose(&target.recommendation),
        );
    }
}

/// Write the metric legend collapsible section to the output.
fn write_metric_legend(out: &mut String, report: &crate::HealthReport) {
    let has_scores = !report.file_scores.is_empty();
    let has_coverage = report.coverage_gaps.is_some();
    let has_hotspots = !report.hotspots.is_empty();
    let has_targets = !report.targets.is_empty();
    if !has_scores && !has_coverage && !has_hotspots && !has_targets {
        return;
    }
    out.push_str("\n---\n\n<details><summary>Metric definitions</summary>\n\n");
    if has_scores {
        out.push_str("- **MI**: Maintainability Index (0\u{2013}100, higher is better)\n");
        out.push_str("- **Order**: risk-aware triage order using the larger of low-MI concern and CRAP risk\n");
        out.push_str("- **Fan-in**: files that import this file (blast radius)\n");
        out.push_str("- **Fan-out**: files this file imports (coupling)\n");
        out.push_str("- **Dead Code**: % of value exports with zero references\n");
        out.push_str("- **Density**: cyclomatic complexity / lines of code\n");
        out.push_str(
            "- **Risk**: max CRAP score for the file; low <15, moderate 15-30, high >=30\n",
        );
    }
    if has_coverage {
        out.push_str(
            "- **File coverage**: runtime files also reachable from a discovered test root\n",
        );
        out.push_str("- **Untested export**: export with no reference chain from any test-reachable module\n");
    }
    if has_hotspots {
        out.push_str("- **Score**: churn \u{00d7} complexity (0\u{2013}100, higher = riskier)\n");
        out.push_str("- **Commits**: commits in the analysis window\n");
        out.push_str("- **Churn**: total lines added + deleted\n");
        out.push_str("- **Trend**: accelerating / stable / cooling\n");
    }
    if has_targets {
        out.push_str(
            "- **Efficiency**: priority / effort (higher = better quick-win value, default sort)\n",
        );
        out.push_str("- **Category**: recommendation type (churn+complexity, high impact, dead code, complexity, coupling, circular dep)\n");
        out.push_str("- **Effort**: estimated effort (low / medium / high) based on file size, function count, and fan-in\n");
        out.push_str("- **Confidence**: recommendation reliability (high = deterministic analysis, medium = heuristic, low = git-dependent)\n");
    }
    out.push_str(
        "\n[Full metric reference](https://fallow.tools/docs/explanations/health/)\n\n</details>\n",
    );
}
