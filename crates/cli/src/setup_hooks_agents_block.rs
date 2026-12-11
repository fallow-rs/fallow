//! Body of the managed `AGENTS.md` block. The body follows the installed
//! gate: its strict mode and the config file format of the project.

use std::path::Path;

use super::script::existing_gate_is_strict;

/// Template of the managed block. `@@RUNTIME_ERROR@@` and `@@GATE_ALL@@`
/// take the sentences of [`agents_block_body`].
const AGENTS_BLOCK_TEMPLATE: &str = include_str!("setup_hooks/agents_block.md");

const RUNTIME_ERROR_PASSES: &str =
    "A JSON runtime error such as `{ \"error\": true, ... }` does not block.";
const RUNTIME_ERROR_BLOCKS: &str = "The gate runs in strict mode: a runtime error, an unexpected exit code, or an unreadable report also blocks a `git commit` or `git push`. Fix the cause of the error before you try again.";

/// The managed block body for a gate with strict mode `strict` in the project
/// at `root`. The `audit.gate` hint uses the syntax of the config file that
/// fallow finds from `root`, and a neutral form when the project has none.
#[must_use]
pub fn agents_block_body(root: &Path, strict: bool) -> String {
    let runtime_error = if strict {
        RUNTIME_ERROR_BLOCKS
    } else {
        RUNTIME_ERROR_PASSES
    };
    AGENTS_BLOCK_TEMPLATE
        .replace("@@RUNTIME_ERROR@@", runtime_error)
        .replace("@@GATE_ALL@@", &gate_all_hint(root))
}

fn gate_all_hint(root: &Path) -> String {
    let path = fallow_engine::project_config::find_config_file(root);
    let name = path
        .as_deref()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned());
    let is_toml = path
        .as_deref()
        .and_then(Path::extension)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"));
    match name {
        Some(name) if is_toml => {
            format!("Set `[audit] gate = \"all\"` in `{name}`")
        }
        Some(name) => format!("Set `\"audit\": {{ \"gate\": \"all\" }}` in `{name}`"),
        None => "Set `audit.gate` to `\"all\"` in the fallow config file".to_string(),
    }
}

