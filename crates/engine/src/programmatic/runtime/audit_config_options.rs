//! The options of a typed audit, resolved against the `audit` config section.

use crate::programmatic::AuditOptions;

/// Resolve the options against the `audit` config section with the
/// precedence of `fallow audit`. `gate`, `fail_on_findings` and `css_deep`
/// win over the config, as `--gate`, `--fail-on-findings` /
/// `--no-fail-on-findings` and `--css-deep` / `--no-css-deep` do. `css` can only turn
/// styling off, as `--no-css` does: the CLI has no flag that overrides
/// `audit.css: false`. [`fallow_config::plan_run`] decides the three domains:
/// the option wins, then the `audit` key, then `duplication.enabled`.
///
/// The destructure names every field, so a new `audit` key does not compile
/// until the typed route applies it, rejects it, or states why it does not
/// apply.
pub(super) fn options_with_audit_config(
    options: &AuditOptions,
    config: &fallow_config::AuditConfig,
    duplication: &fallow_config::DuplicationConfig,
) -> AuditOptions {
    let fallow_config::AuditConfig {
        gate,
        worsened,
        // The health pass reads the margins from the resolved head config.
        worsened_tolerance: _,
        fail_on_findings,
        // The CLI applies both guardrail comparisons to the audit result.
        fail_on_weakening: _,
        fail_on_baseline_growth: _,
        gate_test_files,
        // The run plan reads these keys.
        dead_code: _,
        health: _,
        duplication: _,
        css,
        css_deep,
        // The typed audit uses a temporary base worktree, not the persistent
        // snapshot cache that this key ages out.
        cache_max_age_days: _,
        cache_max_size_mb: _,
        // The resolved run supplies the semantic settings.
        type_aware: _,
        // `diff_risk` reads these keys directly from `ResolvedConfig::audit`.
        approved_dependencies: _,
        added_dependency_scope: _,
    } = config;
    let css = options.css != Some(false) && css.unwrap_or(true);
    let css_deep = css && options.css_deep.or(*css_deep).unwrap_or(true);
    let mut analysis = options.analysis.clone();
    let command = fallow_config::RunCommand::Audit;
    let request = if let Some(lists) = analysis.gates.selection(fallow_config::CommandKind::Audit) {
        analysis.gates.architecture = lists.architecture;
        fallow_config::RunRequest::from_lists(command, &lists.only, &lists.skip)
    } else {
        fallow_config::RunRequest::from_options(
            command,
            options.dead_code,
            options.duplication,
            options.health,
        )
    };
    let plan = fallow_config::plan_run(
        fallow_config::PlanSections {
            duplication,
            audit: config,
        },
        request,
    );
    AuditOptions {
        analysis,
        gate: Some(options.gate.unwrap_or(*gate)),
        worsened: Some(options.worsened.unwrap_or(*worsened)),
        fail_on_findings: Some(
            options
                .fail_on_findings
                .or_else(|| options.analysis.gates.fail_on_findings.then_some(true))
                .or(*fail_on_findings)
                .unwrap_or(false),
        ),
        gate_test_files: Some(
            options
                .gate_test_files
                .or(*gate_test_files)
                .unwrap_or(false),
        ),
        dead_code: Some(plan.dead_code.runs()),
        health: Some(plan.health.runs()),
        duplication: Some(plan.duplication.runs()),
        css: Some(css),
        css_deep: Some(css_deep),
        ..options.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::options_with_audit_config;
    use crate::programmatic::AuditOptions;

    fn gate_test_files(option: Option<bool>, config: Option<bool>) -> Option<bool> {
        let options = AuditOptions {
            gate_test_files: option,
            ..AuditOptions::default()
        };
        let config = fallow_config::AuditConfig {
            gate_test_files: config,
            ..fallow_config::AuditConfig::default()
        };
        options_with_audit_config(
            &options,
            &config,
            &fallow_config::DuplicationConfig::default(),
        )
        .gate_test_files
    }

    #[test]
    fn gate_test_files_reads_the_config_and_the_option_wins() {
        assert_eq!(gate_test_files(None, None), Some(false));
        assert_eq!(gate_test_files(None, Some(true)), Some(true));
        assert_eq!(gate_test_files(Some(false), Some(true)), Some(false));
        assert_eq!(gate_test_files(Some(true), None), Some(true));
    }
}
