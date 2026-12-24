//! Commands whose options do not agree with the settings of their baseline. A
//! converted baseline records the settings of the config, because it is not
//! possible to know the options of the v3 command that saved it. V4 refuses a
//! baseline with other settings and exits 2.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::files::{Edit, Plan};
use super::invocations::gate_runs::{CONFIG, FallowRun, ROOT, quoted};
use super::support::{BaselineKind, DuplicationConfig};

/// The baseline input of a CI wrapper for a combined run or an audit. The
/// wrapper sets `FALLOW_CI_BASELINE`, and each selected analysis reads its own
/// section of the file. No command accepts this name.
pub(super) const CI_BASELINE: &str = "--ci-baseline";

/// The place of a setting in a v4 baseline, and the value that a command
/// option gives to it.
enum Recorded {
    /// A number in `thresholds`.
    Limit(&'static str),
    /// A boolean in `thresholds`.
    Flag(&'static str, bool),
    /// A boolean next to `thresholds`.
    Scope(&'static str, bool),
    /// A name in `thresholds`.
    Name(&'static str),
    Mode,
}

struct Setting {
    /// The first name is the name in the printed command.
    names: &'static [&'static str],
    recorded: Recorded,
}

const fn setting(names: &'static [&'static str], recorded: Recorded) -> Setting {
    Setting { names, recorded }
}

/// The options that change the findings of each analysis.
const DUPLICATION: &[Setting] = &[
    setting(&["--mode"], Recorded::Mode),
    setting(&["--min-tokens"], Recorded::Limit("min_tokens")),
    setting(&["--min-lines"], Recorded::Limit("min_lines")),
    setting(&["--min-occurrences"], Recorded::Limit("min_occurrences")),
    setting(&["--skip-local"], Recorded::Flag("skip_local", true)),
    setting(
        &["--cross-language"],
        Recorded::Flag("cross_language", true),
    ),
    setting(
        &["--ignore-imports"],
        Recorded::Flag("ignore_imports", true),
    ),
    setting(
        &["--no-ignore-imports"],
        Recorded::Flag("ignore_imports", false),
    ),
    setting(
        &["--ignore-symlinks"],
        Recorded::Flag("ignore_symlinks", true),
    ),
    setting(
        &["--no-ignore-symlinks"],
        Recorded::Flag("ignore_symlinks", false),
    ),
    setting(
        &[
            "--production",
            "--production-duplication",
            "--production-dupes",
        ],
        Recorded::Scope("production", true),
    ),
    NO_PRODUCTION,
];

const HEALTH: &[Setting] = &[
    setting(&["--max-cyclomatic"], Recorded::Limit("max_cyclomatic")),
    setting(&["--max-cognitive"], Recorded::Limit("max_cognitive")),
    setting(&["--max-crap"], Recorded::Limit("max_crap")),
    setting(&["--max-file-lines"], Recorded::Limit("max_file_lines")),
    setting(&["--crap-coverage"], Recorded::Name("crap_coverage")),
    setting(
        &["--production", "--production-health"],
        Recorded::Scope("production", true),
    ),
    NO_PRODUCTION,
    TYPE_AWARE,
    NO_TYPE_AWARE,
];

const DEAD_CODE: &[Setting] = &[
    setting(
        &["--include-entry-exports"],
        Recorded::Flag("include_entry_exports", true),
    ),
    setting(
        &["--production", "--production-dead-code"],
        Recorded::Scope("production", true),
    ),
    NO_PRODUCTION,
    TYPE_AWARE,
    NO_TYPE_AWARE,
];

const NO_PRODUCTION: Setting = setting(&["--no-production"], Recorded::Scope("production", false));
const TYPE_AWARE: Setting = setting(&["--type-aware"], Recorded::Scope("type_aware", true));
const NO_TYPE_AWARE: Setting = setting(&["--no-type-aware"], Recorded::Scope("type_aware", false));

/// One analysis with its section in a baseline file and its options.
struct Analysis {
    /// The command and the selection name.
    name: &'static str,
    section: &'static str,
    kind: BaselineKind,
    /// The baseline option of `fallow audit`.
    audit_option: &'static [&'static str],
    settings: &'static [Setting],
}

const ANALYSES: &[Analysis] = &[
    Analysis {
        name: "dead-code",
        section: "dead_code",
        kind: BaselineKind::DeadCode,
        audit_option: &["--dead-code-baseline"],
        settings: DEAD_CODE,
    },
    Analysis {
        name: "health",
        section: "health",
        kind: BaselineKind::Health,
        audit_option: &["--health-baseline"],
        settings: HEALTH,
    },
    Analysis {
        name: "duplication",
        section: "duplication",
        kind: BaselineKind::Duplication,
        audit_option: &["--duplication-baseline", "--dupes-baseline"],
        settings: DUPLICATION,
    },
];

impl Analysis {
    /// The options that name the baseline of this analysis in a run, or `None`
    /// for a run without the analysis. Without an option, only the config names
    /// the baseline.
    fn option(&self, run: &FallowRun) -> Option<&'static [&'static str]> {
        let own = match run.command() {
            // Both commands compare with the same section of the file.
            "check" | "architecture" => "dead-code",
            "dupes" => "duplication",
            name => name,
        };
        if own == self.name {
            return Some(&["--baseline"]);
        }
        let selected = run.selection(self.name) != Some(false);
        match own {
            // `--baseline` of a combined run has only the dead-code findings.
            "" if selected && !run.is_unnamed() => Some(if self.name == "dead-code" {
                &["--baseline"]
            } else {
                &[]
            }),
            "audit" if selected => Some(self.audit_option),
            _ => None,
        }
    }
}