/// Strict mode for the block: the `--strict` or `--no-strict` choice, else
/// strict when a fallow-written project gate script of Claude Code or Codex
/// has strict mode on. The block is one text for every harness, so a strict
/// gate of one harness makes the block strict.
#[must_use]
pub fn agents_block_strict(root: &Path, explicit: Option<bool>) -> bool {
    explicit.unwrap_or_else(|| {
        [".claude", ".codex"].iter().any(|dir| {
            existing_gate_is_strict(&root.join(dir).join("hooks").join("fallow-gate.sh"))
        })
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::ExitCode;

    use tempfile::tempdir;

    use super::agents_block_body;
    use crate::setup_hooks::tests::opts;
    use crate::setup_hooks::{
        AGENTS_BLOCK_END, AGENTS_BLOCK_START, AgentsOutcome, HookAgentArg, is_strict_gate_script,
        remove_managed_block, run_setup_hooks, upsert_managed_block,
    };

    #[test]
    fn agents_block_replaces_managed_section_in_place() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");
        let seeded =
            format!("# agents\n\n{AGENTS_BLOCK_START}\nstale body\n{AGENTS_BLOCK_END}\n\nbelow\n");
        std::fs::write(&agents_path, seeded).unwrap();

        let mut o = opts(tmp.path());
        o.agent = Some(HookAgentArg::Codex);
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);

        let contents = std::fs::read_to_string(&agents_path).unwrap();
        assert!(contents.contains("## Fallow checks"));
        assert!(!contents.contains("stale body"));
        assert!(contents.contains("below"));
    }

    #[test]
    fn agents_block_upsert_preserves_file_when_end_marker_precedes_start() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");
        let seeded =
            format!("# agents\n\n{AGENTS_BLOCK_END}\n\nbetween\n\n{AGENTS_BLOCK_START}\ntail\n");
        std::fs::write(&agents_path, &seeded).unwrap();

        let outcome =
            upsert_managed_block(&agents_path, &agents_block_body(tmp.path(), false), false)
                .unwrap();
        assert!(matches!(outcome, AgentsOutcome::MalformedPreserved));
        assert_eq!(std::fs::read_to_string(&agents_path).unwrap(), seeded);
    }

    #[test]
    fn agents_block_upsert_ignores_stray_end_marker_before_valid_block() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");
        let seeded = format!(
            "# agents\n\n{AGENTS_BLOCK_END}\n\nbetween\n\n{AGENTS_BLOCK_START}\nstale body\n{AGENTS_BLOCK_END}\n\nbelow\n"
        );
        std::fs::write(&agents_path, seeded).unwrap();

        let outcome =
            upsert_managed_block(&agents_path, &agents_block_body(tmp.path(), false), false)
                .unwrap();
        assert!(matches!(outcome, AgentsOutcome::Replaced));
        let after_first = std::fs::read_to_string(&agents_path).unwrap();
        assert!(after_first.contains("between"));
        assert!(!after_first.contains("stale body"));
        assert!(after_first.contains("below"));
        assert_eq!(after_first.matches(AGENTS_BLOCK_START).count(), 1);

        let outcome =
            upsert_managed_block(&agents_path, &agents_block_body(tmp.path(), false), false)
                .unwrap();
        assert!(matches!(outcome, AgentsOutcome::Unchanged));
        let after_second = std::fs::read_to_string(&agents_path).unwrap();
        assert_eq!(after_second, after_first);
    }

    #[test]
    fn agents_block_remove_preserves_file_when_end_marker_precedes_start() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");
        let seeded =
            format!("# agents\n\n{AGENTS_BLOCK_END}\n\nbetween\n\n{AGENTS_BLOCK_START}\ntail\n");
        std::fs::write(&agents_path, &seeded).unwrap();

        let outcome = remove_managed_block(&agents_path, false).unwrap();
        assert!(matches!(outcome, AgentsOutcome::MalformedPreserved));
        assert_eq!(std::fs::read_to_string(&agents_path).unwrap(), seeded);
    }

    #[test]
    fn agents_block_points_to_the_skill_and_is_idempotent() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");
        std::fs::write(&agents_path, "# Project agents\n").unwrap();

        let mut o = opts(tmp.path());
        o.agent = Some(HookAgentArg::Codex);
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        let after_first = std::fs::read_to_string(&agents_path).unwrap();

        // The task map lives in the skill, which loads on demand.
        assert!(after_first.contains("The `fallow` skill has the task map"));
        assert!(after_first.contains("`fallow schema` (`task_matrix`)"));
        assert!(!after_first.contains("When the agent is about to"));

        // A second reinstall is byte-identical (replace-in-place idempotency).
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        let after_second = std::fs::read_to_string(&agents_path).unwrap();
        assert_eq!(after_second, after_first);
        assert_eq!(after_second.matches(AGENTS_BLOCK_START).count(), 1);
    }

    /// `hooks install --target agent --agent codex --strict` writes a strict
    /// gate, so the block must say that a runtime error blocks (issue #6234).
    #[test]
    fn codex_strict_install_writes_strict_agents_block() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");
        std::fs::write(tmp.path().join("fallow.toml"), "").unwrap();
        let mut o = opts(tmp.path());
        o.agent = Some(HookAgentArg::Codex);
        o.strict = Some(true);
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        let script =
            std::fs::read_to_string(tmp.path().join(".codex/hooks/fallow-gate.sh")).unwrap();
        assert!(is_strict_gate_script(&script));
        let block = std::fs::read_to_string(&agents_path).unwrap();
        assert!(block.contains("also blocks"), "{block}");
        assert!(!block.contains("does not block."), "{block}");
        assert!(
            block.contains("`[audit] gate = \"all\"` in `fallow.toml`"),
            "{block}"
        );

        // A rerun without a strict flag keeps strict mode in the gate and the block.
        o.strict = None;
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        assert_eq!(std::fs::read_to_string(&agents_path).unwrap(), block);
    }

    #[test]
    fn agents_block_is_routing_guidance_not_the_gate() {
        let body = agents_block_body(Path::new(""), false);
        assert!(!body.contains("Fallow local gate"));
        assert!(body.contains("PreToolUse hook"));
        assert!(body.contains(
            "When no hook runs the gate, run `fallow audit --format json --quiet --explain --gate-marker agent`"
        ));
        assert!(body.contains("`gate=new-only`"));
    }
}
