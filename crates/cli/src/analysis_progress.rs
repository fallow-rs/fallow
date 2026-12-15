//! Terminal progress for analysis stages.

use std::io::IsTerminal;
use std::time::Duration;

use fallow_config::{OutputFormat, ResolvedConfig};
use fallow_engine::ProgressReporter;
use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};

struct Spinner(ProgressBar);

#[expect(clippy::expect_used, reason = "the spinner template is a constant")]
pub fn start(config: &ResolvedConfig) -> Option<Box<dyn ProgressReporter>> {
    if config.quiet()
        || !std::io::stderr().is_terminal()
        || !matches!(
            config.output,
            OutputFormat::Human | OutputFormat::Compact | OutputFormat::Markdown
        )
    {
        return None;
    }

    let pb = ProgressBar::with_draw_target(None, ProgressDrawTarget::stderr_with_hz(30));
    pb.set_style(
        ProgressStyle::with_template("{spinner:.cyan} fallow: {msg} ({elapsed})")
            .expect("valid progress template")
            .tick_chars("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏ "),
    );
    pb.set_message("starting");
    pb.tick();
    pb.enable_steady_tick(Duration::from_millis(80));
    Some(Box::new(Spinner(pb)))
}

impl ProgressReporter for Spinner {
    fn set_stage(&self, message: &str) {
        self.0.set_message(message.to_owned());
    }

    fn finish(&self) {
        self.0.finish_and_clear();
    }
}
