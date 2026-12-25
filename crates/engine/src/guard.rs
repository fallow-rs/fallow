//! Typed guard report assembly for pre-edit architecture guidance.

use std::fmt;
use std::path::{Component, Path};

use fallow_config::{
    BannedDependencyWorkspaceIndex, CompiledBannedDependencies, ConfigGlobs,
    ResolvedBoundaryConfig, ResolvedConfig, RulePackRule, RulePackRuleKind, Severity,
    discover_workspaces_with_config, load_dir_package_json,
};
use fallow_types::guard::{
    GuardBoundary, GuardFileReport, GuardPolicyRule, GuardReport, GuardSeverities, GuardZone,
};
use fallow_types::suppress::BANNED_DEPENDENCIES_PACK;
use rustc_hash::FxHashSet;

/// Error returned when a guard target cannot be represented safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardError {
    /// The requested target is outside the resolved project root.
    OutsideRoot(String),
}

impl fmt::Display for GuardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutsideRoot(path) => write!(f, "guard target is outside project root: {path}"),
        }
    }
}

impl std::error::Error for GuardError {}

/// Build a typed guard report for one or more target files.
///
/// Paths may be project-relative or absolute under `config.root`. Returned
/// paths are project-root-relative and use forward slashes.
///
/// # Errors
///
/// Returns [`GuardError::OutsideRoot`] for absolute paths outside the project
/// root or relative paths containing parent-directory traversal.
pub fn build_guard_report(
    config: &ResolvedConfig,
    files: &[String],
) -> Result<GuardReport, GuardError> {
    let scopes = compile_rule_scopes(config);
    let banned_deps = CompiledBannedDependencies::compile(&config.banned_dependencies);
    let ws_index = (!banned_deps.is_empty()).then(|| {
        let workspaces = discover_workspaces_with_config(
            &config.root,
            &config.ignore_patterns,
            &config.workspace_patterns,
            &config.ignore_workspaces,
        )
        .map(|(workspaces, _)| workspaces)
        .unwrap_or_default();
        let root_name = load_dir_package_json(&config.root).and_then(|pkg| pkg.name);
        BannedDependencyWorkspaceIndex::new(&config.root, root_name, &workspaces)
    });
    let mut reports = Vec::with_capacity(files.len());
    for file in files {
        reports.push(build_file_report(
            config,
            &scopes,
            &banned_deps,
            ws_index.as_ref(),
            file,
        )?);
    }
    Ok(GuardReport { files: reports })
}

