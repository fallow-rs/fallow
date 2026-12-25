fallow_types::flag_set! {
    /// Flags for `DuplicationOptions`.
    pub struct DuplicationFlags {
        NO_CACHE,
        QUIET,
        /// Fail the run when a loaded `baseline_path` has entries that match nothing.
        FAIL_ON_STALE_BASELINE,
        /// `--fail-on-findings` or `--ci`: fail the run when a clone group remains
        /// after the baseline and suppression filters.
        FAIL_ON_FINDINGS,
        USE_SHARED_DIFF_INDEX,
        /// `--no-package-baselines`: ignore `workspaces.changedSince` for this run.
        NO_PACKAGE_BASELINES,
        EXPLAIN,
        EXPLAIN_SKIPPED,
        /// When true, emit a condensed summary instead of full item-level output.
        SUMMARY,
        /// Emit a timing panel after the report of standalone `fallow duplication`. The
        /// bare run prints its own panel and ignores this field.
        PERFORMANCE,
        /// Emit the verbatim source text on each clone instance in `--format json`
        /// output. `false` is `--no-fragments`: the five location fields still
        /// address the same code. Human and CI renderers ignore this.
        INCLUDE_FRAGMENTS,
        /// Keep a copy of the detection report before the baseline and scope
        /// filters in `DuplicationResult::unfiltered_report`. Combined mode sets this
        /// when health can use the report in place of a second detection.
        RETAIN_UNFILTERED_REPORT,
    }
}

fallow_types::flag_set! {
    /// Flags for `DuplicationRenderOptions`.
    pub struct DuplicationRenderFlags {
        QUIET,
        EXPLAIN,
        SUMMARY,
        SUMMARY_HEADING,
        SHOW_EXPLAIN_TIP,
    }
}

fallow_types::flag_set! {
    /// Flags for `DuplicationResult`.
    pub struct DuplicationResultFlags {
        /// Effective `ignoreImports` (CLI override merged with config). Used by the
        /// human-format note; `config.duplication.ignore_imports` only carries the
        /// toml value, not the resolved CLI/default precedence.
        IGNORE_IMPORTS,
        EXPLAIN_SKIPPED,
        /// Whether `--format json` carries the verbatim source text per clone
        /// instance. Mirrors `DuplicationOptions::include_fragments`.
        INCLUDE_FRAGMENTS,
        /// Whether `--fail-on-stale-baseline` was requested.
        FAIL_ON_STALE_BASELINE,
        /// Whether `--fail-on-findings` (or `--ci`) was requested.
        FAIL_ON_FINDINGS,
        /// The run took its file list from another analysis, so
        /// `workspace_diagnostics` has no entry for a file walk.
        REUSES_FILES,
    }
}
