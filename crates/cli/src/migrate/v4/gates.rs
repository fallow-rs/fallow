//! The gates that failed a v3 run and that a v4 default can switch off.
//!
//! The tables name each config key and each option that is such a gate. The
//! config upgrade and the scan of the commands both read them.

use super::config::DuplicationFiles;
use super::health_gates::{COMPLEXITY_RULE_KEYS, SecurityScope, fails_on_complexity};
use super::invocations::arms_threshold;
use super::invocations::gate_runs::{FallowRun, quoted};
use super::rule_codes::lowered_errors;
use super::support::{CONFIG_FILE_NAMES, ConfigFormat, replacement_rule_code};
use fallow_types::security_rules::is_v4_security_rule_name;
use serde_json::{Map, Value, json};

/// A config setting that fails a run on duplication.
struct ConfigGate {
    /// The setting, as the messages name it.
    name: &'static str,
    /// V3 has the same gate. The migration keeps its file set.
    in_v3: bool,
    is_set: fn(&Value) -> bool,
}

/// Each duplication gate of a config with the v4 names. The baselines and the
/// ignored clones also depend on the file set, and the config upgrade checks
/// them on their own.
const DUPLICATION_GATES: &[ConfigGate] = &[
    ConfigGate {
        name: "duplication.threshold",
        in_v3: true,
        is_set: |config| {
            config
                .pointer("/duplication/threshold")
                .and_then(Value::as_f64)
                .is_some_and(|value| value > 0.0)
        },
    },
    ConfigGate {
        name: "rules.introduced-clone-group",
        in_v3: true,
        is_set: |config| has_severity(config, "introduced-clone-group", "error"),
    },
    ConfigGate {
        name: "audit.failOnFindings",
        in_v3: true,
        is_set: |config| {
            config.pointer("/audit/failOnFindings") == Some(&true.into())
                && config.pointer("/audit/duplication") != Some(&false.into())
                && reports_clones(config)
        },
    },
    ConfigGate {
        name: "rules.code-duplication",
        in_v3: false,
        is_set: |config| has_severity(config, "code-duplication", "error"),
    },
];

/// The severity that a `rules` object gives to a rule, under its v3 or v4 name.
fn severity<'a>(rules: &'a Value, rule: &str) -> Option<&'a str> {
    rules
        .as_object()?
        .iter()
        .find(|(name, _)| replacement_rule_code(name).unwrap_or(name) == rule)
        .and_then(|(_, severity)| severity.as_str())
}

/// The `rules` of the config and of each override.
fn rule_sets(config: &Value) -> impl Iterator<Item = &Value> {
    let overrides = config["overrides"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    std::iter::once(&config["rules"]).chain(overrides.iter().map(|item| &item["rules"]))
}

fn has_severity(config: &Value, rule: &str, wanted: &str) -> bool {
    rule_sets(config).any(|rules| severity(rules, rule) == Some(wanted))
}

/// Whether an audit reports new clone groups, for each file or for the files
/// of an override.
fn reports_clones(config: &Value) -> bool {
    let rule = "introduced-clone-group";
    severity(&config["rules"], rule) != Some("off")
        || rule_sets(config).any(|rules| severity(rules, rule).is_some_and(|level| level != "off"))
}

/// The settings of a config that fail a run on duplication.
pub(super) fn duplication_gates(config: &Value) -> Vec<&'static str> {
    DUPLICATION_GATES
        .iter()
        .filter(|gate| (gate.is_set)(config))
        .map(|gate| gate.name)
        .collect()
}

/// Whether the config has a gate of v3 and no duplication section. Such a
/// config looks the same before and after a migration, so the names in it do
/// not show that the user chose the file set of v4.
pub(super) fn has_undated_gate(config: &Value) -> bool {
    config.get("duplication").is_none()
        && config.get("duplicates").is_none()
        && DUPLICATION_GATES
            .iter()
            .any(|gate| gate.in_v3 && (gate.is_set)(config))
}

