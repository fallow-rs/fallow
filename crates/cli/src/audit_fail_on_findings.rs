//! The switch of `fallow audit --fail-on-findings`.

/// The switch that turned on `--fail-on-findings`, so output can name it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FailOnFindings {
    /// `warn` findings do not fail the verdict.
    #[default]
    Off,
    /// The `--fail-on-findings` flag.
    Flag,
    /// The `audit.failOnFindings` config key.
    Config,
}

impl FailOnFindings {
    /// Whether a counted `warn` finding fails the verdict.
    #[must_use]
    pub const fn is_on(self) -> bool {
        !matches!(self, Self::Off)
    }

    /// The name of the switch, as the user wrote it.
    #[must_use]
    pub const fn switch(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Flag => Some("--fail-on-findings"),
            Self::Config => Some("audit.failOnFindings"),
        }
    }
}
