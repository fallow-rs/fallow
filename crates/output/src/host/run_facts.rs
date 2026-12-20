//! One invocation's bounded observations. Only the extension serializes events.
#![allow(
    missing_docs,
    reason = "The event field definitions are documented by the telemetry command"
)]
use serde::Serialize;

/// Coarse allowlisted reason for a failed workflow telemetry event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureReason {
    Validation,
    UnsupportedFormat,
    Config,
    Analysis,
    Diff,
    Network,
    Auth,
    Gate,
    Signal,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ResultCountBucket {
    #[serde(rename = "0")]
    Zero,
    #[serde(rename = "1-9")]
    OneToNine,
    #[serde(rename = "10-99")]
    TenToNinetyNine,
    #[serde(rename = "100+")]
    OneHundredPlus,
    #[serde(rename = "unknown")]
    Unknown,
}

#[derive(PartialOrd, Ord, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TruncationReason {
    Unknown,
    MaxItems,
    CommentLimit,
    SizeLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheState {
    Cold,
    Warm,
    Partial,
    Unknown,
}

#[derive(PartialOrd, Ord, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum FileCountBucket {
    #[serde(rename = "0-99")]
    Small,
    #[serde(rename = "100-499")]
    Medium,
    #[serde(rename = "500-1999")]
    Large,
    #[serde(rename = "2000+")]
    XLarge,
    #[serde(rename = "unknown")]
    Unknown,
}

#[derive(PartialOrd, Ord, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum FunctionCountBucket {
    #[serde(rename = "0-999")]
    Small,
    #[serde(rename = "1000-9999")]
    Medium,
    #[serde(rename = "10000+")]
    Large,
    #[serde(rename = "unknown")]
    Unknown,
}

#[derive(PartialOrd, Ord, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum AvgFanOutBucket {
    #[serde(rename = "0")]
    Zero,
    #[serde(rename = "<1")]
    LessThanOne,
    #[serde(rename = "1-2")]
    OneToTwo,
    #[serde(rename = "3+")]
    ThreePlus,
    #[serde(rename = "unknown")]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Workflow {
    Audit,
    DeadCode,
    Health,
    Duplication,
    DependencyCleanup,
    CodeQualityReview,
    GithubAction,
    GitlabCi,
    EditorDiagnostic,
    ProgrammaticAnalysis,
    RuntimeCoverageSetup,
    Impact,
    Security,
    SimilarCode,
    Architecture,
    Fix,
    Explain,
    ProjectInventory,
    Setup,
    License,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunScope {
    FullProject,
    ChangedOnly,
    WorkspaceScoped,
    FileScoped,
    Unknown,
}