/// The findings that an option gates on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Judged {
    Duplication,
    Security,
}

/// The options that fail a command on findings of any severity. An empty name
/// is a run without a command. A threshold has its own check, because its
/// value can also need a change.
const OPTION_GATES: &[(&[&str], &[&str], Judged)] = &[
    (
        &["", "dupes", "duplication"],
        PROMOTIONS,
        Judged::Duplication,
    ),
    (
        &["audit"],
        &["--fail-on-findings", "--fail-on-warnings"],
        Judged::Duplication,
    ),
    (&["security"], &["--gate"], Judged::Security),
    (&["security"], PROMOTIONS, Judged::Security),
];

/// The options that count each warning as a failure in v3 and in v4.
const PROMOTIONS: &[&str] = &["--fail-on-findings", "--fail-on-issues", "--ci"];

fn has_option_gate(run: &FallowRun, judged: Judged) -> bool {
    OPTION_GATES.iter().any(|(commands, options, target)| {
        *target == judged && commands.contains(&run.command()) && run.has_any(options)
    })
}

/// Whether an option makes this `fallow security` run a gate.
pub(super) fn is_security_gate(run: &FallowRun) -> bool {
    has_option_gate(run, Judged::Security)
}

/// A command of the project, after the edits of the migration.
#[derive(Clone)]
pub(super) struct Command {
    pub file: String,
    pub line: usize,
    pub runs: Vec<FallowRun>,
    pub origin: Origin,
    /// The commands of a file with the same number all run, and each of them
    /// can fail the job. `None` is a command that a condition can skip.
    pub unit: Option<usize>,
}

/// Where a command comes from.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Origin {
    Script,
    /// A step of the Action or a job of the GitLab template. The v3 wrappers
    /// failed on the number of findings, without an option.
    Wrapper {
        counts: bool,
    },
}

/// The settings that v4 loads after the migration, as far as the gates of the
/// commands depend on them.
#[derive(Clone)]
pub(super) struct GateSettings {
    format: ConfigFormat,
    /// The path of the config, or `None` for a project without a config.
    pub config: Option<String>,
    /// The words for a config without a known path.
    pub place: Option<String>,
    /// The config has a duplication gate, and this run does not write its file
    /// set.
    pub unpinned: bool,
    /// The rules that v4 lowers from `error` and that the config does not set.
    lowered: Vec<String>,
    checks_file_length: bool,
    reports_clones: bool,
    v3: V3Duplication,
    audit: Value,
    security: SecurityScope,
}

/// The duplication settings of the config that v3 used.
#[derive(Clone)]
struct V3Duplication {
    /// The config turns on the near matches of the analysis.
    near: bool,
    /// The settings that failed a run on duplication.
    gates: Vec<&'static str>,
}

impl GateSettings {
    pub(super) fn new(
        config: &Value,
        path: Option<String>,
        format: ConfigFormat,
    ) -> Result<Self, String> {
        Ok(Self {
            format,
            config: path,
            place: None,
            unpinned: false,
            lowered: lowered_errors(&config["rules"])?,
            checks_file_length: checks_file_length(config),
            reports_clones: reports_clones(config),
            v3: V3Duplication {
                near: config.pointer("/duplication/near") == Some(&true.into()),
                gates: DUPLICATION_GATES
                    .iter()
                    .filter(|gate| gate.in_v3 && (gate.is_set)(config))
                    .map(|gate| gate.name)
                    .collect(),
            },
            audit: config["audit"].clone(),
            security: SecurityScope::from_config(config),
        })
    }

