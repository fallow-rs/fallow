use std::path::Path;
use std::process::ExitCode;

use fallow_config::{ExternalPluginDef, FallowConfig};

use crate::exit_codes::exit_invalid_input;
#[path = "init_git_hook_location.rs"]
pub mod git_hook_location;
use git_hook_location::{HookTarget, detect_hook_target, write_hook};

#[cfg(test)]
#[path = "init_agents_guide_tests.rs"]
mod agents_guide_tests;
#[cfg(test)]
#[path = "init_hook_script_tests.rs"]
mod hook_script_tests;
#[path = "init_project_files.rs"]
mod project_files;
use project_files::{
    check_outside_link, display_hook_path, ensure_gitignore, refuse_config_link,
    refuse_outside_link,
};

const AGENTS_GUIDE_FILENAME: &str = "AGENTS.md";
/// Static template used as the ground truth for the empty-project case and
/// regression tests. Production code uses `build_agents_guide` instead.
#[cfg(test)]
const AGENTS_GUIDE_TEMPLATE: &str = include_str!("init_agents_guide_template.md");

pub use fallow_engine::programmatic::runtime::config_seed::{
    ProjectInfo, ProjectInfoFlags, build_json_config, detect_project,
    detect_project_with_dependencies, has_local_schema_file, init_seed_adjustments,
};

/// Build an AGENTS.md guide string tailored to the detected project.
///
/// Prefill rules:
/// - `Primary app or package:` is always blank (human-judgment field).
/// - `Module boundaries:` is filled for monorepos only; the tool label uses
///   the same trust ladder as `Install:` (a lockfile-default-sniffed
///   yarn/npm `workspace_tool` stays unlabeled, e.g. a Bun workspace must
///   not read "npm workspaces").
/// - No UI-framework or Storybook lines (presence-based, misfire on peer deps).
/// - A provenance HTML comment is emitted under `## Commands` only when at
///   least one Commands line is prefilled.
/// - `Install:` from `package_manager` when Some; else from `workspace_tool`
///   when it is `pnpm` (driven by pnpm-workspace.yaml, reliable); else blank.
/// - `Test:` only when `test_framework` is Some AND not ambiguous; capitalized.
/// - `Typecheck or lint:` filled with `tsc --noEmit` only when `has_typescript`.
pub fn build_agents_guide(info: &ProjectInfo) -> String {
    let prefill = build_agents_guide_prefill(info);

    format!(
        r"# AGENTS.md

This file gives coding agents project-specific context. Keep it short and update it when workflows change.

## Project Overview

- Primary app or package:
- Main entry points:
- Important directories:

## Architecture Notes

- Module boundaries:{module_boundaries_suffix}
- Generated or vendored code:
- Sensitive areas:

## Commands

{provenance_comment}- Install:{install_suffix}
- Build:
- Test:{test_suffix}
- Typecheck or lint:{typecheck_suffix}

## Fallow

- Before you edit a shared module, check architecture rules with `fallow guard <files>`. Trace callers with `fallow trace <file>:<symbol>` or import paths with `fallow trace --path <from> <to>`. Check exact TypeScript consumers with `fallow dead-code --type-aware --symbol-impact <file>:<export>`.
- Use `fallow audit --format json --quiet` as the end-of-change check before each commit, not mid-task to polish functions.
- When `fallow audit` or `fallow health` flags a function above the complexity threshold, simplify its control flow. Do not extract single-use helpers only to clear the threshold. When a change clears a finding against a base, `fallow audit` reports `cleared_complexity.functions[].expanded_cognitive` with single-use helpers inlined.
- Use `fallow dead-code --format json --quiet`, `fallow duplication --format json --quiet`, and `fallow health --format json --quiet` for targeted checks.
- Use `fallow project info --entry-points --format json --quiet` and `fallow project boundaries --format json --quiet` to inspect project shape.

{task_matrix_block}

## Agent Rules

- Do not edit:
- Always ask before:
- Preferred style:
",
        module_boundaries_suffix = space_prefixed(&prefill.module_boundaries),
        provenance_comment = prefill.provenance_comment,
        install_suffix = space_prefixed(&prefill.install_line),
        test_suffix = space_prefixed(&prefill.test_line),
        typecheck_suffix = space_prefixed(&prefill.typecheck_line),
        task_matrix_block = prefill.task_matrix_block,
    )
}

struct AgentsGuidePrefill {
    install_line: String,
    test_line: String,
    typecheck_line: String,
    provenance_comment: &'static str,
    module_boundaries: String,
    task_matrix_block: String,
}

fn build_agents_guide_prefill(info: &ProjectInfo) -> AgentsGuidePrefill {
    let install_line = agents_install_line(info);
    let test_line = agents_test_line(info);
    let typecheck_line = if info.flags.contains(ProjectInfoFlags::HAS_TYPESCRIPT) {
        "tsc --noEmit".to_string()
    } else {
        String::new()
    };

    let any_commands_prefilled =
        !install_line.is_empty() || !test_line.is_empty() || !typecheck_line.is_empty();

    let provenance_comment = if any_commands_prefilled {
        "<!-- fallow init prefilled these from package.json; confirm before relying on them -->\n"
    } else {
        ""
    };

    let module_boundaries = agents_module_boundaries_line(info);

    // The task-to-command matrix is static (not project-derived), rendered
    // from the single `crate::task_matrix::TASK_MATRIX` slice so it stays in
    // sync with the agent-hook managed block, the schema manifest, and the
    // generated SKILL.md section. Wrapped in the same `generated:task-matrix`
    // markers so `scripts/generate-agent-docs.mjs` can regenerate it in place.
    let task_matrix_block = format!(
        "<!-- generated:task-matrix:start -->\n{}<!-- generated:task-matrix:end -->",
        crate::task_matrix::render_task_matrix_markdown()
    );

    AgentsGuidePrefill {
        install_line,
        test_line,
        typecheck_line,
        provenance_comment,
        module_boundaries,
        task_matrix_block,
    }
}

/// Return `""` for an empty value, otherwise `" {value}"`. Used to splice an
/// optional prefilled value after a fixed `- Field:` label in AGENTS.md.
fn space_prefixed(value: &str) -> String {
    if value.is_empty() {
        String::new()
    } else {
        format!(" {value}")
    }
}

/// Compute the `Install:` value for the AGENTS.md Commands section.
///
/// Prefers `package_manager` (canonical field in package.json), falls back to
/// `workspace_tool == "pnpm"` (inferred from pnpm-workspace.yaml). Never
/// emits a lockfile-sniffed `yarn install`/`npm install` to avoid false
/// labelling.
fn agents_install_line(info: &ProjectInfo) -> String {
    if let Some(pm) = &info.package_manager {
        return format!("{pm} install");
    }
    if info.workspace_tool.as_deref() == Some("pnpm") {
        return "pnpm install".to_string();
    }
    String::new()
}

/// Compute the `Test:` value for the AGENTS.md Commands section.
///
/// Returns the capitalized framework name only when exactly one framework is
/// detected. Returns an empty string when the framework is ambiguous or absent.
fn agents_test_line(info: &ProjectInfo) -> String {
    if info
        .flags
        .contains(ProjectInfoFlags::TEST_FRAMEWORK_AMBIGUOUS)
    {
        return String::new();
    }
    info.test_framework.clone().unwrap_or_default()
}

/// Compute the `Module boundaries:` suffix for the Architecture Notes section.
///
/// Returns a string like `pnpm workspaces (packages/*, apps/*)` for monorepos,
/// or an empty string for non-monorepos. The tool label follows the same trust
/// ladder as [`agents_install_line`]: the `packageManager` field, then pnpm
/// (driven by pnpm-workspace.yaml). The lockfile-default-sniffed yarn/npm
/// values of `workspace_tool` are NOT used, because they confidently mislabel
/// e.g. Bun workspaces (package.json `workspaces` + bun.lock) as
/// "npm workspaces"; those emit the tool-neutral `workspaces (...)` form.
fn agents_module_boundaries_line(info: &ProjectInfo) -> String {
    if !info.flags.contains(ProjectInfoFlags::IS_MONOREPO) || info.workspace_patterns.is_empty() {
        return String::new();
    }
    let patterns = info.workspace_patterns.join(", ");
    let tool = info
        .package_manager
        .as_deref()
        .or_else(|| (info.workspace_tool.as_deref() == Some("pnpm")).then_some("pnpm"));
    match tool {
        Some(tool) => format!("{tool} workspaces ({patterns})"),
        None => format!("workspaces ({patterns})"),
    }
}

