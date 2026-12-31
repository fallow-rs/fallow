//! The opt-in baseline growth gate: `--fail-on-baseline-growth`, or
//! `audit.failOnBaselineGrowth` for `fallow audit`.
//!
//! `--fail-on-stale-baseline` fails when a baseline keeps an entry that matches
//! nothing. It cannot see the other direction: a change that adds a finding and
//! re-saves the baseline in the same commit passes every gate. This gate
//! compares each baseline that a run loads with the same file at a base ref, and
//! it fails when the baseline has a key that the base file does not have.
//!
//! The comparison reads two file versions and runs no analysis, so the command
//! evaluates it before the analysis starts. A base ref that git cannot resolve
//! is then an exit 2 before any work, and the verdict is ready for the
//! `gate_outcomes` of the envelope that the command renders. The command records
//! the verdict in a slot for this process, the same way
//! [`crate::output_runtime`] records the loaded baseline, because the gate
//! applies to five commands and each of them builds its envelope in a
//! different place. The command that armed the gate is recorded with it, so a
//! section that one run renders as a part of another command does not repeat
//! the entry.
//!
//! The verdict line prints after the report and regardless of `--quiet`, for
//! the reason [`crate::baseline_gate`] documents: a gate that the repository
//! armed must say what it decided in every output format.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;

use fallow_engine::baseline::{BaselineFile, BaselineKind};
use fallow_engine::baseline_growth::{
    BaseBaselineError, BaselineGrowth, compare_files, compare_v3_duplication, compare_v3_health,
    v3_base_error,
};
use fallow_output::{
    BaselineGrowthFile, BaselineGrowthGuardrail, GateOutcome, GateStatus, MAX_LISTED_BASELINE_KEYS,
};

/// The command that armed the gate, so only its envelope carries the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrowthOwner {
    /// `fallow dead-code`.
    DeadCode,
    /// `fallow duplication`.
    Duplication,
    /// `fallow health`.
    Health,
    /// The bare `fallow` run.
    Combined,
    /// `fallow audit`.
    Audit,
}

/// Who asks for the comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrowthSwitch {
    /// Nobody. The run compares no baseline.
    Off,
    /// `--fail-on-baseline-growth`. A run that has nothing to compare is an
    /// error, because the caller asked for a gate that cannot fail.
    Flag,
    /// `audit.failOnBaselineGrowth`. The key applies to each audit of the
    /// project, also to one without a baseline or with HEAD as its base.
    Config,
    /// An agent gate, for a project with the gate off. The growth goes into
    /// the report and never fails the run.
    Report,
}

impl GrowthSwitch {
    /// Whether a new entry fails the run.
    const fn enforces(self) -> bool {
        matches!(self, Self::Flag | Self::Config)
    }

    /// The flag or the key, for a message.
    const fn name(self) -> &'static str {
        match self {
            Self::Config => "audit.failOnBaselineGrowth",
            Self::Off | Self::Flag | Self::Report => "--fail-on-baseline-growth",
        }
    }
}

/// The settings of the gate, from the command line and the config.
#[derive(Debug, Clone, Copy)]
pub struct GrowthFlags<'a> {
    pub switch: GrowthSwitch,
    /// `--baseline-base <ref>`.
    pub base: Option<&'a str>,
    /// `--changed-since` / `--base`, the explicit input of the audit base
    /// resolver when `--baseline-base` is not given.
    pub changed_since: Option<&'a str>,
}

/// One baseline that the run loads, and the command format it is in.
#[derive(Debug, Clone, Copy)]
pub struct GrowthTarget<'a> {
    pub path: &'a Path,
    pub kind: BaselineKind,
}

/// The targets of a run: each baseline path that the run loads, in order.
#[must_use]
pub fn targets<'a>(candidates: &[(Option<&'a Path>, BaselineKind)]) -> Vec<GrowthTarget<'a>> {
    candidates
        .iter()
        .filter_map(|&(path, kind)| path.map(|path| GrowthTarget { path, kind }))
        .collect()
}

