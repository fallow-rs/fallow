//! GitHub job summary renderer for the combined (`fallow`) report envelope.

use rustc_hash::FxHashSet;

use super::*;

const PROD_FAILING_VERDICTS: &[&str] = &["safe_to_delete", "review_required", "low_traffic"];

/// The heading of the combined summary: the same title as the sticky comment.
const COMBINED_TITLE: &str = "## Fallow combined report\n\n";

struct CombinedCounts {
    check: usize,
    duplication: usize,
    /// Invalid suppression markers and stale suppressions of the duplication
    /// section.
    duplication_comments: usize,
    /// Distinct complexity units (functions or files) above threshold after
    /// the baseline, when known.
    complex_units: usize,
    /// Exact complexity finding count when every unit above threshold is
    /// listed in `health.findings`. Zero when findings are truncated or
    /// unlisted, where `unlisted_complex_units` holds the known unit count.
    complex_findings: usize,
    /// Known units above threshold when the finding list is truncated or
    /// unlisted (`--top` or `--score`), so the status line reports functions
    /// above threshold rather than an invented finding count.
    unlisted_complex_units: usize,
    /// Distinct listed function units (excluding `exceeded == "file_lines"`).
    listed_functions: usize,
    /// Distinct listed file-length units (`exceeded == "file_lines"`).
    listed_files: usize,
    /// Non-complexity health findings owned by the health section: invalid
    /// threshold overrides, styling findings, health-only prop-drilling
    /// chains, and static coverage gaps.
    other_health: usize,
    prod_failing: usize,
    prod_advisory: usize,
    hot_paths: usize,
}

impl CombinedCounts {
    fn health(&self) -> usize {
        self.complex_findings + self.other_health + self.prod_failing
    }

    fn has_complexity(&self) -> bool {
        self.complex_findings > 0 || self.unlisted_complex_units > 0
    }

    fn total(&self) -> usize {
        self.check
            + self.duplication
            + self.duplication_comments
            + self.health()
            + self.unlisted_complex_units
    }
}

fn prop_drilling_key(chain: &Value) -> String {
    let prop = s(chain, "prop");
    let hops: Vec<String> = arr(chain, "hops")
        .map(|hop| {
            format!(
                "{}:{}:{}",
                s(hop, "file"),
                u(hop, "line"),
                s(hop, "component")
            )
        })
        .collect();
    if !hops.is_empty() {
        return format!("chain:{prop}:{}", hops.join("->"));
    }
    let id = s(chain, "finding_id");
    if !id.is_empty() {
        return format!("id:{id}");
    }
    format!("chain:{prop}")
}

fn health_only_prop_drilling_count(env: &Value, health: &Value) -> usize {
    let check_keys: FxHashSet<String> = env
        .get("check")
        .map(|check| {
            arr(check, "prop_drilling_chains")
                .map(prop_drilling_key)
                .collect()
        })
        .unwrap_or_default();
    if check_keys.is_empty() {
        return arr(health, "prop_drilling_chains").count();
    }
    arr(health, "prop_drilling_chains")
        .filter(|chain| !check_keys.contains(&prop_drilling_key(chain)))
        .count()
}