/// Render the string values of a JSON array as a TOML inline array.
fn toml_string_array(values: &[serde_json::Value]) -> String {
    let items: Vec<&str> = values
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    fallow_config::toml_string_array(&items)
}

/// Build a TOML config string tailored to the detected project.
///
/// The detection-derived values (entry, ignorePatterns, workspaces.patterns) are
/// read from the shared `fallow setup recommend` core (`onboarding::proposed_config_value`)
/// so the TOML scaffold can never drift from the JSON scaffold or from
/// `fallow setup recommend`. Sourcing from that value is also what keeps the loader's
/// `patterns` key correct: the loader's `WorkspaceConfig` field is `patterns`, so
/// a `packages` key would be silently dropped, losing monorepo scoping.
fn build_toml_config(info: &ProjectInfo) -> String {
    let base = crate::onboarding::proposed_config_value(info);

    let mut lines = vec![
        "# fallow.toml - Codebase analysis configuration".to_string(),
        "# See https://fallow.tools/docs/ for documentation".to_string(),
        String::new(),
    ];

    if let Some(entry) = base.get("entry").and_then(serde_json::Value::as_array) {
        lines.push(format!("entry = {}", toml_string_array(entry)));
    }
    if let Some(ignore) = base
        .get("ignorePatterns")
        .and_then(serde_json::Value::as_array)
    {
        lines.push(format!("ignorePatterns = {}", toml_string_array(ignore)));
    }

    lines.push(String::new());

    if let Some(patterns) = base
        .get("workspaces")
        .and_then(|w| w.get("patterns"))
        .and_then(serde_json::Value::as_array)
    {
        lines.push("[workspaces]".to_string());
        lines.push(format!("patterns = {}", toml_string_array(patterns)));
        lines.push(String::new());
    }

    lines.push("[duplication]".to_string());
    lines.push(
        "# Seed override: changed from default 2 to 3 to hide pair-only clones on a first run."
            .to_string(),
    );
    lines.push("# Lower to 2 to report every duplicate pair.".to_string());
    lines.push("minOccurrences = 3".to_string());
    lines.push("# Common additions (uncomment to enable):".to_string());
    lines.push("# ignore = [".to_string());
    lines.push(
        "#   \"**/lib/**\",          # for repos that publish transpiled output to lib/"
            .to_string(),
    );
    lines.push("#   \"**/legacy/**\",       # for repos with legacy-build artifacts".to_string());
    lines.push("#   \"**/__generated__/**\", # Relay, GraphQL Code Generator".to_string());
    lines.push("#   \"**/generated/**\"     # OpenAPI, Protobuf codegen".to_string());
    lines.push("# ]".to_string());
    lines.push(String::new());

    lines.push(
        "# Per-rule severity: \"error\" (fail CI), \"warn\" (report only), \"off\" (ignore)"
            .to_string(),
    );
    lines.push("[rules]".to_string());
    if let Some(framework) = &info.test_framework {
        lines.push(format!(
            "# Seed override: lowered from default \"error\" to \"warn\" because {framework} was detected."
        ));
        lines.push("# Remove this override to restore the default \"error\" severity.".to_string());
        lines.push("unused-dependency = \"warn\"".to_string());
    }

    lines.push(String::new());
    lines.join("\n")
}

/// Print a summary of what was detected and any non-default seed adjustments.
fn print_detection_summary(info: &ProjectInfo) {
    let type_label = if info.flags.contains(ProjectInfoFlags::HAS_TYPESCRIPT) {
        "TypeScript"
    } else {
        "JavaScript"
    };
    if info.flags.contains(ProjectInfoFlags::IS_MONOREPO) {
        let tool = info.workspace_label().unwrap_or("workspace");
        eprintln!("  Detected: {type_label} monorepo ({tool})");
    } else {
        eprintln!("  Detected: {type_label}");
    }

    let mut frameworks = Vec::new();
    if let Some(test) = &info.test_framework {
        frameworks.push(test.as_str());
    }
    if let Some(ui) = &info.ui_framework {
        frameworks.push(ui.as_str());
    }
    if info.flags.contains(ProjectInfoFlags::HAS_STORYBOOK) {
        frameworks.push("Storybook");
    }
    if !frameworks.is_empty() {
        eprintln!("  Detected: {}", frameworks.join(", "));
    }

    let mut customizations = Vec::new();
    if info.flags.contains(ProjectInfoFlags::IS_MONOREPO) && !info.workspace_patterns.is_empty() {
        customizations.push("workspace patterns");
    }
    if info.flags.contains(ProjectInfoFlags::HAS_STORYBOOK) {
        customizations.push("framework ignore rules");
    }
    if info.test_framework.is_some() {
        customizations.push("test framework rules");
    }
    if !customizations.is_empty() {
        eprintln!("  Config includes {}", customizations.join(" and "));
    }

    let adjustments = init_seed_adjustments(info);
    if !adjustments.is_empty() {
        eprintln!("  Seed adjustments from defaults:");
        for adj in adjustments {
            eprintln!(
                "    - {} = {} (default: {}): {}",
                adj.setting, adj.seed_value, adj.default_value, adj.reason
            );
        }
    }
}

fallow_types::flag_set! {
    /// Flags for [`InitOptions`].
    pub(crate) struct InitFlags {
        USE_TOML,
        AGENTS,
        HOOKS,
        DECLINE,
        QUIET,
    }
}

/// Options for the `init` command.
pub struct InitOptions<'a> {
    pub root: &'a Path,
    /// Flags for this request.
    pub(crate) flags: InitFlags,
}

/// Options for installing a managed Git pre-commit hook.
pub struct GitHooksInstallOptions<'a> {
    pub root: &'a Path,
    pub dry_run: bool,
    pub force: bool,
    /// Run `fallow config baselines prune` before the audit and stage the pruned files.
    pub prune_baselines: bool,
}

/// Options for uninstalling a managed Git pre-commit hook.
pub struct GitHooksUninstallOptions<'a> {
    pub root: &'a Path,
    pub dry_run: bool,
    pub force: bool,
}

pub fn run_init(opts: &InitOptions<'_>) -> ExitCode {
    if opts.flags.contains(InitFlags::DECLINE) {
        return run_init_decline(opts.root, opts.flags.contains(InitFlags::QUIET));
    }
    if opts.flags.contains(InitFlags::AGENTS) {
        return run_init_agents(opts.root);
    }
    if opts.flags.contains(InitFlags::HOOKS) {
        return run_git_hooks_install(&GitHooksInstallOptions {
            root: opts.root,
            dry_run: false,
            force: false,
            prune_baselines: false,
        });
    }
    run_init_config(
        opts.root,
        opts.flags.contains(InitFlags::USE_TOML),
        opts.flags.contains(InitFlags::QUIET),
    )
}

/// `init --decline`: persist a deliberate "stay unconfigured" decision so the
/// first-contact setup hint and the `setup` next-step stop appearing for this
/// project. Storage is a field in the existing Impact store under `.fallow/`
/// (no new state file); this neither enables Impact tracking nor writes a
/// config file.
fn run_init_decline(root: &Path, quiet: bool) -> ExitCode {
    let newly = match crate::impact::decline_onboarding(root) {
        Ok(newly) => newly,
        Err(err) => {
            eprintln!("{}", err.message());
            return exit_invalid_input();
        }
    };
    if !quiet {
        println!(
            "{}",
            if newly {
                "Fallow setup hints disabled for this project."
            } else {
                "Fallow setup hints were already disabled for this project."
            }
        );
    }
    ExitCode::SUCCESS
}