fn build_file_report(
    config: &ResolvedConfig,
    scopes: &[RuleScope<'_>],
    banned_deps: &CompiledBannedDependencies,
    ws_index: Option<&BannedDependencyWorkspaceIndex>,
    input: &str,
) -> Result<GuardFileReport, GuardError> {
    let rel_path = normalize_target_path(config, input)?;
    let full_path = config.root.join(&rel_path);
    let is_manifest = is_package_json_manifest(&full_path);
    let rules = config.resolve_rules_for_path(&full_path);
    let zone_name = config.boundaries.classify_zone(&rel_path);
    let zone = zone_name.and_then(|name| guard_zone(&config.boundaries, name));
    let boundary = guard_boundary(&config.boundaries, &rel_path, zone_name);
    let mut policy_rules = guard_policy_rules(scopes, &rel_path, zone_name, rules.policy_violation);
    policy_rules.extend(guard_custom_rules(
        config,
        &rel_path,
        rules.policy_violation,
    ));
    let banned_rules = guard_banned_dependency_rules(
        config,
        banned_deps,
        ws_index,
        &full_path,
        &rel_path,
        zone_name,
    );
    let has_manifest_banned = is_manifest && !banned_rules.is_empty();
    policy_rules.extend(banned_rules);
    let notes = guard_notes(
        config,
        zone_name,
        boundary.coverage_required,
        has_manifest_banned,
    );

    Ok(GuardFileReport {
        exists: full_path.exists(),
        boundary,
        policy_rules,
        severities: GuardSeverities {
            boundary_violation: rules.boundary_violation.to_string(),
            boundary_coverage: rules.boundary_coverage.to_string(),
            boundary_call_violation: rules.boundary_call_violation.to_string(),
            policy_violation: rules.policy_violation.to_string(),
        },
        path: rel_path,
        zone,
        notes,
    })
}

fn normalize_target_path(config: &ResolvedConfig, input: &str) -> Result<String, GuardError> {
    let normalized = input.replace('\\', "/");
    let path = Path::new(&normalized);
    if looks_windows_absolute(&normalized) && !path.is_absolute() {
        return Err(GuardError::OutsideRoot(input.to_string()));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(GuardError::OutsideRoot(input.to_string()));
    }

    let canonical_root = std::fs::canonicalize(&config.root)
        .map_err(|_| GuardError::OutsideRoot(input.to_string()))?;
    let relative = if path.is_absolute() {
        strip_root_prefix(path, &config.root, &canonical_root)
            .ok_or_else(|| GuardError::OutsideRoot(input.to_string()))?
    } else {
        path
    };
    let rel_path = normalize_relative_path(relative, input)?;

    let candidate = canonical_root.join(&rel_path);
    if fallow_io::path_guard::outside_link(&canonical_root, &candidate).is_some() {
        return Err(GuardError::OutsideRoot(input.to_string()));
    }

    Ok(rel_path)
}

fn strip_root_prefix<'a>(path: &'a Path, root: &Path, canonical_root: &Path) -> Option<&'a Path> {
    if let Ok(rel) = path.strip_prefix(root) {
        return Some(rel);
    }
    if let Ok(rel) = path.strip_prefix(canonical_root) {
        return Some(rel);
    }
    let ancestors: Vec<&Path> = path.ancestors().collect();
    for ancestor in ancestors.into_iter().rev() {
        if std::fs::canonicalize(ancestor).ok().as_deref() == Some(canonical_root) {
            return path.strip_prefix(ancestor).ok();
        }
    }
    None
}

fn looks_windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3 && bytes[1] == b':' && bytes[2] == b'/'
}

fn normalize_relative_path(path: &Path, original: &str) -> Result<String, GuardError> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().replace('\\', "/")),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(GuardError::OutsideRoot(original.to_string()));
            }
        }
    }
    Ok(parts.join("/"))
}

fn guard_zone(boundaries: &ResolvedBoundaryConfig, name: &str) -> Option<GuardZone> {
    boundaries
        .zones
        .iter()
        .find(|zone| zone.name == name)
        .map(|zone| GuardZone {
            name: zone.name.clone(),
            patterns: zone.patterns.clone(),
        })
}

fn guard_boundary(
    boundaries: &ResolvedBoundaryConfig,
    rel_path: &str,
    zone_name: Option<&str>,
) -> GuardBoundary {
    let configured = boundaries_configured(boundaries);
    let coverage_required = zone_name.is_none()
        && boundaries.coverage.require_all_files
        && !boundaries.allows_unmatched(rel_path);

    let Some(zone_name) = zone_name else {
        return GuardBoundary {
            configured,
            unrestricted: true,
            allowed_zones: Vec::new(),
            allowed_type_only_zones: Vec::new(),
            forbidden_calls: Vec::new(),
            coverage_required,
        };
    };

    let forbidden_calls = boundaries
        .calls_forbidden_by_zone
        .get(zone_name)
        .cloned()
        .unwrap_or_default();
    let Some(rule) = boundaries
        .rules
        .iter()
        .find(|rule| rule.from_zone == zone_name)
    else {
        return GuardBoundary {
            configured,
            unrestricted: true,
            allowed_zones: Vec::new(),
            allowed_type_only_zones: Vec::new(),
            forbidden_calls,
            coverage_required,
        };
    };

    let mut allowed_zones = vec![zone_name.to_string()];
    allowed_zones.extend(rule.allowed_zones.iter().cloned());
    allowed_zones.sort();
    allowed_zones.dedup();

    GuardBoundary {
        configured,
        unrestricted: false,
        allowed_zones,
        allowed_type_only_zones: rule.allow_type_only_zones.clone(),
        forbidden_calls,
        coverage_required,
    }
}