/// What the gate found for one baseline.
#[derive(Debug, Clone)]
enum Verdict {
    /// The base ref has no file at this path: the change adds the baseline.
    New,
    /// The comparison ran. An empty growth is a pass.
    Compared(BaselineGrowth),
}

#[derive(Debug, Clone)]
struct JudgedBaseline {
    path: PathBuf,
    kind: BaselineKind,
    verdict: Verdict,
}

/// The verdict for every baseline of one run.
#[derive(Debug, Clone)]
pub struct GrowthGate {
    switch: GrowthSwitch,
    /// `None` when the run loads no baseline.
    base: Option<ResolvedBase>,
    baselines: Vec<JudgedBaseline>,
}

/// The base ref and how the gate found it.
#[derive(Debug, Clone)]
struct ResolvedBase {
    git_ref: String,
    /// How an implicit base was found, for example `merge-base with
    /// origin/main`. `None` for `--baseline-base` and `--changed-since`.
    description: Option<String>,
    /// Commits of the default branch that the change merged after `git_ref`.
    /// A key that one of them has is no growth by this change.
    inherited_refs: Vec<String>,
}

impl ResolvedBase {
    fn label(&self) -> String {
        // A full commit hash hides the rest of the sentence.
        let is_hash =
            self.git_ref.len() >= 40 && self.git_ref.bytes().all(|byte| byte.is_ascii_hexdigit());
        let git_ref = if is_hash {
            &self.git_ref[..12]
        } else {
            &self.git_ref
        };
        self.description.as_ref().map_or_else(
            || git_ref.to_owned(),
            |description| format!("{git_ref} ({description})"),
        )
    }
}

impl GrowthGate {
    fn added_entries(&self) -> usize {
        self.baselines
            .iter()
            .map(|judged| match &judged.verdict {
                Verdict::New => 0,
                Verdict::Compared(growth) => growth.added_entries(),
            })
            .sum()
    }

    fn failed(&self) -> bool {
        self.added_entries() > 0
    }

