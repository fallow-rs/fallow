//! `fallow config cache prune`: run the audit cache GC policy on demand and
//! report every considered entry.
//!
//! The decision logic is [`sweep_reusable_caches_with_report`], the same code
//! path every `fallow audit` run applies silently; this module only resolves
//! the threshold, orders the report, and renders it.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_output::{AuditCachePruneEntry, AuditCachePruneOutput};

use crate::base_worktree::{
    CacheLimitFlags, CacheLimitSource, ResolvedCacheLimits, ResolvedCacheMaxAge, SweepDecision,
    SweepEntry, SweepMode, SweepPass, SweepReport, SweepScope, SweepSizes,
    apply_reusable_cache_size_cap, log_sweep_entries, resolve_cache_limits,
    sweep_reusable_caches_with_report,
};
use crate::report::sink::outln;
use crate::report::{format_bytes, plural};
use crate::{emit_input_error, report};

pub struct AuditCachePruneOptions<'a> {
    pub root: &'a Path,
    pub config_path: Option<&'a PathBuf>,
    pub allow_remote_extends: bool,
    pub dry_run: bool,
    pub limits: CacheLimitFlags,
    pub output: fallow_config::OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    pub quiet: bool,
}

impl From<crate::cli_args::AuditCachePruneLimitArgs> for CacheLimitFlags {
    fn from(args: crate::cli_args::AuditCachePruneLimitArgs) -> Self {
        Self {
            max_age_days: args.max_age_days,
            max_size_mb: args.max_size_mb,
        }
    }
}

pub fn run_audit_cache_prune(opts: &AuditCachePruneOptions<'_>) -> ExitCode {
    let limits = resolve_cache_limits(
        opts.root,
        opts.config_path,
        opts.allow_remote_extends,
        opts.limits,
    );
    let resolved = limits.age;
    let scan_root = std::env::temp_dir();
    if let Err(error) = std::fs::read_dir(&scan_root) {
        return emit_input_error(
            &format!(
                "failed to read the audit cache scan root {}: {error}",
                scan_root.display()
            ),
            opts.output,
        );
    }
    let mode = if opts.dry_run {
        SweepMode::DryRun
    } else {
        SweepMode::Apply
    };
    let cache_dir = project_cache_dir(opts);
    let mut report = SweepReport::default();
    for dir in fallow_engine::audit_snapshot_dir::audit_snapshot_scan_dirs() {
        let part = sweep_reusable_caches_with_report(
            opts.root,
            resolved.max_age,
            &dir,
            mode,
            SweepSizes::Measure,
            SweepScope::All,
        );
        report.entries.extend(part.entries);
    }
    apply_reusable_cache_size_cap(opts.root, &mut report, limits.size.max_bytes, mode);
    report
        .entries
        .extend(crate::audit::sweep_base_snapshot_cache(
            fallow_io::path_guard::CacheTarget::new(opts.root, &cache_dir),
            resolved.max_age,
            mode,
            std::time::SystemTime::now(),
        ));
    report
        .entries
        .sort_by(|left, right| left.path.cmp(&right.path));
    // Each scan also visits the Git-registered entries of the repository.
    report
        .entries
        .dedup_by(|left, right| left.path == right.path);
    log_sweep_entries(&report, mode, resolved.max_age);

    let counts = PruneCounts::tally(&report.entries);
    if matches!(opts.output, fallow_config::OutputFormat::Json) {
        // `--quiet` never suppresses the JSON envelope (`emit_report_json`
        // precedent shared with `config cache clear`).
        return emit_prune_json(opts, &scan_root, &limits, &report.entries, &counts);
    }
    if !opts.quiet {
        print_prune_human(opts, &scan_root, &limits, &report.entries, &counts);
    }
    ExitCode::SUCCESS
}