fn run_init_config(root: &Path, use_toml: bool, quiet: bool) -> ExitCode {
    let existing_names = [
        ".fallowrc.json",
        ".fallowrc.jsonc",
        "fallow.toml",
        ".fallow.toml",
    ];
    // The link check comes before the exists check, so a link out of the
    // project gets the same answer whether its target exists or not.
    for name in &existing_names {
        let path = root.join(name);
        if let Err(code) = refuse_config_link(root, &path, use_toml) {
            return code;
        }
        if path.exists() {
            eprintln!("{name} already exists");
            return exit_invalid_input();
        }
    }

    let info = detect_project(root);

    if use_toml {
        let config_path = root.join("fallow.toml");
        let config_content = build_toml_config(&info);
        if let Err(e) = std::fs::write(&config_path, config_content) {
            eprintln!("Error: Failed to write fallow.toml: {e}");
            return exit_invalid_input();
        }
        eprintln!("Created fallow.toml");
    } else {
        let config_path = root.join(".fallowrc.json");
        let config_content = build_json_config(&info);
        if let Err(e) = std::fs::write(&config_path, config_content) {
            eprintln!("Error: Failed to write .fallowrc.json: {e}");
            return exit_invalid_input();
        }
        eprintln!("Created .fallowrc.json");
    }

    print_detection_summary(&info);
    ensure_gitignore(root);
    if !quiet {
        let cwd = std::env::current_dir().ok();
        eprintln!("{}", init_next_step(root, cwd.as_deref()));
    }

    ExitCode::SUCCESS
}

/// The line `fallow init` prints after it writes the config. Without it, the
/// first run ends with no pointer to the first report.
///
/// When the config root is not the current directory, both commands carry
/// `--root`, because a bare `fallow` analyzes the current directory.
fn init_next_step(root: &Path, cwd: Option<&Path>) -> String {
    let same_dir =
        cwd.is_some_and(
            |cwd| match (dunce::canonicalize(root), dunce::canonicalize(cwd)) {
                (Ok(root), Ok(cwd)) => root == cwd,
                _ => false,
            },
        );
    let root_flag = if same_dir {
        String::new()
    } else {
        format!(
            " --root {}",
            fallow_engine::shell_quote::shell_quote(&root.to_string_lossy())
        )
    };
    format!(
        "Next: run `fallow{root_flag}` for a first report. Run `fallow setup agent install --dry-run{root_flag}` to see the setup for coding agents."
    )
}

fn run_init_agents(root: &Path) -> ExitCode {
    let agents_path = root.join(AGENTS_GUIDE_FILENAME);
    if let Err(code) = refuse_outside_link(root, &agents_path) {
        return code;
    }
    if agents_path.exists() {
        eprintln!("{AGENTS_GUIDE_FILENAME} already exists");
        return exit_invalid_input();
    }

    let info = detect_project(root);
    let guide = build_agents_guide(&info);
    if let Err(e) = std::fs::write(&agents_path, guide) {
        eprintln!("Error: Failed to write {AGENTS_GUIDE_FILENAME}: {e}");
        return exit_invalid_input();
    }

    eprintln!("Created {AGENTS_GUIDE_FILENAME}");
    ExitCode::SUCCESS
}

pub fn is_managed_git_hook(text: &str) -> bool {
    text.contains(GIT_HOOK_MARKER) || text.contains(V3_GIT_HOOK_MARKER)
}

const V3_GIT_HOOK_MARKER: &str = "# Generated by fallow hooks install --target git.";
pub const GIT_HOOK_MARKER: &str = "# Generated by fallow setup hooks install --target git.";

/// The hook lines that define `run_fallow` for the first fallow install they
/// find. A Git client keeps its own `PATH` and does not add
/// `node_modules/.bin`, so a project-local install is not visible to
/// `command -v`. The arms try `./node_modules/.bin` of the work tree root
/// (the pinned version), `PATH`, Yarn Plug'n'Play and `npx --no-install`.
/// An install counts only when `--version` prints a fallow version, the same
/// check that the agent gate script uses. A launcher that exists but cannot
/// run (for example an npm shim whose package is gone) blocks the commit
/// when no later install works, and the hook prints its path and its first
/// error line. When no install exists, the hook keeps the commit and prints
/// one line on stderr, so that the skipped audit is visible. The block uses
/// only shell builtins and the package managers, because the `PATH` of a Git
/// client can be very small.
const RESOLVE_FALLOW_BLOCK: &str = include_str!("init_resolve_fallow.sh");

/// The hook lines that run the staged audit. The first commit of a
/// repository has no HEAD to compare with, so the hook keeps that commit and
/// names the skip.
const STAGED_AUDIT_BLOCK: &str = r#"if ! git rev-parse --verify --quiet HEAD >/dev/null; then
  echo "fallow-hook: no commit at HEAD yet, skipping the pre-commit audit." >&2
  exit 0
fi
run_fallow audit --staged --quiet --gate-marker pre-commit
"#;

/// Hint message when an existing pre-commit hook prevents installation.
fn existing_hook_conflict_message(hook_path: &str, prune_baselines: bool) -> String {
    let body = indent_block(&hook_body(prune_baselines), "  ");
    format!(
        "{hook_path} already exists. Add the following block to your existing hook:\n\n{}",
        body.trim_end()
    )
}

/// Hint printed when an existing pre-commit hook prevents installation.
/// Mirrors the resolution block emitted by [`run_git_hooks_install`] so the
/// caller can paste it into their existing hook by hand.
#[cfg(test)]
fn existing_hook_hint(hook_path: &str, prune_baselines: bool) -> String {
    format!(
        "Error: {}",
        existing_hook_conflict_message(hook_path, prune_baselines)
    )
}

/// Hint printed when Lefthook is the active hook manager. Resolves package-local
/// launchers under a `run: |` scalar.
fn lefthook_hint(prune_baselines: bool) -> String {
    let body = indent_block(&hook_body(prune_baselines), "          ");
    format!(
        "Lefthook detected. Add the following to your lefthook.yml:\n\n  pre-commit:\n    commands:\n      fallow:\n        run: |\n{}",
        body.trim_end()
    )
}

/// The shell lines that every hook form runs: resolve fallow, prune the
/// baselines when asked, then audit the staged changes.
fn hook_body(prune_baselines: bool) -> String {
    let prune = if prune_baselines {
        prune_baselines_block("run_fallow")
    } else {
        String::new()
    };
    format!("{RESOLVE_FALLOW_BLOCK}{prune}{STAGED_AUDIT_BLOCK}")
}

/// The hook lines that prune the configured baselines before the audit.
///
/// The prune reads the working tree, while the commit carries the index. So the
/// step runs only when the working tree matches the index: no unstaged change
/// and no untracked file. Then the files that `git add -u` stages are exactly
/// the files that the prune wrote. A commit with paths (`git commit <path>`,
/// `--only`) builds a temporary `next-index-*` index, and a file staged there
/// does not reach the real index, so the step skips it. A failed prune, or an
/// older fallow without the command, never blocks the commit: the audit stays
/// the gate.
fn prune_baselines_block(run: &str) -> String {
    format!(
        r#"case "${{GIT_INDEX_FILE:-}}" in
  *next-index-*)
    echo "fallow: skipped baselines prune: a commit with paths uses a temporary index" >&2
    ;;
  *)
    if ! git diff --quiet || [ -n "$(git ls-files --others --exclude-standard)" ]; then
      echo "fallow: skipped baselines prune: the working tree has unstaged or untracked changes" >&2
    elif {run} config baselines prune --quiet; then
      git add -u
    else
      echo "fallow: baselines prune did not finish; the commit continues" >&2
    fi
    ;;
esac
"#
    )
}

fn indent_block(block: &str, indent: &str) -> String {
    let mut indented = String::with_capacity(block.len());
    for line in block.lines() {
        indented.push_str(indent);
        indented.push_str(line);
        indented.push('\n');
    }
    indented
}

/// Git hook manager selected for a repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitHookManager {
    Git,
    Husky,
    Lefthook,
}

/// Result of installing or removing a Git hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GitHookOutcome {
    Created,
    Updated,
    Unchanged,
    Removed,
    NotPresent,
    Manual,
}

/// Structured outcome of a Git hook install or uninstall operation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct GitHookReport {
    pub manager: GitHookManager,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub outcome: GitHookOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Execute `setup hooks install --target git` and return a structured report.
