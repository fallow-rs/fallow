//! Guardrails step: `audit.failOnBaselineGrowth` and `audit.failOnWeakening` in
//! the project config.
//!
//! The commit gate and CI both run `fallow audit`, and both read these keys, so
//! one reviewed setting covers them. The hook script has no switch of its own.
//!
//! A new setup turns the gates on. An existing setup stays as it is, because a
//! gate that starts to fail after an upgrade is a surprise for a team. The
//! caller passes `--guardrails` to turn them on there.

use std::path::{Path, PathBuf};

use fallow_config::{
    CodeConfigTrust, ConfigFormat, FailOnWeakening, FallowConfig, WeakeningKind,
    set_config_value_in_string,
};
use fallow_output::{AgentGateState, AgentGateStatus, AgentGuardrailGate};

use super::{Ctx, CtxFlags, Mode, Reason, Scope, Step, StepReport, StepRow as _, StepStatus};
use crate::setup_hooks::{
    AGENTS_BLOCK_START, CLAUDE_GATE_DIR, CODEX_GATE_DIR, GROK_GATE_DIR, is_generated_gate_script,
};
use crate::state_file::read_optional_text_in_root;

/// The first release that reads `audit.failOnBaselineGrowth`. An older fallow
/// stops at the unknown key, so the config names this version as its minimum.
const FIRST_VERSION: (u64, u64, u64) = (4, 3, 0);
const NEW_CONFIG_FILE: &str = ".fallowrc.json";
const SCHEMA_URL: &str = "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json";
/// The flag that turns the gates on, for a message.
pub const ENABLE_COMMAND: &str = "fallow setup agent install --guardrails";

const GROWTH_KEY: &str = "audit.failOnBaselineGrowth";
const WEAKENING_KEY: &str = "audit.failOnWeakening";

/// Whether a run turns the gates on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// `--no-guardrails`.
    Never,
    /// No flag: a new setup turns the gates on, an existing setup does not.
    NewSetup,
    /// `--guardrails`.
    Always,
}

impl Request {
    pub const fn from_flags(on: bool, off: bool) -> Self {
        match (on, off) {
            (true, _) => Self::Always,
            (_, true) => Self::Never,
            _ => Self::NewSetup,
        }
    }
}

/// The two gates as the config of the project sets them.
struct Settings {
    /// The config file, or `None` for a project without one.
    path: Option<PathBuf>,
    growth: Option<bool>,
    weakening: Option<FailOnWeakening>,
    minimum_version: Option<String>,
}

impl Settings {
    fn read(root: &Path) -> Result<Self, String> {
        let path = FallowConfig::try_find_config_path_with_trust(root, CodeConfigTrust::Deny)?;
        let Some(path) = path else {
            return Ok(Self {
                path: None,
                growth: None,
                weakening: None,
                minimum_version: None,
            });
        };
        let mut options = fallow_engine::project_config::ConfigFileOptions::default();
        options.code_config = CodeConfigTrust::Deny;
        let file = fallow_engine::project_config::load_config_file(root, Some(&path), options)
            .map_err(|error| first_line(error.message()))?;
        Ok(Self {
            growth: file.config.audit.fail_on_baseline_growth,
            weakening: file.config.audit.fail_on_weakening.clone(),
            minimum_version: file.config.minimum_version,
            path: Some(path),
        })
    }

    fn growth_on(&self) -> bool {
        self.growth == Some(true)
    }

    fn weakening_kinds(&self) -> Vec<WeakeningKind> {
        self.weakening
            .as_ref()
            .map_or_default(FailOnWeakening::kinds)
    }

    /// The gates that `request` turns on: each gate without a value, and with
    /// `--guardrails` also a gate that the config turns off.
    fn missing(&self, request: Request) -> Vec<AgentGuardrailGate> {
        let explicit = request == Request::Always;
        let mut missing = Vec::new();
        if self.growth.is_none() || (explicit && !self.growth_on()) {
            missing.push(AgentGuardrailGate::BaselineGrowth);
        }
        if self.weakening.is_none() || (explicit && self.weakening_kinds().is_empty()) {
            missing.push(AgentGuardrailGate::GuardrailWeakening);
        }
        missing
    }
}