fn other_health_categories(env: &Value, health: &Value) -> [(&'static str, usize); 5] {
    let coverage_gaps = health.get("coverage_gaps").cloned().unwrap_or(Value::Null);
    [
        (
            "Invalid threshold overrides",
            arr(health, "threshold_findings").count(),
        ),
        ("Styling findings", arr(health, "styling_findings").count()),
        (
            "Prop drilling",
            health_only_prop_drilling_count(env, health),
        ),
        ("Untested files", arr(&coverage_gaps, "files").count()),
        ("Untested exports", arr(&coverage_gaps, "exports").count()),
    ]
}

fn duplication_comment_categories(env: &Value) -> [(&'static str, usize); 2] {
    let count = |key| {
        env.get("duplication")
            .map_or(0, |duplication| arr(duplication, key).count())
    };
    [
        (
            "Invalid suppression markers",
            count("range_marker_problems"),
        ),
        ("Stale suppressions", count("stale_suppressions")),
    ]
}

fn complexity_unit_key(row: &Value) -> (&str, u64, u64, &str) {
    (
        s(row, "path"),
        u(row, "line"),
        u(row, "col"),
        s(row, "name"),
    )
}

fn combined_counts(env: &Value) -> CombinedCounts {
    let check = env
        .get("check")
        .map_or(0, |check| u(check, "total_findings") as usize);
    // Visible groups plus what a presentation cap withheld, NOT
    // `stats.clone_groups`. The two differ for two unrelated reasons and only
    // one of them belongs here: a filtered combined run leaves `stats`
    // describing the unfiltered corpus while `clone_groups[]` holds the
    // actionable set, and counting `stats` there reports findings a reader
    // cannot inspect (issue #1250); a presentation cap such as `--top`
    // truncates the array while `stats` stays right. `clone_groups_omitted`
    // counts only the second, and no combined envelope carries it today
    // because the bare command takes no `--top`.
    let duplication = env.get("duplication").map_or(0, |duplication| {
        arr(duplication, "clone_groups")
            .count()
            .saturating_add(u(duplication, "clone_groups_omitted") as usize)
    });
    let duplication_comments = duplication_comment_categories(env)
        .into_iter()
        .map(|(_, count)| count)
        .sum();
    let health = env.get("health").cloned().unwrap_or(Value::Null);
    let summary = health.get("summary").cloned().unwrap_or(Value::Null);
    let listed_rows: Vec<&Value> = arr(&health, "findings").collect();
    let listed_complexity = listed_rows.len();
    let mut function_units = FxHashSet::default();
    let mut file_units = FxHashSet::default();
    for row in &listed_rows {
        let key = complexity_unit_key(row);
        if s(row, "exceeded") == "file_lines" {
            file_units.insert(key);
        } else {
            function_units.insert(key);
        }
    }
    let listed_functions = function_units.len();
    let listed_files = file_units.len();
    let listed_units = listed_functions + listed_files;

    let above = u(&summary, "functions_above_threshold");
    let listing = complexity_listing(&health, &summary, listed_complexity, above);
    // After the baseline when one is loaded: the functions it accepts are
    // not findings of this run. A legacy baselined envelope without
    // `remaining_findings` whose listed findings are empty is clean when
    // `ComplexityListing` confirms the section was listed.
    let known_units = if let Some((remaining, _)) = baselined_complexity(&summary) {
        remaining as usize
    } else if listed_complexity == 0 && !listing.count_unlisted() {
        0
    } else {
        above as usize
    };
    let (complex_units, complex_findings, unlisted_complex_units) = if listed_units >= known_units {
        (listed_units.max(known_units), listed_complexity, 0)
    } else {
        (known_units, 0, known_units)
    };

    let other_health = other_health_categories(env, &health)
        .into_iter()
        .map(|(_, count)| count)
        .sum();
    let runtime = health
        .get("runtime_coverage")
        .cloned()
        .unwrap_or(Value::Null);
    let prod_failing = arr(&runtime, "findings")
        .filter(|finding| PROD_FAILING_VERDICTS.contains(&s(finding, "verdict")))
        .count();
    let prod_advisory = arr(&runtime, "findings")
        .filter(|finding| !PROD_FAILING_VERDICTS.contains(&s(finding, "verdict")))
        .count();
    let hot_paths = arr(&runtime, "hot_paths").count();
    CombinedCounts {
        check,
        duplication,
        duplication_comments,
        complex_units,
        complex_findings,
        unlisted_complex_units,
        listed_functions,
        listed_files,
        other_health,
        prod_failing,
        prod_advisory,
        hot_paths,
    }
}

fn hot_path_label(env: &Value, n: usize) -> String {
    let touched = env
        .get("health")
        .and_then(|health| health.get("runtime_coverage"))
        .is_some_and(|runtime| s(runtime, "verdict") == "hot-path-touched");
    let plural = if n == 1 { "" } else { "s" };
    if touched {
        format!("hot path{plural} touched")
    } else {
        format!("hot path{plural}")
    }
}

fn combined_zero_case(env: &Value, counts: &CombinedCounts) -> String {
    let vitals = env
        .get("health")
        .and_then(|health| health.get("vital_signs"))
        .cloned()
        .unwrap_or(Value::Null);
    let gate_failed = crate::report::gate_outcome_text::verdict_gate_failed(env);
    let banner = if gate_failed {
        "> [!CAUTION]\n> **Quality gate failed**\n\n"
    } else {
        "> [!NOTE]\n> **Quality gate passed**\n\n"
    };
    let mut out = format!("{COMBINED_TITLE}{banner}");
    if gate_failed && env.pointer("/_meta/scope").is_some() {
        out.push_str("No findings in the current scope.");
    } else if counts.prod_advisory > 0 || counts.hot_paths > 0 {
        out.push_str("No code findings, no duplication, no blocking health findings");
        if counts.prod_advisory > 0 {
            let _ = write!(
                out,
                ", {} runtime coverage advisory finding{}",
                counts.prod_advisory,
                if counts.prod_advisory == 1 { "" } else { "s" },
            );
        }
        if counts.hot_paths > 0 {
            let _ = write!(
                out,
                ", {} {}",
                counts.hot_paths,
                hot_path_label(env, counts.hot_paths),
            );
        }
        out.push('.');
    } else {
        out.push_str("No code findings, no duplication, ");
        // A health baseline that accepts functions gets them as context, so
        // the line does not read as a project with no complex functions.
        let accepted = env
            .get("health")
            .and_then(|health| health.get("summary"))
            .and_then(baselined_complexity)
            .map_or(0, |(_, accepted)| accepted);
        if accepted > 0 {
            let _ = write!(
                out,
                "no new complex functions ({accepted} in the baseline)."
            );
        } else {
            out.push_str("no complex functions.");
        }
    }
    if let Some(maintainability) = opt_f(&vitals, "maintainability_avg") {
        let _ = write!(
            out,
            "\n\n| Metric | Value |\n|:-------|------:|\n| [Maintainability]({HEALTH_DOCS}#maintainability-index-mi) | **{}** / 100 |\n",
            pct(maintainability),
        );
    }
    out
}

/// `4 code findings, 1 clone group, 1 health finding.`: one clause per area
/// that has a finding, in the order of the sections below.
fn combined_status_line(env: &Value, counts: &CombinedCounts) -> String {
    let noun = |count: usize, singular: &str, plural: &str| {
        format!("{count} {}", if count == 1 { singular } else { plural })
    };
    let mut parts = Vec::new();
    if counts.check > 0 {
        parts.push(noun(counts.check, "code finding", "code findings"));
    }
    if counts.duplication > 0 {
        parts.push(noun(counts.duplication, "clone group", "clone groups"));
    }
    if counts.duplication_comments > 0 {
        parts.push(noun(
            counts.duplication_comments,
            "duplication comment finding",
            "duplication comment findings",
        ));
    }
    if counts.unlisted_complex_units > 0 {
        parts.push(noun(
            counts.unlisted_complex_units,
            "function above threshold",
            "functions above threshold",
        ));
    }
    let health = counts.health();
    if health > 0 {
        parts.push(noun(health, "health finding", "health findings"));
    }
    if counts.prod_advisory > 0 {
        parts.push(noun(
            counts.prod_advisory,
            "coverage advisory finding",
            "coverage advisory findings",
        ));
    }
    if counts.hot_paths > 0 {
        parts.push(format!(
            "{} {}",
            counts.hot_paths,
            hot_path_label(env, counts.hot_paths)
        ));
    }
    format!("{}.\n\n", parts.join(", "))
}

fn combined_check_breakdown(env: &Value, counts: &CombinedCounts) -> String {
    if counts.check == 0 {
        return String::new();
    }
    let check = env.get("check").cloned().unwrap_or(Value::Null);
    format!(
        "<details>\n<summary><strong><a href=\"{DEAD_CODE_DOCS}\">Code findings</a> ({})</strong></summary>\n\n| Category | Count |\n|:---------|------:|\n{}\n\n</details>\n\n",
        counts.check,
        dead_code_category_table(&check),
    )
}

fn file_link(links: &LinkContext, path: &str, start: &str, end: &str) -> String {
    let safe_path =
        super::github_summary_audit_rows::display_summary_path_with_prefix(path, &links.prefix);
    let display = markdown_table_code_span(&format!("{safe_path}:{start}-{end}"));
    if links.repo.is_empty()
        || links.sha.is_empty()
        || safe_path.is_empty()
        || path_escapes_repo_root(&safe_path)
    {
        display
    } else {
        format!(
            "[{display}](https://github.com/{}/blob/{}/{}#L{start}-L{end})",
            links.repo,
            links.sha,
            encode_link_path(&safe_path),
        )
    }
}

/// Return `true` when normalizing `..` segments in `path` would climb above the
/// repository root and strip the commit SHA from a GitHub blob URL.
fn path_escapes_repo_root(path: &str) -> bool {
    let mut depth = 0usize;
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if depth == 0 {
                    return true;
                }
                depth -= 1;
            }
            _ => depth += 1,
        }
    }
    false
}