    /// The envelope entry: `observed` is the number of new keys and
    /// `threshold` is zero, the number of new keys the gate allows.
    #[must_use]
    pub fn outcome(&self) -> GateOutcome {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a baseline key count never approaches the f64 integer limit"
        )]
        let observed = self.added_entries() as f64;
        GateOutcome::measured(crate::gates::status_of(self.failed()), true, observed, 0.0)
    }

    /// The `guardrails.baseline_growth` member of the report.
    fn guardrail(&self) -> BaselineGrowthGuardrail {
        BaselineGrowthGuardrail {
            enforced: self.switch.enforces(),
            base: self.base.as_ref().map(|base| base.git_ref.clone()),
            added_entries: self.added_entries(),
            baselines: self
                .baselines
                .iter()
                .map(|judged| {
                    let growth = match &judged.verdict {
                        Verdict::New => None,
                        Verdict::Compared(growth) => Some(growth),
                    };
                    BaselineGrowthFile {
                        path: fallow_output::display_path(&judged.path),
                        analysis: judged.kind.as_str().to_owned(),
                        new_file: growth.is_none(),
                        added_entries: growth.map_or(0, BaselineGrowth::added_entries),
                        keys: growth.map_or_default(|growth| {
                            growth
                                .categories
                                .iter()
                                .flat_map(|grown| {
                                    grown
                                        .keys
                                        .iter()
                                        .map(move |key| format!("{}: {key}", grown.category))
                                })
                                .take(MAX_LISTED_BASELINE_KEYS)
                                .collect()
                        }),
                    }
                })
                .collect(),
        }
    }

    /// Print one line for each baseline that is new or grows, for a run that
    /// does not enforce the gate.
    fn note_growth(&self) {
        for judged in &self.baselines {
            let growth = match &judged.verdict {
                Verdict::New => {
                    self.note_new(judged);
                    continue;
                }
                Verdict::Compared(growth) => growth,
            };
            let added = growth.added_entries();
            if added > 0 {
                errln!(
                    "Note: this change adds {added} {} to the {} baseline {}, and no gate \
                     enforces it. Tell the user.",
                    if added == 1 { "entry" } else { "entries" },
                    judged.kind.as_str(),
                    fallow_output::display_path(&judged.path),
                );
            }
        }
    }

    /// Print one line for a baseline that the base does not have. The agent
    /// gate forwards the lines that start with `Note: this change `.
    fn note_new(&self, judged: &JudgedBaseline) {
        errln!(
            "Note: this change adds the {} baseline {}. {} does not have it, so it is a new \
             baseline and passes the growth gate. The next change compares against it.",
            judged.kind.as_str(),
            fallow_output::display_path(&judged.path),
            self.base
                .as_ref()
                .map_or_else(|| "The base".to_owned(), ResolvedBase::label),
        );
    }

    /// Print the verdict for each baseline and report whether the gate failed.
    fn report(&self) -> bool {
        let base = self.base.as_ref().map_or_default(ResolvedBase::label);
        for judged in &self.baselines {
            match &judged.verdict {
                Verdict::New => self.note_new(judged),
                Verdict::Compared(growth) if !growth.is_empty() => {
                    errln!(
                        "Baseline growth gate failed: {} has {} {} that {base} does not have. \
                         Fix the new findings, or get a review for each new key:",
                        fallow_output::display_path(&judged.path),
                        growth.added_entries(),
                        if growth.added_entries() == 1 {
                            "key"
                        } else {
                            "keys"
                        },
                    );
                    for grown in &growth.categories {
                        for key in &grown.keys {
                            errln!(
                                "  {}: {}",
                                grown.category,
                                fallow_output::display_text(&key.to_string())
                            );
                        }
                    }
                }
                Verdict::Compared(_) => {}
            }
        }
        self.failed()
    }
}

/// The verdict of the run in this process.
#[derive(Debug, Clone)]
struct Recorded {
    owner: GrowthOwner,
    /// `None` when no gate enforces the comparison.
    outcome: Option<GateOutcome>,
    guardrail: Option<BaselineGrowthGuardrail>,
}

static RECORDED: Mutex<Option<Recorded>> = Mutex::new(None);

fn record(recorded: Option<Recorded>) {
    if let Ok(mut slot) = RECORDED.lock() {
        *slot = recorded;
    }
}

/// Clear the verdict that a previous command run left in this process.
pub fn reset() {
    record(None);
}

/// The recorded verdict, when `owner` is the command that armed the gate.
#[must_use]
pub fn recorded_outcome(owner: GrowthOwner) -> Option<GateOutcome> {
    RECORDED
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .filter(|recorded| recorded.owner == owner)
        .and_then(|recorded| recorded.outcome)
}

/// The growth of the baselines of this audit, for `guardrails` in the report.
#[must_use]
pub fn recorded_guardrail() -> Option<BaselineGrowthGuardrail> {
    RECORDED
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .filter(|recorded| recorded.owner == GrowthOwner::Audit)
        .and_then(|recorded| recorded.guardrail)
}