#[derive(PartialOrd, Ord, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigShape {
    Unknown,
    Default,
    CustomConfig,
    CustomRules,
    PluginsEnabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputDestination {
    Stdout,
    File,
    CiComment,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisMode {
    Static,
    RuntimeCoverage,
    ProductionCoverage,
    Security,
    SimilarCode,
    Fix,
    Unknown,
}

/// The entry point of an `audit` workflow run. The value comes from the parsed
/// command only: it never holds a path, a flag value, or a command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditMode {
    /// `fallow audit`, the gating report.
    Gate,
    /// `fallow audit --brief`.
    Brief,
    /// `--walkthrough-guide`.
    WalkthroughGuide,
    /// `--walkthrough`, the staged tour.
    Walkthrough,
    /// `--walkthrough-file`, the check of a judgment file.
    WalkthroughValidate,
    /// `fallow audit --decisions`.
    DecisionSurface,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkflowContext {
    pub run_scope: RunScope,
    pub config_shape: ConfigShape,
    pub output_destination: OutputDestination,
    pub analysis_mode: AnalysisMode,
    /// Set only on the `audit` workflow.
    pub audit_mode: Option<AuditMode>,
}

/// Facts collected during a single command. Parent tokens stay out of JSON events.
#[derive(Debug)]
pub struct RunFacts {
    pub workflow: Workflow,
    pub context: WorkflowContext,
    pub elapsed: std::time::Duration,
    pub exit_code: std::process::ExitCode,
    pub parent_run: Option<String>,
    pub notice_printed: bool,
    pub observations: Observations,
}

/// Analysis summaries shared by nested command runners.
#[derive(Debug, Default)]
pub struct Observations {
    pub failure_reason: Option<FailureReason>,
    pub config_shape: Option<ConfigShape>,
    pub file_count_bucket: Option<FileCountBucket>,
    pub function_count_bucket: Option<FunctionCountBucket>,
    pub avg_fan_out_bucket: Option<AvgFanOutBucket>,
    pub findings_present: Option<bool>,
    pub report_truncated: Option<bool>,
    pub truncation_reason: Option<TruncationReason>,
    pub cache_state: Option<CacheState>,
    count: Option<usize>,
}

impl Observations {
    pub fn note_result_count(&mut self, count: usize) {
        if self.findings_present != Some(true) || self.count.is_some() {
            self.count = Some(
                self.count
                    .unwrap_or_default()
                    .saturating_add(count)
                    .min(100),
            );
        }
        self.findings_present = Some(self.findings_present.unwrap_or_default() || count > 0);
    }

    pub fn note_findings_present(&mut self, present: bool) {
        if present {
            self.findings_present = Some(true);
            self.count = None;
        } else {
            self.note_result_count(0);
        }
    }

    /// The command's final count replaces intermediate counts.
    pub fn note_final_result_count(&mut self, count: usize) {
        self.count = Some(0);
        self.note_result_count(count);
    }

    #[must_use]
    pub fn result_count_bucket(&self) -> Option<ResultCountBucket> {
        self.findings_present?;
        Some(match self.count {
            None => ResultCountBucket::Unknown,
            Some(0) => ResultCountBucket::Zero,
            Some(1..=9) => ResultCountBucket::OneToNine,
            Some(10..=99) => ResultCountBucket::TenToNinetyNine,
            Some(_) => ResultCountBucket::OneHundredPlus,
        })
    }

    pub fn note_config_shape(&mut self, shape: ConfigShape) {
        self.config_shape = self.config_shape.max(Some(shape));
    }

    pub fn note_report_truncation(&mut self, truncated: bool, reason: TruncationReason) {
        self.report_truncated = self.report_truncated.max(Some(truncated));
        if truncated {
            self.truncation_reason = self.truncation_reason.max(Some(reason));
        }
    }

    pub fn note_failure_reason(&mut self, reason: FailureReason) {
        if matches!(self.failure_reason, None | Some(FailureReason::Unknown)) {
            self.failure_reason = Some(reason);
        }
    }

    pub fn note_cache_state(&mut self, hits: usize, misses: usize) {
        self.cache_state = Some(match (hits, misses) {
            (0, 0) => CacheState::Unknown,
            (0, _) => CacheState::Cold,
            (_, 0) => CacheState::Warm,
            _ => CacheState::Partial,
        });
    }

    pub fn note_cache_state_unknown(&mut self) {
        self.note_cache_state(0, 0);
    }

    pub fn note_analysis_scale(&mut self, files: Option<usize>, functions: Option<usize>) {
        self.file_count_bucket = self.file_count_bucket.max(files.map(file_count_bucket));
        self.function_count_bucket = self
            .function_count_bucket
            .max(functions.map(function_count_bucket));
    }

    pub fn note_graph_structure_counts(&mut self, modules: usize, edges: usize) {
        self.avg_fan_out_bucket = self
            .avg_fan_out_bucket
            .max(Some(avg_fan_out_bucket(modules, edges)));
    }
}

const fn file_count_bucket(count: usize) -> FileCountBucket {
    match count {
        0..=99 => FileCountBucket::Small,
        100..=499 => FileCountBucket::Medium,
        500..=1999 => FileCountBucket::Large,
        _ => FileCountBucket::XLarge,
    }
}

const fn function_count_bucket(count: usize) -> FunctionCountBucket {
    match count {
        0..=999 => FunctionCountBucket::Small,
        1000..=9999 => FunctionCountBucket::Medium,
        _ => FunctionCountBucket::Large,
    }
}

const fn avg_fan_out_bucket(module_count: usize, edge_count: usize) -> AvgFanOutBucket {
    if module_count == 0 {
        AvgFanOutBucket::Unknown
    } else if edge_count == 0 {
        AvgFanOutBucket::Zero
    } else if edge_count < module_count {
        AvgFanOutBucket::LessThanOne
    } else if edge_count < module_count.saturating_mul(3) {
        AvgFanOutBucket::OneToTwo
    } else {
        AvgFanOutBucket::ThreePlus
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_runs_preserve_unknown_counts_and_first_specific_failure() {
        let mut facts = Observations::default();
        assert_eq!(facts.result_count_bucket(), None);
        facts.note_result_count(9);
        facts.note_result_count(1);
        assert_eq!(
            facts.result_count_bucket(),
            Some(ResultCountBucket::TenToNinetyNine)
        );
        facts.note_findings_present(true);
        facts.note_result_count(0);
        assert_eq!(
            facts.result_count_bucket(),
            Some(ResultCountBucket::Unknown)
        );
        facts.note_final_result_count(100);
        assert_eq!(
            facts.result_count_bucket(),
            Some(ResultCountBucket::OneHundredPlus)
        );
        facts.note_failure_reason(FailureReason::Unknown);
        facts.note_failure_reason(FailureReason::Config);
        facts.note_failure_reason(FailureReason::Analysis);
        assert_eq!(facts.failure_reason, Some(FailureReason::Config));
        assert_eq!(Observations::default().findings_present, None);
    }
    #[test]
    fn file_count_bucket_boundaries_are_coarse() {
        assert_eq!(file_count_bucket(0), FileCountBucket::Small);
        assert_eq!(file_count_bucket(99), FileCountBucket::Small);
        assert_eq!(file_count_bucket(100), FileCountBucket::Medium);
        assert_eq!(file_count_bucket(499), FileCountBucket::Medium);
        assert_eq!(file_count_bucket(500), FileCountBucket::Large);
        assert_eq!(file_count_bucket(1999), FileCountBucket::Large);
        assert_eq!(file_count_bucket(2000), FileCountBucket::XLarge);
    }

    #[test]
    fn function_count_bucket_boundaries_are_coarse() {
        assert_eq!(function_count_bucket(0), FunctionCountBucket::Small);
        assert_eq!(function_count_bucket(999), FunctionCountBucket::Small);
        assert_eq!(function_count_bucket(1000), FunctionCountBucket::Medium);
        assert_eq!(function_count_bucket(9999), FunctionCountBucket::Medium);
        assert_eq!(function_count_bucket(10000), FunctionCountBucket::Large);
    }

    #[test]
    fn avg_fan_out_bucket_boundaries_are_coarse() {
        assert_eq!(avg_fan_out_bucket(0, 0), AvgFanOutBucket::Unknown);
        assert_eq!(avg_fan_out_bucket(4, 0), AvgFanOutBucket::Zero);
        assert_eq!(avg_fan_out_bucket(4, 3), AvgFanOutBucket::LessThanOne);
        assert_eq!(avg_fan_out_bucket(4, 4), AvgFanOutBucket::OneToTwo);
        assert_eq!(avg_fan_out_bucket(4, 11), AvgFanOutBucket::OneToTwo);
        assert_eq!(avg_fan_out_bucket(4, 12), AvgFanOutBucket::ThreePlus);
    }
}
