//! The options of Fallow 3 that Fallow 4 rejects. The argument parser prints
//! the hint of a rejected option, and `fallow migrate v4` reads the same rows
//! to edit or to name the option in the commands of a project.

/// What replaces a removed option or value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The new name has the same meaning.
    Rename(&'static str),
    /// No replacement is necessary. The text gives the reason.
    Remove(&'static str),
    /// Only `fallow health` has the option. A combined run accepted it in v3.
    Health,
    /// `fallow health` and `fallow audit` accept the option. A combined run
    /// reads the config key or the environment variable instead.
    HealthInput {
        config: &'static str,
        env: &'static str,
    },
}

impl Change {
    pub const fn is_health(self) -> bool {
        matches!(self, Self::Health | Self::HealthInput { .. })
    }
}

pub struct RemovedOption {
    pub name: &'static str,
    pub change: Change,
}

const fn option(name: &'static str, change: Change) -> RemovedOption {
    RemovedOption { name, change }
}

pub const OPTIONS: &[RemovedOption] = &[
    option("--output", Change::Rename("--format")),
    option(
        "--branch",
        Change::Remove("The hook compares staged changes with HEAD."),
    ),
    option("--include-dupes", Change::Rename("--include-duplication")),
    option(
        "--production-dupes",
        Change::Rename("--production-duplication"),
    ),
    option("--score", Change::Health),
    option("--trend", Change::Health),
    option("--trend-from", Change::Health),
    option(
        "--coverage",
        Change::HealthInput {
            config: "health.coverage",
            env: "FALLOW_COVERAGE",
        },
    ),
    option(
        "--coverage-root",
        Change::HealthInput {
            config: "health.coverageRoot",
            env: "FALLOW_COVERAGE_ROOT",
        },
    ),
    option("--save-snapshot", Change::Health),
    option("--churn-file", Change::Health),
];

impl RemovedOption {
    pub fn find(name: &str) -> Option<&'static Self> {
        OPTIONS.iter().find(|option| option.name == name)
    }

    pub fn hint(&self, combined: bool) -> String {
        match self.change {
            Change::Rename(new) => format!("Use `{new}`."),
            Change::Remove(reason) => format!("Remove `{}`. {reason}", self.name),
            Change::HealthInput { config, env } if combined => format!(
                "To keep one run, set `{env}` or `{config}`. `fallow health` and `fallow audit` accept `{}`.",
                self.name
            ),
            Change::Health | Change::HealthInput { .. } => {
                format!("Use `fallow health {}`.", self.name)
            }
        }
    }
}

/// A removed value of an option that stays.
pub struct RemovedValue {
    pub option: &'static str,
    pub value: &'static str,
    pub change: Change,
}

pub const EMAIL_HASH: RemovedValue = RemovedValue {
    option: "--ownership-emails",
    value: "hash",
    change: Change::Rename("anonymized"),
};

pub const BASELINE_COUNT: RemovedValue = RemovedValue {
    option: "--baseline-mode",
    value: "count",
    change: Change::Remove("Use identity matching."),
};

pub const VALUES: [RemovedValue; 2] = [EMAIL_HASH, BASELINE_COUNT];

impl RemovedValue {
    /// The error for a command line with this value.
    pub fn error(&self) -> String {
        let Self { option, value, .. } = self;
        let advice = match self.change {
            Change::Rename(new) => format!("Use `{option} {new}`."),
            Change::Remove(reason) => reason.to_owned(),
            Change::Health | Change::HealthInput { .. } => String::new(),
        };
        format!(
            "`{option} {value}` was removed in v4. {advice} {}",
            fallow_types::MIGRATE_V4_HINT
        )
    }
}

/// The removed variables and their new names.
pub const VARIABLES: &[(&str, &str)] =
    &[("FALLOW_PRODUCTION_DUPES", "FALLOW_PRODUCTION_DUPLICATION")];

#[cfg(test)]
mod tests {
    use super::RemovedOption;

    #[test]
    fn coverage_hint_names_single_run_inputs_only_without_a_command() {
        let option = RemovedOption::find("--coverage").expect("coverage row exists");
        let combined = option.hint(true);
        assert!(combined.contains("FALLOW_COVERAGE"), "{combined}");
        assert!(combined.contains("health.coverage"), "{combined}");

        let named = option.hint(false);
        assert!(!named.contains("FALLOW_COVERAGE"), "{named}");
        assert!(named.contains("fallow health --coverage"), "{named}");
    }
}