/// The step for each command whose baseline has other settings after this
/// plan.
pub(super) fn steps(plan: &Plan) -> Vec<String> {
    let mut steps = Vec::new();
    for command in &plan.commands {
        for run in &command.runs {
            if run.has_any(&["--no-baseline", "--save-baseline"]) {
                continue;
            }
            for analysis in ANALYSES {
                let Some(save) = save_command(plan, analysis, run) else {
                    continue;
                };
                steps.push(format!(
                    "{}:{}: The {} baseline of this command has other settings than its options, and v4 then exits 2. {save} The new baseline accepts all current findings, so review them first. A baseline fits one set of options. Give a command with other options its own baseline.",
                    command.file, command.line, analysis.name
                ));
            }
        }
    }
    steps
}

/// The baseline that the run compares with this analysis: its text in the
/// command or in the config, and its path.
fn baseline(
    plan: &Plan,
    analysis: &Analysis,
    run: &FallowRun,
    dir: &str,
) -> Option<(String, PathBuf)> {
    if let Some(value) = run.value(analysis.option(run)?) {
        return Some((value.to_owned(), find(plan, dir, value)?));
    }
    if let Some(value) = run.value(&[CI_BASELINE]) {
        let path = find(plan, dir, value)?;
        let source = content(plan, &path)?;
        if !source[analysis.section].is_null() {
            return Some((value.to_owned(), path));
        }
        // V4 stops at a file without a section for the run. Otherwise this
        // analysis reads the baseline of the config.
        if !has_section(&source, run) {
            return None;
        }
    }
    // Another directory or config can name another baseline.
    if !dir.is_empty() || run.has_any(ROOT) || !uses_config(plan, run) {
        return None;
    }
    let (_, path) = plan
        .config_baselines
        .iter()
        .find(|(kind, _)| *kind == analysis.kind)?;
    Some((path.to_string_lossy().replace('\\', "/"), path.clone()))
}

