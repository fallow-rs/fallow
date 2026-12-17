//! Body of the managed `AGENTS.md` block. The body follows the installed
//! gate: its strict mode and the config file format of the project.

use std::path::Path;

use super::{
    AgentsBlockReport, AgentsOutcome, SetupHooksOptions, find_managed_block_bounds,
    is_generated_gate_script, is_strict_gate_script, upsert_managed_block,
};
use crate::state_file::{read_optional_text, read_optional_text_in_root};

/// Template of the managed block. `@@RUNTIME_ERROR@@` and `@@GATE_ALL@@`
/// take the sentences of [`agents_block_body`].
const AGENTS_BLOCK_TEMPLATE: &str = include_str!("setup_hooks/agents_block.md");

const RUNTIME_ERROR_PASSES: &str = "A JSON runtime error such as `{ \"error\": true, ... }` does not block, unless `FALLOW_GATE_STRICT=1` is set.";
const RUNTIME_ERROR_BLOCKS: &str = "The installed gate runs in strict mode: a JSON runtime error such as `{ \"error\": true, ... }` also blocks the command, unless `FALLOW_GATE_STRICT=0` is set. Fix the cause of the error before you try again.";

/// The project directories of the harnesses with a gate script.
pub const CLAUDE_GATE_DIR: &str = ".claude";
pub const GROK_GATE_DIR: &str = ".cursor";
pub const CODEX_GATE_DIR: &str = ".codex";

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
            format!("Set `gate = \"all\"` in the `[audit]` table of `{name}`")
        }
        Some(name) => format!("Set `\"audit\": {{ \"gate\": \"all\" }}` in `{name}`"),
        None => "Set `audit.gate` to `\"all\"` in the fallow config file".to_string(),
    }
}

/// Strict mode for the block after the current install. A gate directory in
/// `rewritten` gets the `pending` choice of `--strict` or `--no-strict`, and
/// keeps the mode of its script when `pending` is `None`. Each other gate
/// keeps the mode of its fallow-written project script. The block is one
/// text for every harness, so a strict gate of one harness makes the block
/// strict: then the block never says that a runtime error passes while a
/// gate blocks it.
#[must_use]
pub fn agents_block_strict(root: &Path, pending: Option<bool>, rewritten: &[&str]) -> bool {
    [CLAUDE_GATE_DIR, CODEX_GATE_DIR, GROK_GATE_DIR]
        .iter()
        .any(|dir| {
            pending
                .filter(|_| rewritten.contains(dir))
                .unwrap_or_else(|| project_gate_is_strict(root, dir))
        })
}

/// True when the project gate script of `dir` is fallow-written and strict.
/// The read stays inside the project and refuses a file that is not a
/// regular file.
fn project_gate_is_strict(root: &Path, dir: &str) -> bool {
    let path = root.join(dir).join("hooks").join("fallow-gate.sh");
    read_optional_text_in_root(root, &path)
        .ok()
        .flatten()
        .is_some_and(|script| is_generated_gate_script(&script) && is_strict_gate_script(&script))
}

/// Keep an existing project `AGENTS.md` block in line with a project
/// gate install. An `AGENTS.md` that links outside the project stays as it
/// is: the hook install does not own that file, so it does not write
/// through the link.
pub(super) fn refresh_agents_block(
    opts: &SetupHooksOptions<'_>,
    rewritten: &[&str],
) -> Result<Option<AgentsBlockReport>, String> {
    let path = opts.root.join("AGENTS.md");
    if fallow_io::path_guard::outside_link(opts.root, &path).is_some() {
        return Ok(None);
    }
    let strict = agents_block_strict(opts.root, opts.strict, rewritten);
    let body = agents_block_body(opts.root, strict);
    Ok(refresh_managed_block(
        &path,
        &body,
        opts.flags
            .contains(crate::setup_hooks::SetupHooksFlags::DRY_RUN),
    )
    .map_err(|e| format!("Failed to update {}: {e}", path.display()))?
    .map(|outcome| AgentsBlockReport { path, outcome }))
}

/// Replace the managed block in `path` when the file has one, and leave the
/// file alone otherwise. A gate install that does not own the block, such as
/// the Claude Code gate, keeps an existing block in line with the gate.
fn refresh_managed_block(
    path: &Path,
    body: &str,
    dry_run: bool,
) -> std::io::Result<Option<AgentsOutcome>> {
    let has_block =
        read_optional_text(path)?.is_some_and(|text| find_managed_block_bounds(&text).is_some());
    if !has_block {
        return Ok(None);
    }
    upsert_managed_block(path, body, dry_run).map(Some)
}

#[cfg(test)]
mod tests {
    use crate::setup_hooks::SetupHooksFlags;
    use std::io::ErrorKind;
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

    /// `setup hooks install --target agent --agent codex --strict` writes a strict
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
        assert!(block.contains("runs in strict mode"), "{block}");
        assert!(!block.contains("does not block."), "{block}");
        assert!(
            block.contains("`gate = \"all\"` in the `[audit]` table of `fallow.toml`"),
            "{block}"
        );