fn guard_notes(
    config: &ResolvedConfig,
    zone_name: Option<&str>,
    coverage_required: bool,
    has_manifest_banned: bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    if boundaries_configured(&config.boundaries) && zone_name.is_none() {
        notes.push(
            "Files outside every zone are unrestricted for import and call checks.".to_string(),
        );
        if coverage_required {
            notes.push(
                "boundaries.coverage.requireAllFiles is enabled: reachable files with no zone are reported as boundary-coverage violations."
                    .to_string(),
            );
        }
    }
    if !boundaries_configured(&config.boundaries)
        && config.rule_packs.is_empty()
        && config.banned_dependencies.is_empty()
        && !config.has_custom_rules()
    {
        notes.push(
            "No boundary zones, rule packs, bannedDependencies, or customRules are configured."
                .to_string(),
        );
    }
    if has_manifest_banned {
        notes.push(
            "package.json cannot use inline suppression comments; use allowWorkspaces, exclude, or sections under bannedDependencies to exempt a manifest."
                .to_string(),
        );
    }
    if zone_name.is_some() {
        notes.push("Same-zone imports are always allowed.".to_string());
    }
    notes
}

fn is_package_json_manifest(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some("package.json")
}

fn guard_banned_dependency_rules(
    config: &ResolvedConfig,
    banned_deps: &CompiledBannedDependencies,
    ws_index: Option<&BannedDependencyWorkspaceIndex>,
    full_path: &Path,
    rel_path: &str,
    zone: Option<&str>,
) -> Vec<GuardPolicyRule> {
    let Some(ws_index) = ws_index else {
        return Vec::new();
    };
    let is_manifest = is_package_json_manifest(full_path);
    if is_manifest && !ws_index.is_checked_manifest(rel_path) {
        return Vec::new();
    }
    let (owner_name, owner_rel_root) = ws_index.owner_of(full_path);
    let in_scope = banned_deps.rules_in_scope(rel_path, zone, owner_name, owner_rel_root);
    in_scope
        .into_iter()
        .filter_map(|index| banned_deps.rules().get(index))
        .filter(|rule| !is_manifest || rule.pattern.applies_to_manifest())
        .filter_map(|rule| {
            let severity = rule.effective_severity(config, full_path);
            if severity == Severity::Off {
                return None;
            }
            let mut parts: Vec<String> = Vec::new();
            if let Some(msg) = &rule.message {
                parts.push(msg.clone());
            }
            if is_manifest && !rule.rule.sections.is_empty() {
                let names: Vec<&str> = rule.rule.sections.iter().map(|s| s.as_str()).collect();
                parts.push(format!("Applies to sections: {}.", names.join(", ")));
            }
            if !is_manifest && rule.rule.ignore_type_only {
                parts.push("Type-only imports are ignored.".to_owned());
            }
            let message = (!parts.is_empty()).then(|| parts.join(" "));
            Some(GuardPolicyRule {
                pack: BANNED_DEPENDENCIES_PACK.to_owned(),
                rule_id: rule.key.clone(),
                kind: "banned-dependency".to_owned(),
                patterns: vec![rule.key.clone()],
                allowed_names: Vec::new(),
                denied_names: Vec::new(),
                match_subpaths: None,
                allowed_files: Vec::new(),
                proof_kinds: Vec::new(),
                message,
                severity: severity.to_string(),
                suppress_token: format!("policy-violation:{BANNED_DEPENDENCIES_PACK}/{}", rule.key),
            })
        })
        .collect()
}

