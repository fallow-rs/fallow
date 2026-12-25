//! Hooks step: the commit and push gate, delegated to the
//! `setup hooks install --target agent` engine so both entry points stay
//! byte-identical.

use super::{Ctx, Harness, Mode, Reason, Scope, Step, StepReport, StepRow as _, StepStatus};
use crate::agent_install::CtxFlags;
use crate::setup_hooks::SetupHooksFlags;
use crate::setup_hooks::{
    AgentsBlockReport, AgentsOutcome, GateReport, HookAgentArg, ScriptOutcome, SettingsOutcome,
    SetupHooksOptions, execute_agent_hooks, gate_script_refusal, symlinked_hook_target,
};

pub fn install(ctx: &Ctx, harnesses: &[Harness]) -> Vec<StepReport> {
    let blockers = preflight(ctx, harnesses);
    if !blockers.is_empty() {
        return blockers;
    }
    harnesses.iter().flat_map(|h| run(ctx, *h)).collect()
}

pub fn uninstall(ctx: &Ctx, harnesses: &[Harness]) -> Vec<StepReport> {
    let blockers = preflight(ctx, harnesses);
    if !blockers.is_empty() {
        return blockers;
    }
    harnesses.iter().flat_map(|h| run(ctx, *h)).collect()
}

/// Pre-validate all selected harness gates before any harness writes or deletes
/// files. Returns blocker rows when any gate would refuse or fail.
pub fn preflight(ctx: &Ctx, harnesses: &[Harness]) -> Vec<StepReport> {
    let mut blockers = Vec::new();
    for &harness in harnesses {
        let Some(agent) = hook_agent(harness) else {
            continue;
        };
        let dry_opts = hook_options(ctx, agent, true);
        match symlinked_hook_target(&dry_opts, ctx.mode) {
            Ok(Some(_)) => continue,
            Ok(None) => {}
            Err(message) => {
                blockers.push(StepReport::failed(
                    Some(harness),
                    Step::Hooks,
                    ctx.scope(),
                    message,
                ));
                continue;
            }
        }
        match gate_script_refusal(&dry_opts, ctx.mode) {
            Ok(Some((script_path, message))) => {
                blockers.push(
                    StepReport::new(Some(harness), Step::Hooks, StepStatus::Refused, ctx.scope())
                        .path(ctx, &script_path)
                        .reason(Reason::UserEdited)
                        .detail(message),
                );
                continue;
            }
            Ok(None) => {}
            Err(message) => {
                blockers.push(StepReport::failed(
                    Some(harness),
                    Step::Hooks,
                    ctx.scope(),
                    message,
                ));
                continue;
            }
        }
        if let Err(message) = execute_agent_hooks(&dry_opts, ctx.mode) {
            blockers.push(StepReport::failed(
                Some(harness),
                Step::Hooks,
                ctx.scope(),
                message,
            ));
        }
    }
    blockers
}

const fn hook_agent(harness: Harness) -> Option<HookAgentArg> {
    match harness {
        Harness::Claude => Some(HookAgentArg::Claude),
        Harness::Codex => Some(HookAgentArg::Codex),
        Harness::Grok => Some(HookAgentArg::Grok),
        Harness::Opencode | Harness::Gemini | Harness::Copilot => None,
    }
}

fn hook_options(ctx: &Ctx, agent: HookAgentArg, dry_run: bool) -> SetupHooksOptions<'_> {
    SetupHooksOptions {
        root: &ctx.root,
        agent: Some(agent),
        flags: fallow_types::flag_set!(SetupHooksFlags {
            DRY_RUN: dry_run,
            FORCE: ctx.flags.contains(CtxFlags::FORCE),
            USER: ctx.flags.contains(CtxFlags::USER),
            GITIGNORE_CLAUDE: ctx.flags.contains(CtxFlags::GITIGNORE_CLAUDE),
            UNINSTALL: ctx.mode == Mode::Uninstall,
        }),
        home: ctx.home.as_deref(),
        strict: ctx.strict,
        local_only: ctx.local_only,
    }
}