    /// The rules that failed this command in v3 and that only warn in v4.
    fn lowered_rules(&self, run: &FallowRun, origin: Origin) -> Vec<&str> {
        let command = run.command();
        if run.has_any(REPORTS)
            || run.has_any(&["--brief"])
            || run.has_any(PROMOTIONS)
            || (command == "audit" && self.promotes_audit(run))
        {
            return Vec::new();
        }
        let selects = |analysis: &str, key: &str| {
            run.selection(analysis)
                .unwrap_or_else(|| command != "audit" || self.audit[key] != false)
        };
        let (dead_code, complexity) = match command {
            "audit" => (
                selects("dead-code", "deadCode"),
                selects("health", "health"),
            ),
            // V3 also judged a combined run only in its human format.
            "" if origin == Origin::Script && !run.is_human() => (false, false),
            "" => (selects("dead-code", ""), selects("health", "")),
            "dead-code" | "check" => (true, false),
            "health" => (false, fails_on_complexity(run.options())),
            _ => (false, false),
        };
        let own = run.rules();
        self.lowered
            .iter()
            .map(String::as_str)
            .filter(|rule| {
                if COMPLEXITY_RULE_KEYS.contains(rule) {
                    let measured = *rule != "long-file"
                        || self.checks_file_length
                        || run.has_any(&["--max-file-lines"]);
                    return complexity && measured;
                }
                dead_code
                    && own.as_ref().is_none_or(|own| {
                        own.iter()
                            .any(|name| replacement_rule_code(name).unwrap_or(name) == *rule)
                    })
            })
            .collect()
    }

    /// Whether an audit counts each warning as a failure.
    fn promotes_audit(&self, run: &FallowRun) -> bool {
        run.has_any(&["--fail-on-findings", "--fail-on-warnings"])
            || (self.audit["failOnFindings"] == true
                && !run.has_any(&["--no-fail-on-findings", "--no-fail-on-warnings"]))
    }

    /// Whether the run fails on clone groups of each severity, or has a gate of
    /// a config without the v3 file set.
    fn gates_duplication(&self, run: &FallowRun, origin: Origin) -> bool {
        let unpinned = self.unpinned
            && matches!(run.command(), "" | "audit" | "dupes" | "duplication")
            && !run.has_any(REPORTS);
        if run.command() == "audit" && !self.reports_clones {
            return false;
        }
        (unpinned && self.selects_duplication(run)) || self.fails_on_clones(run, origin)
    }

    fn selects_duplication(&self, run: &FallowRun) -> bool {
        run.selection("duplication")
            .unwrap_or_else(|| run.command() != "audit" || self.audit["duplication"] != false)
    }

    /// Whether the run fails on clone groups of each severity.
    fn fails_on_clones(&self, run: &FallowRun, origin: Origin) -> bool {
        let is_audit = run.command() == "audit";
        if is_audit && !self.reports_clones {
            return false;
        }
        let counted = origin == Origin::Wrapper { counts: true }
            && matches!(run.command(), "" | "dupes" | "duplication");
        let promoted = is_audit && !run.has_any(REPORTS) && self.promotes_audit(run);
        self.selects_duplication(run)
            && (counted || promoted || has_option_gate(run, Judged::Duplication))
    }

    /// Whether a gate of the run counted near matches in v3. V4 reports these
    /// matches, but it does not count them.
    fn counted_near(&self, run: &FallowRun, origin: Origin) -> bool {
        let command = run.command();
        // V3 judged a combined run in a script only in its human format, or
        // with an option that promotes the findings.
        let is_report = command.is_empty() && origin == Origin::Script && !run.is_human();
        if run.has_any(AUDIT_VIEWS)
            || !(self.v3.near || run.has_any(&["--near", "--dupes-near"]))
            || run.has_any(&["--report-only"])
        {
            return false;
        }
        let has = |gate: &str| self.v3.gates.contains(&gate);
        let reports = self.selects_duplication(run);
        // `--no-findings-gate` keeps a threshold and a minimum score.
        let explicit = match command {
            "health" => run.has_any(&["--min-score"]),
            "" | "dupes" | "duplication" => {
                let value = run.value(&["--threshold", "--dupes-threshold"]);
                reports
                    && !is_report
                    && value.map_or_else(|| has("duplication.threshold"), arms_threshold)
            }
            "audit" => has("rules.introduced-clone-group") && reports && !run.has_any(REPORTS),
            _ => false,
        };
        let promoted = matches!(command, "" | "audit" | "dupes" | "duplication")
            && !run.has_any(REPORTS)
            && self.fails_on_clones(run, origin);
        explicit || promoted
    }

