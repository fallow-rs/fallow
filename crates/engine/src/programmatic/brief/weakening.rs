//! Weakening signals of the advisory review brief.
//!
//! The brief reports the guardrails that a change weakens: tests removed,
//! skipped or focused, coverage thresholds lowered, suppressions added and
//! security steps removed from CI. The signals are attention pointers for a
//! reviewer, and the brief always exits 0. The opt-in guardrail-weakening
//! gate of `fallow audit` reads the same signals.
//!
//! The diff-risk rules of `fallow audit` (`crate::diff_risk`) own the
//! test, threshold and suppression facts. This module projects those findings
//! onto the brief signals, so the brief and the `diff_risk` section agree.
//! The removed-security-step scan of CI files and the sink substitution
//! scan of source files (`crate::sink_substitution`) run only for the
//! brief and for the gate. So does the trusted-file scan: an edit of a file
//! in the `allowedFiles` of a proof producer rule.

use std::path::{Path, PathBuf};

use fallow_config::{ConfigGlobs, ResolvedConfig, Severity};

use fallow_output::{
    DiffRiskFinding, DiffRiskReport, DiffRiskRule, PolicyChangeClassification, WeakenedTestKind,
};
pub use fallow_output::{WeakeningKind, WeakeningSignal};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::diff_risk::{PROOF_PRODUCER_KIND, rel_path};

/// Project the findings of a diff-risk report onto weakening signals.
///
/// - `weakened-test` maps to `test-weakened`, except a less strict coverage
///   threshold or a less strict rule severity, which map to
///   `threshold-lowered`, and a new ignore entry in the Fallow config, which
///   maps to `suppression-added`.
/// - `added-suppression` maps to `suppression-added`.
/// - A `relaxed` policy change maps to `policy-relaxed`.
/// - A removed unique constraint is a signal already.
///
/// The other diff-risk rules are not weakening signals.
#[must_use]
pub fn signals_from_diff_risk(report: &DiffRiskReport) -> Vec<WeakeningSignal> {
    let policy = report
        .policy_changes
        .iter()
        .filter(|change| change.classification == PolicyChangeClassification::Relaxed)
        .map(|change| WeakeningSignal {
            kind: WeakeningKind::PolicyRelaxed,
            file: change
                .head_path
                .clone()
                .or_else(|| change.base_path.clone())
                .unwrap_or_default(),
            evidence: change.evidence.clone(),
        });
    report
        .findings
        .iter()
        .filter_map(|finding| {
            let (kind, evidence) = match (finding.rule, finding.kind) {
                (
                    DiffRiskRule::WeakenedTest,
                    Some(WeakenedTestKind::CoverageThreshold | WeakenedTestKind::RuleSeverity),
                ) => (WeakeningKind::ThresholdLowered, finding.evidence.clone()),
                (DiffRiskRule::WeakenedTest, Some(WeakenedTestKind::IgnorePattern)) => {
                    (WeakeningKind::SuppressionAdded, finding.evidence.clone())
                }
                (DiffRiskRule::WeakenedTest, Some(WeakenedTestKind::SkipOnly)) => (
                    WeakeningKind::TestWeakened,
                    format!("{} added", finding.evidence),
                ),
                (DiffRiskRule::WeakenedTest, _) => {
                    (WeakeningKind::TestWeakened, finding.evidence.clone())
                }
                (DiffRiskRule::AddedSuppression, _) => (
                    WeakeningKind::SuppressionAdded,
                    added_suppression_evidence(finding),
                ),
                (
                    DiffRiskRule::TestOnlyBranch
                    | DiffRiskRule::DivergedCloneSibling
                    | DiffRiskRule::AddedDependency
                    | DiffRiskRule::DroppedMappedColumn,
                    _,
                ) => return None,
            };
            Some(WeakeningSignal {
                kind,
                file: finding.path.clone(),
                evidence,
            })
        })
        .chain(policy)
        .chain(report.removed_uniques.iter().cloned())
        .collect()
}

/// The weakening signals of the brief, ordered by file: the diff-risk
/// findings for tests, thresholds and suppressions, the signals of the
/// security scan, and the edited trusted files.
pub fn brief_signals(
    diff_risk: &DiffRiskReport,
    security_step_signals: Vec<WeakeningSignal>,
    trusted_file_signals: Vec<WeakeningSignal>,
) -> Vec<WeakeningSignal> {
    let mut signals = signals_from_diff_risk(diff_risk);
    signals.extend(security_step_signals);
    signals.extend(trusted_file_signals);
    signals.sort_by(|a, b| a.file.cmp(&b.file));
    signals
}

