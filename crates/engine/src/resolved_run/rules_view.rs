//! Effective per-rule severities and finding-level exceptions for
//! `fallow config show --resolved`.

use std::collections::BTreeMap;

use fallow_config::{
    AnalysisSelection, AuditGate, CommandKind, FallowConfig, SEMANTIC_REFINABLE_KINDS, Severity,
};
use fallow_output::{ResolvedRuleView, RuleSeverityExceptionView};
use fallow_types::rules::{Rule, RuleSurface};

use super::ResolvedRun;

const AUDIT_ONLY_RULES: [Rule; 6] = [
    Rule::WeakenedTest,
    Rule::AddedSuppression,
    Rule::TestOnlyBranch,
    Rule::DivergedCloneSibling,
    Rule::AddedDependency,
    Rule::DroppedMappedColumn,
];

const COMPLEXITY_RULES: [Rule; 4] = [
    Rule::HighCyclomaticComplexity,
    Rule::HighCognitiveComplexity,
    Rule::HighCrapScore,
    Rule::LongFile,
];

const PRODUCTION_DISABLED_RULES: [Rule; 6] = [
    Rule::UnusedDevDependency,
    Rule::UnusedOptionalDependency,
    Rule::TestOnlyDependency,
    Rule::TestOnlyExport,
    Rule::TestOnlyFile,
    Rule::UnusedPackageImport,
];

struct RuleContext<'a> {
    run: &'a ResolvedRun,
    /// Loaded rule-pack severities, or `None` when rule packs were configured
    /// but no mode entry loaded them.
    rule_pack_severities: Option<Vec<Severity>>,
}

impl<'a> RuleContext<'a> {
    const fn command(&self) -> CommandKind {
        self.run.command
    }

    const fn config(&self) -> &'a FallowConfig {
        &self.run.file
    }

    fn dead_code_runs(&self) -> bool {
        *self.run.dead_code.selection.value() == AnalysisSelection::Run
    }

    fn duplication_runs(&self) -> bool {
        *self.run.duplication.selection.value() == AnalysisSelection::Run
    }

    fn health_runs(&self) -> bool {
        *self.run.health.selection.value() == AnalysisSelection::Run
    }

    fn dead_code_production(&self) -> bool {
        *self.run.dead_code.production.value()
    }

    fn type_aware_enabled(&self) -> bool {
        self.run
            .type_aware()
            .is_ok_and(|settings| *settings.enabled.value())
    }
}

impl ResolvedRun {
    /// Compute the effective severity and finding-level exceptions of each rule
    /// for this resolved run.
    pub(super) fn rules_view(&self) -> BTreeMap<String, ResolvedRuleView> {
        let ctx = RuleContext {
            run: self,
            rule_pack_severities: self.collect_rule_pack_severities(),
        };
        let mut out = BTreeMap::new();
        for &rule in Rule::ALL {
            if rule == Rule::SharedState {
                continue;
            }
            let code = rule.descriptor().code;
            let configured = self.file.rules.severity_for_kind(rule);
            let entry = resolve_rule_entry(&ctx, rule, configured);
            out.insert(code.to_owned(), entry);
        }
        out.insert(
            "introduced-clone-group".to_owned(),
            resolve_introduced_clone_group(&ctx),
        );
        out
    }

    fn collect_rule_pack_severities(&self) -> Option<Vec<Severity>> {
        let packs = self
            .off
            .as_ref()
            .or(self.on.as_ref())
            .map(|entry| entry.config.rule_packs.as_slice());
        let Some(packs) = packs else {
            return if self.file.rule_packs.is_empty() {
                Some(Vec::new())
            } else {
                None
            };
        };
        let mut severities = Vec::new();
        for pack in packs {
            for rule in &pack.rules {
                if let Some(sev) = rule.severity
                    && !severities.contains(&sev)
                {
                    severities.push(sev);
                }
            }
        }
        Some(severities)
    }
}

fn resolve_introduced_clone_group(ctx: &RuleContext<'_>) -> ResolvedRuleView {
    let configured = ctx.config().rules.introduced_clone_group;
    if ctx.command() != CommandKind::Audit {
        return disabled_or_same(configured, "reported only by fallow audit");
    }
    if !ctx.duplication_runs() {
        return disabled_or_same(configured, "duplication analysis does not run");
    }
    let mut exceptions = Vec::new();
    for entry in &ctx.config().overrides {
        if let Some(override_sev) = entry.rules.introduced_clone_group
            && override_sev != configured
        {
            exceptions.push(RuleSeverityExceptionView {
                when: format!("file matches overrides entry: {}", entry.files.join(", ")),
                severity: override_sev,
            });
        }
    }
    ResolvedRuleView {
        severity: configured,
        configured: None,
        reason: None,
        exceptions,
    }
}