    /// The step for the gates that counted near matches. It has no setting to
    /// restore the v3 result, so the user must choose a check.
    fn near_step(&self, commands: &[Command]) -> Option<String> {
        let mut gates = Affected::default();
        let option = self.config_words();
        if self.v3.near {
            for name in &self.v3.gates {
                gates.lines.push(match self.place() {
                    Some(place) => format!("`{name}` in {place}"),
                    None => format!("`{name}`"),
                });
            }
        }
        for command in commands {
            if command
                .runs
                .iter()
                .any(|run| self.counted_near(run, command.origin))
            {
                gates.add(command, &[""]);
            }
        }
        gates.step(|lines, _| {
            format!(
                "V4 does not count near matches (`duplication.near`) in the duplication percentage, the health score or a gate. These gates counted them in v3 and can pass in v4: {lines}. No v4 setting restores this result. To fail on each near match, also run `fallow duplication{option} --near --format json --quiet | jq -e '(.near_clone_groups // []) | length == 0'`. If exact matches are sufficient for these gates, no change is necessary."
            )
        })
    }

    /// The options that select the config, with a space before them. Fallow finds
    /// a config with a default name in the project root and above it.
    fn config_words(&self) -> String {
        let Some(path) = &self.config else {
            return String::new();
        };
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let is_default = CONFIG_FILE_NAMES.contains(&name);
        match (is_default, dir) {
            (true, dir) if dir.split('/').all(|part| matches!(part, "" | "..")) => String::new(),
            (true, dir) => format!(" --root {}", quoted(dir)),
            (false, _) => format!(" --config {}", quoted(path)),
        }
    }

    /// Whether the run needs `--candidates` for the findings of v3.
    fn misses_security(&self, run: &FallowRun, origin: Origin) -> bool {
        run.command() == "security"
            && self.security.needs_option()
            && !run.has_any(&["--candidates"])
            && (is_security_gate(run)
                || self.security == SecurityScope::ErrorRules
                || origin == Origin::Wrapper { counts: true })
    }

    /// The steps for the gates that the migration cannot keep. Each step names
    /// the lines of its commands.
    pub(super) fn steps(
        &self,
        commands: &[Command],
        files: DuplicationFiles,
        notes: &[String],
    ) -> Vec<String> {
        let mut severity = Affected::default();
        let mut clones = Affected::default();
        let mut security = Affected::default();
        let mut counted = Affected::default();
        for command in commands {
            for run in &command.runs {
                severity.add(command, &self.lowered_rules(run, command.origin));
                if self.gates_duplication(run, command.origin) && !files.settled {
                    clones.add(command, &[""]);
                }
                if self.misses_security(run, command.origin) {
                    security.add(command, &[""]);
                }
                if run.command() == "security"
                    && command.origin == (Origin::Wrapper { counts: true })
                    && !is_security_gate(run)
                {
                    counted.add(command, &[""]);
                }
            }
        }
        let config = self.config_step(&severity.names);
        let mut steps: Vec<String> = severity
            .step(|lines, rules| self.severity_step(lines, rules))
            .into_iter()
            .chain(config)
            .collect();
        steps.extend(architecture_steps(commands, notes));
        steps.extend(clones.step(|lines, _| {
            format!(
                "These commands fail on duplication, and their result can change in v4: {lines}. {} Do this before you convert a v3 duplication baseline. After a change of the file set, save each v4 duplication baseline again.",
                files.file_set_step(self.place().as_deref().unwrap_or("the config"))
            )
        }));
        steps.extend(self.near_step(commands));
        steps.extend(security.step(|lines, _| {
            format!(
                "These commands gate on security candidates: {lines}. By default, v4 reports only matches with source evidence, and it exits 2 when that scope leaves out each finding of the gate. To keep the v3 result, add `--candidates` to each command, or set `security.candidates` to `[\"security-sinks\", \"server-leaks\"]` in {}. In an Action step, add the option to `args`. In a GitLab job, add it to `FALLOW_ARGS`.",
                self.place().as_deref().unwrap_or("a `.fallowrc.json` file")
            )
        }));
        steps.extend(counted.step(|lines, _| {
            format!(
                "The v3 Action and GitLab template failed on each security candidate: {lines}. In v4 these jobs pass on a warning. To keep the gate, set `fail-on-findings: true` in the Action step, or `FALLOW_FAIL_ON_FINDINGS: \"true\"` in the GitLab job."
            )
        }));
        steps
    }