fn first_line(message: &str) -> String {
    message.lines().next().unwrap_or_default().to_owned()
}

/// Whether fallow already set up an agent in this project: a gate script or the
/// managed text in `AGENTS.md` exists. Read this before a step writes a file.
pub fn is_existing_setup(root: &Path) -> bool {
    let read = |path: PathBuf| read_optional_text_in_root(root, &path).ok().flatten();
    [CLAUDE_GATE_DIR, CODEX_GATE_DIR, GROK_GATE_DIR]
        .iter()
        .filter_map(|dir| read(root.join(dir).join("hooks/fallow-gate.sh")))
        .any(|script| is_generated_gate_script(&script))
        || read(root.join("AGENTS.md")).is_some_and(|text| {
            text.contains(AGENTS_BLOCK_START) || text.contains(super::MARKER_PREFIX)
        })
}

fn row(status: StepStatus) -> StepReport {
    StepReport::new(None, Step::Guardrails, status, Scope::Shared)
}

/// Turn the gates on, or say why they stay as they are. No row for
/// `--no-guardrails` and for a user-scope install, which has no project config.
pub fn install(ctx: &Ctx, request: Request, existing_setup: bool) -> Option<StepReport> {
    if request == Request::Never || ctx.flags.contains(CtxFlags::USER) {
        return None;
    }
    let settings = match Settings::read(&ctx.root) {
        Ok(settings) => settings,
        Err(message) => {
            return Some(
                row(StepStatus::Skipped)
                    .reason(Reason::ConfigNotEditable)
                    .detail(format!(
                        "fallow cannot read the config: {}. {}",
                        message.trim_end_matches('.'),
                        by_hand()
                    )),
            );
        }
    };
    let path = settings
        .path
        .clone()
        .unwrap_or_else(|| ctx.root.join(NEW_CONFIG_FILE));
    let missing = settings.missing(request);
    if missing.is_empty() {
        return Some(
            row(StepStatus::Unchanged)
                .path(ctx, &path)
                .detail(describe(&settings)),
        );
    }
    if request == Request::NewSetup && existing_setup {
        return Some(
            row(StepStatus::Skipped)
                .path(ctx, &path)
                .reason(Reason::ExistingSetup)
                .detail(format!(
                    "{} off. To fail a commit that grows a baseline or weakens a check, run {ENABLE_COMMAND}",
                    off_label(&missing)
                )),
        );
    }
    if let Some(installed) = older_installed_fallow(&ctx.root) {
        return Some(
            row(StepStatus::Skipped)
                .path(ctx, &path)
                .reason(Reason::FallowTooOld)
                .detail(format!(
                    "node_modules has fallow {installed}, which rejects {GROWTH_KEY}. Upgrade it to {} or newer, then run {ENABLE_COMMAND}",
                    minimum_version()
                )),
        );
    }
    if let Some(link) = ctx.symlink_on([path.as_path()]) {
        return Some(
            row(StepStatus::Skipped)
                .path(ctx, &path)
                .symlinked(ctx, &link),
        );
    }
    Some(match write(ctx, &settings, &path, &missing) {
        Ok(()) => row(StepStatus::Written).path(ctx, &path).detail(format!(
            "{}{}",
            written_detail(&missing),
            unreadable_parent_note(&ctx.root, &settings)
        )),
        Err(WriteError::NotEditable(message)) => row(StepStatus::Skipped)
            .path(ctx, &path)
            .reason(Reason::ConfigNotEditable)
            .detail(message),
        Err(WriteError::Io(message)) => {
            StepReport::failed(None, Step::Guardrails, Scope::Shared, message).path(ctx, &path)
        }
    })
}

