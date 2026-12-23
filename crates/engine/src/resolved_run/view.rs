//! The serializable view of a resolved run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use fallow_config::{
    AnalysisSelection, CommandKind, RuleDecision, RuleRunContext, SkipReason,
    WorkspaceDiagnosticKind,
};
use fallow_output::{
    AnalysesView, AnalysisView, EnvView, RESOLVED_RUN_VIEW_SCHEMA_VERSION, ResolvedRunKind,
    ResolvedRunView, RunSettingsView, SelectionView,
};
use fallow_types::rules::{RULES, Rule, RuleSet, RuleSurface};
use fallow_types::sourced::Sourced;

use super::{AnalysisDecision, ResolvedRun};
use crate::programmatic::ArchitectureSelection;

const fn selection_view(selection: AnalysisSelection) -> SelectionView {
    match selection {
        AnalysisSelection::Run => SelectionView::Run,
        AnalysisSelection::Skipped(SkipReason::NotRequested) => SelectionView::NotRequested,
        AnalysisSelection::Skipped(SkipReason::Config(_)) => SelectionView::OffByConfig,
    }
}

fn analysis_view(decision: &AnalysisDecision) -> AnalysisView {
    AnalysisView {
        selection: decision.selection.clone().map(selection_view),
        production: decision.production.clone(),
    }
}

fn cloned<T: Clone>(value: &Sourced<T>) -> Sourced<T> {
    value.clone()
}

/// `path` relative to `root`, also when `path` reaches the root through a
/// directory link (issue #6995). Another path stays as it is.
fn relative_to_root(root: &Path, path: &Path) -> PathBuf {
    if path.is_relative() {
        return path.to_path_buf();
    }
    if let Ok(relative) = path.strip_prefix(root) {
        return relative.to_path_buf();
    }
    let real_root = dunce::canonicalize(root).ok();
    path.ancestors()
        .skip(1)
        .find(|dir| real_root.is_some() && dunce::canonicalize(dir).ok() == real_root)
        .and_then(|dir| path.strip_prefix(dir).ok())
        .map_or_else(|| path.to_path_buf(), Path::to_path_buf)
}

impl ResolvedRun {
    /// The view of every decision of the run, with its source. The
    /// environment block names the variables and never holds a value.
    ///
    /// `architecture` is the part of the dead-code analysis that the request
    /// selects. The run does not hold it, because each part needs the same
    /// analysis.
    pub fn view(&self, architecture: ArchitectureSelection) -> ResolvedRunView {
        let settings = &self.settings;
        let audit_base = self.audit_base();
        let type_aware = self.type_aware().ok();
        ResolvedRunView {
            schema_version: RESOLVED_RUN_VIEW_SCHEMA_VERSION,
            kind: ResolvedRunKind::ResolvedRun,
            surface: self.surface,
            command: self.command,
            root: cloned(&self.root),
            config_file: cloned(&self.config_file),
            analyses: AnalysesView {
                dead_code: analysis_view(&self.dead_code),
                duplication: analysis_view(&self.duplication),
                health: analysis_view(&self.health),
            },
            settings: RunSettingsView {
                threads: cloned(&settings.threads),
                no_cache: cloned(&settings.no_cache),
                allow_remote_extends: cloned(&settings.allow_remote_extends),
                max_file_size_bytes: cloned(&settings.max_file_size_bytes),
                cache_dir: cloned(&settings.cache_dir),
                cache_max_size_mb: cloned(&settings.cache_max_size_mb),
                package_baselines: cloned(&settings.package_baselines),
                include_entry_exports: cloned(&settings.include_entry_exports),
                type_aware: type_aware.map(|setting| cloned(&setting.enabled)),
                type_aware_require: type_aware.map(|setting| cloned(&setting.require)),
                type_aware_projects: type_aware.map(|setting| {
                    cloned(&setting.projects).map(|paths| {
                        paths
                            .iter()
                            .map(|path| relative_to_root(self.root.value(), path))
                            .collect()
                    })
                }),
                audit_base: audit_base.named,
                audit_base_fallback: audit_base.fallback,
            },
            rules: self.rules_view(
                architecture,
                type_aware.is_some_and(|setting| *setting.enabled.value()),
            ),
            env: self.env_view(),
            fell_back: self.fallback.is_some(),
        }
    }

    /// The rules that the command reports with its selected analyses and
    /// without a flag that turns on more findings, such as `--css` of `fallow
    /// health`. No command of the view reports a security rule: only `fallow
    /// security` does.
    fn reported_rules(&self, architecture: ArchitectureSelection) -> RuleSet {
        let audit = self.command == CommandKind::Audit;
        let runs = |decision: &AnalysisDecision| decision.selection.value().runs();
        let architecture = if self.command == CommandKind::DeadCode {
            ArchitectureSelection::Exclude
        } else {
            architecture
        };
        let css = audit && self.file.audit.css.unwrap_or(true);
        RULES
            .iter()
            .filter(|row| match row.surface() {
                Some(RuleSurface::DeadCode) => {
                    runs(&self.dead_code) && architecture != ArchitectureSelection::Only
                }
                Some(RuleSurface::Architecture) => {
                    runs(&self.dead_code) && architecture != ArchitectureSelection::Exclude
                }
                Some(RuleSurface::Duplication) => runs(&self.duplication),
                Some(RuleSurface::Health) => {
                    runs(&self.health)
                        && match row.rule {
                            Rule::UntestedFile | Rule::UntestedExport => !audit,
                            Rule::CssTokenDrift
                            | Rule::CssDuplicateBlock
                            | Rule::CssSelectorComplexity
                            | Rule::CssDeadSurface
                            | Rule::CssBrokenReference => css,
                            _ => true,
                        }
                }
                Some(RuleSurface::Security) => false,
                None if row.rule == Rule::DivergedCloneSibling => audit && runs(&self.duplication),
                None => audit,
            })
            .fold(RuleSet::empty(), |rules, row| rules.with(row.rule))
    }

    /// The severity of each rule. Empty when no analysis runs, because the
    /// run then has no resolved config.
    fn rules_view(
        &self,
        architecture: ArchitectureSelection,
        type_aware: bool,
    ) -> BTreeMap<&'static str, RuleDecision> {
        let production = *self.dead_code.production.value();
        let config = self
            .entry(production)
            .map_or_else(|| self.mode_config(), |entry| Some(&entry.config));
        config.map_or_else(BTreeMap::new, |config| {
            let context = RuleRunContext {
                command: self.command,
                reported: self.reported_rules(architecture),
                production,
                type_aware,
                config,
            };
            self.file.rules.decisions(&context).collect()
        })
    }

    /// The variables by name. A variable that the run reads but whose value
    /// it rejects is in `ignored`, as a variable that the run does not read.
    fn env_view(&self) -> EnvView {
        let rejected: Vec<&str> = self
            .notices
            .iter()
            .filter_map(|notice| match &notice.kind {
                WorkspaceDiagnosticKind::EnvValueIgnored { name } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        let (ignored_values, read): (Vec<&'static str>, Vec<&'static str>) = self
            .env_read
            .iter()
            .map(|var| var.name())
            .partition(|name| rejected.contains(name));
        let mut ignored: Vec<&'static str> =
            self.env_ignored.iter().map(|var| var.name()).collect();
        ignored.extend(ignored_values);
        EnvView { read, ignored }
    }
}