pub fn execute_git_hooks_install(
    opts: &GitHooksInstallOptions<'_>,
) -> Result<GitHookReport, String> {
    let root = opts.root;
    let hook_content = build_pre_commit_hook_content(opts.prune_baselines);
    match detect_hook_target(root, false)? {
        HookTarget::Husky(hook_path) => {
            check_outside_link(root, &hook_path)?;
            install_hook_file(
                &hook_path,
                ".husky/pre-commit",
                GitHookManager::Husky,
                &hook_content,
                opts,
            )
        }
        HookTarget::Lefthook => Ok(GitHookReport {
            manager: GitHookManager::Lefthook,
            path: None,
            outcome: GitHookOutcome::Manual,
            hint: Some(lefthook_hint(opts.prune_baselines)),
        }),
        HookTarget::GitHooks(hook_path) => {
            let label = display_hook_path(root, &hook_path).replace('\\', "/");
            install_hook_file(&hook_path, &label, GitHookManager::Git, &hook_content, opts)
        }
    }
}

/// Print the human summary for a completed Git hook install.
pub fn print_git_hooks_install_summary(report: &GitHookReport, opts: &GitHooksInstallOptions<'_>) {
    if let Some(hint) = &report.hint {
        eprintln!("{hint}");
        return;
    }
    let label = report.path.as_deref().unwrap_or("pre-commit");
    match (report.outcome, opts.dry_run) {
        (GitHookOutcome::Unchanged, _) => eprintln!("{label} unchanged (already installed)"),
        (GitHookOutcome::Created, true) => eprintln!("Would create {label}"),
        (GitHookOutcome::Created, false) => eprintln!("Created {label}"),
        (GitHookOutcome::Updated, true) => eprintln!("Would overwrite {label}"),
        (GitHookOutcome::Updated, false) => eprintln!("Updated {label}"),
        _ => {}
    }
    eprintln!(
        "\nThe hook runs `fallow audit --staged`: it audits the staged changes against HEAD \
         (gate=new-only by default). Unstaged edits and untracked files do not affect the verdict."
    );
    if opts.prune_baselines {
        eprintln!(
            "Before the audit, the hook runs `fallow config baselines prune` and stages the pruned \
             baseline files. It skips the prune when the working tree has unstaged or \
             untracked changes, and for a commit with paths."
        );
    }
    eprintln!("To skip the hook on a single commit: git commit --no-verify");
}

pub fn run_git_hooks_install(opts: &GitHooksInstallOptions<'_>) -> ExitCode {
    match execute_git_hooks_install(opts) {
        Ok(report) => {
            print_git_hooks_install_summary(&report, opts);
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("Error: {msg}");
            exit_invalid_input()
        }
    }
}

/// Render the managed pre-commit hook script.
fn build_pre_commit_hook_content(prune_baselines: bool) -> String {
    let resolve = RESOLVE_FALLOW_BLOCK;
    let prune = if prune_baselines {
        format!(
            "# Remove the baseline entries of findings that this commit fixes.\n{}",
            prune_baselines_block("run_fallow")
        )
    } else {
        String::new()
    };
    format!(
        r#"#!/bin/sh
{GIT_HOOK_MARKER}
# fallow pre-commit hook -- gate commits on dead code, complexity, duplication, and styling.
# The hook audits the staged changes against HEAD and reads the files from the index,
# so unstaged edits and untracked files do not affect the verdict.
# Audit defaults to gate=new-only, so inherited findings on touched files do not block
# commits; only findings introduced by the changeset fail the gate. Set audit.gate = "all"
# in fallow.toml to fail on every finding in changed files.
# Remove or edit this file to change the hook behavior.
# Bypass on a single commit with: git commit --no-verify

{resolve}{prune}{STAGED_AUDIT_BLOCK}"#
    )
}

/// Write (or preview) the managed hook at `hook_path`. An existing file whose
/// contents match the managed script returns `Unchanged` so repeat runs are
/// idempotent; user-edited or foreign hooks still require `--force`.
fn install_hook_file(
    hook_path: &Path,
    label: &str,
    manager: GitHookManager,
    hook_content: &str,
    opts: &GitHooksInstallOptions<'_>,
) -> Result<GitHookReport, String> {
    let existed = hook_path.exists();
    if existed {
        let existing = std::fs::read_to_string(hook_path)
            .map_err(|e| format!("Failed to read {label}: {e}"))?;
        if existing == hook_content {
            return Ok(GitHookReport {
                manager,
                path: Some(label.to_owned()),
                outcome: GitHookOutcome::Unchanged,
                hint: None,
            });
        }
        if !opts.force {
            return Err(existing_hook_conflict_message(label, opts.prune_baselines));
        }
    }
    if !opts.dry_run {
        write_hook(hook_path, hook_content).map_err(|e| format!("Failed to write {label}: {e}"))?;
    }
    Ok(GitHookReport {
        manager,
        path: Some(label.to_owned()),
        outcome: if existed {
            GitHookOutcome::Updated
        } else {
            GitHookOutcome::Created
        },
        hint: None,
    })
}

/// Execute `setup hooks uninstall --target git` and return a structured report.
pub fn execute_git_hooks_uninstall(
    opts: &GitHooksUninstallOptions<'_>,
) -> Result<GitHookReport, String> {
    let (manager, hook_path) = match detect_hook_target(opts.root, true)? {
        HookTarget::Husky(path) => {
            check_outside_link(opts.root, &path)?;
            (GitHookManager::Husky, path)
        }
        HookTarget::GitHooks(path) => (GitHookManager::Git, path),
        HookTarget::Lefthook => {
            return Ok(GitHookReport {
                manager: GitHookManager::Lefthook,
                path: None,
                outcome: GitHookOutcome::Manual,
                hint: Some(
                    "Lefthook detected. Remove the fallow command from your lefthook.yml manually."
                        .to_string(),
                ),
            });
        }
    };
    let label = display_hook_path(opts.root, &hook_path).replace('\\', "/");
    if !hook_path.exists() {
        return Ok(GitHookReport {
            manager,
            path: Some(label),
            outcome: GitHookOutcome::NotPresent,
            hint: None,
        });
    }
    let content =
        std::fs::read_to_string(&hook_path).map_err(|e| format!("Failed to read {label}: {e}"))?;
    if !is_managed_git_hook(&content) && !opts.force {
        return Err(format!(
            "{label} was not generated by fallow. Re-run with --force to remove it anyway."
        ));
    }
    if !opts.dry_run {
        std::fs::remove_file(&hook_path).map_err(|e| format!("Failed to remove {label}: {e}"))?;
    }
    Ok(GitHookReport {
        manager,
        path: Some(label),
        outcome: GitHookOutcome::Removed,
        hint: None,
    })
}

/// Print the human summary for a completed Git hook uninstall.
pub fn print_git_hooks_uninstall_summary(
    report: &GitHookReport,
    opts: &GitHooksUninstallOptions<'_>,
) {
    if let Some(hint) = &report.hint {
        eprintln!("{hint}");
        return;
    }
    let label = report.path.as_deref().unwrap_or("pre-commit");
    match (report.outcome, opts.dry_run) {
        (GitHookOutcome::NotPresent, _) => eprintln!("{label} unchanged (not present)"),
        (GitHookOutcome::Removed, true) => eprintln!("Would remove {label}"),
        (GitHookOutcome::Removed, false) => eprintln!("Removed {label}"),
        _ => {}
    }
}

#[cfg(test)]
fn run_git_hooks_uninstall(opts: &GitHooksUninstallOptions<'_>) -> ExitCode {
    match execute_git_hooks_uninstall(opts) {
        Ok(report) => {
            print_git_hooks_uninstall_summary(&report, opts);
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("Error: {msg}");
            exit_invalid_input()
        }
    }
}

pub fn run_config_schema(json_style: crate::json_style::JsonStyle) -> ExitCode {
    let schema = FallowConfig::json_schema();
    match json_style.serialize_report(schema) {
        Ok(json) => {
            crate::report::sink::stdoutln!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Error: failed to serialize schema: {e}");
            exit_invalid_input()
        }
    }
}

pub fn run_plugin_schema(json_style: crate::json_style::JsonStyle) -> ExitCode {
    let schema = ExternalPluginDef::json_schema();
    match json_style.serialize_report(schema) {
        Ok(json) => {
            crate::report::sink::stdoutln!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Error: failed to serialize plugin schema: {e}");
            exit_invalid_input()
        }
    }
}