fn run(ctx: &Ctx, harness: Harness) -> Vec<StepReport> {
    let agent = match harness {
        Harness::Claude => HookAgentArg::Claude,
        Harness::Codex => HookAgentArg::Codex,
        Harness::Grok => HookAgentArg::Grok,
        Harness::Opencode => {
            return vec![
                StepReport::new(Some(harness), Step::Hooks, StepStatus::Skipped, ctx.scope())
                    .reason(Reason::UnsupportedHarness)
                    .detail("OpenCode uses JavaScript/TypeScript plugins under .opencode/plugins/ instead of a shell PreToolUse hook. It still reads AGENTS.md"),
            ];
        }
        Harness::Gemini => {
            return vec![
                StepReport::new(Some(harness), Step::Hooks, StepStatus::Skipped, ctx.scope())
                    .reason(Reason::UnsupportedHarness)
                    .detail("Gemini CLI uses a different BeforeTool hook contract in .gemini/settings.json. It still reads AGENTS.md through GEMINI.md"),
            ];
        }
        Harness::Copilot => {
            return vec![
                StepReport::new(Some(harness), Step::Hooks, StepStatus::Skipped, ctx.scope())
                    .reason(Reason::UnsupportedHarness)
                    .detail("GitHub Copilot uses a different .github/hooks contract. It still reads AGENTS.md"),
            ];
        }
    };
    let opts = hook_options(ctx, agent, ctx.flags.contains(CtxFlags::DRY_RUN));
    match symlinked_hook_target(&opts, ctx.mode) {
        Ok(Some(target)) => {
            return vec![
                StepReport::new(Some(harness), Step::Hooks, StepStatus::Skipped, ctx.scope())
                    .path(ctx, &target.path)
                    .symlinked(ctx, &target.link),
            ];
        }
        Ok(None) => {}
        Err(message) => {
            return vec![StepReport::failed(
                Some(harness),
                Step::Hooks,
                ctx.scope(),
                message,
            )];
        }
    }
    match gate_script_refusal(&opts, ctx.mode) {
        Ok(Some((script_path, message))) => {
            return vec![
                StepReport::new(Some(harness), Step::Hooks, StepStatus::Refused, ctx.scope())
                    .path(ctx, &script_path)
                    .reason(Reason::UserEdited)
                    .detail(message),
            ];
        }
        Ok(None) => {}
        Err(message) => {
            return vec![StepReport::failed(
                Some(harness),
                Step::Hooks,
                ctx.scope(),
                message,
            )];
        }
    }
    let report = match execute_agent_hooks(&opts, ctx.mode) {
        Ok(Some(report)) => report,
        Ok(None) => return Vec::new(),
        Err(message) => {
            return vec![StepReport::failed(
                Some(harness),
                Step::Hooks,
                ctx.scope(),
                message,
            )];
        }
    };

    let mut steps: Vec<StepReport> = Vec::new();
    if let Some(claude) = report.claude {
        steps.extend(gate_steps(ctx, harness, &claude, "PreToolUse gate handler"));
    }
    if let Some(grok) = report.grok {
        steps.extend(gate_steps(
            ctx,
            harness,
            &grok,
            "beforeShellExecution gate handler",
        ));
    }
    if let Some(codex) = report.codex {
        steps.extend(gate_steps(
            ctx,
            harness,
            &codex.gate,
            "PreToolUse gate handler; Codex runs it after you trust it in /hooks",
        ));
        if let Some(block) = &codex.agents_block {
            steps.push(routing_block_step(ctx, harness, block));
        }
    }
    steps
}

/// Rows for one script-backed gate: the hook config handler and the script.
fn gate_steps(
    ctx: &Ctx,
    harness: Harness,
    gate: &GateReport,
    handler_detail: &str,
) -> Vec<StepReport> {
    let settings_status = match (&gate.settings_outcome, ctx.mode) {
        (SettingsOutcome::Created | SettingsOutcome::Updated { .. }, Mode::Install) => {
            StepStatus::Written
        }
        (SettingsOutcome::Updated { .. }, Mode::Uninstall) => StepStatus::Removed,
        (SettingsOutcome::Created, Mode::Uninstall) => StepStatus::Unchanged,
        (SettingsOutcome::Unchanged { .. } | SettingsOutcome::NotPresent, _) => {
            StepStatus::Unchanged
        }
    };
    let handler = StepReport::new(Some(harness), Step::Hooks, settings_status, ctx.scope())
        .path(ctx, &gate.settings_path)
        .detail(handler_detail);
    let (script_status, reason) = match gate.script_outcome {
        ScriptOutcome::Created | ScriptOutcome::Updated => (StepStatus::Written, None),
        ScriptOutcome::Removed => (StepStatus::Removed, None),
        ScriptOutcome::Unchanged | ScriptOutcome::NotPresent => (StepStatus::Unchanged, None),
        ScriptOutcome::UserEditedPreserved => (StepStatus::Refused, Some(Reason::UserEdited)),
    };
    let mut script = StepReport::new(Some(harness), Step::Hooks, script_status, ctx.scope())
        .path(ctx, &gate.script_path)
        .detail("gate script");
    if matches!(gate.script_outcome, ScriptOutcome::UserEditedPreserved) {
        script.detail =
            Some("modified or not fallow-generated; pass --force to replace it".to_string());
    }
    script.reason = reason;
    vec![handler, script]
}

fn routing_block_step(ctx: &Ctx, harness: Harness, block: &AgentsBlockReport) -> StepReport {
    let (status, reason) = match block.outcome {
        AgentsOutcome::Inserted | AgentsOutcome::Replaced => (StepStatus::Written, None),
        AgentsOutcome::Removed => (StepStatus::Removed, None),
        AgentsOutcome::Unchanged | AgentsOutcome::NotPresent => (StepStatus::Unchanged, None),
        AgentsOutcome::MalformedPreserved => {
            (StepStatus::Refused, Some(Reason::ManagedBlockMalformed))
        }
    };
    let detail = match block.outcome {
        AgentsOutcome::MalformedPreserved => {
            "fallow markers are out of order; repair AGENTS.md by hand".to_string()
        }
        _ => "routing block".to_string(),
    };
    let mut step = StepReport::new(Some(harness), Step::Hooks, status, Scope::Shared)
        .path(ctx, &block.path)
        .detail(detail);
    step.reason = reason;
    step
}