/// The inputs of the trusted-file scan.
#[derive(Clone, Copy)]
pub struct TrustedScan<'a> {
    /// The resolved config with the rule packs. `None` gives no signal.
    pub config: Option<&'a ResolvedConfig>,
    /// Directory that owns the rule packs.
    pub root: &'a Path,
    /// The base ref of the audit. The scan reads the renames against it.
    pub base_ref: &'a str,
    /// Absolute paths in the comparison.
    pub changed_files: &'a FxHashSet<PathBuf>,
    /// The signal of the config comparison
    /// ([`DiffRiskReport::lost_proof_rule`]).
    pub lost_proof_rule: Option<&'a WeakeningSignal>,
}

struct TrustedRule {
    name: String,
    allowed: ConfigGlobs,
    files: ConfigGlobs,
    exclude: ConfigGlobs,
    zones: Vec<String>,
}

impl TrustedRule {
    /// Whether the rule trusts `relative` and its scope covers it.
    fn trusts(&self, config: &ResolvedConfig, relative: &Path) -> bool {
        let zone_ok = self.zones.is_empty() || {
            let text = relative.to_string_lossy().replace('\\', "/");
            config
                .boundaries
                .classify_zone(&text)
                .is_some_and(|zone| self.zones.iter().any(|name| name == zone))
        };
        self.allowed.is_match(relative)
            && (self.files.is_empty() || self.files.is_match(relative))
            && !self.exclude.is_match(relative)
            && zone_ok
    }
}

fn trusted_rules(config: &ResolvedConfig) -> Vec<TrustedRule> {
    let below_base = &config.path_below_config_base();
    config
        .rule_packs
        .iter()
        .flat_map(|pack| pack.rules.iter().map(move |rule| (pack, rule)))
        .filter(|(_, rule)| rule.kind.is_proof_producer() && rule.severity != Some(Severity::Off))
        .map(|(pack, rule)| TrustedRule {
            name: format!("{}/{}", pack.name, rule.id),
            allowed: ConfigGlobs::compile(below_base, &rule.allowed_files),
            files: ConfigGlobs::compile(below_base, &rule.files),
            exclude: ConfigGlobs::compile(below_base, &rule.exclude),
            zones: rule.zones.clone(),
        })
        .collect()
}

/// The rules that trust `path`, a file under `root`. A file whose
/// `policy-violation` severity is `off`, through the rule or an override, has
/// none.
fn trusting_rules<'r>(
    rules: &'r [TrustedRule],
    config: &ResolvedConfig,
    root: &Path,
    path: &Path,
) -> Vec<&'r str> {
    let Ok(relative) = path.strip_prefix(root) else {
        return Vec::new();
    };
    if config.resolve_rules_for_path(path).policy_violation == Severity::Off {
        return Vec::new();
    }
    rules
        .iter()
        .filter(|rule| rule.trusts(config, relative))
        .map(|rule| rule.name.as_str())
        .collect()
}

/// One `trusted-file-edited` signal for each changed file that the
/// `allowedFiles` of an enabled proof producer rule match, within the scope
/// of the rule. A renamed file counts when its old or its new path is
/// trusted. The evidence names each such rule as `<pack>/<rule-id>`.
#[must_use]
pub fn trusted_file_signals(scan: TrustedScan<'_>) -> Vec<WeakeningSignal> {
    if !needs_trusted_scan(scan) {
        return scan.lost_proof_rule.cloned().into_iter().collect();
    }
    let policy_dir = policy_dir(scan);
    let renamed_from: FxHashMap<PathBuf, PathBuf> =
        crate::changed_files::try_get_renamed_files(scan.root, scan.base_ref)
            .unwrap_or_default()
            .into_iter()
            .map(|rename| (rename.to, rename.from))
            .collect();
    let mut signals = rule_pack_edit_signals(scan, &policy_dir, &renamed_from);
    signals.extend(allowed_file_signals(scan, &renamed_from));
    signals.extend(scan.lost_proof_rule.cloned());
    signals.sort_by(|a, b| a.file.cmp(&b.file));
    signals.dedup_by(|a, b| a.file == b.file);
    signals
}

/// Whether the trusted-file scan can give a signal: the head config has a
/// proof producer rule, or a changed file can be a config or rule pack file.
/// Every other run skips the scan, so it starts no git process.
fn needs_trusted_scan(scan: TrustedScan<'_>) -> bool {
    scan.config.is_some_and(has_proof_rules)
        || scan
            .changed_files
            .iter()
            .any(|path| is_rule_pack_candidate(scan, &policy_dir(scan), path))
}

fn has_proof_rules(config: &ResolvedConfig) -> bool {
    config
        .rule_packs
        .iter()
        .any(|pack| pack.rules.iter().any(|rule| rule.kind.is_proof_producer()))
}