pub fn run_rule_pack_schema(json_style: crate::json_style::JsonStyle) -> ExitCode {
    let schema = fallow_config::RulePackDef::json_schema();
    match json_style.serialize_report(schema) {
        Ok(json) => {
            crate::report::sink::stdoutln!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Error: failed to serialize rule pack schema: {e}");
            exit_invalid_input()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The next step names a bare `fallow` only when the config root is the
    /// current directory.
    #[test]
    fn init_next_step_adds_root_only_for_another_directory() {
        let dir = tempfile::tempdir().unwrap();
        let here = init_next_step(dir.path(), Some(dir.path()));
        assert!(
            here.starts_with("Next: run `fallow` for a first report."),
            "{here}"
        );
        assert!(!here.contains("--root"), "{here}");

        let other = tempfile::tempdir().unwrap();
        let there = init_next_step(dir.path(), Some(other.path()));
        assert!(there.contains("`fallow --root "), "{there}");
        assert!(
            there.contains("`fallow setup agent install --dry-run --root "),
            "{there}"
        );
    }

    fn config_opts(root: &Path, use_toml: bool) -> InitOptions<'_> {
        InitOptions {
            root,
            flags: InitFlags::empty().with_value(InitFlags::USE_TOML, use_toml),
        }
    }

    fn agents_opts(root: &Path) -> InitOptions<'_> {
        InitOptions {
            root,
            flags: InitFlags::AGENTS,
        }
    }

    fn hooks_opts(root: &Path) -> InitOptions<'_> {
        InitOptions {
            root,
            flags: InitFlags::HOOKS,
        }
    }

    fn parse_jsonc_config(content: &str) -> serde_json::Value {
        jsonc_parser::parse_to_serde_value(content, &jsonc_parser::ParseOptions::default())
            .expect("parse generated jsonc")
    }

    #[test]
    fn init_creates_json_config_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let exit = run_init(&config_opts(root, false));
        assert_eq!(exit, ExitCode::SUCCESS);
        let path = root.join(".fallowrc.json");
        assert!(path.exists());
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("$schema"));
        assert!(content.contains("rules"));
    }

    #[test]
    fn init_creates_toml_config_when_requested() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let exit = run_init(&config_opts(root, true));
        assert_eq!(exit, ExitCode::SUCCESS);
        let path = root.join("fallow.toml");
        assert!(path.exists());
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("fallow.toml"));
        assert!(content.contains("entry"));
        assert!(content.contains("[rules]"));
    }

    #[test]
    fn init_fails_if_fallowrc_json_exists() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".fallowrc.json"), "{}").unwrap();
        let exit = run_init(&config_opts(root, false));
        assert_eq!(exit, exit_invalid_input());
    }

    #[test]
    fn init_json_config_is_valid_jsonc() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let _ = run_init(&config_opts(root, false));
        let content = std::fs::read_to_string(root.join(".fallowrc.json")).unwrap();
        let parsed = parse_jsonc_config(&content);
        assert!(parsed.is_object());
        assert!(parsed["$schema"].is_string());
        assert!(content.contains("// Common additions (uncomment to enable):"));
    }

    #[test]
    fn init_json_template_writes_min_occurrences_three() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let _ = run_init(&config_opts(root, false));
        let content = std::fs::read_to_string(root.join(".fallowrc.json")).unwrap();
        let parsed = parse_jsonc_config(&content);
        assert_eq!(
            parsed["duplication"]["minOccurrences"], 3,
            "fresh installs default minOccurrences to 3 to hide pair-only noise"
        );
    }

    #[test]
    fn init_toml_template_writes_min_occurrences_three() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let _ = run_init(&config_opts(root, true));
        let content = std::fs::read_to_string(root.join("fallow.toml")).unwrap();
        assert!(
            content.contains("minOccurrences = 3"),
            "fresh installs default minOccurrences to 3 to hide pair-only noise"
        );
    }

    #[test]
    fn init_existing_config_blocks_both_formats() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".fallowrc.json"), "{}").unwrap();
        assert_eq!(run_init(&config_opts(root, false)), exit_invalid_input());
        assert_eq!(run_init(&config_opts(root, true)), exit_invalid_input());
    }

    #[test]
    fn init_agents_creates_agents_guide() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let exit = run_init(&agents_opts(root));
        assert_eq!(exit, ExitCode::SUCCESS);
        let path = root.join("AGENTS.md");
        assert!(path.exists());
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("# AGENTS.md"));
        assert!(content.contains("Project Overview"));
        assert!(content.contains("fallow audit --format json --quiet"));
        // The task-to-command matrix renders into the scaffolded guide.
        assert!(content.contains("When the agent is about to"));
        assert!(content.contains("fallow dead-code --trace <file>:<export>"));
        assert!(content.contains("<!-- generated:task-matrix:start -->"));
        assert!(!root.join(".fallowrc.json").exists());
        assert!(!root.join("fallow.toml").exists());
    }

    #[test]
    fn init_agents_refuses_to_overwrite_existing_guide() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("AGENTS.md"), "# Existing guide\n").unwrap();
        let exit = run_init(&agents_opts(root));
        assert_eq!(exit, exit_invalid_input());
        let content = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
        assert_eq!(content, "# Existing guide\n");
    }

    #[test]
    fn init_agents_template_is_not_a_readiness_score() {
        // Static template baseline.
        let template = AGENTS_GUIDE_TEMPLATE.to_lowercase();
        assert!(!template.contains("readiness"));
        assert!(!template.contains("score"));
        assert!(!template.contains("grade"));

        // Fully-prefilled output (fixture 1 equivalent).
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\n",
        )
        .unwrap();
        std::fs::write(root.join("tsconfig.json"), "{}").unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"devDependencies": {"vitest": "^1"}}"#,
        )
        .unwrap();
        let info = detect_project(root);
        let generated = build_agents_guide(&info).to_lowercase();
        assert!(!generated.contains("readiness"));
        assert!(!generated.contains("score"));
        assert!(!generated.contains("grade"));

        // Empty-project output (fixture 4 equivalent).
        let empty_info = ProjectInfo {
            flags: ProjectInfoFlags::empty(),
            workspace_patterns: Vec::new(),
            workspace_tool: None,
            test_framework: None,
            ui_framework: None,
            package_manager: None,
        };
        let empty_generated = build_agents_guide(&empty_info).to_lowercase();
        assert!(!empty_generated.contains("readiness"));
        assert!(!empty_generated.contains("score"));
        assert!(!empty_generated.contains("grade"));
    }

    #[test]
    fn detect_project_reads_flow_style_pnpm_packages() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("pnpm-workspace.yaml"),
            "packages: [packages/*, apps/*] # members\n",
        )
        .unwrap();
        std::fs::write(root.join("package.json"), "{}").unwrap();
        let info = detect_project(root);
        assert_eq!(info.workspace_patterns, ["packages/*", "apps/*"]);
    }

    #[test]
    fn agents_guide_prefills_monorepo_pnpm_vitest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\n",
        )
        .unwrap();
        std::fs::write(root.join("tsconfig.json"), "{}").unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"devDependencies": {"vitest": "^1"}}"#,
        )
        .unwrap();

        let exit = run_init(&agents_opts(root));
        assert_eq!(exit, ExitCode::SUCCESS);
        let content = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();

        assert!(content.contains("- Install: pnpm install"), "Install line");
        assert!(content.contains("- Test: Vitest"), "Test line");
        assert!(
            content.contains("- Typecheck or lint: tsc --noEmit"),
            "Typecheck line"
        );
        assert!(
            content.contains("- Module boundaries: pnpm workspaces (packages/*)"),
            "Module boundaries line"
        );
        assert!(
            content.contains(
                "<!-- fallow init prefilled these from package.json; confirm before relying on them -->"
            ),
            "Provenance comment"
        );
        // Primary app stays blank.
        assert!(
            content.contains("- Primary app or package:"),
            "Primary app blank"
        );
        let primary_line = content
            .lines()
            .find(|l| l.contains("Primary app or package:"))
            .unwrap();
        assert_eq!(
            primary_line.trim(),
            "- Primary app or package:",
            "Primary app line must have nothing after the colon"
        );
        // No UI framework or Storybook lines.
        assert!(!content.contains("UI framework"), "No UI framework line");
        assert!(!content.contains("Storybook"), "No Storybook line");
    }

    #[test]
    fn agents_guide_respects_package_manager_field() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"packageManager": "yarn@4.1.0"}"#,
        )
        .unwrap();

        let exit = run_init(&agents_opts(root));
        assert_eq!(exit, ExitCode::SUCCESS);
        let content = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
        assert!(
            content.contains("- Install: yarn install"),
            "yarn from packageManager field"
        );
    }

    #[test]
    fn agents_guide_ambiguous_test_framework_stays_blank() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"devDependencies": {"vitest": "^1", "jest": "^29"}}"#,
        )
        .unwrap();

        let exit = run_init(&agents_opts(root));
        assert_eq!(exit, ExitCode::SUCCESS);
        let content = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
        // Test line must be blank (just "- Test:" with nothing after the colon).
        let test_line = content
            .lines()
            .find(|l| l.trim_start().starts_with("- Test:"))
            .expect("- Test: line should be present");
        assert_eq!(
            test_line.trim(),
            "- Test:",
            "Ambiguous test framework must leave - Test: blank"
        );
    }

    #[test]
    fn agents_guide_bun_workspace_stays_tool_neutral() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Bun-shaped workspace: package.json `workspaces` + bun.lock, no
        // packageManager field, no pnpm-workspace.yaml. workspace_tool falls
        // back to "npm", which must NOT leak into the scaffold.
        std::fs::write(
            root.join("package.json"),
            r#"{"workspaces": ["packages/*"]}"#,
        )
        .unwrap();
        std::fs::write(root.join("bun.lock"), "{}").unwrap();

        let exit = run_init(&agents_opts(root));
        assert_eq!(exit, ExitCode::SUCCESS);
        let content = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
        assert!(
            content.contains("- Module boundaries: workspaces (packages/*)"),
            "tool-neutral boundaries label, got: {content}"
        );
        assert!(
            !content.contains("npm workspaces"),
            "lockfile-default npm label must not appear"
        );
    }

    #[test]
    fn agents_guide_package_manager_labels_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"workspaces": ["packages/*"], "packageManager": "bun@1.2.0"}"#,
        )
        .unwrap();

        let exit = run_init(&agents_opts(root));
        assert_eq!(exit, ExitCode::SUCCESS);
        let content = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
        assert!(
            content.contains("- Module boundaries: bun workspaces (packages/*)"),
            "packageManager field labels boundaries, got: {content}"
        );
        assert!(content.contains("- Install: bun install"), "Install line");
    }

    #[test]
    fn detect_test_framework_ambiguous_vitest_and_jest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"devDependencies": {"vitest": "^1", "jest": "^29"}}"#,
        )
        .unwrap();
        let info = detect_project(dir.path());
        assert!(
            info.flags
                .contains(ProjectInfoFlags::TEST_FRAMEWORK_AMBIGUOUS),
            "both vitest and jest present => ambiguous"
        );
        // test_framework still holds the first-match value.
        assert_eq!(info.test_framework.as_deref(), Some("Vitest"));
    }

    #[test]
    fn detect_package_manager_field() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"packageManager": "pnpm@9.0.0"}"#,
        )
        .unwrap();
        let info = detect_project(dir.path());
        assert_eq!(
            info.package_manager.as_deref(),
            Some("pnpm"),
            "packageManager parsed to just the manager name"
        );
    }

    #[test]
    fn hooks_fails_without_git_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let exit = run_init(&hooks_opts(root));
        assert_eq!(exit, exit_invalid_input());
    }

    #[test]
    fn hooks_creates_git_hook() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        let exit = run_init(&hooks_opts(root));
        assert_eq!(exit, ExitCode::SUCCESS);
        let hook_path = root.join(".git/hooks/pre-commit");
        assert!(hook_path.exists());
        let content = std::fs::read_to_string(&hook_path).unwrap();
        assert!(content.contains("run_fallow audit --staged --quiet --gate-marker pre-commit"));
        assert!(content.contains(GIT_HOOK_MARKER));
        assert!(!content.contains("--base"));
        assert!(content.contains("command -v fallow"));
        assert!(content.contains("gate=new-only"));
    }

    #[test]
    fn hooks_prefers_husky() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".husky")).unwrap();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        let exit = run_init(&hooks_opts(root));
        assert_eq!(exit, ExitCode::SUCCESS);
        let husky_hook = root.join(".husky/pre-commit");
        assert!(husky_hook.exists());
        assert!(!root.join(".git/hooks/pre-commit").exists());
        let content = std::fs::read_to_string(&husky_hook).unwrap();
        assert!(content.contains(GIT_HOOK_MARKER));
        assert!(content.contains("run_fallow audit --staged --quiet"));
    }

    #[test]
    fn hooks_fails_if_hook_already_exists() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        std::fs::write(root.join(".git/hooks/pre-commit"), "#!/bin/sh\n").unwrap();
        let exit = run_init(&hooks_opts(root));
        assert_eq!(exit, exit_invalid_input());
    }

    #[test]
    fn git_hooks_uninstall_removes_managed_hook() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        assert_eq!(
            run_git_hooks_install(&GitHooksInstallOptions {
                root,
                dry_run: false,
                force: false,
                prune_baselines: false,
            }),
            ExitCode::SUCCESS
        );

        let hook_path = root.join(".git/hooks/pre-commit");
        assert!(hook_path.exists());
        assert_eq!(
            run_git_hooks_uninstall(&GitHooksUninstallOptions {
                root,
                dry_run: false,
                force: false,
            }),
            ExitCode::SUCCESS
        );
        assert!(!hook_path.exists());
    }

    #[test]
    fn git_hooks_uninstall_preserves_user_hook_without_force() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        let hook_path = root.join(".git/hooks/pre-commit");
        std::fs::write(&hook_path, "#!/bin/sh\necho user\n").unwrap();

        assert_eq!(
            run_git_hooks_uninstall(&GitHooksUninstallOptions {
                root,
                dry_run: false,
                force: false,
            }),
            exit_invalid_input()
        );
        assert!(hook_path.exists());
    }

    #[test]
    fn git_hooks_uninstall_force_removes_user_hook() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        let hook_path = root.join(".git/hooks/pre-commit");
        std::fs::write(&hook_path, "#!/bin/sh\necho user\n").unwrap();

        assert_eq!(
            run_git_hooks_uninstall(&GitHooksUninstallOptions {
                root,
                dry_run: false,
                force: true,
            }),
            ExitCode::SUCCESS
        );
        assert!(!hook_path.exists());
    }

    #[test]
    fn hooks_detects_lefthook() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("lefthook.yml"), "").unwrap();
        let exit = run_init(&hooks_opts(root));
        assert_eq!(exit, ExitCode::SUCCESS);
    }

    #[cfg(unix)]
    #[test]
    fn hooks_file_is_executable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        let _ = run_init(&hooks_opts(root));
        let meta = std::fs::metadata(root.join(".git/hooks/pre-commit")).unwrap();
        let mode = meta.permissions().mode();
        assert!(
            mode & 0o111 != 0,
            "hook should be executable, mode={mode:o}"
        );
    }

    #[test]
    fn init_creates_gitignore_with_fallow_entry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let _ = run_init(&config_opts(root, false));
        let content = std::fs::read_to_string(root.join(".gitignore")).unwrap();
        assert!(content.contains(".fallow/"));
    }

    #[test]
    fn init_appends_to_existing_gitignore() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".gitignore"), "node_modules/\n").unwrap();
        let _ = run_init(&config_opts(root, false));
        let content = std::fs::read_to_string(root.join(".gitignore")).unwrap();
        assert!(content.starts_with("node_modules/\n"));
        assert!(content.contains(".fallow/"));
    }

    #[test]
    fn init_does_not_duplicate_gitignore_entry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".gitignore"), "node_modules/\n.fallow/\n").unwrap();
        let _ = run_init(&config_opts(root, false));
        let content = std::fs::read_to_string(root.join(".gitignore")).unwrap();
        assert_eq!(content.matches(".fallow").count(), 1);
    }

    #[test]
    fn init_recognizes_fallow_without_trailing_slash() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".gitignore"), ".fallow\n").unwrap();
        let _ = run_init(&config_opts(root, false));
        let content = std::fs::read_to_string(root.join(".gitignore")).unwrap();
        assert_eq!(content.matches(".fallow").count(), 1);
    }

    #[test]
    fn init_appends_newline_to_gitignore_without_trailing_newline() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".gitignore"), "node_modules/").unwrap();
        let _ = run_init(&config_opts(root, false));
        let content = std::fs::read_to_string(root.join(".gitignore")).unwrap();
        assert_eq!(content, "node_modules/\n.fallow/\n");
    }

    #[test]
    fn detect_empty_project() {
        let dir = tempfile::tempdir().unwrap();
        let info = detect_project(dir.path());
        assert!(!info.flags.contains(ProjectInfoFlags::IS_MONOREPO));
        assert!(!info.flags.contains(ProjectInfoFlags::HAS_TYPESCRIPT));
        assert!(!info.flags.contains(ProjectInfoFlags::HAS_STORYBOOK));
        assert!(info.workspace_tool.is_none());
        assert!(info.test_framework.is_none());
        assert!(info.ui_framework.is_none());
        assert!(!info.flags.contains(ProjectInfoFlags::HAS_LOCAL_SCHEMA));
    }

    /// Issue #1794: `detect_project` must flag a local schema only when
    /// `node_modules/fallow/schema.json` actually exists, so `fallow init`
    /// and `fallow setup recommend` never emit a local `$schema` path that fails
    /// to resolve in an editor.
    #[test]
    fn detect_local_schema_present() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules/fallow")).unwrap();
        std::fs::write(dir.path().join("node_modules/fallow/schema.json"), "{}").unwrap();
        let info = detect_project(dir.path());
        assert!(info.flags.contains(ProjectInfoFlags::HAS_LOCAL_SCHEMA));
    }

    #[test]
    fn detect_typescript_project() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tsconfig.json"), "{}").unwrap();
        let info = detect_project(dir.path());
        assert!(info.flags.contains(ProjectInfoFlags::HAS_TYPESCRIPT));
    }

    #[test]
    fn detect_pnpm_monorepo() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\n",
        )
        .unwrap();
        let info = detect_project(dir.path());
        assert!(info.flags.contains(ProjectInfoFlags::IS_MONOREPO));
        assert_eq!(info.workspace_tool.as_deref(), Some("pnpm"));
        assert_eq!(info.workspace_patterns, vec!["packages/*"]);
    }

    #[test]
    fn detect_project_aggregates_workspace_member_frameworks() {
        // A pnpm monorepo whose framework lives in a workspace member, not the
        // root package.json (the common shape). Root has only tooling; the
        // Next.js app is in apps/web. Root-only detection would miss it.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"private":true,"devDependencies":{"typescript":"^5"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("pnpm-workspace.yaml"),
            "packages:\n  - 'apps/*'\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("apps/web")).unwrap();
        std::fs::write(
            root.join("apps/web/package.json"),
            r#"{"name":"@acme/web","dependencies":{"next":"^14","react":"^18"}}"#,
        )
        .unwrap();

        let info = detect_project(root);
        assert!(info.flags.contains(ProjectInfoFlags::IS_MONOREPO));
        assert_eq!(
            info.ui_framework.as_deref(),
            Some("React"),
            "a framework in a workspace member must be detected, not just root deps"
        );
    }

    #[test]
    fn detect_npm_workspaces() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"workspaces": ["packages/*", "apps/*"]}"#,
        )
        .unwrap();
        let info = detect_project(dir.path());
        assert!(info.flags.contains(ProjectInfoFlags::IS_MONOREPO));
        assert_eq!(info.workspace_tool.as_deref(), Some("npm"));
        assert_eq!(info.workspace_patterns, vec!["packages/*", "apps/*"]);
    }

    #[test]
    fn detect_yarn_workspaces() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"workspaces": ["packages/*"]}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("yarn.lock"), "").unwrap();
        let info = detect_project(dir.path());
        assert!(info.flags.contains(ProjectInfoFlags::IS_MONOREPO));
        assert_eq!(info.workspace_tool.as_deref(), Some("yarn"));
    }

    #[test]
    fn detect_react_vitest_storybook() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"devDependencies": {"vitest": "^1", "react": "^18"}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join(".storybook")).unwrap();
        std::fs::write(dir.path().join("tsconfig.json"), "{}").unwrap();

        let info = detect_project(dir.path());
        assert!(info.flags.contains(ProjectInfoFlags::HAS_TYPESCRIPT));
        assert!(info.flags.contains(ProjectInfoFlags::HAS_STORYBOOK));
        assert_eq!(info.test_framework.as_deref(), Some("Vitest"));
        assert_eq!(info.ui_framework.as_deref(), Some("React"));
    }

    #[test]
    fn detect_jest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"devDependencies": {"jest": "^29"}}"#,
        )
        .unwrap();
        let info = detect_project(dir.path());
        assert_eq!(info.test_framework.as_deref(), Some("Jest"));
    }

    #[test]
    fn detect_vue() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"dependencies": {"vue": "^3"}}"#,
        )
        .unwrap();
        let info = detect_project(dir.path());
        assert_eq!(info.ui_framework.as_deref(), Some("Vue"));
    }

    #[test]
    fn detect_angular() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"dependencies": {"@angular/core": "^17"}}"#,
        )
        .unwrap();
        let info = detect_project(dir.path());
        assert_eq!(info.ui_framework.as_deref(), Some("Angular"));
    }

    #[test]
    fn detect_svelte() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"devDependencies": {"svelte": "^4"}}"#,
        )
        .unwrap();
        let info = detect_project(dir.path());
        assert_eq!(info.ui_framework.as_deref(), Some("Svelte"));
    }

    #[test]
    fn detect_playwright() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"devDependencies": {"@playwright/test": "^1"}}"#,
        )
        .unwrap();
        let info = detect_project(dir.path());
        assert_eq!(info.test_framework.as_deref(), Some("Playwright"));
    }

    #[test]
    fn json_config_empty_project_is_valid() {
        let info = ProjectInfo {
            flags: ProjectInfoFlags::empty(),
            workspace_patterns: Vec::new(),
            workspace_tool: None,
            test_framework: None,
            ui_framework: None,
            package_manager: None,
        };
        let json = build_json_config(&info);
        let parsed = parse_jsonc_config(&json);
        assert!(parsed["$schema"].is_string());
        assert!(parsed["entry"].is_array());
        assert!(parsed["duplication"].is_object());
        assert!(parsed["rules"].is_object());
        assert!(json.contains("{js,jsx,mjs}"));
    }

    /// Issue #1794: end-to-end through `build_json_config`, with a local
    /// schema detected the emitted `$schema` is the local npm-package path.
    #[test]
    fn json_config_schema_is_local_when_detected() {
        let info = ProjectInfo {
            flags: ProjectInfoFlags::HAS_LOCAL_SCHEMA,
            workspace_patterns: Vec::new(),
            workspace_tool: None,
            test_framework: None,
            ui_framework: None,
            package_manager: None,
        };
        let json = build_json_config(&info);
        let parsed = parse_jsonc_config(&json);
        assert_eq!(parsed["$schema"], "./node_modules/fallow/schema.json");
    }

    #[test]
    fn init_json_has_jsonc_provenance_header() {
        let info = ProjectInfo {
            flags: ProjectInfoFlags::empty(),
            workspace_patterns: Vec::new(),
            workspace_tool: None,
            test_framework: None,
            ui_framework: None,
            package_manager: None,
        };
        let json = build_json_config(&info);
        // Guards against a silent no-op of `insert_json_header_comment` if the
        // `$schema`-first anchor ever changes.
        let comment = json
            .find("// This file is JSONC: fallow reads these comments; generic JSON tools may not.")
            .expect("generated .fallowrc.json must carry the JSONC-provenance header comment");
        let schema = json.find("\"$schema\"").expect("$schema key present");
        assert!(comment < schema, "header comment must precede $schema");
    }

    #[test]
    fn json_config_typescript_uses_ts_extensions() {
        let info = ProjectInfo {
            flags: ProjectInfoFlags::HAS_TYPESCRIPT,
            workspace_patterns: Vec::new(),
            workspace_tool: None,
            test_framework: None,
            ui_framework: None,
            package_manager: None,
        };
        let json = build_json_config(&info);
        assert!(json.contains("{ts,tsx,js,jsx}"));
    }

    #[test]
    fn json_config_monorepo_includes_workspaces() {
        let info = ProjectInfo {
            flags: ProjectInfoFlags::IS_MONOREPO.with(ProjectInfoFlags::HAS_TYPESCRIPT),
            workspace_patterns: vec!["packages/*".to_string(), "apps/*".to_string()],
            workspace_tool: Some("pnpm".to_string()),
            test_framework: None,
            ui_framework: None,
            package_manager: None,
        };
        let json = build_json_config(&info);
        let parsed = parse_jsonc_config(&json);
        assert!(parsed["workspaces"]["patterns"].is_array());
        let patterns = parsed["workspaces"]["patterns"].as_array().unwrap();
        assert_eq!(patterns.len(), 2);
    }

    #[test]
    fn json_config_storybook_adds_ignore() {
        let info = ProjectInfo {
            flags: ProjectInfoFlags::HAS_TYPESCRIPT.with(ProjectInfoFlags::HAS_STORYBOOK),
            workspace_patterns: Vec::new(),
            workspace_tool: None,
            test_framework: None,
            ui_framework: None,
            package_manager: None,
        };
        let json = build_json_config(&info);
        let parsed = parse_jsonc_config(&json);
        let ignore = parsed["ignorePatterns"].as_array().unwrap();
        assert!(ignore.iter().any(|v| v == ".storybook/**"));
    }

    #[test]
    fn json_config_test_framework_adds_rule() {
        let info = ProjectInfo {
            flags: ProjectInfoFlags::HAS_TYPESCRIPT,
            workspace_patterns: Vec::new(),
            workspace_tool: None,
            test_framework: Some("Vitest".to_string()),
            ui_framework: None,
            package_manager: None,
        };
        let json = build_json_config(&info);
        let parsed = parse_jsonc_config(&json);
        assert_eq!(parsed["rules"]["unused-dependency"], "warn");
    }

    #[test]
    fn toml_config_monorepo_includes_workspaces() {
        let info = ProjectInfo {
            flags: ProjectInfoFlags::IS_MONOREPO.with(ProjectInfoFlags::HAS_TYPESCRIPT),
            workspace_patterns: vec!["packages/*".to_string()],
            workspace_tool: Some("pnpm".to_string()),
            test_framework: None,
            ui_framework: None,
            package_manager: None,
        };
        let toml = build_toml_config(&info);
        assert!(toml.contains("[workspaces]"));
        assert!(
            toml.contains("patterns = [\"packages/*\"]"),
            "monorepo TOML must use the loader's `patterns` key, not `packages`"
        );
    }

    /// The generated JSON scaffold (also the `fallow fix` missing-config seed via
    /// `init::build_json_config`, see `fix/config.rs`) must LOAD through the real
    /// config loader, not merely parse as JSONC. A monorepo's workspace patterns
    /// must survive the round-trip under the correct `patterns` key.
    #[test]
    fn init_json_output_loads_through_real_loader() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let info = ProjectInfo {
            flags: fallow_types::flag_set!(ProjectInfoFlags {
                IS_MONOREPO: true,
                HAS_TYPESCRIPT: true,
                HAS_STORYBOOK: true,
            }),
            workspace_patterns: vec!["packages/*".to_string(), "apps/*".to_string()],
            workspace_tool: Some("pnpm".to_string()),
            test_framework: Some("Vitest".to_string()),
            ui_framework: None,
            package_manager: Some("pnpm".to_string()),
        };
        // The filename extension drives format detection, so this MUST be a real
        // config name (`.fallowrc.json`); an arbitrary name would be parsed as TOML.
        let path = root.join(".fallowrc.json");
        std::fs::write(&path, build_json_config(&info)).unwrap();
        let config = FallowConfig::load(&path)
            .unwrap_or_else(|e| panic!("init JSON scaffold must load through the loader: {e:?}"));
        assert_eq!(
            config.workspaces.map(|w| w.patterns).unwrap_or_default(),
            info.workspace_patterns,
            "workspace patterns must survive the round-trip"
        );
    }

    /// The generated TOML scaffold must LOAD through the real config loader with
    /// its workspace patterns preserved end-to-end (which the string-shape
    /// assertion in `toml_config_monorepo_includes_workspaces` does not cover).
    /// That sibling test pins the exact key the scaffold writes (`patterns`);
    /// because `packages` is now a back-compat serde alias, this loader test would
    /// still pass on the old key, so the sibling string assertion is the format guard.
    #[test]
    fn init_toml_output_loads_and_preserves_workspaces() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let info = ProjectInfo {
            flags: ProjectInfoFlags::IS_MONOREPO.with(ProjectInfoFlags::HAS_TYPESCRIPT),
            workspace_patterns: vec!["packages/*".to_string()],
            workspace_tool: Some("pnpm".to_string()),
            test_framework: None,
            ui_framework: None,
            package_manager: None,
        };
        let path = root.join("fallow.toml");
        std::fs::write(&path, build_toml_config(&info)).unwrap();
        let config = FallowConfig::load(&path)
            .unwrap_or_else(|e| panic!("init TOML scaffold must load through the loader: {e:?}"));
        assert_eq!(
            config.workspaces.map(|w| w.patterns).unwrap_or_default(),
            info.workspace_patterns,
            "workspace patterns must survive the round-trip under the `patterns` key"
        );
    }

    #[test]
    fn toml_config_storybook_adds_ignore() {
        let info = ProjectInfo {
            flags: ProjectInfoFlags::HAS_STORYBOOK,
            workspace_patterns: Vec::new(),
            workspace_tool: None,
            test_framework: None,
            ui_framework: None,
            package_manager: None,
        };
        let toml = build_toml_config(&info);
        assert!(toml.contains("ignorePatterns = [\".storybook/**\"]"));
        assert!(toml.contains("[duplication]"));
        assert!(toml.contains("#   \"**/lib/**\""));
    }
}