/// The project cache directory that holds the base-snapshot files, resolved
/// like the analysis commands do: `FALLOW_CACHE_DIR`, then `cache.dir`, then
/// `<root>/.fallow`. A relative path resolves from the root, and a `cache.dir`
/// outside the project is ignored. A config that does not load gives the
/// default, so prune never fails on a bad config.
fn project_cache_dir(opts: &AuditCachePruneOptions<'_>) -> PathBuf {
    if let Some(dir) = fallow_config::EnvSnapshot::capture().cache_dir() {
        return opts.root.join(dir);
    }
    let env = fallow_config::EnvSnapshot::capture();
    let code_trust = crate::run_inputs::resolved_cli_code_config_trust(None, &env);
    let options = fallow_engine::project_config::ConfigFileOptions::new(
        opts.allow_remote_extends,
        code_trust,
        &env,
    );
    let configured = crate::runtime_support::loaded_config(
        opts.root,
        opts.config_path.map(PathBuf::as_path),
        options,
    )
    .and_then(|config| config.cache.dir);
    fallow_config::config_cache_dir(opts.root, configured)
}

/// Aggregate decision counts. `removed + kept + skipped + failed == found ==
/// entries.len()` holds by construction, and per-entry outcomes never move
/// the exit code (a shared runner's foreign entries would otherwise fail
/// every invocation); machine consumers gate on `complete`.
struct PruneCounts {
    found: usize,
    removed: usize,
    kept: usize,
    skipped: usize,
    failed: usize,
    lock_only: usize,
    lock_reclaimed: usize,
    owner_live: usize,
    /// Legacy pre-#1815 registrations cleared while the cache directory stayed
    /// warm on disk; a subset of `kept`, and never part of `reclaimed_bytes`.
    deregistered: usize,
    reclaimed_bytes: u64,
}

impl PruneCounts {
    fn tally(entries: &[SweepEntry]) -> Self {
        let mut counts = Self {
            found: entries.len(),
            removed: 0,
            kept: 0,
            skipped: 0,
            failed: 0,
            lock_only: 0,
            lock_reclaimed: 0,
            owner_live: 0,
            deregistered: 0,
            reclaimed_bytes: 0,
        };
        for entry in entries {
            match entry.disposition.decision() {
                SweepDecision::Removed => {
                    counts.removed += 1;
                    counts.reclaimed_bytes = counts
                        .reclaimed_bytes
                        .saturating_add(entry.size_bytes.unwrap_or(0));
                }
                SweepDecision::Kept => counts.kept += 1,
                SweepDecision::Skipped => counts.skipped += 1,
                SweepDecision::Failed => counts.failed += 1,
            }
            match entry.disposition.reason() {
                "lock-only" => counts.lock_only += 1,
                "orphaned-lock" => counts.lock_reclaimed += 1,
                "owner-live" => counts.owner_live += 1,
                "legacy-deregistered" => counts.deregistered += 1,
                _ => {}
            }
        }
        counts
    }

    const fn complete(&self) -> bool {
        self.skipped == 0 && self.failed == 0
    }
}

fn emit_prune_json(
    opts: &AuditCachePruneOptions<'_>,
    scan_root: &Path,
    limits: &ResolvedCacheLimits,
    entries: &[SweepEntry],
    counts: &PruneCounts,
) -> ExitCode {
    let entries = entries
        .iter()
        .map(|entry| AuditCachePruneEntry {
            path: entry.path.clone(),
            pass: entry.pass,
            disposition: entry.disposition.decision(),
            reason: entry.disposition.reason(),
            age_days: entry.age_days,
            size_bytes: entry.size_bytes,
            owner_root: entry.owner_root.as_deref().map(sanitize_owner_path),
        })
        .collect();
    let value = AuditCachePruneOutput {
        command: "cache prune",
        root: opts.root.to_path_buf(),
        scan_root: scan_root.to_path_buf(),
        dry_run: opts.dry_run,
        max_age_days: limits.age.days,
        max_age_source: limits.age.source,
        max_size_mb: limits.size.mb,
        max_size_source: limits.size.source,
        entries,
        found: counts.found,
        removed: counts.removed,
        kept: counts.kept,
        skipped: counts.skipped,
        failed: counts.failed,
        deregistered: counts.deregistered,
        complete: counts.complete(),
        reclaimed_bytes: counts.reclaimed_bytes,
    };
    report::emit_kind_json(
        &value,
        "audit-cache-prune",
        opts.json_style,
        crate::exit_codes::EXIT_OK,
    )
}