fn boundaries_configured(boundaries: &ResolvedBoundaryConfig) -> bool {
    !boundaries.zones.is_empty() || !boundaries.logical_groups.is_empty()
}

fn guard_policy_rules(
    scopes: &[RuleScope<'_>],
    rel_path: &str,
    zone: Option<&str>,
    master_severity: fallow_config::Severity,
) -> Vec<GuardPolicyRule> {
    if master_severity == fallow_config::Severity::Off {
        return Vec::new();
    }

    scopes
        .iter()
        .filter(|scope| {
            compiled_scope_applies(&scope.files, &scope.exclude, &scope.zones, rel_path, zone)
        })
        .filter_map(|scope| guard_policy_rule(scope.pack, scope.rule, master_severity))
        .collect()
}

fn guard_custom_rules(
    config: &ResolvedConfig,
    rel_path: &str,
    master_severity: fallow_config::Severity,
) -> Vec<GuardPolicyRule> {
    if master_severity == fallow_config::Severity::Off {
        return Vec::new();
    }
    let Some(code) = &config.code else {
        return Vec::new();
    };
    if code.manifest.rules.is_empty() {
        return Vec::new();
    }
    let below_base = config.path_below_config_base();
    code.manifest
        .rules
        .iter()
        .filter_map(|rule| {
            let severity = rule.severity.unwrap_or(master_severity);
            if severity == fallow_config::Severity::Off {
                return None;
            }
            let files = ConfigGlobs::compile(&below_base, &rule.files);
            let exclude = ConfigGlobs::compile(&below_base, &rule.exclude);
            if (!files.is_empty() && !files.is_match(rel_path)) || exclude.is_match(rel_path) {
                return None;
            }
            Some(GuardPolicyRule {
                pack: rule.namespace.clone(),
                rule_id: rule.id.clone(),
                kind: "custom".to_owned(),
                patterns: rule.files.clone(),
                allowed_names: Vec::new(),
                denied_names: Vec::new(),
                match_subpaths: None,
                allowed_files: Vec::new(),
                proof_kinds: Vec::new(),
                message: None,
                severity: severity.to_string(),
                suppress_token: format!("policy-violation:{}/{}", rule.namespace, rule.id),
            })
        })
        .collect()
}

/// One rule-pack rule with its file and zone scope compiled once per report.
struct RuleScope<'a> {
    pack: &'a str,
    rule: &'a RulePackRule,
    files: ConfigGlobs,
    exclude: ConfigGlobs,
    zones: FxHashSet<String>,
}

fn compile_rule_scopes(config: &ResolvedConfig) -> Vec<RuleScope<'_>> {
    let below_base = &config.path_below_config_base();
    config
        .rule_packs
        .iter()
        .flat_map(|pack| {
            pack.rules.iter().map(move |rule| RuleScope {
                pack: pack.name.as_str(),
                rule,
                files: ConfigGlobs::compile(below_base, &rule.files),
                exclude: ConfigGlobs::compile(below_base, &rule.exclude),
                zones: rule.zones.iter().cloned().collect(),
            })
        })
        .collect()
}

fn compiled_scope_applies(
    files: &ConfigGlobs,
    exclude: &ConfigGlobs,
    zones: &FxHashSet<String>,
    relative: &str,
    zone: Option<&str>,
) -> bool {
    (files.is_empty() || files.is_match(relative))
        && !exclude.is_match(relative)
        && (zones.is_empty() || zone.is_some_and(|zone| zones.contains(zone)))
}