#[cfg(test)]
mod config_schema_drift {
    //! Compare the CLI config schema with the public file.
    //! The `schema` feature derives the document. Default builds read the copy in `fallow-config`.

    use super::FallowConfig;

    /// Cargo resolves the symlink to the root file when it packages the CLI.
    const COMMITTED: &str = include_str!("../schema.json");

    #[test]
    fn schema_json_matches_the_cli() {
        let schema = FallowConfig::json_schema();
        assert!(schema.is_object());
        let committed: serde_json::Value =
            serde_json::from_str(COMMITTED).expect("committed schema.json must parse as JSON");
        assert_eq!(
            committed, schema,
            "Run `npm run generate:contracts` to update the config schema."
        );
    }

    /// Issue #1794: `fallow.dev` never resolved in DNS. Guards against
    /// reintroducing the dead domain into the `$schema` doc comment (which
    /// schemars surfaces verbatim into `schema.json`'s description field).
    #[test]
    fn schema_json_has_no_dead_fallow_dev_reference() {
        assert!(
            !COMMITTED.contains("fallow.dev"),
            "schema.json must not reference the dead fallow.dev domain; \
             use ./node_modules/fallow/schema.json or the raw.githubusercontent.com fallback"
        );
    }

    /// Issue #2623: editors fetch these committed bytes, not the derived
    /// value, so the JSONC dialect keywords are pinned on the published file
    /// as well as on the generator.
    #[test]
    fn schema_json_advertises_the_jsonc_dialect() {
        let committed: serde_json::Value =
            serde_json::from_str(COMMITTED).expect("committed schema.json must parse as JSON");
        let root = committed
            .as_object()
            .expect("committed schema.json must be an object");

        assert_eq!(
            root.get("allowTrailingCommas"),
            Some(&serde_json::Value::Bool(true)),
            "schema.json must tell JSON language service clients that trailing commas are accepted"
        );
        assert_eq!(
            root.get("allowComments"),
            Some(&serde_json::Value::Bool(true)),
            "schema.json must tell JSON language service clients that comments are accepted"
        );
    }
}