    /// The step for a file length limit that the config sets. The user can
    /// also run the command by hand, so the step needs no command.
    fn config_step(&self, named: &[&str]) -> Option<String> {
        let path = self.config.as_ref()?;
        let rules: Vec<&str> = self
            .lowered
            .iter()
            .map(String::as_str)
            .filter(|rule| *rule == "long-file" && self.checks_file_length)
            .filter(|rule| !named.contains(rule))
            .collect();
        (!rules.is_empty()).then(|| {
            format!(
                "V4 lowers the severity of {} from error to warn. `{path}` configures these checks, and a run that failed on such a finding in v3 passes in v4. To keep these gates, {}.",
                rules.join(", "),
                self.error_settings(&rules)
            )
        })
    }

    fn severity_step(&self, lines: &str, rules: &[&str]) -> String {
        let names = rules.join(", ");
        let settings = self.error_settings(rules);
        format!(
            "V4 lowers the severity of {names} from error to warn. These commands failed on such a finding in v3 and pass in v4: {lines}. To keep these gates, {settings}."
        )
    }

    fn place(&self) -> Option<String> {
        let path = self.config.as_ref().map(|path| format!("`{path}`"));
        path.or_else(|| self.place.clone())
    }

    /// The instruction that sets the rules to `error`. The user can copy the
    /// values into the config.
    fn error_settings(&self, rules: &[&str]) -> String {
        if let Some(path) = &self.config
            && !matches!(self.format, ConfigFormat::Json)
        {
            let lines: Vec<String> = rules
                .iter()
                .map(|rule| format!("`{rule} = \"error\"`"))
                .collect();
            return format!(
                "set these values in the `[rules]` table of `{path}`: {}",
                lines.join(", ")
            );
        }
        let rules: Map<String, Value> = rules
            .iter()
            .map(|rule| ((*rule).to_owned(), "error".into()))
            .collect();
        let place = match self.place() {
            Some(place) => format!("set these values in {place}"),
            None => "create a `.fallowrc.json` file with these values".to_owned(),
        };
        format!("{place}: `{}`", json!({ "rules": rules }))
    }
}

/// The steps for the checks that v4 moved out of `dead-code`, one for each
/// command that the user must add.
fn architecture_steps(commands: &[Command], notes: &[String]) -> Vec<String> {
    let mut found: Vec<((String, Option<&str>), Affected)> = Vec::new();
    for command in commands {
        for run in command.runs.iter().filter(|run| is_plain_dead_code(run)) {
            let covered = commands
                .iter()
                .filter(|other| runs_together(other, command))
                .flat_map(|other| &other.runs)
                .any(|other| covers_architecture(other, run));
            if covered || has_architecture_note(notes, command) {
                continue;
            }
            let text = (run.architecture_command(), run.dir());
            let index = found.iter().position(|(known, _)| *known == text);
            let index = index.unwrap_or_else(|| {
                found.push((text, Affected::default()));
                found.len() - 1
            });
            found[index].1.add(command, &[""]);
        }
    }
    found
        .into_iter()
        .filter_map(|((text, dir), affected)| {
            affected.step(|lines, _| {
                let place = match dir {
                    None => " in the directory of the command".to_owned(),
                    Some("") => String::new(),
                    Some(dir) => format!(" in the directory `{dir}`"),
                };
                format!(
                    "V4 moved cycles, boundary violations and policy violations out of `dead-code`: {lines}. To keep these checks{place}, also run `{text}` in the same job or script."
                )
            })
        })
        .collect()
}

