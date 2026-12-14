use std::sync::OnceLock;

use fallow_config::ResolvedConfig;

/// A host reports the stages of one analysis run.
pub trait ProgressReporter: Send + Sync {
    /// Show the current stage.
    fn set_stage(&self, message: &str);

    /// Clear the progress display.
    fn finish(&self);
}

type ProgressFactory = fn(&ResolvedConfig) -> Option<Box<dyn ProgressReporter>>;

static FACTORY: OnceLock<ProgressFactory> = OnceLock::new();

/// Register the host factory once per process. Hosts without a factory receive no progress events.
pub fn set_progress_factory(factory: ProgressFactory) {
    let _ = FACTORY.set(factory);
}

pub struct AnalysisProgress(Option<Box<dyn ProgressReporter>>);

pub fn new_analysis_progress(config: &ResolvedConfig) -> AnalysisProgress {
    AnalysisProgress(FACTORY.get().and_then(|start| start(config)))
}

impl AnalysisProgress {
    pub fn set_stage(&self, message: &str) {
        if let Some(reporter) = &self.0 {
            reporter.set_stage(message);
        }
    }

    pub fn finish(&self) {
        if let Some(reporter) = &self.0 {
            reporter.finish();
        }
    }
}