fn print_prune_human(
    opts: &AuditCachePruneOptions<'_>,
    scan_root: &Path,
    limits: &ResolvedCacheLimits,
    entries: &[SweepEntry],
    counts: &PruneCounts,
) {
    if entries.is_empty() {
        outln!(
            "audit cache prune: no cache entries found in {}",
            scan_root.display()
        );
        return;
    }
    outln!("{}", header_line(scan_root, limits));
    for entry in entries {
        // Lock-only leftovers can number in the thousands (issue #2169); they
        // collapse into one trailing count line instead of one row each.
        if matches!(entry.disposition.reason(), "lock-only" | "orphaned-lock") {
            continue;
        }
        outln!("{}", entry_row(entry, opts.dry_run));
    }
    if counts.lock_reclaimed > 0 {
        let verb = if opts.dry_run {
            "would remove"
        } else {
            "removed"
        };
        let s = plural(counts.lock_reclaimed);
        outln!(
            "  {verb} {} lock file{s} with no cache",
            counts.lock_reclaimed,
        );
    }
    if counts.lock_only > 0 {
        let s = plural(counts.lock_only);
        outln!(
            "  {} lock file{s} with no cache remain (harmless)",
            counts.lock_only,
        );
    }
    if counts.owner_live > 0 {
        let plural_entries = if counts.owner_live == 1 {
            "entry"
        } else {
            "entries"
        };
        outln!(
            "  kept {} {plural_entries} owned by other live projects; run `fallow config cache clear --root <path> --yes` in a project to clear its own cache",
            counts.owner_live,
        );
    }
    if counts.deregistered > 0 {
        let verb = if opts.dry_run {
            "would deregister"
        } else {
            "deregistered"
        };
        let s = plural(counts.deregistered);
        outln!(
            "  {verb} {} legacy git registration{s}; the cache stays warm on disk (not counted as reclaimed)",
            counts.deregistered,
        );
    }
    let verb = if opts.dry_run {
        "would reclaim"
    } else {
        "reclaimed"
    };
    // Lock sidecars have their own line above; counting them here would
    // read as "0 B across 15000 of 15000 entries" on a host full of them.
    let lock_entries = counts.lock_only + counts.lock_reclaimed;
    let found = counts.found - lock_entries;
    let plural_entries = if found == 1 { "entry" } else { "entries" };
    outln!(
        "{verb} {} across {} of {found} {plural_entries}",
        format_bytes(counts.reclaimed_bytes),
        counts.removed - counts.lock_reclaimed,
    );
}

fn header_line(scan_root: &Path, limits: &ResolvedCacheLimits) -> String {
    let scan_root = scan_root.display();
    let age = age_header(&limits.age);
    let size = if limits.size.max_bytes.is_none() {
        // With both limits off, only orphaned entries are reclaimed.
        if limits.age.max_age.is_none() {
            return format!(
                "audit cache prune ({age}; size cap disabled; reclaiming orphaned entries only) in {scan_root}"
            );
        }
        "size cap disabled".to_string()
    } else {
        format!(
            "size cap {} MiB per repository from {}",
            limits.size.mb,
            limits.size.source.as_str()
        )
    };
    format!("audit cache prune ({age}; {size}) in {scan_root}")
}

