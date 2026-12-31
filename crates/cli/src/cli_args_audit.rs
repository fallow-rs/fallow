//! Value enums of the `fallow audit` flags.

/// CLI mirror of [`fallow_config::AuditGate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum AuditGateArg {
    /// Only findings introduced by the current changeset affect the verdict.
    NewOnly,
    /// All findings in changed files affect the verdict.
    All,
}

/// CLI value of `--worsened`, mirroring `fallow_config::AuditWorsened`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum AuditWorsenedArg {
    /// A worsened finding sets the verdict to at least warn.
    Warn,
    /// A worsened finding counts the same as an introduced finding.
    Error,
    /// Only growth in an already-exceeded metric counts as worsened (warn).
    Off,
}

/// CLI value of `--fail-on-weakening`, mirroring `fallow_config::WeakeningKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum WeakeningKindArg {
    /// Every kind. A bare `--fail-on-weakening` gives this value.
    All,
    /// A test was removed, skipped or focused, or a test file lost assertions.
    TestWeakened,
    /// A coverage threshold was lowered, or a Fallow rule became less strict.
    ThresholdLowered,
    /// A suppression comment or a Fallow ignore entry was added.
    SuppressionAdded,
    /// A security step was removed from CI, or a security sink was swapped.
    SecurityCheckRemoved,
    /// A file in the `allowedFiles` of a proof producer rule changed.
    TrustedFileEdited,
    /// A config change relaxed a gate setting or removed a seal.
    PolicyRelaxed,
    /// A Prisma or Drizzle model lost a unique constraint.
    UniqueConstraintRemoved,
}

impl WeakeningKindArg {
    /// The kinds that this value arms.
    #[must_use]
    pub fn kinds(self) -> &'static [fallow_config::WeakeningKind] {
        use fallow_config::WeakeningKind;
        match self {
            Self::All => &WeakeningKind::ALL,
            Self::TestWeakened => &[WeakeningKind::TestWeakened],
            Self::ThresholdLowered => &[WeakeningKind::ThresholdLowered],
            Self::SuppressionAdded => &[WeakeningKind::SuppressionAdded],
            Self::SecurityCheckRemoved => &[WeakeningKind::SecurityCheckRemoved],
            Self::TrustedFileEdited => &[WeakeningKind::TrustedFileEdited],
            Self::PolicyRelaxed => &[WeakeningKind::PolicyRelaxed],
            Self::UniqueConstraintRemoved => &[WeakeningKind::UniqueConstraintRemoved],
        }
    }
}

impl From<AuditWorsenedArg> for fallow_config::AuditWorsened {
    fn from(value: AuditWorsenedArg) -> Self {
        match value {
            AuditWorsenedArg::Warn => Self::Warn,
            AuditWorsenedArg::Error => Self::Error,
            AuditWorsenedArg::Off => Self::Off,
        }
    }
}

impl From<AuditGateArg> for fallow_config::AuditGate {
    fn from(value: AuditGateArg) -> Self {
        match value {
            AuditGateArg::NewOnly => Self::NewOnly,
            AuditGateArg::All => Self::All,
        }
    }
}

/// The subcommands of `fallow config cache`.
#[derive(clap::Subcommand)]
pub enum CacheCli {
    /// Count reusable audit caches for this project without changing them.
    Status,

    /// Remove reusable audit caches for a specific project root.
    ///
    /// Deletes this project's cache entries unconditionally. To apply the
    /// age-based cleanup policy across all cache entries instead, run
    /// `fallow config cache prune`.
    Clear {
        /// Print what would be removed without modifying the filesystem.
        #[arg(long)]
        dry_run: bool,

        /// Skip the confirmation prompt in non-interactive environments.
        #[arg(long, alias = "force")]
        yes: bool,
    },

    /// Apply the audit cache cleanup policy and report each entry.
    ///
    /// Runs the same cleanup policy that `fallow audit` applies automatically:
    /// removes orphaned marker files, reclaims entries older than the age
    /// threshold, and removes abandoned entries whose owner project directory
    /// is gone. Also trims base-snapshot files in the project cache directory
    /// (`pass: "snapshot"`), removing files older than the threshold and
    /// keeping at most the 32 newest. Then removes the least recently used
    /// entries of this repository past the size cap. Entries owned by other
    /// existing projects are untouched. Pass `--dry-run` to preview every decision without
    /// modifying the filesystem. `--root` defaults to the current directory.
    /// Reported sizes come from a recursive directory walk, which can take a
    /// few seconds on large caches. To delete a single project's caches
    /// unconditionally, run `fallow config cache clear --root <path> --yes`.
    Prune {
        /// Preview cleanup decisions without modifying the filesystem.
        #[arg(long)]
        dry_run: bool,

        #[command(flatten)]
        limits: AuditCachePruneLimitArgs,
    },
}

/// The per-run overrides of the audit cache limits.
#[derive(Clone, Copy, Debug, Default, clap::Args)]
pub struct AuditCachePruneLimitArgs {
    /// Maximum cache age in days (default: 30). Overrides
    /// `FALLOW_AUDIT_CACHE_MAX_AGE_DAYS` and `audit.cacheMaxAgeDays` in the
    /// config file. Pass `0` to disable age-based cleanup while still
    /// removing orphaned markers and entries for deleted projects; to delete
    /// one project's caches unconditionally, run
    /// `fallow config cache clear --root <path> --yes`.
    #[arg(long, value_name = "N")]
    pub max_age_days: Option<u32>,

    /// Size cap in MiB for the caches of this repository (default: 10240).
    /// Overrides `FALLOW_AUDIT_CACHE_MAX_SIZE_MB` and `audit.cacheMaxSizeMb`
    /// in the config file. Prune removes the least recently used entries
    /// until the rest fits the cap. The entry of `--root` always stays. Pass
    /// `0` to disable the size cap.
    #[arg(long, value_name = "MB")]
    pub max_size_mb: Option<u32>,
}

/// The `fallow audit` flags that a gate run, such as the generated
/// pre-commit hook, sets.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct AuditGateRunArgs {
    /// Internal marker identifying a gate run (such as `pre-commit`), set by
    /// the generated Git hook so Fallow Impact can record a containment event
    /// when the gate blocks then clears. Hidden. Only `agent` changes the
    /// audit: the report has a `guardrails` object, and a new
    /// `added-suppression` approval does not count until a commit has it.
    #[arg(long, value_name = "MARKER", hide = true)]
    pub gate_marker: Option<String>,

    /// Audit staged changes in the git index instead of the working tree.
    /// Compares staged files against `HEAD` (`git diff --cached`) and reads
    /// file contents from the index, so unstaged edits and untracked files do
    /// not affect the verdict. A file that was staged and then deleted from
    /// the working tree is still audited. Because the base is always `HEAD`,
    /// `--base` and `--changed-since` are rejected. Used by the generated Git
    /// pre-commit hook.
    #[arg(long, help_heading = "Scope")]
    pub staged: bool,
}