/// Percent-encode the characters that would break a Markdown link destination
/// or the surrounding table cell.
fn encode_link_path(path: &str) -> String {
    path.replace('%', "%25")
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('<', "%3C")
        .replace('>', "%3E")
        .replace('|', "%7C")
}

fn combined_duplication_breakdown(
    env: &Value,
    counts: &CombinedCounts,
    links: &LinkContext,
) -> String {
    if counts.duplication == 0 {
        return String::new();
    }
    let duplication = env.get("duplication").cloned().unwrap_or(Value::Null);
    let stats = duplication.get("stats").cloned().unwrap_or(Value::Null);
    let groups = sorted_clone_groups(&duplication);
    let files_with_clones = u(&stats, "files_with_clones") as usize;
    let rows = groups
        .iter()
        .take(5)
        .map(|group| {
            let locations = arr(group, "instances")
                .map(|instance| {
                    file_link(
                        links,
                        s(instance, "file"),
                        &num(instance, "start_line"),
                        &num(instance, "end_line"),
                    )
                })
                .collect::<Vec<_>>()
                .join("<br>");
            format!(
                "| {locations} | {} | {} |",
                num(group, "line_count"),
                num(group, "token_count"),
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let tail = if counts.duplication > 5 {
        format!("\n\nThe table shows 5 of {} groups.", counts.duplication)
    } else {
        String::new()
    };
    format!(
        "<details>\n<summary><strong><a href=\"{DUPLICATION_DOCS}\">Duplication</a> ({} in {}, {} lines, {}%)</strong></summary>\n\n| Locations | Lines | Tokens |\n|:----------|------:|-------:|\n{rows}{tail}\n\n</details>\n\n",
        plural_n(counts.duplication, "group"),
        plural_n(files_with_clones, "file"),
        num(&stats, "duplicated_lines"),
        pct(f_or_zero(&stats, "duplication_percentage")),
    )
}

fn combined_duplication_comments_breakdown(env: &Value, counts: &CombinedCounts) -> String {
    if counts.duplication_comments == 0 {
        return String::new();
    }
    format!(
        "<details>\n<summary><strong><a href=\"{SUPPRESSION_DOCS}\">Duplication comments</a> ({})</strong></summary>\n\n{}\n\n</details>\n\n",
        counts.duplication_comments,
        category_table(&duplication_comment_categories(env)),
    )
}

/// The categories that have a finding, with their counts.
fn category_table(categories: &[(&str, usize)]) -> String {
    let rows = categories
        .iter()
        .filter(|&&(_, count)| count > 0)
        .map(|(label, count)| format!("| {label} | {count} |"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("| Category | Count |\n|:---------|------:|\n{rows}")
}

fn complexity_breakdown_label(summary: &Value, counts: &CombinedCounts) -> String {
    let accepted = baselined_complexity(summary)
        .filter(|&(_, accepted)| accepted > 0)
        .map(|(_, accepted)| accepted);
    let baseline_suffix = accepted
        .map(|count| format!(", {count} in the baseline"))
        .unwrap_or_default();
    let new_prefix = if accepted.is_some() { "new " } else { "" };

    if counts.unlisted_complex_units == 0 && counts.listed_files > 0 {
        if counts.listed_functions == 0 {
            let file_word = if counts.listed_files == 1 {
                "file"
            } else {
                "files"
            };
            return format!(
                "{} {new_prefix}{file_word} above threshold{baseline_suffix}",
                counts.listed_files,
            );
        }
        return format!(
            "{} {new_prefix}findings ({}, {} above threshold){baseline_suffix}",
            counts.complex_findings,
            plural_n(counts.listed_functions, "function"),
            plural_n(counts.listed_files, "file"),
        );
    }

    if counts.complex_units == 0 {
        return plural_n(counts.complex_findings, "finding");
    }
    let fn_word = if counts.complex_units == 1 {
        "function"
    } else {
        "functions"
    };
    if counts.complex_findings > counts.complex_units {
        return format!(
            "{} {new_prefix}findings across {} {fn_word} above threshold{baseline_suffix}",
            counts.complex_findings, counts.complex_units,
        );
    }
    format!(
        "{} {new_prefix}{fn_word} above threshold{baseline_suffix}",
        counts.complex_units,
    )
}

/// Sort the complex functions by the priority tuple in ascending order,
/// then reverse the list. This reverses the order of equal entries.
fn ranked_health_findings(health: &Value) -> Vec<Value> {
    let mut findings = fallow_output::json_function_rows(arr(health, "findings"));
    findings.sort_by_key(|it| {
        (
            exceeded_priority(it),
            severity_priority(it),
            it.get("crap").is_some_and(|crap| !crap.is_null()),
            u(it, "cyclomatic"),
            u(it, "cognitive"),
            u(it, "line_count"),
        )
    });
    findings.reverse();
    findings
}

fn combined_complexity_breakdown(env: &Value, counts: &CombinedCounts) -> String {
    if !counts.has_complexity() {
        return String::new();
    }
    let health = env.get("health").cloned().unwrap_or(Value::Null);
    let summary = health.get("summary").cloned().unwrap_or(Value::Null);
    let findings = ranked_health_findings(&health);
    let show_crap = summary
        .get("max_crap_threshold")
        .is_some_and(|threshold| !threshold.is_null())
        || findings
            .iter()
            .any(|finding| finding.get("crap").is_some_and(|crap| !crap.is_null()));
    let cyc_t = threshold_or(&summary, "max_cyclomatic_threshold", "default");
    let cog_t = threshold_or(&summary, "max_cognitive_threshold", "default");
    let crap_t = threshold_or(&summary, "max_crap_threshold", "default");
    let crap_header = if show_crap {
        format!(" | [CRAP]({HEALTH_DOCS}#crap-score)")
    } else {
        String::new()
    };
    let crap_separator = if show_crap { "|-----:" } else { "" };
    let table = if findings.is_empty() {
        String::new()
    } else {
        let rows = findings
            .iter()
            .take(5)
            .map(|it| {
                let crap_column = if show_crap {
                    format!(" | {}", crap_cell(it))
                } else {
                    String::new()
                };
                format!(
                    "| {} | {} | {} | {} | {}{crap_column} | {} |",
                    markdown_table_code_span(&format!(
                        "{}:{}",
                        display_summary_path(s(it, "path")),
                        num(it, "line")
                    )),
                    code_cell(it, "name"),
                    markdown_table_text(str_or(it, "severity", "moderate")),
                    metric_cell(it, "cyclomatic", &["cyclomatic", "both", "all"]),
                    metric_cell(it, "cognitive", &["cognitive", "both", "all"]),
                    num(it, "line_count"),
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "| File | Function | Severity | [Cyclomatic]({HEALTH_DOCS}#cyclomatic-complexity) | [Cognitive]({HEALTH_DOCS}#cognitive-complexity){crap_header} | Lines |\n|:-----|:---------|:---------|----------:|---------:{crap_separator}|------:|\n{rows}\n\n"
        )
    };
    let crap_footer = if show_crap {
        format!(", CRAP >= {crap_t}")
    } else {
        String::new()
    };
    let file_lines_footer = summary
        .get("max_file_lines_threshold")
        .filter(|value| !value.is_null())
        .map(|value| format!(", file lines > {}", fmt_num(value)))
        .unwrap_or_default();
    let files = threshold_or(&summary, "files_analyzed", "unknown");
    let functions = threshold_or(&summary, "functions_analyzed", "unknown");
    let label = complexity_breakdown_label(&summary, counts);
    format!(
        "<details>\n<summary><strong><a href=\"{HEALTH_DOCS}#complexity-metrics\">Complexity</a> ({label})</strong></summary>\n\n{table}**{files}** {}, **{functions}** {} analyzed (thresholds: cyclomatic > {cyc_t}, cognitive > {cog_t}{crap_footer}{file_lines_footer})\n\n</details>\n\n",
        count_word(&files, "file", "files"),
        count_word(&functions, "function", "functions"),
    )
}

fn combined_other_health_breakdown(env: &Value, counts: &CombinedCounts) -> String {
    if counts.other_health == 0 {
        return String::new();
    }
    let health = env.get("health").cloned().unwrap_or(Value::Null);
    format!(
        "<details>\n<summary><strong><a href=\"{HEALTH_DOCS}\">Health categories</a> ({})</strong></summary>\n\n{}\n\n</details>\n\n",
        counts.other_health,
        category_table(&other_health_categories(env, &health)),
    )
}

fn combined_runtime_breakdown(env: &Value, counts: &CombinedCounts) -> String {
    let prod_total = counts.prod_failing + counts.prod_advisory;
    if prod_total == 0 && counts.hot_paths == 0 {
        return String::new();
    }
    let runtime = env
        .get("health")
        .and_then(|health| health.get("runtime_coverage"))
        .cloned()
        .unwrap_or(Value::Null);
    let hot_suffix = if counts.hot_paths > 0 {
        format!(
            ", {} {}",
            counts.hot_paths,
            hot_path_label(env, counts.hot_paths)
        )
    } else {
        String::new()
    };
    let mut out = format!(
        "<details>\n<summary><strong><a href=\"{HEALTH_DOCS}#runtime-coverage\">Runtime coverage</a> ({prod_total} finding{}{hot_suffix})</strong></summary>\n\n",
        if prod_total == 1 { "" } else { "s" },
    );
    if prod_total > 0 {
        out.push_str("| File | Function | Verdict | Invocations | Confidence |\n|:-----|:---------|:--------|------------:|:-----------|\n");
        out.push_str(
            &arr(&runtime, "findings")
                .take(5)
                .map(|it| {
                    let invocations = it
                        .get("invocations")
                        .filter(|value| !value.is_null())
                        .map_or_else(|| "-".to_owned(), fmt_num);
                    format!(
                        "| {} | {} | {} | {invocations} | {} |",
                        markdown_table_code_span(&format!(
                            "{}:{}",
                            display_summary_path(s(it, "path")),
                            num(it, "line")
                        )),
                        code_cell(it, "function"),
                        code_cell(it, "verdict"),
                        markdown_table_text(s(it, "confidence")),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
        if counts.hot_paths > 0 {
            out.push_str("\n\n");
        }
    }
    if counts.hot_paths > 0 {
        out.push_str("| File | Function | Invocations | Percentile |\n|:-----|:---------|------------:|-----------:|\n");
        out.push_str(
            &arr(&runtime, "hot_paths")
                .take(5)
                .map(|it| {
                    format!(
                        "| {} | {} | {} | {} |",
                        markdown_table_code_span(&format!(
                            "{}:{}",
                            display_summary_path(s(it, "path")),
                            num(it, "line")
                        )),
                        code_cell(it, "function"),
                        num(it, "invocations"),
                        num(it, "percentile"),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
        out.push_str("\n\n");
    }
    out.push_str("</details>\n\n");
    out
}

fn combined_vitals(env: &Value) -> String {
    let health = env.get("health").cloned().unwrap_or(Value::Null);
    let vitals = health.get("vital_signs").cloned().unwrap_or(Value::Null);
    let has_vitals = vitals.as_object().is_some_and(|vitals| !vitals.is_empty());
    if !has_vitals {
        return String::new();
    }
    let scores: Vec<f64> = arr(&health, "file_scores")
        .filter_map(|score| opt_f(score, "maintainability_index"))
        .collect();
    let scoped_maintainability = if scores.is_empty() {
        None
    } else {
        let avg = scores.iter().sum::<f64>() / scores.len() as f64;
        Some((avg * 10.0).round() / 10.0)
    };
    let mut out = format!(
        "#### [Codebase health]({HEALTH_DOCS})\n\n| Metric | Value |\n|:-------|------:|\n"
    );
    let maintainability = opt_f(&vitals, "maintainability_avg");
    if let Some(avg) = maintainability {
        let _ = writeln!(
            out,
            "| [Maintainability]({HEALTH_DOCS}#maintainability-index-mi) | **{}** / 100 |",
            pct(avg),
        );
    }
    if let Some(scoped) = scoped_maintainability {
        let rounded_avg = (maintainability.unwrap_or_default() * 10.0).round() / 10.0;
        if (scoped - rounded_avg).abs() > f64::EPSILON {
            let _ = writeln!(
                out,
                "| [Maintainability]({HEALTH_DOCS}#maintainability-index-mi) (changed files) | **{}** / 100 |",
                fmt_num(&serde_json::json!(scoped)),
            );
        }
    }
    if let Some(avg_cyclomatic) = opt_f(&vitals, "avg_cyclomatic") {
        let _ = writeln!(
            out,
            "| [Avg complexity]({HEALTH_DOCS}#cyclomatic-complexity) | {} |",
            pct(avg_cyclomatic),
        );
    }
    // The population row matters only when a module scope or a template adds
    // to the average; with functions alone it repeats the function count.
    if let Some(population) = vitals
        .get("cyclomatic_population")
        .filter(|value| value.is_object())
        .filter(|population| {
            population["modules"]["count"].as_u64().unwrap_or(0) > 0
                || population["templates"]["count"].as_u64().unwrap_or(0) > 0
        })
    {
        let _ = writeln!(
            out,
            "| Cyclomatic units | Functions: {}, module scopes: {}, templates: {} |",
            num(&population["functions"], "count"),
            num(&population["modules"], "count"),
            num(&population["templates"], "count")
        );
        if let Some(max) = population["modules"]["max"].as_u64() {
            let _ = writeln!(
                out,
                "| Module-scope max cyclomatic (aggregate only) | {max} |"
            );
        }
    }
    out.push('\n');
    out
}

fn combined_tips(env: &Value) -> String {
    let check = env.get("check").cloned().unwrap_or(Value::Null);
    let fixable = arr(&check, "unused_exports").count()
        + arr(&check, "unused_dependencies").count()
        + arr(&check, "unused_enum_members").count();
    if fixable == 0 {
        return String::new();
    }
    let mut out = String::from("> [!TIP]\n> Run `fallow fix --dry-run` to preview auto-fixes.\n");
    if arr(&check, "unused_exports").count() > 0 {
        let _ = writeln!(
            out,
            "> Add [`/** @public */`]({SUPPRESSION_DOCS}) above exports to preserve them."
        );
    }
    out
}

#[must_use]
pub(super) fn render_combined_summary(env: &Value, links: &LinkContext) -> String {
    super::github_summary_audit_rows::with_summary_path_prefix(&links.prefix, || {
        let counts = combined_counts(env);
        let header = health_score_header(&env.get("health").cloned().unwrap_or(Value::Null));
        if counts.total() == 0 {
            return format!("{header}{}", combined_zero_case(env, &counts));
        }
        let (alert, verdict) = if crate::report::gate_outcome_text::verdict_gate_failed(env) {
            ("CAUTION", "Quality gate failed")
        } else {
            ("WARNING", "Review needed")
        };
        format!(
            "{header}{COMBINED_TITLE}> [!{alert}]\n> **{verdict}**\n\n{}{}{}{}{}{}{}{}{}",
            combined_status_line(env, &counts),
            combined_check_breakdown(env, &counts),
            combined_duplication_breakdown(env, &counts, links),
            combined_duplication_comments_breakdown(env, &counts),
            combined_complexity_breakdown(env, &counts),
            combined_other_health_breakdown(env, &counts),
            combined_runtime_breakdown(env, &counts),
            combined_vitals(env),
            combined_tips(env),
        )
    })
}