/// Whether the run had the architecture findings of v3.
fn is_plain_dead_code(run: &FallowRun) -> bool {
    run.is_unnamed()
        || matches!(run.command(), "dead-code" | "check")
            && run.rules().is_none()
            && !run.has_any(REPORTS)
}

/// The options of `fallow audit` that print a view and do not judge it.
const AUDIT_VIEWS: &[&str] = &[
    "--brief",
    "--decisions",
    "--walkthrough",
    "--walkthrough-guide",
    "--walkthrough-file",
];

/// The options that switch off the findings gate.
const REPORTS: &[&str] = &["--report-only", "--no-findings-gate"];

/// Whether a run of both commands is certain when one of them runs.
fn runs_together(one: &Command, other: &Command) -> bool {
    one.unit.is_some() && one.unit == other.unit && one.file == other.file
}

/// Whether a run fails on the architecture findings of `run`.
fn covers_architecture(other: &FallowRun, run: &FallowRun) -> bool {
    let includes = match other.command() {
        "architecture" => true,
        "" => !other.is_unnamed() && other.selection("architecture") != Some(false),
        _ => false,
    };
    includes && other.rules().is_none() && !other.has_any(REPORTS) && other.has_scope_of(run)
}

/// Whether another note already names the command for this line. The migration
/// can add lines to a wrapper job, and its note has the line before the edit.
fn has_architecture_note(notes: &[String], command: &Command) -> bool {
    let place = match command.origin {
        Origin::Script => format!("{}:{}:", command.file, command.line),
        Origin::Wrapper { .. } => format!("{}:", command.file),
    };
    notes
        .iter()
        .any(|note| note.starts_with(&place) && note.contains("architecture"))
}

/// The commands that one step names, and the rules that it is about.
#[derive(Default)]
struct Affected<'a> {
    lines: Vec<String>,
    names: Vec<&'a str>,
}

impl<'a> Affected<'a> {
    fn add(&mut self, command: &Command, names: &[&'a str]) {
        if names.is_empty() {
            return;
        }
        let line = format!("{}:{}", command.file, command.line);
        if !self.lines.contains(&line) {
            self.lines.push(line);
        }
        for name in names {
            if !self.names.contains(name) {
                self.names.push(name);
            }
        }
    }

    fn step(mut self, text: impl FnOnce(&str, &[&str]) -> String) -> Option<String> {
        self.names.sort_unstable();
        (!self.lines.is_empty()).then(|| text(&self.lines.join(", "), &self.names))
    }
}

pub(super) fn selects_security(config: &Value) -> bool {
    config
        .pointer("/security/candidates")
        .is_some_and(|value| !value.is_null())
}

pub(super) fn has_security_error(config: &Value) -> bool {
    rule_sets(config).any(|rules| {
        rules.as_object().is_some_and(|rules| {
            rules
                .iter()
                .any(|(name, severity)| severity == "error" && is_v4_security_rule_name(name))
        })
    })
}

/// Whether the config sets a limit for the length of a file. V3 and v4 have no
/// limit by default.
pub(super) fn checks_file_length(config: &Value) -> bool {
    let is_set = |section: &Value| {
        section["maxFileLines"]
            .as_f64()
            .is_some_and(|limit| limit > 0.0)
    };
    let health = &config["health"];
    is_set(health)
        || health["thresholdOverrides"]
            .as_array()
            .is_some_and(|items| items.iter().any(is_set))
}