/// Run a command under the gate.
///
/// With the gate off this only runs the command, after it refuses a
/// `--baseline-base` that has no gate to feed. Otherwise it judges every target
/// before the command runs, records the verdict for the envelope, runs the
/// command, prints the verdict, and makes a passing run exit 1 when the gate
/// failed. A run that already exits non-zero keeps its exit code.
pub fn run_gated(
    ctx: &GrowthContext<'_>,
    targets: &[GrowthTarget<'_>],
    run: impl FnOnce() -> ExitCode,
) -> ExitCode {
    let flags = ctx.flags;
    if !flags.switch.enforces() && flags.base.is_some() {
        return usage_error(
            ctx,
            "--baseline-base needs --fail-on-baseline-growth. Add the flag, or remove \
             --baseline-base.",
        );
    }
    let judged = match flags.switch {
        GrowthSwitch::Off => return run(),
        GrowthSwitch::Flag => {
            if targets.is_empty() {
                return usage_error(
                    ctx,
                    "--fail-on-baseline-growth needs a baseline to compare. Pass --baseline (on bare \
                     `fallow`: --baseline or the baselines config, on `fallow audit`: \
                     --dead-code-baseline, --health-baseline or --duplication-baseline), set the `baselines` \
                     section of the config, or remove the flag.",
                );
            }
            judge_flag(ctx, targets).map(Judged::Compared)
        }
        GrowthSwitch::Config => judge_audit(ctx, targets),
        // A comparison that nobody asked for never stops the run.
        GrowthSwitch::Report => judge_audit(ctx, targets).or(Ok(Judged::NoBase)),
    };
    match judged {
        Ok(Judged::Compared(gate)) => run_judged(ctx, &gate, run),
        // The audit reports the missing base itself.
        Ok(Judged::NoBase) => run(),
        Ok(Judged::ShallowClone) => {
            record(Some(Recorded {
                owner: ctx.owner,
                outcome: flags
                    .switch
                    .enforces()
                    .then(|| GateOutcome::measured(GateStatus::Skipped, true, 0.0, 0.0)),
                guardrail: None,
            }));
            let code = run();
            record(None);
            code
        }
        Err(message) => usage_error(ctx, &message),
    }
}

/// The result of the comparison for an audit.
enum Judged {
    Compared(GrowthGate),
    /// Fallow finds no base ref, or the directory is no git repository.
    NoBase,
    /// A shallow clone has no commit to compare with. The audit then exits 2.
    ShallowClone,
}

fn run_judged(
    ctx: &GrowthContext<'_>,
    gate: &GrowthGate,
    run: impl FnOnce() -> ExitCode,
) -> ExitCode {
    let enforced = gate.switch.enforces();
    record(Some(Recorded {
        owner: ctx.owner,
        outcome: enforced.then(|| gate.outcome()),
        guardrail: Some(gate.guardrail()),
    }));
    let code = run();
    record(None);
    if !enforced {
        gate.note_growth();
        return code;
    }
    if gate.report() && code == ExitCode::SUCCESS {
        return ExitCode::from(crate::exit_codes::gate_failed_exit_code(
            fallow_output::GateName::BaselineGrowth,
            true,
        ));
    }
    code
}

/// Say that a run which asked for the gate deliberately did not apply it.
pub fn note_stood_down(flags: GrowthFlags<'_>, reason: &str) {
    if flags.switch.enforces() {
        errln!("Note: --fail-on-baseline-growth did not run: {reason}.");
    }
}

/// Where the gate runs and who armed it.
#[derive(Debug, Clone, Copy)]
pub struct GrowthContext<'a> {
    pub root: &'a Path,
    pub flags: GrowthFlags<'a>,
    pub owner: GrowthOwner,
    /// The checkout of `fallow audit --staged`, whose `root` is a temporary
    /// worktree.
    pub staged_host: Option<&'a Path>,
    pub output: fallow_config::OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
}

fn usage_error(ctx: &GrowthContext<'_>, message: &str) -> ExitCode {
    crate::error::emit_input_error_with_style(message, ctx.output, ctx.json_style)
}

fn judge_flag(ctx: &GrowthContext<'_>, targets: &[GrowthTarget<'_>]) -> Result<GrowthGate, String> {
    let flags = ctx.flags;
    let base = resolve_base(ctx.root, flags)?;
    if flags.base.is_none() && fallow_engine::baseline_growth::ref_is_head(ctx.root, &base.git_ref)
    {
        // The audit resolver prefers the merge-base with the upstream. On a
        // branch that tracks its own pushed copy, that is HEAD. A comparison
        // with HEAD always passes, and a gate that cannot fail is fail-open.
        return Err(format!(
            "--fail-on-baseline-growth resolved its base to {} (HEAD), so the gate cannot \
             detect growth. Pass --baseline-base <ref>, for example \
             --baseline-base origin/main.",
            base.label(),
        ));
    }
    judge_against(ctx, targets, base)
}

