pub use fallow_engine::health::HealthExecutionOptions as HealthOptions;
use fallow_engine::health::{
    HealthAnalysisResult, NoGroupResolver, RuntimeCoverageProvider, UngroupedHealthSession,
};
use fallow_engine::resolved_run::Runnable;
use fallow_output::runtime_coverage_wire::{RuntimeCoverageFailure, RuntimeCoverageRequest};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
pub type HealthResult = HealthAnalysisResult<NoGroupResolver>;

struct Provider<'a> {
    fixture: Option<(&'a [u8], &'a AtomicUsize)>,
}

impl RuntimeCoverageProvider for Provider<'_> {
    fn analyze(
        &self,
        input: &RuntimeCoverageRequest,
    ) -> Result<fallow_output::RuntimeCoverageReport, RuntimeCoverageFailure> {
        let Some((bytes, size)) = self.fixture else {
            return crate::analyze_runtime(input).result;
        };
        super::coverage::analyze_with_transport(
            input,
            super::coverage_license::RuntimeLicense {
                jwt: String::new(),
                watermark: None,
            },
            |request, _| {
                let (response, len) =
                    super::coverage::in_process_response_transport(request, bytes)?;
                size.store(len, Ordering::Relaxed);
                Ok(response)
            },
        )
    }
}

fn execute(
    opts: &HealthOptions<'_>,
    run: Runnable<'_>,
    provider: &Provider<'_>,
) -> Result<HealthResult, ExitCode> {
    UngroupedHealthSession::load(opts, &run)
        .and_then(|session| session.run_with_provider(opts, provider))
        .map_err(|error| match error {
            fallow_engine::health::HealthError::Message { message, exit_code } => {
                crate::error::emit_error(
                    &message,
                    crate::exit_codes::ErrorExitCode::passthrough(exit_code),
                    opts.output,
                )
            }
            fallow_engine::health::HealthError::Printed(code) => ExitCode::from(code),
        })
}

pub fn execute_health_in(
    opts: &HealthOptions<'_>,
    run: Runnable<'_>,
) -> Result<HealthResult, ExitCode> {
    execute(opts, run, &Provider { fixture: None })
}

pub fn benchmark_execute_health_with_response(
    opts: &HealthOptions<'_>,
    run: Runnable<'_>,
    bytes: &[u8],
    size: &AtomicUsize,
) -> Result<HealthResult, ExitCode> {
    execute(
        opts,
        run,
        &Provider {
            fixture: Some((bytes, size)),
        },
    )
}