fn guard_policy_rule(
    pack: &str,
    rule: &RulePackRule,
    master_severity: fallow_config::Severity,
) -> Option<GuardPolicyRule> {
    let severity = rule.severity.unwrap_or(master_severity);
    if severity == fallow_config::Severity::Off {
        return None;
    }

    Some(GuardPolicyRule {
        pack: pack.to_string(),
        rule_id: rule.id.clone(),
        kind: rule.kind.as_str().to_string(),
        patterns: rule_patterns(rule),
        allowed_names: rule.allow_names.clone(),
        denied_names: rule.deny_names.clone(),
        match_subpaths: (rule.kind == RulePackRuleKind::BannedImport && !rule.match_subpaths)
            .then_some(false),
        allowed_files: rule.allowed_files.clone(),
        proof_kinds: rule.proof_kinds.clone(),
        message: rule.message.clone(),
        severity: severity.to_string(),
        suppress_token: format!("policy-violation:{pack}/{}", rule.id),
    })
}

fn rule_patterns(rule: &RulePackRule) -> Vec<String> {
    match rule.kind {
        RulePackRuleKind::BannedCall => rule.callees.clone(),
        RulePackRuleKind::BannedImport => rule.specifiers.clone(),
        RulePackRuleKind::BannedEffect => rule
            .effects
            .iter()
            .map(|effect| effect.as_str().to_string())
            .collect(),
        RulePackRuleKind::BannedExport => rule.exports.clone(),
        RulePackRuleKind::GdpProofProducer | RulePackRuleKind::ProofProducer => rule
            .proof_factories()
            .iter()
            .map(fallow_config::RulePackSymbol::label)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::{
        BoundaryCallsConfig, BoundaryConfig, BoundaryCoverageConfig, BoundaryRule, BoundaryZone,
        EffectKind, FallowConfig, ForbiddenCallRule, ForbiddenCallee, OutputFormat, RulePackDef,
        RulePackRule, RulePackRuleKind, RulesConfig, Severity,
    };
    use std::fs;

    fn rule(id: &str, kind: RulePackRuleKind) -> RulePackRule {
        RulePackRule {
            id: id.to_string(),
            kind,
            callees: Vec::new(),
            specifiers: Vec::new(),
            allow_names: Vec::new(),
            deny_names: Vec::new(),
            match_subpaths: true,
            effects: Vec::new(),
            exports: Vec::new(),
            factories: Vec::new(),
            allowed_files: Vec::new(),
            unique_kinds: None,
            strict_provenance: false,
            no_exported_provers: None,
            no_proof_forging: None,
            proof_types: Vec::new(),
            proof_kinds: Vec::new(),
            ignore_type_only: false,
            files: Vec::new(),
            exclude: Vec::new(),
            zones: Vec::new(),
            message: None,
            severity: None,
        }
    }

    fn pack(rules: Vec<RulePackRule>) -> RulePackDef {
        RulePackDef {
            schema: None,
            version: 1,
            name: "team-policy".to_string(),
            description: None,
            rules,
        }
    }

    #[test]
    fn scope_glob_single_star_stays_within_one_segment() {
        let globs = ConfigGlobs::compile(Path::new(""), &["src/*.ts".to_string()]);
        assert!(globs.is_match("src/a.ts"));
        assert!(!globs.is_match("src/nested/a.ts"));
    }

    fn resolve(root: &Path, configure: impl FnOnce(&mut FallowConfig)) -> ResolvedConfig {
        let mut config = FallowConfig {
            rules: RulesConfig {
                policy_violation: Severity::Warn,
                ..RulesConfig::default()
            },
            ..FallowConfig::default()
        };
        configure(&mut config);
        config.resolve(root.to_path_buf(), OutputFormat::Json, 1, true, true, None)
    }

    #[test]
    fn zoned_file_reports_allow_rule_and_forbidden_call() {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(temp.path().join("src/domain")).expect("create dir");
        fs::write(temp.path().join("src/domain/user.ts"), "").expect("write file");
        let config = resolve(temp.path(), |config| {
            config.boundaries = BoundaryConfig {
                zones: vec![
                    BoundaryZone {
                        name: "domain".to_string(),
                        patterns: vec!["src/domain/**".to_string()],
                        auto_discover: Vec::new(),
                        root: None,
                        public_files: vec![],
                    },
                    BoundaryZone {
                        name: "shared".to_string(),
                        patterns: vec!["src/shared/**".to_string()],
                        auto_discover: Vec::new(),
                        root: None,
                        public_files: vec![],
                    },
                ],
                rules: vec![BoundaryRule {
                    from: "domain".to_string(),
                    allow: vec!["shared".to_string()],
                    allow_type_only: vec!["ui".to_string()],
                }],
                calls: BoundaryCallsConfig {
                    forbidden: vec![ForbiddenCallRule {
                        from: "domain".to_string(),
                        callee: ForbiddenCallee::Single("child_process.*".to_string()),
                    }],
                },
                ..BoundaryConfig::default()
            };
        });

        let report =
            build_guard_report(&config, &["src/domain/user.ts".to_string()]).expect("report");
        let file = &report.files[0];

        assert!(file.exists);
        assert_eq!(
            file.zone.as_ref().map(|zone| zone.name.as_str()),
            Some("domain")
        );
        assert!(!file.boundary.unrestricted);
        assert_eq!(file.boundary.allowed_zones, vec!["domain", "shared"]);
        assert_eq!(file.boundary.allowed_type_only_zones, vec!["ui"]);
        assert_eq!(file.boundary.forbidden_calls, vec!["child_process.*"]);
        assert!(file.notes.iter().any(|note| note.contains("Same-zone")));
    }

    fn required_coverage_config(root: &Path) -> ResolvedConfig {
        resolve(root, |config| {
            config.boundaries = BoundaryConfig {
                zones: vec![BoundaryZone {
                    name: "domain".to_string(),
                    patterns: vec!["src/domain/**".to_string()],
                    auto_discover: Vec::new(),
                    root: None,
                    public_files: vec![],
                }],
                coverage: BoundaryCoverageConfig {
                    require_all_files: true,
                    allow_unmatched: vec!["src/generated/**".to_string()],
                },
                ..BoundaryConfig::default()
            };
        })
    }

    #[test]
    fn unzoned_file_reports_required_coverage() {
        let temp = tempfile::tempdir().expect("tempdir");
        let config = required_coverage_config(temp.path());

        let report =
            build_guard_report(&config, &["src/ui/button.ts".to_string()]).expect("report");
        let file = &report.files[0];

        assert!(file.zone.is_none());
        assert!(file.boundary.unrestricted);
        assert!(file.boundary.coverage_required);
        assert!(
            file.notes
                .iter()
                .any(|note| note.contains("outside every zone"))
        );

        let allowed =
            build_guard_report(&config, &["src/generated/client.ts".to_string()]).expect("report");
        assert!(!allowed.files[0].boundary.coverage_required);
    }

    #[test]
    fn required_coverage_notes_state_the_requirement() {
        let temp = tempfile::tempdir().expect("tempdir");
        let config = required_coverage_config(temp.path());

        let report =
            build_guard_report(&config, &["src/ui/button.ts".to_string()]).expect("report");
        let notes = &report.files[0].notes;

        assert!(
            notes
                .iter()
                .any(|note| note.contains("requireAllFiles") && note.contains("boundary-coverage")),
            "unzoned file under required coverage must state the requirement: {notes:?}"
        );
        assert!(
            !notes
                .iter()
                .any(|note| note.contains("unrestricted for boundary checks")),
            "the unrestricted note must not claim to cover the coverage check: {notes:?}"
        );

        let allowed =
            build_guard_report(&config, &["src/generated/client.ts".to_string()]).expect("report");
        assert!(
            !allowed.files[0]
                .notes
                .iter()
                .any(|note| note.contains("requireAllFiles")),
            "allowUnmatched paths must not state a coverage requirement"
        );
    }

    #[test]
    fn pack_rule_scope_filters_policy_rules() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut domain_rule = rule("pure-domain", RulePackRuleKind::BannedEffect);
        domain_rule.effects = vec![EffectKind::Network];
        domain_rule.files = vec!["src/domain/**".to_string()];
        let mut excluded_rule = rule("no-generated-process", RulePackRuleKind::BannedCall);
        excluded_rule.callees = vec!["child_process.*".to_string()];
        excluded_rule.exclude = vec!["src/domain/**".to_string()];
        let mut config = resolve(temp.path(), |_| {});
        config.rule_packs = vec![pack(vec![domain_rule, excluded_rule])];

        let report =
            build_guard_report(&config, &["src/domain/user.ts".to_string()]).expect("report");
        let rules = &report.files[0].policy_rules;

        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].rule_id, "pure-domain");
        assert_eq!(rules[0].kind, "banned-effect");
        assert_eq!(rules[0].patterns, vec!["network"]);
        assert_eq!(
            rules[0].suppress_token,
            "policy-violation:team-policy/pure-domain"
        );
        assert_eq!(rules[0].severity, "warn");
    }

    #[test]
    fn compiled_rule_scopes_match_individual_file_reports() {
        let temp = tempfile::tempdir().expect("tempdir");
        let mut config = resolve(temp.path(), |config| {
            config.boundaries = BoundaryConfig {
                zones: vec![
                    BoundaryZone {
                        name: "domain".to_string(),
                        patterns: vec!["src/domain/**".to_string()],
                        auto_discover: Vec::new(),
                        root: None,
                        public_files: vec![],
                    },
                    BoundaryZone {
                        name: "app".to_string(),
                        patterns: vec!["src/app/**".to_string()],
                        auto_discover: Vec::new(),
                        root: None,
                        public_files: vec![],
                    },
                ],
                ..BoundaryConfig::default()
            };
        });
        let mut domain_rule = rule("domain-only", RulePackRuleKind::BannedImport);
        domain_rule.files = vec!["src/domain/**".to_string()];
        domain_rule.exclude = vec!["src/domain/generated/**".to_string()];
        let mut app_rule = rule("app-zone", RulePackRuleKind::BannedCall);
        app_rule.zones = vec!["app".to_string()];
        let mut invalid_glob_rule = rule("invalid-glob", RulePackRuleKind::BannedExport);
        invalid_glob_rule.files = vec!["[".to_string()];
        config.rule_packs = vec![pack(vec![domain_rule, app_rule, invalid_glob_rule])];

        let files = vec![
            "src/domain/user.ts".to_string(),
            "src/domain/generated/client.ts".to_string(),
            "src/app/page.ts".to_string(),
            "src/other.ts".to_string(),
        ];
        let batch = build_guard_report(&config, &files).expect("batch report");
        let individual = files
            .iter()
            .flat_map(|file| {
                build_guard_report(&config, std::slice::from_ref(file))
                    .expect("individual report")
                    .files
            })
            .collect::<Vec<_>>();

        assert_eq!(
            serde_json::to_value(&batch.files).expect("serialize batch reports"),
            serde_json::to_value(&individual).expect("serialize individual reports")
        );
        let rule_ids = batch
            .files
            .iter()
            .map(|file| {
                file.policy_rules
                    .iter()
                    .map(|rule| rule.rule_id.as_str())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            rule_ids,
            vec![
                vec!["domain-only", "invalid-glob"],
                vec!["invalid-glob"],
                vec!["app-zone", "invalid-glob"],
                vec!["invalid-glob"],
            ]
        );
    }

    #[test]
    fn nonexistent_target_reports_exists_false() {
        let temp = tempfile::tempdir().expect("tempdir");
        let config = resolve(temp.path(), |_| {});

        let report = build_guard_report(&config, &["src/missing.ts".to_string()]).expect("report");

        assert_eq!(report.files[0].path, "src/missing.ts");
        assert!(!report.files[0].exists);
    }

    #[test]
    fn guard_reports_banned_import_denied_names_and_match_subpaths() {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(temp.path().join("src")).expect("create src");
        fs::write(temp.path().join("src/index.ts"), "export const a = 1;\n").expect("write");

        let mut banned = rule("no-effect-root-sync", RulePackRuleKind::BannedImport);
        banned.specifiers = vec!["effect".to_string()];
        banned.deny_names = vec!["runSync".to_string()];
        banned.match_subpaths = false;
        let mut config = resolve(temp.path(), |_| {});
        config.rule_packs = vec![pack(vec![banned])];

        let report = build_guard_report(&config, &["src/index.ts".to_string()]).expect("report");
        assert_eq!(report.files[0].policy_rules.len(), 1);
        let policy = &report.files[0].policy_rules[0];
        assert_eq!(policy.patterns, vec!["effect"]);
        assert_eq!(policy.denied_names, vec!["runSync"]);
        assert_eq!(policy.match_subpaths, Some(false));
    }

    #[test]
    fn path_outside_root_errors() {
        let temp = tempfile::tempdir().expect("tempdir");
        let config = resolve(temp.path(), |_| {});

        let err = build_guard_report(&config, &["../outside.ts".to_string()]).unwrap_err();

        assert!(matches!(err, GuardError::OutsideRoot(_)));
    }

    #[test]
    fn uncanonicalizable_root_fails_closed() {
        let temp = tempfile::tempdir().expect("tempdir");
        let missing_root = temp.path().join("does-not-exist");
        let config = resolve(&missing_root, |_| {});

        let err = build_guard_report(&config, &["src/a.ts".to_string()]).unwrap_err();

        assert!(matches!(err, GuardError::OutsideRoot(_)));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_root_alias_and_outward_symlinks_are_handled_safely() {
        use std::os::unix::fs::symlink;

        let outer = tempfile::tempdir().expect("tempdir");
        let project = outer.path().join("project");
        let alias = outer.path().join("project-link");
        let outside = outer.path().join("outside");
        fs::create_dir_all(project.join("src/domain")).expect("create domain dir");
        fs::write(project.join("src/domain/user.ts"), "").expect("write user");
        fs::create_dir_all(outside.join("src")).expect("create outside dir");
        fs::write(outside.join("src/a.ts"), "").expect("write outside file");
        symlink(&project, &alias).expect("symlink root alias");
        symlink(outside.join("src"), project.join("away")).expect("symlink outward dir");
        symlink(outside.join("src/a.ts"), project.join("src/ext.ts"))
            .expect("symlink outward file");
        symlink(
            outside.join("src/missing.ts"),
            project.join("src/dangling.ts"),
        )
        .expect("symlink dangling");

        let canonical_project = fs::canonicalize(&project).expect("canonicalize project");
        let config = resolve(&canonical_project, |_| {});

        let existing = alias
            .join("src/domain/user.ts")
            .to_string_lossy()
            .into_owned();
        let future = alias
            .join("src/domain/new/z.ts")
            .to_string_lossy()
            .into_owned();
        let report = build_guard_report(&config, &[existing, future]).expect("alias report");
        assert_eq!(report.files[0].path, "src/domain/user.ts");
        assert!(report.files[0].exists);
        assert_eq!(report.files[1].path, "src/domain/new/z.ts");
        assert!(!report.files[1].exists);

        for escaped in [
            "away/a.ts".to_string(),
            "away/new.ts".to_string(),
            "src/ext.ts".to_string(),
            "src/dangling.ts".to_string(),
            alias.join("away/a.ts").to_string_lossy().into_owned(),
        ] {
            let err = build_guard_report(&config, &[escaped]).unwrap_err();
            assert!(matches!(err, GuardError::OutsideRoot(_)));
        }
    }
}