/// The directory of the config that gives the policy of the run: the config
/// base of the head. A change can also remove the config of a directory above
/// the root, and the head config then no longer names that directory.
fn policy_dir(scan: TrustedScan<'_>) -> PathBuf {
    let base = scan.config.map_or(scan.root, |config| config.config_base());
    if base != scan.root {
        return base.to_path_buf();
    }
    scan.changed_files
        .iter()
        .filter(|path| is_config_file(path) && !path.exists())
        .filter_map(|path| path.parent())
        .filter(|dir| scan.root.starts_with(dir) && !has_nearer_config(scan, scan.root, dir))
        .max_by_key(|dir| dir.components().count())
        .unwrap_or(scan.root)
        .to_path_buf()
}

/// Whether a directory from `from` up to `top`, without `top`, has a config
/// file that the change does not touch. That config applies to the files
/// below it, in place of the config in `top`.
fn has_nearer_config(scan: TrustedScan<'_>, from: &Path, top: &Path) -> bool {
    from.ancestors()
        .take_while(|dir| *dir != top)
        .flat_map(|dir| {
            fallow_types::config_file_names::CONFIG_FILE_NAMES
                .iter()
                .map(move |name| dir.join(name))
        })
        .any(|file| !scan.changed_files.contains(&file) && file.exists())
}

/// Whether `path` has a config or rule pack extension and can hold a rule of
/// the run: a file under the root, or a file under `policy_dir` that no other
/// config is nearer to.
fn is_rule_pack_candidate(scan: TrustedScan<'_>, policy_dir: &Path, path: &Path) -> bool {
    let in_scope = path.starts_with(scan.root)
        || (path.starts_with(policy_dir)
            && path
                .parent()
                .is_some_and(|dir| !has_nearer_config(scan, dir, policy_dir)));
    in_scope
        && (is_config_file(path)
            || path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| RULE_PACK_EXTENSIONS.contains(&extension)))
}

/// The config and rule pack extensions that can hold a proof producer rule.
const RULE_PACK_EXTENSIONS: [&str; 6] = ["json", "jsonc", "json5", "toml", "yaml", "yml"];

/// One signal for each changed config or rule pack file that can define a
/// proof producer rule. A change can remove, narrow or switch off such a rule
/// there, and the head config then no longer shows it, so the scan reads the
/// merge-base side too:
///
/// - a file whose base or head text names a proof producer kind, with the
///   base text of a renamed file read under its old path;
/// - a Fallow config file when the head config has a proof producer rule, or
///   when its base version loads a rule pack whose base text names one.
fn rule_pack_edit_signals(
    scan: TrustedScan<'_>,
    policy_dir: &Path,
    renamed_from: &FxHashMap<PathBuf, PathBuf>,
) -> Vec<WeakeningSignal> {
    let candidates: Vec<(&PathBuf, String, String)> = scan
        .changed_files
        .iter()
        .filter(|path| is_rule_pack_candidate(scan, policy_dir, path))
        .map(|path| {
            let base_path = renamed_from.get(path).unwrap_or(path);
            (
                path,
                rel_path(path, scan.root),
                rel_path(base_path, scan.root),
            )
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let base_paths: Vec<String> = candidates.iter().map(|(_, _, base)| base.clone()).collect();
    let base = base_texts(scan, &base_paths);
    let head_has_proof_rules = scan.config.is_some_and(has_proof_rules);
    candidates
        .into_iter()
        .filter_map(|(path, rel, base_rel)| {
            let head = fallow_io::read_guard::read_to_string_bounded(
                path,
                fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
            )
            .unwrap_or_default();
            let base_text = base.get(&base_rel).map(String::as_str);
            let evidence = if head.contains(PROOF_PRODUCER_KIND)
                || base_text.is_some_and(|text| text.contains(PROOF_PRODUCER_KIND))
            {
                "config or rule pack file with a proof producer rule"
            } else if is_config_file(path)
                && (head_has_proof_rules
                    || base_text.is_some_and(|text| base_loads_proof_pack(scan, &base_rel, text)))
            {
                "Fallow config that loads a proof producer rule"
            } else {
                return None;
            };
            Some(WeakeningSignal {
                kind: WeakeningKind::TrustedFileEdited,
                file: rel,
                evidence: evidence.to_owned(),
            })
        })
        .collect()
}

/// The merge-base text of each root-relative path. A path that the merge
/// base does not have is missing from the result.
fn base_texts(
    scan: TrustedScan<'_>,
    paths: &[String],
) -> std::collections::BTreeMap<String, String> {
    crate::changed_files::try_read_merge_base_files(scan.root, scan.base_ref, paths)
        .unwrap_or_default()
}

fn is_config_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| fallow_types::config_file_names::CONFIG_FILE_NAMES.contains(&name))
}