/// Compare the baselines with the commit that the audit compares the change
/// with. That commit can be HEAD: the audit then judges the uncommitted work,
/// and so does this gate.
fn judge_audit(ctx: &GrowthContext<'_>, targets: &[GrowthTarget<'_>]) -> Result<Judged, String> {
    let compared = |base| judge_against(ctx, targets, base).map(Judged::Compared);
    if ctx.flags.base.is_some() {
        return compared(resolve_base(ctx.root, ctx.flags)?);
    }
    if targets.is_empty() {
        return Ok(Judged::Compared(GrowthGate {
            switch: ctx.flags.switch,
            base: None,
            baselines: Vec::new(),
        }));
    }
    let Ok(resolved) = fallow_engine::programmatic::audit_base::resolve_audit_base(
        ctx.root,
        ctx.flags.changed_since,
    ) else {
        return Ok(Judged::NoBase);
    };
    if resolved.is_head_of_shallow_clone(ctx.root) {
        return Ok(Judged::ShallowClone);
    }
    compared(ResolvedBase {
        git_ref: resolved.compare_commit(ctx.root),
        inherited_refs: ctx.staged_host.map_or(resolved.inherited_refs, |host| {
            fallow_engine::repo_refs::merged_default_branch_refs(host, "HEAD")
        }),
        description: resolved.description,
    })
}