/// Say that uninstall keeps the keys: CI can depend on them.
pub fn uninstall(ctx: &Ctx) -> Option<StepReport> {
    debug_assert_eq!(ctx.mode, Mode::Uninstall);
    if ctx.flags.contains(CtxFlags::USER) {
        return None;
    }
    let settings = Settings::read(&ctx.root).ok()?;
    let path = settings.path.clone()?;
    (settings.growth_on() || !settings.weakening_kinds().is_empty()).then(|| {
        row(StepStatus::Unchanged).path(ctx, &path).detail(format!(
            "kept, because CI can use these gates. Remove {GROWTH_KEY} and {WEAKENING_KEY} to turn them off"
        ))
    })
}

/// The state of both gates, for `setup agent status`.
pub fn status(root: &Path) -> Vec<AgentGateStatus> {
    let settings = Settings::read(root);
    let gate = |gate, config_key: &str, state, detail| AgentGateStatus {
        gate,
        state,
        config_key: config_key.to_owned(),
        detail,
    };
    let settings = match settings {
        Ok(settings) => settings,
        Err(message) => {
            let detail = Some(format!("fallow cannot read the config: {message}"));
            return vec![
                gate(
                    AgentGuardrailGate::BaselineGrowth,
                    GROWTH_KEY,
                    AgentGateState::Unknown,
                    detail.clone(),
                ),
                gate(
                    AgentGuardrailGate::GuardrailWeakening,
                    WEAKENING_KEY,
                    AgentGateState::Unknown,
                    detail,
                ),
            ];
        }
    };
    let state = |on| {
        if on {
            AgentGateState::On
        } else {
            AgentGateState::Off
        }
    };
    let kinds = settings.weakening_kinds();
    vec![
        gate(
            AgentGuardrailGate::BaselineGrowth,
            GROWTH_KEY,
            state(settings.growth_on()),
            None,
        ),
        gate(
            AgentGuardrailGate::GuardrailWeakening,
            WEAKENING_KEY,
            state(!kinds.is_empty()),
            (!kinds.is_empty()).then(|| kind_names(&kinds)),
        ),
    ]
}