fn disabled_or_same(configured: Severity, reason: &str) -> ResolvedRuleView {
    if configured == Severity::Off {
        ResolvedRuleView {
            severity: Severity::Off,
            configured: None,
            reason: None,
            exceptions: Vec::new(),
        }
    } else {
        ResolvedRuleView {
            severity: Severity::Off,
            configured: Some(configured),
            reason: Some(reason.to_owned()),
            exceptions: Vec::new(),
        }
    }
}

fn resolve_rule_entry(ctx: &RuleContext<'_>, rule: Rule, configured: Severity) -> ResolvedRuleView {
    if let Some(disabled) = command_scope_disable(ctx, rule, configured) {
        return disabled;
    }
    if let Some(disabled) = mode_or_threshold_disable(ctx, rule, configured) {
        return disabled;
    }

    let (severity, reason) = effective_severity_override(ctx, rule, configured);
    let mut exceptions = Vec::new();
    collect_rule_exceptions(ctx, rule, severity, &mut exceptions);

    ResolvedRuleView {
        severity,
        configured: (severity != configured).then_some(configured),
        reason,
        exceptions,
    }
}

fn command_scope_disable(
    ctx: &RuleContext<'_>,
    rule: Rule,
    configured: Severity,
) -> Option<ResolvedRuleView> {
    if AUDIT_ONLY_RULES.contains(&rule) && ctx.command() != CommandKind::Audit {
        return Some(disabled_or_same(
            configured,
            "reported only by fallow audit",
        ));
    }
    match rule.descriptor().surface() {
        Some(RuleSurface::Security) if ctx.command() != CommandKind::Security => Some(
            disabled_or_same(configured, "reported only by fallow security"),
        ),
        Some(RuleSurface::Architecture)
            if ctx.command() == CommandKind::DeadCode || !ctx.dead_code_runs() =>
        {
            Some(disabled_or_same(
                configured,
                "architecture rules do not run for this command",
            ))
        }
        Some(RuleSurface::DeadCode)
            if !(ctx.dead_code_runs()
                || (rule == Rule::StaleSuppression && ctx.duplication_runs())) =>
        {
            Some(disabled_or_same(
                configured,
                "dead-code analysis does not run",
            ))
        }
        Some(RuleSurface::Duplication) if !ctx.duplication_runs() => Some(disabled_or_same(
            configured,
            "duplication analysis does not run",
        )),
        Some(RuleSurface::Health) if !ctx.health_runs() => {
            Some(disabled_or_same(configured, "health analysis does not run"))
        }
        _ => None,
    }
}

fn mode_or_threshold_disable(
    ctx: &RuleContext<'_>,
    rule: Rule,
    configured: Severity,
) -> Option<ResolvedRuleView> {
    if ctx.dead_code_runs()
        && ctx.dead_code_production()
        && PRODUCTION_DISABLED_RULES.contains(&rule)
    {
        return Some(disabled_or_same(
            configured,
            "production mode disables this rule",
        ));
    }
    if ctx.dead_code_runs() && !ctx.dead_code_production() && rule == Rule::TypeOnlyDependency {
        return Some(disabled_or_same(
            configured,
            "reported only in production mode",
        ));
    }
    if ctx.health_runs()
        && rule == Rule::LongFile
        && !ctx.config().health.file_lines_check_enabled()
    {
        return Some(disabled_or_same(
            configured,
            "health.maxFileLines is not set",
        ));
    }
    if ctx.command() == CommandKind::Audit && rule == Rule::CodeDuplication {
        return Some(disabled_or_same(
            configured,
            "audit uses introduced-clone-group instead of code-duplication",
        ));
    }
    None
}

fn effective_severity_override(
    ctx: &RuleContext<'_>,
    rule: Rule,
    configured: Severity,
) -> (Severity, Option<String>) {
    if rule == Rule::PrivateTypeLeak
        && ctx.dead_code_runs()
        && ctx.type_aware_enabled()
        && configured == Severity::Off
        && !ctx.config().rules.private_type_leaks_configured
    {
        return (
            Severity::Warn,
            Some("type-aware analysis enables private-type-leak by default".to_owned()),
        );
    }
    (configured, None)
}