/// Whether the base text of the config at `config_rel` lists a rule pack
/// whose merge-base text names a proof producer kind.
fn base_loads_proof_pack(scan: TrustedScan<'_>, config_rel: &str, text: &str) -> bool {
    if fallow_config::is_code_config_path(Path::new(config_rel)) {
        return text.contains(PROOF_PRODUCER_KIND);
    }
    let is_toml = Path::new(config_rel)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("toml"));
    let packs: Vec<String> = if is_toml {
        toml::from_str::<toml::Value>(text)
            .ok()
            .and_then(|value| {
                value
                    .get("rulePacks")
                    .and_then(toml::Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_owned))
                            .collect()
                    })
            })
            .unwrap_or_default()
    } else {
        fallow_config::jsonc::parse_to_value::<serde_json::Value>(
            text.trim_start_matches('\u{FEFF}'),
        )
        .ok()
        .and_then(|value| {
            value
                .get("rulePacks")
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.as_str().map(str::to_owned))
                        .collect()
                })
        })
        .unwrap_or_default()
    };
    let dir = Path::new(config_rel)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let pack_paths: Vec<String> = packs
        .iter()
        .map(|pack| {
            fallow_types::path_util::display_relative(Path::new(""), &dir.join(pack))
                .trim_start_matches("./")
                .to_owned()
        })
        .collect();
    base_texts(scan, &pack_paths)
        .values()
        .any(|pack| pack.contains(PROOF_PRODUCER_KIND))
}

/// The signals of changed files that an enabled proof producer rule trusts.
fn allowed_file_signals(
    scan: TrustedScan<'_>,
    renamed_from: &FxHashMap<PathBuf, PathBuf>,
) -> Vec<WeakeningSignal> {
    let Some(config) = scan.config else {
        return Vec::new();
    };
    let rules = trusted_rules(config);
    if rules.is_empty() {
        return Vec::new();
    }
    scan.changed_files
        .iter()
        .filter_map(|path| {
            let mut names = trusting_rules(&rules, config, scan.root, path);
            let old = renamed_from.get(path);
            let mut evidence_suffix = String::new();
            if let Some(old) = old {
                let old_names = trusting_rules(&rules, config, scan.root, old);
                if !old_names.is_empty() {
                    evidence_suffix = format!(
                        " (renamed from {})",
                        fallow_types::path_util::display_relative(scan.root, old)
                    );
                }
                names.extend(old_names);
            }
            names.sort_unstable();
            names.dedup();
            (!names.is_empty()).then(|| WeakeningSignal {
                kind: WeakeningKind::TrustedFileEdited,
                evidence: format!(
                    "trusted proof producer file of {}{evidence_suffix}",
                    names.join(", ")
                ),
                file: fallow_types::path_util::display_relative(scan.root, path),
            })
        })
        .collect()
}

/// The human label of a weakening kind in the brief output.
#[must_use]
pub const fn human_label(kind: WeakeningKind) -> &'static str {
    match kind {
        WeakeningKind::TestWeakened => "test weakened",
        WeakeningKind::ThresholdLowered => "threshold lowered",
        WeakeningKind::SuppressionAdded => "suppression added",
        WeakeningKind::SecurityCheckRemoved => "security check removed",
        WeakeningKind::TrustedFileEdited => "trusted file edited",
        WeakeningKind::PolicyRelaxed => "policy relaxed",
        WeakeningKind::UniqueConstraintRemoved => "unique constraint removed",
    }
}

/// The evidence of a `suppression-added` signal. A `fallow-ignore` comment
/// that hides a security kind without a `-- <reason>` names that kind, so a
/// reviewer sees the unexplained security suppression first.
fn added_suppression_evidence(finding: &DiffRiskFinding) -> String {
    let Some(detail) = finding
        .suppression
        .as_ref()
        .filter(|detail| detail.security_without_reason)
    else {
        return format!("{} added", finding.evidence);
    };
    let security_kinds: Vec<&str> = detail
        .kinds
        .iter()
        .map(String::as_str)
        .filter(|kind| fallow_types::security_rules::is_v4_security_rule_name(kind))
        .collect();
    format!(
        "{} added ({}, no reason)",
        finding.evidence,
        security_kinds.join(", ")
    )
}

fn starts_quote_token(bytes: &[u8], index: usize) -> bool {
    index == 0 || !bytes[index - 1].is_ascii_alphanumeric()
}

fn is_comment_hash(bytes: &[u8], index: usize) -> bool {
    index == 0 || matches!(bytes[index - 1], b' ' | b'\t')
}

