//! The switch of `fallow audit --fail-on-warnings`.

/// The switch that turned on `--fail-on-warnings`, so output can name it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FailOnWarnings {
    /// `warn` findings do not fail the verdict.
    #[default]
    Off,
    /// The `--fail-on-warnings` flag.
    Flag,
    /// The `--fail-on-findings` flag.
    FindingsFlag,
    /// The `audit.failOnWarnings` config key.
    Config,
}

impl FailOnWarnings {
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
            Self::FindingsFlag => Some("--fail-on-findings"),
            Self::Flag => Some("--fail-on-warnings"),
            Self::Config => Some("audit.failOnWarnings"),
        }
    }
}