fn collect_rule_exceptions(
    ctx: &RuleContext<'_>,
    rule: Rule,
    severity: Severity,
    exceptions: &mut Vec<RuleSeverityExceptionView>,
) {
    let mut promotes_class_member = false;
    if rule == Rule::UnusedClassMember
        && ctx.dead_code_runs()
        && ctx.type_aware_enabled()
        && severity == Severity::Warn
        && !ctx.config().rules.unused_class_members_configured
    {
        promotes_class_member = true;
        exceptions.push(RuleSeverityExceptionView {
            when: "finding has complete type-aware evidence without reachability caveats"
                .to_owned(),
            severity: Severity::Error,
        });
    }

    if ctx.dead_code_runs()
        && ctx.type_aware_enabled()
        && SEMANTIC_REFINABLE_KINDS.contains(&rule)
        && (severity == Severity::Error || promotes_class_member)
    {
        exceptions.push(RuleSeverityExceptionView {
            when: "type-aware companion is unavailable".to_owned(),
            severity: Severity::Warn,
        });
    }

    if rule == Rule::StaleSuppression
        && !ctx.dead_code_runs()
        && ctx.duplication_runs()
        && severity != Severity::Off
    {
        exceptions.push(RuleSeverityExceptionView {
            when: "suppression marker is not for code-duplication while dead-code analysis does not run"
                .to_owned(),
            severity: Severity::Off,
        });
    }

    collect_override_exceptions(ctx, rule, severity, exceptions);

    if rule == Rule::PolicyViolation && severity != Severity::Off {
        collect_policy_exceptions(ctx, severity, exceptions);
    }

    if ctx.command() == CommandKind::Audit {
        collect_audit_exceptions(ctx, rule, severity, exceptions);
    }
}

fn collect_override_exceptions(
    ctx: &RuleContext<'_>,
    rule: Rule,
    severity: Severity,
    exceptions: &mut Vec<RuleSeverityExceptionView>,
) {
    for entry in &ctx.config().overrides {
        if let Some(override_sev) = entry.rules.severity_for_kind(rule)
            && override_sev != severity
        {
            exceptions.push(RuleSeverityExceptionView {
                when: format!("file matches overrides entry: {}", entry.files.join(", ")),
                severity: override_sev,
            });
        }
    }
}

fn collect_policy_exceptions(
    ctx: &RuleContext<'_>,
    severity: Severity,
    exceptions: &mut Vec<RuleSeverityExceptionView>,
) {
    if !ctx.config().banned_dependencies.is_empty() {
        let has_default_banned = ctx
            .config()
            .banned_dependencies
            .entries
            .values()
            .any(|entry| entry.severity().is_none());
        if has_default_banned && severity != Severity::Error {
            exceptions.push(RuleSeverityExceptionView {
                when: "banned dependency without an explicit entry severity".to_owned(),
                severity: Severity::Error,
            });
        }
        let mut explicit_sevs = Vec::new();
        for entry in ctx.config().banned_dependencies.entries.values() {
            if let Some(entry_sev) = entry.severity()
                && entry_sev != severity
                && !explicit_sevs.contains(&entry_sev)
            {
                explicit_sevs.push(entry_sev);
            }
        }
        for entry_sev in explicit_sevs {
            exceptions.push(RuleSeverityExceptionView {
                when: "banned dependency with an explicit entry severity".to_owned(),
                severity: entry_sev,
            });
        }
    }

    match &ctx.rule_pack_severities {
        Some(severities) => {
            for &pack_sev in severities {
                if pack_sev != severity {
                    exceptions.push(RuleSeverityExceptionView {
                        when: "rule pack defines its own rule severity".to_owned(),
                        severity: pack_sev,
                    });
                }
            }
        }
        None if severity != Severity::Error => {
            exceptions.push(RuleSeverityExceptionView {
                when: "rule pack can define its own rule severity".to_owned(),
                severity: Severity::Error,
            });
        }
        None => {}
    }
}

fn collect_audit_exceptions(
    ctx: &RuleContext<'_>,
    rule: Rule,
    severity: Severity,
    exceptions: &mut Vec<RuleSeverityExceptionView>,
) {
    let gate_test_files = ctx.config().audit.gate_test_files.unwrap_or(false);
    if ctx.health_runs()
        && COMPLEXITY_RULES.contains(&rule)
        && severity == Severity::Error
        && !gate_test_files
    {
        exceptions.push(RuleSeverityExceptionView {
            when: "finding is in a test file and audit.gateTestFiles is off".to_owned(),
            severity: Severity::Warn,
        });
    }
    if ctx.health_runs()
        && rule == Rule::HighCrapScore
        && severity == Severity::Error
        && ctx.config().audit.gate == AuditGate::NewOnly
    {
        exceptions.push(RuleSeverityExceptionView {
            when: "new-only gate finding has only an estimated CRAP score".to_owned(),
            severity: Severity::Warn,
        });
    }
    if rule == Rule::WeakenedTest && severity != Severity::Error {
        if severity == Severity::Off {
            exceptions.push(RuleSeverityExceptionView {
                when: "base config sets weakened-test to warn".to_owned(),
                severity: Severity::Warn,
            });
        }
        exceptions.push(RuleSeverityExceptionView {
            when: "base config sets weakened-test to error".to_owned(),
            severity: Severity::Error,
        });
    }
}