fn judge_against(
    ctx: &GrowthContext<'_>,
    targets: &[GrowthTarget<'_>],
    base: ResolvedBase,
) -> Result<GrowthGate, String> {
    let baselines = targets
        .iter()
        .map(|target| {
            Ok(JudgedBaseline {
                path: target
                    .path
                    .strip_prefix(ctx.root)
                    .unwrap_or(target.path)
                    .to_path_buf(),
                kind: target.kind,
                verdict: judge_one(ctx, target, &base)?,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(GrowthGate {
        switch: ctx.flags.switch,
        base: Some(base),
        baselines,
    })
}

/// `--baseline-base` when given, else the audit base resolver: the explicit
/// `--changed-since` / `--base`, then `FALLOW_AUDIT_BASE`, then the merge-base
/// with the upstream or the remote default branch.
fn resolve_base(root: &Path, flags: GrowthFlags<'_>) -> Result<ResolvedBase, String> {
    if let Some(base) = flags.base {
        fallow_engine::validate::validate_git_ref(base).map_err(|reason| {
            format!("--baseline-base '{base}' is not a valid git ref: {reason}")
        })?;
        return Ok(ResolvedBase {
            git_ref: base.to_owned(),
            description: None,
            inherited_refs: Vec::new(),
        });
    }
    let resolved =
        fallow_engine::programmatic::audit_base::resolve_audit_base(root, flags.changed_since)
            .map_err(|_| {
                "--fail-on-baseline-growth could not find a base ref to compare the baseline with. \
             Pass --baseline-base <ref>, for example --baseline-base origin/main."
                    .to_owned()
            })?;
    if resolved.is_head_of_shallow_clone(root) {
        return Err("A shallow clone cannot compare baseline growth against HEAD itself. Fetch the base history or pass --baseline-base <ref>.".to_owned());
    }
    Ok(ResolvedBase {
        git_ref: resolved.git_ref,
        description: resolved.description,
        inherited_refs: resolved.inherited_refs,
    })
}

fn judge_one(
    ctx: &GrowthContext<'_>,
    target: &GrowthTarget<'_>,
    base: &ResolvedBase,
) -> Result<Verdict, String> {
    let path = target.path;
    let name = ctx.flags.switch.name();
    let git_ref = base.git_ref.as_str();
    let head_text = fallow_engine::saved_file::read_saved_file_in_cwd(path).map_err(|error| {
        format!(
            "{name} could not read the baseline {}: {error}",
            path.display()
        )
    })?;
    if v3_kind(&head_text) == Some(target.kind) {
        let mut advice =
            BaselineFile::with_migration_path(fallow_types::MIGRATE_V4_HINT, path, ctx.root, None);
        // A new save can accept new findings, so it is the step only for the
        // health files that the migration cannot convert.
        if target.kind == BaselineKind::Health {
            let _ = write!(
                advice,
                " If the migration leaves the file unchanged, run `fallow health \
                 --save-baseline {}`.",
                path.display()
            );
        }
        return Err(format!(
            "{name} needs a v4 baseline, and {} is a Fallow 3 baseline. {advice}",
            path.display()
        ));
    }
    let base_text = fallow_engine::baseline_growth::read_baseline_at_ref(path, git_ref)
        .map_err(|error| base_error_message(name, &error, path, git_ref))?;
    let Some(base_text) = base_text else {
        return Ok(Verdict::New);
    };
    let mut growth = compare_with_base(target.kind, &base_text, &head_text).map_err(|error| {
        format!(
            "{name} could not compare {} at {git_ref}: {error}",
            path.display()
        )
    })?;
    for inherited in &base.inherited_refs {
        // A merged commit without the file, or with a file that cannot be
        // compared, accepts no key.
        if let Ok(Some(text)) =
            fallow_engine::baseline_growth::read_baseline_at_ref(path, inherited)
            && let Ok(newer) = compare_with_base(target.kind, &text, &head_text)
        {
            growth.retain_common(newer);
        }
    }
    Ok(Verdict::Compared(growth))
}

/// The analysis of a v3 baseline file, or `None` for another file.
fn v3_kind(text: &str) -> Option<BaselineKind> {
    BaselineFile::legacy_kind(&serde_json::from_str(text).ok()?)
}

/// Compare the current baseline with the base file, which can still have the v3
/// format in the pull request that migrates the project.
fn compare_with_base(
    kind: BaselineKind,
    base_text: &str,
    head_text: &str,
) -> Result<BaselineGrowth, String> {
    let Some(base_kind) = v3_kind(base_text) else {
        return compare_files(kind, base_text, head_text);
    };
    if base_kind != kind {
        return Err(v3_base_error("it is a baseline of another analysis"));
    }
    let base = serde_json::from_str(base_text).map_err(|error| error.to_string())?;
    match kind {
        BaselineKind::DeadCode => {
            let base = crate::migrate::convert_dead_code_baseline(base)
                .map_err(|reason| v3_base_error(&reason))?;
            compare_files(kind, &base, head_text)
        }
        BaselineKind::Duplication => compare_v3_duplication(&base, head_text),
        BaselineKind::Health => compare_v3_health(&base, head_text),
    }
}

fn base_error_message(name: &str, error: &BaseBaselineError, path: &Path, git_ref: &str) -> String {
    match error {
        BaseBaselineError::RefUnavailable => {
            let (remote, branch) = git_ref.split_once('/').unwrap_or(("origin", git_ref));
            format!(
                "{name} cannot resolve the base ref '{git_ref}', so it cannot \
                 compare the baseline {}. Fetch it with `git fetch {remote} {branch}`, or check \
                 out with full history (`fetch-depth: 0` on actions/checkout, `GIT_DEPTH: 0` in \
                 GitLab CI).",
                path.display()
            )
        }
        BaseBaselineError::NotARepository => format!(
            "{name} needs git history, and the baseline {} is not in a git \
             work tree. Run fallow in a git checkout, or turn the gate off.",
            path.display()
        ),
        BaseBaselineError::GitMissing(reason) => format!(
            "{name} needs git, and git could not start: {reason}. Install git \
             and make it available on PATH, or turn the gate off."
        ),
        BaseBaselineError::GitFailed(reason) => format!(
            "{name} could not read the baseline {} at '{git_ref}': {reason}",
            path.display()
        ),
    }
}