fn kind_names(kinds: &[WeakeningKind]) -> String {
    kinds
        .iter()
        .map(|kind| kind.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn describe(settings: &Settings) -> String {
    let kinds = settings.weakening_kinds();
    let growth = if settings.growth_on() { "on" } else { "off" };
    let weakening = if kinds.is_empty() {
        "off".to_owned()
    } else {
        kind_names(&kinds)
    };
    format!("your config sets {GROWTH_KEY}: {growth}, {WEAKENING_KEY}: {weakening}")
}

fn off_label(missing: &[AgentGuardrailGate]) -> &'static str {
    match missing {
        [AgentGuardrailGate::BaselineGrowth] => "the baseline growth gate is",
        [AgentGuardrailGate::GuardrailWeakening] => "the guardrail weakening gate is",
        _ => "the baseline growth gate and the guardrail weakening gate are",
    }
}

fn written_detail(missing: &[AgentGuardrailGate]) -> String {
    let effects: Vec<&str> = missing
        .iter()
        .map(|gate| match gate {
            AgentGuardrailGate::BaselineGrowth => "adds a finding to a baseline",
            AgentGuardrailGate::GuardrailWeakening => "weakens a check",
        })
        .collect();
    format!(
        "fallow audit fails, in the commit gate and in CI, when a change {}. Pass --no-guardrails to skip",
        effects.join(" or ")
    )
}

/// The weakening gate compares its own setting with the base config. It cannot
/// read a package, a URL, or a path outside the project scope, so it fails the
/// change that adds the setting.
fn unreadable_parent_note(root: &Path, settings: &Settings) -> String {
    settings
        .path
        .as_deref()
        .map_or_default(|path| fallow_engine::diff_risk::unreadable_config_sources(root, path))
        .first()
        .map_or_default(|entry| {
            format!(
                ". The config extends {entry}, which the gate cannot compare, so the gate also fails the change that adds these keys. Review that change, then run its audit with --no-fail-on-weakening"
            )
        })
}

/// The value that `minimumVersion` gets. A build before the first release with
/// the key names its own version, so it can read the config that it wrote.
fn minimum_version() -> String {
    let running = parse_version(env!("CARGO_PKG_VERSION")).unwrap_or(FIRST_VERSION);
    let (major, minor, patch) = running.min(FIRST_VERSION);
    format!("{major}.{minor}.{patch}")
}

/// `MAJOR.MINOR.PATCH`, without the prerelease and build parts.
fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|part| part.parse().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// The version of the fallow in `node_modules`, when it does not know the keys.
fn older_installed_fallow(root: &Path) -> Option<String> {
    let manifest = root.join("node_modules/fallow/package.json");
    let text = std::fs::read_to_string(manifest).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let version = value.get("version")?.as_str()?;
    (parse_version(version)? < parse_version(&minimum_version())?).then(|| version.to_owned())
}

enum WriteError {
    NotEditable(String),
    Io(String),
}

/// The default value of `audit.failOnWeakening` for a new setup.
fn default_kinds() -> serde_json::Value {
    WeakeningKind::AGENT_SETUP
        .iter()
        .map(|kind| kind.as_str())
        .collect()
}

fn by_hand() -> String {
    format!(
        "Add {GROWTH_KEY}: true and {WEAKENING_KEY}: {} by hand",
        default_kinds()
    )
}

fn write(
    ctx: &Ctx,
    settings: &Settings,
    path: &Path,
    missing: &[AgentGuardrailGate],
) -> Result<(), WriteError> {
    let mut edits: Vec<(&[&str], serde_json::Value)> = Vec::new();
    let too_low = settings
        .minimum_version
        .as_deref()
        .and_then(parse_version)
        .is_none_or(|declared| Some(declared) < parse_version(&minimum_version()));
    if too_low {
        edits.push((&["minimumVersion"], minimum_version().into()));
    }
    for gate in missing {
        edits.push(match gate {
            AgentGuardrailGate::BaselineGrowth => (&["audit", "failOnBaselineGrowth"], true.into()),
            AgentGuardrailGate::GuardrailWeakening => {
                (&["audit", "failOnWeakening"], default_kinds())
            }
        });
    }
    let (mut text, format) = if settings.path.is_some() {
        read_editable(ctx, path)?
    } else {
        let schema = if ctx.root.join("node_modules/fallow/schema.json").is_file() {
            "./node_modules/fallow/schema.json"
        } else {
            SCHEMA_URL
        };
        (
            format!("{{\n  \"$schema\": \"{schema}\"\n}}\n"),
            ConfigFormat::Json,
        )
    };
    for (key_path, value) in edits {
        text = set_config_value_in_string(&text, format, key_path, &value)
            .map_err(|error| WriteError::NotEditable(first_line(&error.to_string())))?;
    }
    if ctx.flags.contains(CtxFlags::DRY_RUN) {
        return Ok(());
    }
    fallow_config::atomic_write(path, text.as_bytes())
        .map_err(|error| WriteError::Io(format!("cannot write {}: {error}", path.display())))
}

/// The text of a config file that fallow can edit: a JSON or TOML file in the
/// project root. A code config needs an edit by a person, and a config above the
/// root belongs to another project too.
fn read_editable(ctx: &Ctx, path: &Path) -> Result<(String, ConfigFormat), WriteError> {
    let by_hand = |why: &str| WriteError::NotEditable(format!("{why}. {}", by_hand()));
    if path.parent() != Some(ctx.root.as_path()) {
        return Err(by_hand("the config is above the project root"));
    }
    let format = match path.extension().and_then(|extension| extension.to_str()) {
        Some("json" | "jsonc") => ConfigFormat::Json,
        Some("toml") => ConfigFormat::Toml,
        _ => return Err(by_hand("fallow does not edit a config that is code")),
    };
    let text = std::fs::read_to_string(path)
        .map_err(|error| WriteError::Io(format!("cannot read {}: {error}", path.display())))?;
    Ok((text, format))
}

#[cfg(test)]
#[path = "guardrails_tests.rs"]
mod tests;