fn age_header(resolved: &ResolvedCacheMaxAge) -> String {
    if resolved.max_age.is_none() {
        // `git gc --prune=now` trains the opposite expectation for `0`, so the
        // disabled case names the setting that disabled it.
        let zero_source = match resolved.source {
            CacheLimitSource::Flag => "--max-age-days 0",
            CacheLimitSource::Env => "FALLOW_AUDIT_CACHE_MAX_AGE_DAYS=0",
            // The built-in default is 30, never 0.
            CacheLimitSource::Config | CacheLimitSource::Default => "audit.cacheMaxAgeDays 0",
        };
        return format!("age-based reclaim disabled by {zero_source}");
    }
    format!(
        "threshold {}d from {}",
        resolved.days,
        resolved.source.as_str()
    )
}

fn entry_row(entry: &SweepEntry, dry_run: bool) -> String {
    // The legacy current-path case only clears the git registration; "kept"
    // would hide the mutation and "removed" would claim one that never
    // happens, so the action names the deregistration itself.
    let action = if entry.disposition.reason() == "legacy-deregistered" {
        if dry_run {
            "would deregister"
        } else {
            "deregistered"
        }
    } else {
        match (entry.disposition.decision(), dry_run) {
            (SweepDecision::Removed, true) => "would remove",
            (SweepDecision::Removed, false) => "removed",
            (SweepDecision::Kept, _) => "kept",
            (SweepDecision::Skipped, _) => "skipped",
            (SweepDecision::Failed, _) => "failed",
        }
    };
    let name = entry.path.file_name().map_or_else(
        || entry.path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let mut segments: Vec<String> = Vec::new();
    if let Some(size) = entry.size_bytes {
        segments.push(format_bytes(size));
    }
    match entry.disposition.reason() {
        "aged-out" => {
            push_age(&mut segments, entry);
            if entry.pass == SweepPass::Foreign
                && let Some(owner) = entry.owner_root.as_deref()
            {
                segments.push(format!("owner missing: {}", sanitize_owner_path(owner)));
            }
        }
        "owner-missing" => {
            if let Some(owner) = entry.owner_root.as_deref() {
                segments.push(format!("owner missing: {}", sanitize_owner_path(owner)));
            } else {
                segments.push("owner missing".to_string());
            }
        }
        "orphaned-sidecars" => segments.push("orphaned marker files".to_string()),
        "legacy-registered" => segments.push("legacy git registration".to_string()),
        "over-capacity" => {
            push_age(&mut segments, entry);
            let cap = if entry.pass == SweepPass::Snapshot {
                "beyond the newest-snapshots cap"
            } else {
                "beyond the size cap"
            };
            segments.push(cap.to_string());
        }
        "legacy-deregistered" => {
            segments.push("legacy git registration; cache stays warm on disk".to_string());
        }
        "fresh" => push_age(&mut segments, entry),
        "owner-live" => push_owner(&mut segments, entry, "owner live"),
        "owner-unverifiable" => push_owner(&mut segments, entry, "owner unverifiable"),
        "age-gc-disabled" => segments.push("age-based reclaim disabled".to_string()),
        "grace-seeded" => segments.push("first seen, ages from now".to_string()),
        "recreated" => segments.push("recreated during prune".to_string()),
        "not-owned" => segments.push("owned by another user".to_string()),
        "lock-contention" => segments.push("lock held by another process".to_string()),
        "remove-failed" => segments.push("removal failed".to_string()),
        _ => {}
    }
    let mut row = format!("  {action:<12} {name}");
    for segment in segments {
        row.push_str("  ");
        row.push_str(&segment);
    }
    row
}

fn push_age(segments: &mut Vec<String>, entry: &SweepEntry) {
    if let Some(age) = entry.age_days {
        segments.push(format!("aged {age}d"));
    }
}

fn push_owner(segments: &mut Vec<String>, entry: &SweepEntry, label: &str) {
    if let Some(owner) = entry.owner_root.as_deref() {
        segments.push(format!("{label}: {}", sanitize_owner_path(owner)));
    }
}

/// The recorded owner root is untrusted sidecar content promoted to rendered
/// output: keep the first line only and strip control characters.
fn sanitize_owner_path(owner: &Path) -> String {
    let raw = owner.display().to_string();
    raw.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|character| !character.is_control())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base_worktree::SweepDisposition;

    fn entry(disposition: SweepDisposition, size_bytes: Option<u64>) -> SweepEntry {
        SweepEntry {
            path: PathBuf::from("/tmp/fallow-audit-base-cache-aa-root-bb"),
            pass: SweepPass::Foreign,
            disposition,
            age_days: Some(42),
            owner_root: Some(PathBuf::from("/repo/owner")),
            size_bytes,
        }
    }

    #[test]
    fn counts_partition_every_decision_and_close_over_found() {
        let entries = vec![
            entry(SweepDisposition::ReclaimedAged, Some(10)),
            entry(SweepDisposition::ReclaimedOrphan, None),
            entry(SweepDisposition::KeptFresh, Some(5)),
            entry(SweepDisposition::KeptNotOwned, Some(7)),
            entry(SweepDisposition::KeptLockOnly, None),
            entry(SweepDisposition::KeptOwnerLive, Some(3)),
            entry(SweepDisposition::KeptLegacyDeregistered, Some(64)),
            entry(SweepDisposition::SkippedLocked, Some(1)),
            entry(SweepDisposition::RemoveFailed, Some(2)),
        ];
        let counts = PruneCounts::tally(&entries);
        assert_eq!(counts.found, entries.len());
        assert_eq!(
            counts.removed + counts.kept + counts.skipped + counts.failed,
            counts.found,
        );
        assert_eq!(counts.removed, 2);
        assert_eq!(counts.kept, 5);
        assert_eq!(counts.skipped, 1);
        assert_eq!(counts.failed, 1);
        assert_eq!(counts.lock_only, 1);
        assert_eq!(counts.owner_live, 1);
        assert_eq!(counts.deregistered, 1);
        assert_eq!(
            counts.reclaimed_bytes, 10,
            "a deregistered-but-kept legacy entry must not add its size to reclaimed bytes",
        );
        assert!(!counts.complete());
        assert!(PruneCounts::tally(&[entry(SweepDisposition::KeptFresh, None)]).complete());
    }

    #[test]
    fn entry_rows_use_dry_run_wording_and_sanitized_owner() {
        let mut aged = entry(SweepDisposition::ReclaimedAged, Some(1_288_490_188));
        aged.owner_root = Some(PathBuf::from("/repo/owner\nsecond line\u{7}"));
        assert_eq!(
            entry_row(&aged, false),
            "  removed      fallow-audit-base-cache-aa-root-bb  1.2 GiB  aged 42d  owner missing: /repo/owner",
        );
        assert_eq!(
            entry_row(&aged, true),
            "  would remove fallow-audit-base-cache-aa-root-bb  1.2 GiB  aged 42d  owner missing: /repo/owner",
        );
        let seeded = entry(SweepDisposition::KeptGraceSeeded, Some(2048));
        assert_eq!(
            entry_row(&seeded, false),
            "  kept         fallow-audit-base-cache-aa-root-bb  2 KiB  first seen, ages from now",
        );
        let mut capped = entry(SweepDisposition::ReclaimedOverCapacity, Some(2048));
        capped.pass = SweepPass::Snapshot;
        capped.path = PathBuf::from("/repo/.fallow/cache/audit-base-v13/00000000000000ff.bin");
        assert_eq!(
            entry_row(&capped, true),
            "  would remove 00000000000000ff.bin  2 KiB  aged 42d  beyond the newest-snapshots cap",
        );
        let deregistered = entry(SweepDisposition::KeptLegacyDeregistered, Some(2048));
        assert_eq!(
            entry_row(&deregistered, false),
            "  deregistered fallow-audit-base-cache-aa-root-bb  2 KiB  legacy git registration; cache stays warm on disk",
        );
        assert_eq!(
            entry_row(&deregistered, true),
            "  would deregister fallow-audit-base-cache-aa-root-bb  2 KiB  legacy git registration; cache stays warm on disk",
        );
    }
}