        // A rerun without a strict flag keeps strict mode in the gate and the block.
        o.strict = None;
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        assert_eq!(std::fs::read_to_string(&agents_path).unwrap(), block);
    }

    /// `setup hooks install --target agent --agent claude --strict` keeps an
    /// existing block in line with the new strict gate, and does not add a
    /// block to a file without one.
    #[test]
    fn claude_gate_install_refreshes_an_existing_block() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");
        std::fs::write(&agents_path, "# agents\n").unwrap();
        let mut o = opts(tmp.path());
        o.agent = Some(HookAgentArg::Claude);
        o.strict = Some(true);
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        assert_eq!(std::fs::read_to_string(&agents_path).unwrap(), "# agents\n");

        let stale = agents_block_body(tmp.path(), false);
        std::fs::write(
            &agents_path,
            format!("# agents\n\n{AGENTS_BLOCK_START}\n{stale}{AGENTS_BLOCK_END}\n"),
        )
        .unwrap();
        o.strict = None;
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        let block = std::fs::read_to_string(&agents_path).unwrap();
        assert!(block.contains("runs in strict mode"), "{block}");

        o.flags = o.flags.with(SetupHooksFlags::DRY_RUN);
        o.strict = Some(false);
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        assert_eq!(std::fs::read_to_string(&agents_path).unwrap(), block);
    }

    #[test]
    fn agents_block_inserts_under_tooling_heading() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");
        let seeded = "# agents\n\n## Tooling\n\nUse bun.\n\n## Other\n\nmore.\n";
        std::fs::write(&agents_path, seeded).unwrap();

        let mut o = opts(tmp.path());
        o.agent = Some(HookAgentArg::Codex);
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);

        let contents = std::fs::read_to_string(&agents_path).unwrap();
        let tooling_idx = contents.find("## Tooling").unwrap();
        let block_idx = contents.find(AGENTS_BLOCK_START).unwrap();
        let other_idx = contents.find("## Other").unwrap();
        assert!(
            tooling_idx < block_idx && block_idx < other_idx,
            "managed block should land between `## Tooling` and `## Other`"
        );
    }

    #[test]
    fn agents_block_appended_uses_hr_separator_when_no_heading() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");
        std::fs::write(&agents_path, "# agents\n\nsome prose.\n").unwrap();

        let mut o = opts(tmp.path());
        o.agent = Some(HookAgentArg::Codex);
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);

        let contents = std::fs::read_to_string(&agents_path).unwrap();
        let hr_idx = contents.find("\n---\n").unwrap();
        let block_idx = contents.find(AGENTS_BLOCK_START).unwrap();
        assert!(
            hr_idx < block_idx,
            "expected `---` separator before managed block"
        );
    }

    #[test]
    fn agents_block_errors_on_invalid_utf8() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("AGENTS.md");
        std::fs::write(&path, [0xff, 0xfe, 0xfd]).unwrap();

        let err = upsert_managed_block(&path, "", false).expect_err("invalid UTF-8 should error");
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn uninstall_removes_managed_block_from_agents() {
        let tmp = tempdir().unwrap();
        let agents_path = tmp.path().join("AGENTS.md");
        let body = agents_block_body(tmp.path(), false);
        let seeded = format!(
            "# agents\n\nprose before.\n\n---\n\n{AGENTS_BLOCK_START}\n{body}{AGENTS_BLOCK_END}\n"
        );
        std::fs::write(&agents_path, seeded).unwrap();

        let mut o = opts(tmp.path());
        o.agent = Some(HookAgentArg::Codex);
        o.flags = o.flags.with(SetupHooksFlags::UNINSTALL);
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);

        let contents = std::fs::read_to_string(&agents_path).unwrap();
        assert!(!contents.contains(AGENTS_BLOCK_START));
        assert!(!contents.contains("Fallow local gate"));
        assert!(contents.contains("prose before."));
    }

    /// A Claude Code gate install does not write through an `AGENTS.md` that
    /// links outside the project.
    #[cfg(unix)]
    #[test]
    fn claude_gate_install_skips_an_agents_md_link_outside_the_project() {
        let tmp = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let target = outside.path().join("AGENTS.md");
        let stale = agents_block_body(tmp.path(), false);
        let seeded = format!("{AGENTS_BLOCK_START}\n{stale}{AGENTS_BLOCK_END}\n");
        std::fs::write(&target, &seeded).unwrap();
        std::os::unix::fs::symlink(&target, tmp.path().join("AGENTS.md")).unwrap();
        let mut o = opts(tmp.path());
        o.agent = Some(HookAgentArg::Claude);
        o.strict = Some(true);
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), seeded);
    }

    #[test]
    fn agents_block_is_routing_guidance_not_the_gate() {
        let body = agents_block_body(Path::new(""), false);
        assert!(!body.contains("Fallow local gate"));
        assert!(body.contains("`PreToolUse` hook"));
        assert!(body.contains("`beforeShellExecution` hook"));
        assert!(body.contains(
            "When no hook runs the gate, run `fallow audit --format json --quiet --explain --gate-marker agent`"
        ));
        assert!(body.contains("`gate=new-only`"));
    }
}