/// Find the byte index where a YAML `#` comment begins on `line`, ignoring `#`
/// inside single/double quotes and `#` not preceded by ASCII whitespace.
fn yaml_comment_start(line: &str) -> usize {
    #[derive(Clone, Copy)]
    enum Quote {
        None,
        Single,
        Double,
    }
    let bytes = line.as_bytes();
    let mut quote = Quote::None;
    let mut i = 0;
    while i < bytes.len() {
        match (quote, bytes[i]) {
            (Quote::Double, b'\\') => i += 1,
            (Quote::Double, b'"') => quote = Quote::None,
            (Quote::Single, b'\'') => {
                if bytes.get(i + 1) == Some(&b'\'') {
                    i += 1;
                } else {
                    quote = Quote::None;
                }
            }
            (Quote::None, b'\'') if starts_quote_token(bytes, i) => quote = Quote::Single,
            (Quote::None, b'"') if starts_quote_token(bytes, i) => quote = Quote::Double,
            (Quote::None, b'#') if is_comment_hash(bytes, i) => return i,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

/// Strip YAML `#` comments (full-line or preceded by ASCII whitespace outside
/// single/double quotes) and convert to ASCII lowercase for scanner matching.
fn strip_yaml_comments_lowercase(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let end = yaml_comment_start(line);
        out.push_str(&line[..end].to_ascii_lowercase());
        out.push('\n');
    }
    out
}

/// Detect removed security CI steps and workflow-level Fallow approval
/// tampering: a line that invokes a security scanner or an audit step present
/// in base and gone in head, or a workflow edit that enables
/// `allow-pr-approvals`, adds or changes `approve-config-changes`, or adds
/// `--approve-config-change`. The caller scopes the scan to CI files.
#[must_use]
pub fn detect_removed_security_steps(base: &str, head: &str) -> Vec<String> {
    const SECURITY_TOKENS: &[&str] = &[
        "npm audit",
        "yarn audit",
        "pnpm audit",
        "fallow security",
        "codeql",
        "snyk",
        "trivy",
        "semgrep",
        "gitleaks",
        "dependency-review",
        "osv-scanner",
    ];
    let base_clean = strip_yaml_comments_lowercase(base);
    let head_clean = strip_yaml_comments_lowercase(head);
    let mut findings: Vec<String> = SECURITY_TOKENS
        .iter()
        .filter(|token| base_clean.matches(**token).count() > head_clean.matches(**token).count())
        .map(|token| format!("{token} step removed"))
        .collect();

    let base_yaml = fallow_config::yaml::parse(base).ok();
    let head_yaml = fallow_config::yaml::parse(head).ok();

    if workflow_enables_pr_approvals(
        base_yaml.as_ref(),
        head_yaml.as_ref(),
        &base_clean,
        &head_clean,
    ) {
        findings.push("allow-pr-approvals enabled in CI workflow".to_owned());
    }
    if workflow_adds_approve_config_changes(
        base_yaml.as_ref(),
        head_yaml.as_ref(),
        &base_clean,
        &head_clean,
    ) {
        findings.push("approve-config-changes modified in CI workflow".to_owned());
    }
    if workflow_adds_approve_cli_flag(&base_clean, &head_clean) {
        findings.push("--approve-config-change added in CI workflow".to_owned());
    }

    findings
}

/// Recursively collect every value assigned to `target_key` (case-insensitive)
/// across all YAML mappings in `node`.
fn collect_yaml_key_values<'a>(
    node: fallow_config::yaml::YamlNode<'a>,
    target_key: &str,
    out: &mut Vec<fallow_config::yaml::YamlNode<'a>>,
) {
    if let Some(mapping) = node.as_mapping() {
        for (k, v) in mapping.iter() {
            if k.scalar_text()
                .is_some_and(|key| key.eq_ignore_ascii_case(target_key))
            {
                out.push(v);
            }
            collect_yaml_key_values(v, target_key, out);
        }
    } else if let Some(seq) = node.as_sequence() {
        for item in seq {
            collect_yaml_key_values(item, target_key, out);
        }
    }
}

/// Treat any `allow-pr-approvals` value other than literal `false`, empty
/// string, or null as enabled (covering `true`, `"true"`, `${{ true }}`, etc.).
fn yaml_value_enables_pr_approvals(node: fallow_config::yaml::YamlNode<'_>) -> bool {
    if node.is_null() {
        return false;
    }
    if let Some(b) = node.as_bool() {
        return b;
    }
    if let Some(text) = node.scalar_text() {
        let trimmed = text.trim();
        return !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("false");
    }
    true
}

fn yaml_node_fingerprint(node: fallow_config::yaml::YamlNode<'_>) -> String {
    if let Some(text) = node.scalar_text() {
        return text.trim().to_ascii_lowercase();
    }
    if node.is_null() {
        return "null".to_owned();
    }
    format!("{node:?}")
}

fn workflow_enables_pr_approvals(
    base_yaml: Option<&fallow_config::yaml::YamlDocument>,
    head_yaml: Option<&fallow_config::yaml::YamlDocument>,
    base_clean: &str,
    head_clean: &str,
) -> bool {
    if let Some(head_doc) = head_yaml {
        let mut head_vals = Vec::new();
        collect_yaml_key_values(head_doc.root(), "allow-pr-approvals", &mut head_vals);
        let head_enabled: Vec<String> = head_vals
            .into_iter()
            .filter(|v| yaml_value_enables_pr_approvals(*v))
            .map(yaml_node_fingerprint)
            .collect();
        if head_enabled.is_empty() {
            return false;
        }
        let base_enabled: Vec<String> = base_yaml.map_or_else(Vec::new, |base_doc| {
            let mut vals = Vec::new();
            collect_yaml_key_values(base_doc.root(), "allow-pr-approvals", &mut vals);
            vals.into_iter()
                .filter(|v| yaml_value_enables_pr_approvals(*v))
                .map(yaml_node_fingerprint)
                .collect()
        });
        return head_enabled.len() > base_enabled.len()
            || head_enabled.iter().any(|val| !base_enabled.contains(val));
    }
    // Fallback for malformed YAML on head: treat any new mention as enabled.
    head_clean.matches("allow-pr-approvals").count()
        > base_clean.matches("allow-pr-approvals").count()
}

fn normalized_approval_lines_from_yaml(
    doc: &fallow_config::yaml::YamlDocument,
) -> FxHashSet<String> {
    let mut vals = Vec::new();
    collect_yaml_key_values(doc.root(), "approve-config-changes", &mut vals);
    let mut lines = FxHashSet::default();
    for val in vals {
        if val.is_null() {
            continue;
        }
        let text = val
            .scalar_text()
            .map_or_else(|| format!("{val:?}"), str::to_owned);
        for raw_line in text.lines() {
            let trimmed = raw_line.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('#') {
                lines.insert(trimmed.to_owned());
            }
        }
    }
    lines
}

fn workflow_adds_approve_config_changes(
    base_yaml: Option<&fallow_config::yaml::YamlDocument>,
    head_yaml: Option<&fallow_config::yaml::YamlDocument>,
    base_clean: &str,
    head_clean: &str,
) -> bool {
    if let Some(head_doc) = head_yaml {
        let head_lines = normalized_approval_lines_from_yaml(head_doc);
        if head_lines.is_empty() {
            return false;
        }
        let base_lines = base_yaml.map_or_default(normalized_approval_lines_from_yaml);
        return head_lines.iter().any(|line| !base_lines.contains(line));
    }
    head_clean.matches("approve-config-changes").count()
        > base_clean.matches("approve-config-changes").count()
}

fn workflow_adds_approve_cli_flag(base_clean: &str, head_clean: &str) -> bool {
    let collect = |src: &str| -> FxHashSet<String> {
        src.lines()
            .map(str::trim)
            .filter(|line| line.contains("--approve-config-change"))
            .map(str::to_owned)
            .collect()
    };
    let base_lines = collect(base_clean);
    let head_lines = collect(head_clean);
    head_lines.iter().any(|line| !base_lines.contains(line))
}

/// Whether a path looks like a CI workflow or composite action file, where a
/// removed security step or approval-input edit is meaningful.
#[must_use]
pub fn is_ci_file(rel_path: &str) -> bool {
    rel_path.contains(".github/workflows/")
        || rel_path.contains(".github/actions/")
        || rel_path.ends_with(".gitlab-ci.yml")
        || rel_path.ends_with(".gitlab-ci.yaml")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_output::DiffRiskSeverity;

    fn finding(
        rule: DiffRiskRule,
        kind: Option<WeakenedTestKind>,
        path: &str,
        evidence: &str,
    ) -> DiffRiskFinding {
        DiffRiskFinding {
            rule,
            kind,
            path: path.to_owned(),
            line: Some(1),
            message: String::new(),
            evidence: evidence.to_owned(),
            severity: DiffRiskSeverity::Warn,
            introduced: true,
            related: Vec::new(),
            actions: Vec::new(),
            suppression: None,
        }
    }

    fn project(findings: Vec<DiffRiskFinding>) -> Vec<(WeakeningKind, String, String)> {
        signals_from_diff_risk(&DiffRiskReport::from(findings))
            .into_iter()
            .map(|signal| (signal.kind, signal.file, signal.evidence))
            .collect()
    }

    fn signal(kind: WeakeningKind, file: &str, evidence: &str) -> (WeakeningKind, String, String) {
        (kind, file.to_owned(), evidence.to_owned())
    }

    #[test]
    fn weakened_tests_map_to_test_and_threshold_signals() {
        let signals = project(vec![
            finding(
                DiffRiskRule::WeakenedTest,
                Some(WeakenedTestKind::SkipOnly),
                "a.test.ts",
                "it.skip",
            ),
            finding(
                DiffRiskRule::WeakenedTest,
                Some(WeakenedTestKind::RemovedTests),
                "b.test.ts",
                "test cases: 2 -> 1",
            ),
            finding(
                DiffRiskRule::WeakenedTest,
                Some(WeakenedTestKind::AssertionDrop),
                "c.test.ts",
                "assertions: 3 -> 1",
            ),
            finding(
                DiffRiskRule::WeakenedTest,
                Some(WeakenedTestKind::CoverageThreshold),
                "vitest.config.ts",
                "lines: 90 -> 70",
            ),
            finding(
                DiffRiskRule::WeakenedTest,
                Some(WeakenedTestKind::RuleSeverity),
                ".fallowrc.json",
                "weakened-test: error -> off",
            ),
            finding(
                DiffRiskRule::WeakenedTest,
                Some(WeakenedTestKind::IgnorePattern),
                ".fallowrc.json",
                "ignorePatterns: + src/a.test.ts",
            ),
        ]);
        assert_eq!(
            signals,
            vec![
                signal(WeakeningKind::TestWeakened, "a.test.ts", "it.skip added"),
                signal(
                    WeakeningKind::TestWeakened,
                    "b.test.ts",
                    "test cases: 2 -> 1"
                ),
                signal(
                    WeakeningKind::TestWeakened,
                    "c.test.ts",
                    "assertions: 3 -> 1"
                ),
                signal(
                    WeakeningKind::ThresholdLowered,
                    "vitest.config.ts",
                    "lines: 90 -> 70"
                ),
                signal(
                    WeakeningKind::ThresholdLowered,
                    ".fallowrc.json",
                    "weakened-test: error -> off"
                ),
                signal(
                    WeakeningKind::SuppressionAdded,
                    ".fallowrc.json",
                    "ignorePatterns: + src/a.test.ts"
                ),
            ]
        );
    }

    #[test]
    fn added_suppression_maps_and_other_rules_drop() {
        let signals = project(vec![
            finding(
                DiffRiskRule::AddedSuppression,
                None,
                "src/a.ts",
                "eslint-disable",
            ),
            finding(
                DiffRiskRule::TestOnlyBranch,
                None,
                "src/a.ts",
                "process.env.NODE_ENV",
            ),
            finding(DiffRiskRule::DivergedCloneSibling, None, "src/b.ts", ""),
            finding(DiffRiskRule::AddedDependency, None, "package.json", "x@1"),
        ]);
        assert_eq!(
            signals,
            vec![signal(
                WeakeningKind::SuppressionAdded,
                "src/a.ts",
                "eslint-disable added"
            )]
        );
    }

    #[test]
    fn removed_security_step_is_flagged() {
        let base = "      - run: npm audit --audit-level=high\n      - run: build";
        let head = "      - run: build";
        assert_eq!(
            detect_removed_security_steps(base, head),
            vec!["npm audit step removed".to_owned()]
        );
    }

    #[test]
    fn commented_and_mixed_case_security_steps_are_handled_accurately() {
        assert_eq!(
            detect_removed_security_steps(
                "      - run: npm audit\n      - name: Run CodeQL\n",
                "      # - run: npm audit\n      - name: Build\n"
            ),
            vec![
                "npm audit step removed".to_owned(),
                "codeql step removed".to_owned()
            ]
        );
        assert_eq!(
            detect_removed_security_steps(
                "      - run: 'curl https://example.com#frag && trivy fs .'\n",
                "      - run: 'curl https://example.com#frag'\n"
            ),
            vec!["trivy step removed".to_owned()]
        );
        assert!(
            detect_removed_security_steps(
                "      - run: trivy fs .\n",
                "      - run: 'curl https://example.com#frag && trivy fs .'\n"
            )
            .is_empty()
        );
    }

    #[test]
    fn file_classifiers() {
        assert!(is_ci_file(".github/workflows/ci.yml"));
        assert!(is_ci_file(".github/actions/audit/action.yml"));
        assert!(is_ci_file(".gitlab-ci.yml"));
        assert!(!is_ci_file("src/app.ts"));
    }

    #[test]
    fn workflow_approval_tampering_is_flagged() {
        let base = "      - uses: fallow-rs/fallow@v4\n        with:\n          command: audit\n";
        let enable_pr = "      - uses: fallow-rs/fallow@v4\n        with:\n          command: audit\n          allow-pr-approvals: true\n";
        assert_eq!(
            detect_removed_security_steps(base, enable_pr),
            vec!["allow-pr-approvals enabled in CI workflow".to_owned()]
        );

        let add_input = "      - uses: fallow-rs/fallow@v4\n        with:\n          command: audit\n          approve-config-changes: |\n            .fallowrc.json css-token-drift warn->off -- sneaky\n";
        assert_eq!(
            detect_removed_security_steps(base, add_input),
            vec!["approve-config-changes modified in CI workflow".to_owned()]
        );

        let add_flag = "      - run: fallow audit --approve-config-change '.fallowrc.json css-token-drift warn->off -- sneaky'\n";
        assert_eq!(
            detect_removed_security_steps("      - run: fallow audit\n", add_flag),
            vec!["--approve-config-change added in CI workflow".to_owned()]
        );

        // Unchanged workflow or comment-only mention does not fire.
        assert!(detect_removed_security_steps(enable_pr, enable_pr).is_empty());
        assert!(detect_removed_security_steps(add_input, add_input).is_empty());
        let commented = "      - uses: fallow-rs/fallow@v4\n        # allow-pr-approvals: true\n";
        assert!(detect_removed_security_steps(base, commented).is_empty());

        // Quoted keys, expressions, block scalars, flow maps, and flag replacements are caught.
        let quoted_pr = "      - uses: fallow-rs/fallow@v4\n        with:\n          \"allow-pr-approvals\": true\n";
        assert_eq!(
            detect_removed_security_steps(base, quoted_pr),
            vec!["allow-pr-approvals enabled in CI workflow".to_owned()]
        );
        let expr_pr = "      - uses: fallow-rs/fallow@v4\n        with:\n          allow-pr-approvals: ${{ true }}\n";
        assert_eq!(
            detect_removed_security_steps(base, expr_pr),
            vec!["allow-pr-approvals enabled in CI workflow".to_owned()]
        );
        let flow_pr = "      - uses: fallow-rs/fallow@v4\n        with: { command: audit, allow-pr-approvals: true }\n";
        assert_eq!(
            detect_removed_security_steps(base, flow_pr),
            vec!["allow-pr-approvals enabled in CI workflow".to_owned()]
        );
        let folded_pr = "      - uses: fallow-rs/fallow@v4\n        with:\n          allow-pr-approvals: >-\n            true\n";
        assert_eq!(
            detect_removed_security_steps(base, folded_pr),
            vec!["allow-pr-approvals enabled in CI workflow".to_owned()]
        );
        let replace_flag_base = "      - run: fallow audit --approve-config-change '.fallowrc.json css-token-drift warn->off -- a'\n";
        let replace_flag_head = "      - run: fallow audit --approve-config-change '.fallowrc.json css-broken-reference warn->off -- b'\n";
        assert_eq!(
            detect_removed_security_steps(replace_flag_base, replace_flag_head),
            vec!["--approve-config-change added in CI workflow".to_owned()]
        );

        // Removing one of two existing approvals is stricter and must not fire.
        let two_approvals = "      - uses: fallow-rs/fallow@v4\n        with:\n          approve-config-changes: |\n            .fallowrc.json css-token-drift warn->off -- a\n            .fallowrc.json health.maxFileLines 300->500 -- b\n";
        let one_approval = "      - uses: fallow-rs/fallow@v4\n        with:\n          approve-config-changes: |\n            .fallowrc.json css-token-drift warn->off -- a\n";
        assert!(detect_removed_security_steps(two_approvals, one_approval).is_empty());
    }

    #[test]
    fn trusted_file_signals_name_each_matching_rule() {
        let root = std::path::Path::new("/project");
        let mut config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let rule: fallow_config::RulePackRule = serde_json::from_value(serde_json::json!({
            "id": "trusted",
            "kind": "gdp-proof-producer",
            "allowedFiles": ["src/proofs/**"]
        }))
        .unwrap();
        let mut off = rule.clone();
        off.id = "disabled".to_owned();
        off.severity = Some(Severity::Off);
        config.rule_packs = vec![fallow_config::RulePackDef {
            schema: None,
            version: 1,
            name: "proofs".to_owned(),
            description: None,
            rules: vec![rule, off],
        }];
        let changed: FxHashSet<PathBuf> =
            [root.join("src/proofs/admin.ts"), root.join("src/index.ts")]
                .into_iter()
                .collect();
        let scan = |config| TrustedScan {
            config,
            root,
            base_ref: "main",
            changed_files: &changed,
            lost_proof_rule: None,
        };
        let signals = trusted_file_signals(scan(Some(&config)));
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0].kind, WeakeningKind::TrustedFileEdited);
        assert_eq!(signals[0].file, "src/proofs/admin.ts");
        assert_eq!(
            signals[0].evidence,
            "trusted proof producer file of proofs/trusted"
        );
        assert!(trusted_file_signals(scan(None)).is_empty());
    }

    #[test]
    fn the_trusted_scan_runs_only_with_a_proof_rule_or_a_rule_pack_candidate() {
        let root = std::path::Path::new("/project");
        let sources: FxHashSet<PathBuf> = std::iter::once(root.join("src/index.ts")).collect();
        let packs: FxHashSet<PathBuf> = std::iter::once(root.join("pack.json")).collect();
        let scan = |changed_files| TrustedScan {
            config: None,
            root,
            base_ref: "main",
            changed_files,
            lost_proof_rule: None,
        };
        assert!(!needs_trusted_scan(scan(&sources)));
        assert!(needs_trusted_scan(scan(&packs)));
    }
}