/// Whether the file of a CI wrapper has a section for an analysis of the run.
/// `architecture` runs the dead-code analysis.
fn has_section(source: &Value, run: &FallowRun) -> bool {
    let runs = |name: &str| run.selection(name) != Some(false);
    ANALYSES.iter().any(|analysis| {
        let selected =
            runs(analysis.name) || (analysis.name == "dead-code" && runs("architecture"));
        selected && !source[analysis.section].is_null()
    })
}

/// The baseline after this plan.
fn content(plan: &Plan, path: &Path) -> Option<Value> {
    if let Some(text) = plan.planned(path) {
        return serde_json::from_str(text).ok();
    }
    let edit = Edit::read(&plan.root, &plan.root.join(path)).ok()?;
    serde_json::from_str(edit.before()).ok()
}

fn save_command(plan: &Plan, analysis: &Analysis, run: &FallowRun) -> Option<String> {
    let dir = run.dir()?;
    let (shown, path) = baseline(plan, analysis, run, dir)?;
    let edited = plan.planned(&path);
    let source = content(plan, &path)?;
    let saved = source.get(analysis.section)?.get("settings")?;
    let mut command = format!("fallow {}", analysis.name);
    for names in [ROOT, CONFIG] {
        if let Some(value) = run.value(names) {
            command = format!("{command} {} {}", names[0], quoted(value));
        }
    }
    let mut differs = false;
    for setting in analysis.settings {
        if !run.has_any(setting.names) {
            continue;
        }
        command = format!("{command} {}", setting.names[0]);
        let value = run.value(setting.names).unwrap_or_default();
        let takes_value = !matches!(setting.recorded, Recorded::Flag(..) | Recorded::Scope(..));
        if takes_value {
            command = format!("{command} {}", quoted(value));
        }
        let agrees = setting.recorded.agrees(saved, value);
        // V4 rejects this value, and its own step names the change.
        if agrees.is_none() && !value.contains('$') {
            return None;
        }
        // A variable can hold the saved value. Report it only when this plan
        // converts the file.
        differs |= agrees.map_or_else(|| edited.is_some(), |agrees| !agrees);
    }
    let place = if dir.is_empty() {
        "the project root".to_owned()
    } else {
        format!("`{dir}`")
    };
    differs.then(|| {
        format!(
            "After you upgrade, run `{command} --save-baseline {} --report-only` in {place}.",
            quoted(&shown)
        )
    })
}

/// Whether the run loads the config of this plan. A path with a variable does
/// not show its config.
fn uses_config(plan: &Plan, run: &FallowRun) -> bool {
    let Some(path) = run.value(CONFIG) else {
        return plan.config_option.is_empty();
    };
    let real = |path: &Path| dunce::canonicalize(plan.root.join(path)).ok();
    real(Path::new(path))
        .is_some_and(|path| plan.config_path.as_deref().and_then(real) == Some(path))
}

impl Recorded {
    /// Whether the baseline has the value of the option. `None` when the text
    /// does not show the value.
    fn agrees(&self, saved: &Value, value: &str) -> Option<bool> {
        let thresholds = &saved["thresholds"];
        match self {
            Self::Limit(key) => {
                let value: f64 = value.parse().ok()?;
                Some(thresholds[*key].as_f64() == Some(value))
            }
            Self::Flag(key, value) => Some(thresholds[*key] == *value),
            Self::Scope(key, value) => Some(saved[*key] == *value),
            Self::Name(key) => (!value.contains('$')).then(|| thresholds[*key] == value),
            Self::Mode => {
                let config: DuplicationConfig =
                    Deserialize::deserialize(json!({"mode": value})).ok()?;
                Some(saved["mode"] == config.mode.to_string())
            }
        }
    }
}

/// The path of a baseline below the project root. A script can name it from
/// its own directory or from the root.
fn find(plan: &Plan, dir: &str, value: &str) -> Option<PathBuf> {
    [Path::new(dir), Path::new("")]
        .into_iter()
        .filter_map(|dir| Edit::read(&plan.root, &plan.root.join(dir).join(value)).ok())
        .map(|edit| edit.path)
        .next()
}
