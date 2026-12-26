//! `fallow setup agent status`: read-only view of every managed surface.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_output::{AgentStatusOutput, AgentSurfaceState as SurfaceState, AgentSurfaceStatus};

use super::{
    Harness, NextAction, SCHEMA_VERSION, Step, display_path, hosts, mcp, resolve_root, skill,
};
use crate::setup_hooks::{find_managed_block_bounds, inspect_hooks};
use crate::state_file::{Existing, read_optional_text};

/// Why an installed surface cannot run its configured command or gate.
///
/// Gate scripts and MCP entries resolve their launchers when a coding agent
/// runs them, so a file that is present and fallow-managed can still fail to
/// start. Carried out of band so the remediation can name the reason instead of
/// parsing `detail`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Blocker {
    /// `jq` is not on PATH. The script exits 0 after one stderr line, which a
    /// PreToolUse hook never shows.
    JqMissing,
    /// A native-capable gate cannot find either supported JSON reader.
    JsonReaderMissing,
    /// A candidate launcher exists, but status cannot execute project code.
    NativeReaderUnverified,
    /// The installed native gate differs from the verified managed template.
    ModifiedNativeGate,
    /// `jq` is available, but no `fallow` launcher exists for the gate to run.
    LauncherMissing { local_only: bool },
    /// PATH resolves a different fallow than this build, and the gate runs
    /// what PATH resolves because the project has no local launcher.
    PathVersion(String),
    /// A fallow-managed MCP entry names a launcher that does not resolve in
    /// this shell, so the MCP server may not start (issue #7757).
    McpLauncherMissing {
        command: String,
        cause: McpLauncherMissingCause,
        replacement_available: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum McpLauncherMissingCause {
    /// `npx --no [--] fallow-mcp` has no `node_modules/.bin/fallow-mcp` in the
    /// project root or an ancestor directory.
    ProjectBin,
    /// A bare launcher name is not on PATH.
    NotOnPath(String),
    /// A path launcher does not exist or is not executable.
    MissingFile,
}

/// One report row with the facts that select the next actions.
struct SurfaceStatus {
    harness: Option<Harness>,
    step: Step,
    state: SurfaceState,
    path: String,
    detail: Option<String>,
    blocker: Option<Blocker>,
    user_scope: bool,
}

impl From<SurfaceStatus> for AgentSurfaceStatus {
    fn from(row: SurfaceStatus) -> Self {
        Self {
            harness: row.harness,
            step: row.step,
            state: row.state,
            path: row.path,
            detail: row.detail,
        }
    }
}

/// Evidence available from inventorying a native gate and its launchers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NativeGateState {
    Available,
    Missing,
    Modified,
    Unverified,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct GateRuntime {
    jq_missing: bool,
    /// Native script identity, local-only flag, and reader evidence available without execution.
    native_gates: Vec<(String, NativeGateState)>,
    /// Installed project-scope gate scripts that restrict execution to the project's own fallow.
    local_only_gates: Vec<String>,
    /// Version reported by the `fallow` on PATH when it is not this build.
    path_version: Option<String>,
}

impl GateRuntime {
    fn probe(root: &Path, hooks: &crate::setup_hooks::HooksStatusReport) -> Self {
        let mut native_gates = Vec::new();
        let mut local_only_gates = Vec::new();
        for status in [&hooks.claude, &hooks.codex_gate, &hooks.grok] {
            if let Some((path, state, local_only)) =
                native_gate_probe(root, status, crate::setup_hooks::GateScope::Project)
            {
                if local_only {
                    local_only_gates.push(path.clone());
                }
                native_gates.push((path, state));
            }
        }
        Self {
            jq_missing: mcp::find_on_path("jq").is_none(),
            native_gates,
            local_only_gates,
            path_version: path_fallow_drift(root),
        }
    }

    fn blocker(&self, path: &str) -> Option<Blocker> {
        let native = self.native_gates.iter().find(|(gate, _)| gate == path);
        if matches!(native, Some((_, NativeGateState::Modified))) {
            return Some(Blocker::ModifiedNativeGate);
        }
        let local_only = self.local_only_gates.iter().any(|gate| gate == path);
        if self.jq_missing {
            match native {
                Some((_, NativeGateState::Available)) => {}
                Some((_, NativeGateState::Missing)) => return Some(Blocker::JsonReaderMissing),
                Some((_, NativeGateState::Unverified)) => {
                    return Some(Blocker::NativeReaderUnverified);
                }
                _ => return Some(Blocker::JqMissing),
            }
        } else if matches!(native, Some((_, NativeGateState::Missing))) {
            return Some(Blocker::LauncherMissing { local_only });
        }
        if local_only {
            return None;
        }
        self.path_version.clone().map(Blocker::PathVersion)
    }
}

fn native_gate_probe(
    root: &Path,
    status: &crate::setup_hooks::HookSurfaceStatus,
    scope: crate::setup_hooks::GateScope,
) -> Option<(String, NativeGateState, bool)> {
    if !(status.installed || (status.managed_block_present && status.user_edited)) {
        return None;
    }
    let script = root.join(&status.path);
    let text = crate::state_file::read_optional_text_in_root(root, &script)
        .ok()
        .flatten()?;
    if !text.contains("# Native JSON protocol: fallow-gate-json-v1") {
        return None;
    }
    if !crate::setup_hooks::is_unmodified_gate_script(
        &text,
        scope,
        status.path.starts_with(".cursor/"),
    ) {
        return Some((status.path.clone(), NativeGateState::Modified, false));
    }
    let local_only = scope == crate::setup_hooks::GateScope::Project
        && crate::setup_hooks::is_local_only_gate_script(&text);
    Some((
        status.path.clone(),
        native_reader_inventory(root, local_only),
        local_only,
    ))
}

fn has_yarn_pnp(root: &Path) -> bool {
    let mut dir = Some(root);
    while let Some(current) = dir {
        if current.join(".pnp.cjs").is_file()
            || current.join(".pnp.js").is_file()
            || current.join(".pnp.mjs").is_file()
        {
            return true;
        }
        if current.join(".git").exists() {
            return false;
        }
        dir = current.parent();
    }
    false
}

fn native_reader_inventory(root: &Path, local_only: bool) -> NativeGateState {
    let current = std::env::current_exe()
        .ok()
        .and_then(|path| dunce::canonicalize(path).ok());
    let candidate_state = |candidate: &Path| {
        if current.as_ref().is_some_and(|current| {
            dunce::canonicalize(candidate).is_ok_and(|candidate| &candidate == current)
        }) {
            NativeGateState::Available
        } else {
            NativeGateState::Unverified
        }
    };
    // The gate tries the launcher of its install root, then Yarn PnP when a
    // `.pnp.*` manifest exists, then (unless local-only) the fallow on PATH,
    // then non-PnP yarn and npx --no-install. It never uses a launcher of a
    // parent directory.
    let local = root.join("node_modules/.bin/fallow");
    if is_executable_file(&local) {
        return candidate_state(&local);
    }
    if has_yarn_pnp(root)
        && mcp::find_on_path("yarn").is_some()
        && root.join("package.json").is_file()
    {
        return NativeGateState::Unverified;
    }
    if local_only {
        return NativeGateState::Missing;
    }
    if let Some(path) = mcp::find_on_path("fallow") {
        return candidate_state(&path);
    }
    let package_runner = mcp::find_on_path("yarn").is_some() || mcp::find_on_path("npx").is_some();
    if package_runner && root.join("package.json").is_file() {
        return NativeGateState::Unverified;
    }
    NativeGateState::Missing
}

/// Version of the `fallow` PATH resolves, when that binary is not this one and
/// reports a version other than this build's.
///
/// The gate runs an executable project-local `node_modules/.bin/fallow` first
/// and the `fallow` on PATH only when no such launcher exists. Returns `None`
/// when that launcher exists, when nothing resolves, when PATH resolves this
/// very executable, or when the probe fails: the gate has further fallbacks
/// and an unreadable binary is not evidence of drift. Status does not run
/// project code, so a local launcher that is executable but cannot start
/// still counts as the runner, although the gate then falls back to PATH.
fn path_fallow_drift(root: &Path) -> Option<String> {
    if is_executable_file(&root.join("node_modules/.bin/fallow")) {
        return None;
    }
    let candidate = std::path::absolute(mcp::find_on_path("fallow")?).ok()?;
    let resolved = dunce::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
    // Resolve directory aliases without losing ownership of a final symlink.
    let entry = candidate
        .parent()
        .and_then(|parent| dunce::canonicalize(parent).ok())
        .and_then(|parent| candidate.file_name().map(|name| parent.join(name)));
    let owned_by = |owner: &Path| {
        candidate.starts_with(owner)
            || resolved.starts_with(owner)
            || entry.as_ref().is_some_and(|path| path.starts_with(owner))
    };
    let project = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let project_launcher = project.ancestors().any(|anchor| {
        let owns_project = anchor.parent().is_some()
            && (anchor.join(".git").exists() || anchor.join("package.json").is_file());
        (owns_project && owned_by(anchor)) || owned_by(&anchor.join("node_modules"))
    });
    if owned_by(&project) || project_launcher {
        return None;
    }
    let current = std::env::current_exe()
        .ok()
        .map(|exe| dunce::canonicalize(&exe).unwrap_or(exe));
    if current.as_deref() == Some(resolved.as_path()) {
        return None;
    }
    let mut command = std::process::Command::new(&resolved);
    command
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let output = fallow_process::output(&mut command).ok()?;
    if !output.status.success() {
        return None;
    }
    let reported = parse_version_output(&String::from_utf8_lossy(&output.stdout))?;
    (reported != env!("CARGO_PKG_VERSION")).then_some(reported)
}

/// Whether `path` is a file that the gate's `[ -x ]` test accepts. Windows
/// has no executable bit, so there a file is enough.
fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

/// Read the version out of a `fallow --version` line (`fallow 3.23.0`).
fn parse_version_output(stdout: &str) -> Option<String> {
    let line = stdout.lines().next()?.trim();
    let version = line.rsplit(' ').next().unwrap_or(line).trim();
    (!version.is_empty()).then(|| version.to_string())
}

/// Entry point for `fallow setup agent status`.
pub fn run_agent_status(
    root: &Path,
    root_explicit: bool,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let root = resolve_root(root, root_explicit);
    let home = fallow_process::HostPaths::from_env().home;
    let surfaces = surfaces(&root, home.as_deref());
    if root.join(".codex/hooks/fallow-gate.sh").is_file()
        && mcp::is_nested_repository(&root, home.as_deref())
    {
        errln!("{}", mcp::NESTED_CODEX_GATE_WARNING);
    }
    let root_arg = root_explicit.then(|| super::root_arg(&root));
    let next_actions = status_next_actions(&surfaces, root_arg.as_deref());
    let report = AgentStatusOutput {
        schema_version: SCHEMA_VERSION,
        fallow_version: env!("CARGO_PKG_VERSION"),
        root: root.display().to_string().replace('\\', "/"),
        evidence: hosts::detect(&root, home.as_deref()),
        surfaces: surfaces.into_iter().map(Into::into).collect(),
        next_actions,
    };
    match output {
        fallow_config::OutputFormat::Json => crate::report::emit_kind_json(
            &report,
            "agent-status",
            json_style,
            crate::exit_codes::EXIT_OK,
        ),
        fallow_config::OutputFormat::Human => {
            crate::report::sink::write_stdout_str(&render_human(&report));
            ExitCode::SUCCESS
        }
        _ => crate::error::emit_input_error(
            "setup agent status supports human and json output",
            output,
        ),
    }
}

fn surfaces(root: &Path, home: Option<&Path>) -> Vec<SurfaceStatus> {
    let mut rows: Vec<SurfaceStatus> = Vec::new();

    let agents = root.join("AGENTS.md");
    rows.push(guide_row(root, home, &agents, None));
    rows.push(import_row(
        root,
        home,
        &root.join("CLAUDE.md"),
        Harness::Claude,
        "CLAUDE.md",
    ));
    rows.push(import_row(
        root,
        home,
        &root.join("GEMINI.md"),
        Harness::Gemini,
        "GEMINI.md",
    ));

    for (harness, name, dir) in skill_dirs(root, false) {
        rows.push(skill_row(root, home, harness, name, &dir));
    }
    if let Some(home) = home {
        let user_scope = home != root;
        for (harness, name, dir) in skill_dirs(home, true) {
            if skill::inspect(&dir) != skill::SkillState::Absent {
                let mut row = skill_row(root, Some(home), harness, name, &dir);
                row.user_scope = user_scope;
                rows.push(row);
            }
        }
    }

    rows.push(mcp_row(
        root,
        home,
        Harness::Claude,
        &root.join(mcp::claude_project_file()),
    ));
    rows.push(mcp_row(
        root,
        home,
        Harness::Codex,
        &root.join(mcp::codex_file()),
    ));
    rows.push(mcp_row(
        root,
        home,
        Harness::Grok,
        &root.join(mcp::cursor_file()),
    ));
    rows.push(opencode_project_mcp_row(root, home));
    rows.push(mcp_row(
        root,
        home,
        Harness::Gemini,
        &root.join(mcp::gemini_file()),
    ));
    if hosts::has_copilot_project_marker(root) {
        rows.push(mcp_row(
            root,
            home,
            Harness::Copilot,
            &root.join(mcp::claude_project_file()),
        ));
    }
    if let Some(home) = home {
        rows.extend(user_mcp_rows(root, home));
    }

    if let Some(home) = home.filter(|home| *home != root) {
        rows.extend(user_gate_rows(root, home));
    }

    let inspection = inspect_hooks(root);
    let hooks = inspection.report;
    let runtime = GateRuntime::probe(root, &hooks);
    rows.push(hook_row(Some(Harness::Grok), &hooks.grok, false, &runtime));
    rows.push(hook_row(
        Some(Harness::Claude),
        &hooks.claude,
        inspection.claude_handler_stale,
        &runtime,
    ));
    rows.push(hook_row(
        Some(Harness::Codex),
        &hooks.codex_gate,
        inspection.codex_handler_stale,
        &runtime,
    ));
    rows.push(hook_row(
        Some(Harness::Codex),
        &hooks.codex,
        false,
        &runtime,
    ));
    rows
}

/// True when `path` is below `root` and resolves outside `root`. Status
/// does not read such a surface, because a cloned repository chooses where
/// its links point.
fn linked_out_of_root(root: &Path, path: &Path) -> bool {
    crate::state_file::resolves_outside_root(root, path)
}

/// The row of a surface that [`linked_out_of_root`] refuses.
fn linked_out_row(
    root: &Path,
    home: Option<&Path>,
    path: &Path,
    harness: Option<Harness>,
    step: Step,
) -> SurfaceStatus {
    SurfaceStatus {
        harness,
        step,
        state: SurfaceState::Absent,
        path: display_path(root, home, path),
        detail: Some(format!(
            "not read: {}",
            crate::state_file::OUTSIDE_ROOT_REASON
        )),
        blocker: None,
        user_scope: false,
    }
}

/// Rows for the user-level MCP entries in `home` (and validated override env
/// directories such as `CODEX_HOME`, `XDG_CONFIG_HOME`, and `COPILOT_HOME`).
/// An entry that starts a package runner runs the fallow-mcp of each project,
/// so it is stale.
fn user_mcp_rows(root: &Path, home: &Path) -> Vec<SurfaceStatus> {
    let env_get = |key: &str| std::env::var_os(key);
    let codex_path = hosts::codex_user_dir(Some(home), env_get).map_or_else(
        || home.join(mcp::codex_file()),
        |(dir, _)| dir.join("config.toml"),
    );
    let opencode_dir = hosts::opencode_user_dir(Some(home), env_get)
        .map_or_else(|| home.join(".config").join("opencode"), |(dir, _)| dir);
    let opencode_json = opencode_dir.join(mcp::opencode_file());
    let opencode_jsonc = opencode_dir.join(mcp::opencode_jsonc_file());
    let opencode_path = if !opencode_json.is_file() && opencode_jsonc.is_file() {
        opencode_jsonc
    } else {
        opencode_json
    };
    let copilot_path = hosts::copilot_user_dir(Some(home), env_get).map_or_else(
        || home.join(".copilot").join(mcp::copilot_user_file()),
        |(dir, _)| dir.join(mcp::copilot_user_file()),
    );
    let mut rows = Vec::new();
    // `~/.claude.json` holds the user-level Claude servers. Status only reads
    // it; fallow never edits it.
    let candidates: [(Harness, PathBuf, PathBuf); 6] = [
        (
            Harness::Claude,
            home.join(".claude.json"),
            root.join(mcp::claude_project_file()),
        ),
        (Harness::Codex, codex_path, root.join(mcp::codex_file())),
        (
            Harness::Grok,
            home.join(mcp::cursor_file()),
            root.join(mcp::cursor_file()),
        ),
        (
            Harness::Opencode,
            opencode_path,
            root.join(mcp::opencode_file()),
        ),
        (
            Harness::Gemini,
            home.join(mcp::gemini_file()),
            root.join(mcp::gemini_file()),
        ),
        (
            Harness::Copilot,
            copilot_path,
            root.join(mcp::claude_project_file()),
        ),
    ];
    for (harness, path, project_path) in candidates {
        // The project row already covers a user path that coincides with the
        // project path (for example when `home == root`).
        if same_target_path(&path, &project_path) {
            continue;
        }
        if linked_out_of_root(root, &path) {
            continue;
        }
        let Existing::Loaded(Some(_)) = mcp::registered_command(&path, harness) else {
            continue;
        };
        rows.push(mcp_row_with_scope(root, Some(home), harness, &path, true));
    }
    rows
}

fn same_target_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    let left_canon = dunce::canonicalize(left).ok();
    let right_canon = dunce::canonicalize(right).ok();
    left_canon.is_some() && left_canon == right_canon
}

fn opencode_project_mcp_row(root: &Path, home: Option<&Path>) -> SurfaceStatus {
    let json_path = root.join(mcp::opencode_file());
    if !json_path.is_file() {
        let jsonc_path = root.join(mcp::opencode_jsonc_file());
        if !linked_out_of_root(root, &jsonc_path) && jsonc_path.is_file() {
            let mut row = mcp_row(root, home, Harness::Opencode, &jsonc_path);
            if row.state == SurfaceState::Absent && row.detail.as_deref() == Some("no fallow entry")
            {
                row.detail = Some(
                    "no fallow entry; opencode.jsonc is not edited to preserve comments, run opencode mcp add"
                        .to_string(),
                );
            }
            return row;
        }
    }
    mcp_row(root, home, Harness::Opencode, &json_path)
}

/// True when an MCP entry starts a package runner that resolves `fallow-mcp`
/// from the current project: `npx`, `bunx`, `pnpm dlx` or `yarn dlx`, also
/// as a `.cmd` or `.exe` file and by path.
fn runs_a_package_runner(command: &mcp::McpCommand) -> bool {
    let name = command
        .command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = name
        .strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".exe"))
        .unwrap_or(&name);
    match name {
        "npx" | "bunx" => true,
        "pnpm" | "yarn" => command.args.first().is_some_and(|arg| arg == "dlx"),
        _ => false,
    }
}

/// Rows for the user-level gate scripts that fallow wrote in `home`. A script
/// without the user scope comes from an older fallow and searches launchers in
/// the session tree, so it is stale.
fn user_gate_rows(root: &Path, home: &Path) -> Vec<SurfaceStatus> {
    [
        (Harness::Claude, ".claude", false),
        (Harness::Codex, ".codex", false),
        (Harness::Grok, ".cursor", true),
    ]
    .into_iter()
    .filter_map(|(harness, dir, shell_event)| {
        let path = home.join(dir).join("hooks").join("fallow-gate.sh");
        let text = read_optional_text(&path).ok().flatten()?;
        if !crate::setup_hooks::is_generated_gate_script(&text) {
            return None;
        }
        let (state, detail) = if !crate::setup_hooks::is_user_scope_gate_script(&text) {
            (
                SurfaceState::Stale,
                "user-level gate script from an older fallow; it runs a fallow launcher of the session directory",
            )
        } else if !crate::setup_hooks::is_unmodified_gate_script(
            &text,
            crate::setup_hooks::GateScope::User,
            shell_event,
        ) {
            (
                SurfaceState::Edited,
                "user-level gate script with local edits; pass --user --force to replace",
            )
        } else if harness == Harness::Grok
            && !crate::setup_hooks::grok_status(home, true).managed_block_present
        {
            (SurfaceState::Stale, "missing beforeShellExecution handler")
        } else {
            (SurfaceState::Installed, "user-level gate script")
        };
        Some(SurfaceStatus {
            harness: Some(harness),
            step: Step::Hooks,
            state,
            path: display_path(root, Some(home), &path),
            detail: Some(detail.to_string()),
            blocker: None,
            user_scope: true,
        })
    })
    .collect()
}

/// Every released skill directory under `base`, harness-neutral first.
fn skill_dirs(base: &Path, user: bool) -> Vec<(Option<Harness>, &'static str, PathBuf)> {
    skill::roots(user)
        .flat_map(|(harness, host)| {
            skill::RELEASED_SKILLS.iter().map(move |released| {
                (
                    harness,
                    released.name,
                    base.join(host).join("skills").join(released.name),
                )
            })
        })
        .collect()
}

fn guide_row(
    root: &Path,
    home: Option<&Path>,
    path: &Path,
    harness: Option<Harness>,
) -> SurfaceStatus {
    if linked_out_of_root(root, path) {
        return linked_out_row(root, home, path, harness, Step::Guide);
    }
    let text = read_optional_text(path).ok().flatten();
    let (state, detail) = match text.as_deref() {
        None => (SurfaceState::Absent, None),
        Some(text) if super::guide::is_outdated(root, text) => (
            SurfaceState::Stale,
            Some("the fallow task map is not current".to_string()),
        ),
        Some(text) if find_managed_block_bounds(text).is_some() => {
            let detail = if super::guide::is_authored(text) {
                "authored by fallow, checks block present"
            } else {
                "checks block present"
            };
            (SurfaceState::Installed, Some(detail.to_string()))
        }
        Some(_) => (
            SurfaceState::Foreign,
            Some("no fallow checks block".to_string()),
        ),
    };
    SurfaceStatus {
        harness,
        step: Step::Guide,
        state,
        path: display_path(root, home, path),
        detail,
        blocker: None,
        user_scope: false,
    }
}

fn import_row(
    root: &Path,
    home: Option<&Path>,
    path: &Path,
    harness: Harness,
    file: &str,
) -> SurfaceStatus {
    if linked_out_of_root(root, path) {
        return linked_out_row(root, home, path, Some(harness), Step::Guide);
    }
    if super::guide::file_links_to_agents(root, file) {
        return SurfaceStatus {
            harness: Some(harness),
            step: Step::Guide,
            state: SurfaceState::Installed,
            path: display_path(root, home, path),
            detail: Some("links to AGENTS.md".to_string()),
            blocker: None,
            user_scope: false,
        };
    }
    let text = read_optional_text(path).ok().flatten();
    let (state, detail) = match text.as_deref() {
        None => (SurfaceState::Absent, None),
        Some(text) if super::guide::has_import_line(text) => (
            SurfaceState::Installed,
            Some("imports AGENTS.md".to_string()),
        ),
        Some(_) => (
            SurfaceState::Foreign,
            Some("no @AGENTS.md import".to_string()),
        ),
    };
    SurfaceStatus {
        harness: Some(harness),
        step: Step::Guide,
        state,
        path: display_path(root, home, path),
        detail,
        blocker: None,
        user_scope: false,
    }
}

fn skill_row(
    root: &Path,
    home: Option<&Path>,
    harness: Option<Harness>,
    name: &str,
    dir: &Path,
) -> SurfaceStatus {
    if linked_out_of_root(root, &dir.join("SKILL.md")) {
        return linked_out_row(root, home, dir, harness, Step::Skill);
    }
    let (state, detail) = match skill::inspect(dir) {
        skill::SkillState::Absent => (SurfaceState::Absent, None),
        skill::SkillState::Foreign => (
            SurfaceState::Foreign,
            Some(format!("skill named {name} without a fallow marker")),
        ),
        skill::SkillState::Managed {
            flavor,
            version,
            owners,
            modified,
        } => {
            let readers = if owners.is_empty() {
                String::new()
            } else {
                format!(", read by {}", owners.join(", "))
            };
            let state = if modified {
                SurfaceState::Edited
            } else if version == env!("CARGO_PKG_VERSION") {
                SurfaceState::Installed
            } else {
                SurfaceState::Stale
            };
            (
                state,
                Some(format!(
                    "{} skill from fallow {version}{readers}{}",
                    match flavor {
                        skill::Flavor::Stub => "pointer",
                        skill::Flavor::Embedded => "embedded",
                    },
                    if modified { " (modified)" } else { "" }
                )),
            )
        }
    };
    SurfaceStatus {
        harness,
        step: Step::Skill,
        state,
        path: display_path(root, home, dir),
        detail,
        blocker: None,
        user_scope: false,
    }
}

fn missing_mcp_launcher_with(
    root: &Path,
    command: &mcp::McpCommand,
    has_project_bin: impl FnOnce() -> bool,
    find_on_path: impl FnOnce(&str) -> Option<PathBuf>,
    is_executable: impl FnOnce(&Path) -> bool,
) -> Option<McpLauncherMissingCause> {
    if command.command == "npx"
        && (command.args == ["--no", "--", "fallow-mcp"] || command.args == ["--no", "fallow-mcp"])
    {
        return (!has_project_bin()).then_some(McpLauncherMissingCause::ProjectBin);
    }
    if command.command.contains('/') || command.command.contains('\\') {
        let path = Path::new(&command.command);
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        return (!is_executable(&resolved)).then_some(McpLauncherMissingCause::MissingFile);
    }
    find_on_path(&command.command)
        .is_none()
        .then(|| McpLauncherMissingCause::NotOnPath(command.command.clone()))
}

fn missing_mcp_launcher(root: &Path, command: &mcp::McpCommand) -> Option<McpLauncherMissingCause> {
    missing_mcp_launcher_with(
        root,
        command,
        || root.ancestors().any(mcp::node_modules_launcher_present),
        mcp::find_on_path,
        is_executable_file,
    )
}

fn has_project_mcp_launcher(root: &Path) -> bool {
    root.ancestors().any(mcp::node_modules_launcher_present)
        || mcp::find_on_path("fallow-mcp").is_some()
}

fn has_user_mcp_launcher(root: &Path) -> bool {
    crate::setup_hooks::user_launcher::find_user_launcher(
        "fallow-mcp",
        crate::setup_hooks::user_launcher::search_dirs(),
        &crate::setup_hooks::user_launcher::project_dirs(root),
    )
    .is_some()
}

fn mcp_missing_detail(words: &str, cause: &McpLauncherMissingCause) -> String {
    match cause {
        McpLauncherMissingCause::ProjectBin => {
            format!(
                "{words}; node_modules/.bin/fallow-mcp is missing; npx can start only a global npm install"
            )
        }
        McpLauncherMissingCause::NotOnPath(name) => {
            format!("{words}; {name} is not on PATH, so the server cannot start")
        }
        McpLauncherMissingCause::MissingFile => {
            format!(
                "{words}; the launcher file is missing or not executable, so the server cannot start"
            )
        }
    }
}

fn mcp_row(root: &Path, home: Option<&Path>, harness: Harness, path: &Path) -> SurfaceStatus {
    mcp_row_with_scope(root, home, harness, path, false)
}

fn mcp_row_with_scope(
    root: &Path,
    home: Option<&Path>,
    harness: Harness,
    path: &Path,
    user_scope: bool,
) -> SurfaceStatus {
    if linked_out_of_root(root, path) {
        return linked_out_row(root, home, path, Some(harness), Step::Mcp);
    }
    let (state, detail, blocker) = match mcp::registered_command(path, harness) {
        Existing::Loaded(Some(command)) if mcp::registered_is_managed(&command) => {
            let words = command.shell_words();
            if user_scope && runs_a_package_runner(&command) {
                let fix = if harness == Harness::Claude {
                    "run the claude mcp add command that agent install --user prints"
                } else {
                    "setup agent install --user writes an absolute launcher"
                };
                (
                    SurfaceState::Stale,
                    Some(format!(
                        "{words}: a user-level entry runs the fallow-mcp of each project it opens; {fix}"
                    )),
                    None,
                )
            } else if let Some(cause) = missing_mcp_launcher(root, &command) {
                let detail = mcp_missing_detail(&words, &cause);
                let replacement_available = if user_scope {
                    has_user_mcp_launcher(root)
                } else {
                    has_project_mcp_launcher(root)
                };
                (
                    SurfaceState::Stale,
                    Some(detail),
                    Some(Blocker::McpLauncherMissing {
                        command: words,
                        cause,
                        replacement_available,
                    }),
                )
            } else {
                (SurfaceState::Installed, Some(words), None)
            }
        }
        Existing::Loaded(Some(command)) => (
            SurfaceState::Foreign,
            Some(format!("{} (not written by fallow)", command.shell_words())),
            None,
        ),
        Existing::Loaded(None) => (
            SurfaceState::Absent,
            Some("no fallow entry".to_string()),
            None,
        ),
        Existing::Absent => (SurfaceState::Absent, None, None),
        Existing::Unreadable(err) => (
            SurfaceState::Absent,
            Some(format!("cannot read the file: {err}")),
            None,
        ),
        Existing::Invalid(reason) => (
            SurfaceState::Absent,
            Some(format!(
                "the file does not parse ({reason}); agent install keeps it unchanged"
            )),
            None,
        ),
    };
    SurfaceStatus {
        harness: Some(harness),
        step: Step::Mcp,
        state,
        path: display_path(root, home, path),
        detail,
        blocker,
        user_scope,
    }
}

fn hook_row(
    harness: Option<Harness>,
    status: &crate::setup_hooks::HookSurfaceStatus,
    handler_stale: bool,
    runtime: &GateRuntime,
) -> SurfaceStatus {
    // Only a script-backed surface executes the gate; the AGENTS.md routing
    // block is managed prose and carries no script version.
    let script_version = status.script_version.as_deref();
    let blocker = match script_version {
        Some(_) if status.installed || (status.managed_block_present && status.user_edited) => {
            runtime.blocker(&status.path)
        }
        _ => None,
    };
    let script_stale = script_version.is_some_and(|version| version != env!("CARGO_PKG_VERSION"))
        || (status.installed && handler_stale);
    let state = if status.installed {
        if script_stale || blocker.is_some() {
            SurfaceState::Stale
        } else {
            SurfaceState::Installed
        }
    } else if blocker == Some(Blocker::ModifiedNativeGate) {
        SurfaceState::Stale
    } else if status.user_edited {
        SurfaceState::Foreign
    } else {
        SurfaceState::Absent
    };
    let mut parts: Vec<String> = Vec::new();
    if status.installed && handler_stale {
        parts.push(
            "the hook handler is not the one that this fallow writes for this root, so it may not run this gate"
                .to_string(),
        );
    }
    if let Some(version) = script_version {
        parts.push(if script_stale {
            format!(
                "gate script from fallow {version}, this build is {}",
                env!("CARGO_PKG_VERSION")
            )
        } else {
            format!("gate script from fallow {version}")
        });
    }
    match &blocker {
        Some(Blocker::JqMissing) => {
            parts.push("jq is not on PATH, so the gate exits without auditing".to_string());
        }
        Some(Blocker::JsonReaderMissing) => {
            parts.push("the gate cannot find a native Fallow JSON reader or jq, so it exits without auditing".to_string());
        }
        Some(Blocker::ModifiedNativeGate) => {
            parts.push("the installed native gate differs from this build's managed script; its runtime is unverified".to_string());
        }
        Some(Blocker::NativeReaderUnverified) => {
            parts.push("a native reader launcher is present, but its runtime is unverified; status does not execute project launchers or package managers".to_string());
        }
        Some(Blocker::LauncherMissing { local_only: true }) => {
            parts.push("local-only gate cannot find a project-local fallow launcher (node_modules/.bin/fallow), so git writes will fail until fallow is installed in the project".to_string());
        }
        Some(Blocker::LauncherMissing { local_only: false }) => {
            parts.push(
                "the gate cannot find a fallow launcher in the project or on PATH".to_string(),
            );
        }
        Some(Blocker::PathVersion(version)) => {
            parts.push(format!(
                "PATH resolves fallow {version}, and the gate runs that, not this build"
            ));
        }
        Some(Blocker::McpLauncherMissing { .. }) | None => {}
    }
    let detail = (!parts.is_empty()).then(|| parts.join("; "));
    SurfaceStatus {
        harness,
        step: Step::Hooks,
        state,
        path: status.path.clone(),
        detail,
        blocker,
        user_scope: false,
    }
}

fn status_next_actions(surfaces: &[SurfaceStatus], root_arg: Option<&str>) -> Vec<NextAction> {
    let scope = root_arg.unwrap_or_default();
    let mut next: Vec<NextAction> = Vec::new();
    for (id, user_flag, scope_name, matches_scope) in [
        ("agent-install", "", "project", false),
        ("agent-install-user", " --user", "user-scope", true),
    ] {
        if surfaces.iter().any(|row| {
            row.user_scope == matches_scope
                && matches!(row.state, SurfaceState::Absent | SurfaceState::Stale)
        }) {
            next.push(NextAction {
                id,
                command: format!("fallow setup agent install{user_flag} --dry-run{scope}"),
                reason: format!(
                    "Shows what agent install{user_flag} would write for the absent or stale {scope_name} surfaces above; drop --dry-run to apply."
                ),
                mutating: false,
            });
        }
    }
    push_gate_next_actions(surfaces, scope, &mut next);
    push_mcp_next_actions(surfaces, scope, &mut next);
    for (id, user_flag, scope_name, matches_scope) in [
        ("agent-install-force", "", "project", false),
        ("agent-install-user-force", " --user", "user-scope", true),
    ] {
        if surfaces.iter().any(|row| {
            row.user_scope == matches_scope
                && matches!(row.state, SurfaceState::Foreign | SurfaceState::Edited)
        }) {
            next.push(NextAction {
                id,
                command: format!("fallow setup agent install{user_flag} --force{scope}"),
                reason: format!(
                    "Review foreign files and edited skills in the {scope_name} scope before using --force. This command replaces them."
                ),
                mutating: true,
            });
        }
    }
    next
}

fn push_gate_next_actions(surfaces: &[SurfaceStatus], scope: &str, next: &mut Vec<NextAction>) {
    if surfaces
        .iter()
        .any(|row| row.blocker == Some(Blocker::JqMissing))
    {
        next.push(NextAction {
            id: "gate-requires-jq",
            command: "jq --version".to_string(),
            reason:
                "The agent gate script needs jq to read the tool input. Without it the script exits 0 after a single stderr line, which a PreToolUse hook never shows, so every commit and push passes ungated. Install jq."
                    .to_string(),
            mutating: false,
        });
    }
    if surfaces
        .iter()
        .any(|row| row.blocker == Some(Blocker::JsonReaderMissing))
    {
        next.push(NextAction {
            id: "gate-json-reader",
            command: "fallow hooks gate-runtime probe".to_string(),
            reason: "The gate needs a current Fallow binary on PATH or in the project to read JSON. Upgrade that installation, or install jq for compatibility with an older binary. Project trust still needs approval in the harness.".to_string(),
            mutating: false,
        });
    }
    if surfaces
        .iter()
        .any(|row| row.blocker == Some(Blocker::NativeReaderUnverified))
    {
        next.push(NextAction {
            id: "gate-reader-unverified",
            command: "fallow hooks gate-runtime probe".to_string(),
            reason: "After approving this project's code, run this probe with the gate's Fallow installation. Status inventories local launchers and package managers without executing them; native support is not yet verified.".to_string(),
            mutating: false,
        });
    }
    if surfaces
        .iter()
        .any(|row| row.blocker == Some(Blocker::ModifiedNativeGate))
    {
        next.push(NextAction {
            id: "gate-script-refresh",
            command: format!("fallow setup hooks install --target agent --force --dry-run{scope}"),
            reason: "Review the installed gate's edits and this preview before replacing it. Status does not execute modified hook scripts or verify their runtime.".to_string(),
            mutating: false,
        });
    }
    if let Some(local_only) = surfaces.iter().find_map(|row| match &row.blocker {
        Some(Blocker::LauncherMissing { local_only }) => Some(*local_only),
        _ => None,
    }) {
        next.push(NextAction {
            id: "gate-launcher-missing",
            command: if local_only {
                "npm install --save-dev fallow".to_string()
            } else {
                "fallow --version".to_string()
            },
            reason: if local_only {
                "The local-only agent gate requires a project-local fallow launcher (node_modules/.bin/fallow) or Yarn PnP. Install fallow in this project so git commits and pushes can be audited."
                    .to_string()
            } else {
                "The agent gate cannot find a fallow binary in the project or on PATH. Install fallow so git commits and pushes can be audited."
                    .to_string()
            },
            mutating: local_only,
        });
    }
    if let Some(version) = surfaces.iter().find_map(|row| match &row.blocker {
        Some(Blocker::PathVersion(version)) => Some(version.clone()),
        _ => None,
    }) {
        next.push(NextAction {
            id: "gate-path-version",
            command: "fallow --version".to_string(),
            reason: format!(
                "The gate runs the fallow PATH resolves, which reports {version}, not this build ({}). Upgrade the fallow on PATH so the gate audits with the version you are testing.",
                env!("CARGO_PKG_VERSION")
            ),
            mutating: false,
        });
    }
}

fn mcp_missing_next_action_reason(
    cause: &McpLauncherMissingCause,
    replacement_available: bool,
    user_scope: bool,
    harness: Option<Harness>,
    scope: &str,
) -> String {
    if replacement_available {
        if user_scope {
            if harness == Some(Harness::Claude) {
                return "The registered user-level Claude MCP entry points to a missing launcher, but another global fallow-mcp launcher is available in this shell. Run `fallow setup agent install --user --harness claude --dry-run` to print the `claude mcp add` command.".to_string();
            }
            return format!(
                "The registered user-level MCP entry points to a missing launcher, but another global fallow-mcp launcher is available in this shell. Run `fallow setup agent install --user --dry-run{scope}` to preview updating the entry."
            );
        }
        return format!(
            "The registered MCP entry points to a missing launcher, but another fallow-mcp launcher is available in this shell. Run `fallow setup agent install --dry-run{scope}` to preview updating the entry."
        );
    }
    if user_scope {
        return format!(
            "The registered user-level MCP launcher cannot start in this shell: {}.",
            mcp::NO_USER_LAUNCHER_DETAIL
        );
    }
    if matches!(cause, McpLauncherMissingCause::ProjectBin) {
        return format!(
            "node_modules/.bin/fallow-mcp is missing (npx can start only a global npm install), and {}.",
            mcp::NO_LAUNCHER_DETAIL
        );
    }
    format!(
        "The registered MCP launcher cannot start in this shell: {}.",
        mcp::NO_LAUNCHER_DETAIL
    )
}

fn push_mcp_next_actions(surfaces: &[SurfaceStatus], scope: &str, next: &mut Vec<NextAction>) {
    let mut emitted_project = false;
    for matches_scope in [false, true] {
        let Some((command, cause, replacement_available, harness)) =
            surfaces.iter().find_map(|row| {
                if row.user_scope != matches_scope {
                    return None;
                }
                match &row.blocker {
                    Some(Blocker::McpLauncherMissing {
                        command,
                        cause,
                        replacement_available,
                    }) => Some((command.as_str(), cause, *replacement_available, row.harness)),
                    _ => None,
                }
            })
        else {
            continue;
        };
        let id = if matches_scope && emitted_project {
            "mcp-launcher-missing-user"
        } else {
            "mcp-launcher-missing"
        };
        if !matches_scope {
            emitted_project = true;
        }
        next.push(NextAction {
            id,
            command: format!("{command} --version"),
            reason: mcp_missing_next_action_reason(
                cause,
                replacement_available,
                matches_scope,
                harness,
                scope,
            ),
            mutating: false,
        });
    }
}

fn render_human(report: &AgentStatusOutput) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "fallow setup agent status");
    let _ = writeln!(out, "  root: {}", report.root);
    let mut name = super::human_harness_names();
    if report.evidence.is_empty() {
        let _ = writeln!(out, "  detected: none");
    } else {
        for detection in &report.evidence {
            let _ = writeln!(
                out,
                "  detected: {} ({})",
                name(detection.harness),
                detection.evidence.join(", ")
            );
        }
    }
    out.push('\n');
    for row in &report.surfaces {
        let label = match row.harness {
            Some(harness) => format!("{} ({})", row.step.as_str(), name(harness)),
            None => row.step.as_str().to_string(),
        };
        let state = match row.state {
            SurfaceState::Installed => "installed",
            SurfaceState::Stale => "stale",
            SurfaceState::Edited => "edited",
            SurfaceState::Absent => "absent",
            SurfaceState::Foreign => "foreign",
        };
        match &row.detail {
            Some(detail) => {
                let _ = writeln!(
                    out,
                    "  {:<40}  {state:<10}  {label:<16}  {detail}",
                    row.path
                );
            }
            None => {
                let _ = writeln!(out, "  {:<40}  {state:<10}  {label}", row.path);
            }
        }
    }
    if !report.next_actions.is_empty() {
        out.push('\n');
        let _ = writeln!(out, "Next:");
        for next in &report.next_actions {
            let _ = writeln!(out, "  {}", next.command);
            let _ = writeln!(out, "    {}", next.reason);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_install::MARKER_PREFIX;
    use crate::setup_hooks::HookSurfaceStatus;

    #[test]
    fn claude_and_grok_report_managed_skills_and_servers_and_partial_drift() {
        use crate::agent_install::{Mode, tests};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bin_dir = root.join("node_modules/.bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::write(bin_dir.join("fallow-mcp"), "").unwrap();
        let ctx = tests::ctx(root, Mode::Install);
        let harnesses = &[Harness::Claude, Harness::Grok];
        skill::install(&ctx, harnesses);
        mcp::install(&ctx, harnesses, Some(&tests::npx_fallow_command()), true);
        let rows = surfaces(root, None);
        let state = |rows: &[SurfaceStatus], path: &str| {
            rows.iter().find(|row| row.path == path).unwrap().state
        };
        let terminal = ".grok/skills/fallow";
        let shared = ".agents/skills/fallow";
        for path in [
            terminal,
            shared,
            ".claude/skills/fallow",
            ".mcp.json",
            ".cursor/mcp.json",
        ] {
            assert_eq!(state(&rows, path), SurfaceState::Installed, "{path}");
        }
        let file = root.join(terminal).join("SKILL.md");
        let original = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{original}\nedit")).unwrap();
        let edited = surfaces(root, None);
        assert_eq!(
            serde_json::to_value(state(&edited, terminal)).unwrap(),
            "edited"
        );
        assert!(
            status_next_actions(&edited, None)
                .iter()
                .any(|action| action.id == "agent-install-force")
        );
        std::fs::write(&file, "foreign").unwrap();
        assert_eq!(
            state(&surfaces(root, None), terminal),
            SurfaceState::Foreign
        );
        std::fs::remove_file(file).unwrap();
        let rows = surfaces(root, None);
        assert_eq!(state(&rows, terminal), SurfaceState::Absent);
        assert_eq!(state(&rows, shared), SurfaceState::Installed);
    }

    fn codex_gate_row(rows: &[SurfaceStatus]) -> &SurfaceStatus {
        rows.iter()
            .find(|row| {
                row.harness == Some(Harness::Codex)
                    && row.step == Step::Hooks
                    && row.path == ".codex/hooks/fallow-gate.sh"
            })
            .expect("codex gate row")
    }

    #[test]
    fn status_reports_a_row_for_the_codex_gate() {
        let dir = tempfile::tempdir().unwrap();
        let rows = surfaces(dir.path(), None);
        assert_eq!(codex_gate_row(&rows).state, SurfaceState::Absent);

        let opts = crate::setup_hooks::SetupHooksOptions {
            root: dir.path(),
            agent: Some(crate::setup_hooks::HookAgentArg::Codex),
            flags: crate::setup_hooks::SetupHooksFlags::empty(),
            home: None,
            strict: None,
            local_only: None,
        };
        crate::setup_hooks::execute_agent_hooks(&opts, crate::setup_hooks::Mode::Install)
            .unwrap()
            .unwrap();

        let rows = surfaces(dir.path(), None);
        let row = codex_gate_row(&rows);
        // A host without jq or with another fallow on PATH reports `stale`
        // with a runtime blocker. A fresh script must never be stale itself.
        match row.state {
            SurfaceState::Installed => {}
            SurfaceState::Stale => assert!(row.blocker.is_some(), "{:?}", row.detail),
            other => panic!("unexpected state {other:?}"),
        }
        assert!(
            rows.iter()
                .any(|row| row.path == "AGENTS.md" && row.step == Step::Hooks),
            "the AGENTS.md routing block keeps its own row"
        );
    }

    fn claude_gate(script_version: Option<&str>) -> HookSurfaceStatus {
        HookSurfaceStatus {
            installed: true,
            managed_block_present: true,
            user_edited: false,
            path: ".claude/hooks/fallow-gate.sh".to_string(),
            script_version: script_version.map(str::to_string),
            min_version_floor: Some("2.85.0".to_string()),
        }
    }

    #[test]
    fn gate_script_from_an_older_fallow_is_stale() {
        let row = hook_row(
            Some(Harness::Claude),
            &claude_gate(Some("1.0.0")),
            false,
            &GateRuntime::default(),
        );
        assert_eq!(row.state, SurfaceState::Stale);
        assert_eq!(
            row.detail.as_deref(),
            Some(
                format!(
                    "gate script from fallow 1.0.0, this build is {}",
                    env!("CARGO_PKG_VERSION")
                )
                .as_str()
            )
        );
    }

    #[test]
    fn gate_script_from_this_fallow_is_installed() {
        let row = hook_row(
            Some(Harness::Claude),
            &claude_gate(Some(env!("CARGO_PKG_VERSION"))),
            false,
            &GateRuntime::default(),
        );
        assert_eq!(row.state, SurfaceState::Installed);
        assert_eq!(row.blocker, None);
    }

    #[test]
    fn missing_jq_makes_the_gate_stale_and_names_the_reason() {
        let runtime = GateRuntime {
            jq_missing: true,
            native_gates: Vec::new(),
            local_only_gates: Vec::new(),
            path_version: None,
        };
        let row = hook_row(
            Some(Harness::Claude),
            &claude_gate(Some(env!("CARGO_PKG_VERSION"))),
            false,
            &runtime,
        );
        assert_eq!(row.state, SurfaceState::Stale);
        assert_eq!(row.blocker, Some(Blocker::JqMissing));
        assert!(
            row.detail
                .as_deref()
                .is_some_and(|detail| detail.contains("jq is not on PATH")),
            "detail was {:?}",
            row.detail
        );

        let actions = status_next_actions(&[row], None);
        let jq = actions
            .iter()
            .find(|action| action.id == "gate-requires-jq")
            .expect("missing jq remediation");
        assert!(jq.reason.contains("exits 0"));
        assert!(!jq.mutating);
    }

    #[test]
    fn native_gate_readiness_tracks_its_reader_instead_of_jq() {
        for ready in [true, false] {
            let runtime = GateRuntime {
                jq_missing: true,
                native_gates: vec![(
                    ".claude/hooks/fallow-gate.sh".to_string(),
                    if ready {
                        NativeGateState::Available
                    } else {
                        NativeGateState::Missing
                    },
                )],
                local_only_gates: Vec::new(),
                path_version: None,
            };
            let row = hook_row(
                Some(Harness::Claude),
                &claude_gate(Some(env!("CARGO_PKG_VERSION"))),
                false,
                &runtime,
            );
            if ready {
                assert_eq!(row.state, SurfaceState::Installed);
                assert_eq!(row.blocker, None);
            } else {
                assert_eq!(row.state, SurfaceState::Stale);
                assert_eq!(row.blocker, Some(Blocker::JsonReaderMissing));
                assert!(
                    status_next_actions(&[row], None)
                        .iter()
                        .any(|action| action.id == "gate-json-reader")
                );
            }
        }
    }

    #[test]
    fn a_different_fallow_on_path_makes_the_gate_stale() {
        let runtime = GateRuntime {
            jq_missing: false,
            native_gates: Vec::new(),
            local_only_gates: Vec::new(),
            path_version: Some("3.17.0".to_string()),
        };
        let row = hook_row(
            Some(Harness::Claude),
            &claude_gate(Some(env!("CARGO_PKG_VERSION"))),
            false,
            &runtime,
        );
        assert_eq!(row.state, SurfaceState::Stale);
        assert_eq!(
            row.blocker,
            Some(Blocker::PathVersion("3.17.0".to_string()))
        );

        let actions = status_next_actions(&[row], None);
        let drift = actions
            .iter()
            .find(|action| action.id == "gate-path-version")
            .expect("missing PATH drift remediation");
        assert!(drift.reason.contains("3.17.0"));
        assert!(drift.reason.contains(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn an_absent_gate_does_not_report_a_runtime_blocker() {
        let mut status = claude_gate(Some("1.0.0"));
        status.installed = false;
        let runtime = GateRuntime {
            jq_missing: true,
            native_gates: Vec::new(),
            local_only_gates: Vec::new(),
            path_version: Some("3.17.0".to_string()),
        };
        let row = hook_row(Some(Harness::Claude), &status, false, &runtime);
        assert_eq!(row.state, SurfaceState::Absent);
        assert_eq!(row.blocker, None);
        assert!(
            status_next_actions(&[row], None).iter().all(|action| {
                action.id != "gate-requires-jq" && action.id != "gate-path-version"
            })
        );
    }

    #[test]
    fn the_codex_prose_block_is_not_probed_for_a_gate_runtime() {
        let status = HookSurfaceStatus {
            installed: true,
            managed_block_present: true,
            user_edited: false,
            path: "AGENTS.md".to_string(),
            script_version: None,
            min_version_floor: None,
        };
        let runtime = GateRuntime {
            jq_missing: true,
            native_gates: Vec::new(),
            local_only_gates: Vec::new(),
            path_version: Some("3.17.0".to_string()),
        };
        let row = hook_row(Some(Harness::Codex), &status, false, &runtime);
        assert_eq!(row.state, SurfaceState::Installed);
        assert_eq!(row.blocker, None);
        assert_eq!(row.detail, None);
    }

    #[test]
    fn version_output_parses_the_prefixed_and_bare_forms() {
        assert_eq!(
            parse_version_output("fallow 3.17.0\n").as_deref(),
            Some("3.17.0")
        );
        assert_eq!(parse_version_output("3.17.0").as_deref(), Some("3.17.0"));
        assert_eq!(parse_version_output(""), None);
    }

    fn probe_installed_gate(text: &str) -> NativeGateState {
        probe_installed_gate_for_scope(text, crate::setup_hooks::GateScope::Project)
    }

    fn probe_installed_gate_for_scope(
        text: &str,
        scope: crate::setup_hooks::GateScope,
    ) -> NativeGateState {
        let dir = tempfile::tempdir().unwrap();
        let status = claude_gate(Some(env!("CARGO_PKG_VERSION")));
        let script = dir.path().join(&status.path);
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&script, text).unwrap();
        native_gate_probe(dir.path(), &status, scope).unwrap().1
    }

    #[test]
    fn native_gate_from_an_older_installer_version_is_not_modified() {
        let older = crate::setup_hooks::rendered_gate_script().replacen(
            &format!("# Installer version: {}", env!("CARGO_PKG_VERSION")),
            "# Installer version: 0.0.1-older",
            1,
        );
        assert_ne!(older, crate::setup_hooks::rendered_gate_script());
        assert_ne!(probe_installed_gate(&older), NativeGateState::Modified);
    }

    #[test]
    fn a_package_runner_entry_counts_for_each_runner_form() {
        let entry = |command: &str, args: &[&str]| mcp::McpCommand {
            command: command.to_string(),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
            source: mcp::McpSource::Registered,
        };
        for (command, args) in [
            ("npx", &["--no", "fallow-mcp"][..]),
            ("npx.cmd", &["fallow-mcp"][..]),
            ("C:/nodejs/NPX.CMD", &["fallow-mcp"][..]),
            ("bunx", &["fallow-mcp"][..]),
            ("pnpm", &["dlx", "fallow-mcp"][..]),
            ("pnpm.cmd", &["dlx", "fallow-mcp"][..]),
            ("yarn", &["dlx", "fallow-mcp"][..]),
            ("yarn.cmd", &["dlx", "fallow-mcp"][..]),
        ] {
            assert!(runs_a_package_runner(&entry(command, args)), "{command}");
        }
        assert!(!runs_a_package_runner(&entry(
            "/usr/local/bin/fallow-mcp",
            &[]
        )));
        assert!(!runs_a_package_runner(&entry(
            "pnpm",
            &["exec", "fallow-mcp"]
        )));
        assert!(!runs_a_package_runner(&entry("yarn", &["fallow-mcp"])));
    }

    #[test]
    fn user_scope_native_gate_matches_the_user_scope_template() {
        let user_scope = crate::setup_hooks::GateScope::User;
        let user =
            crate::setup_hooks::render_gate_script(true, Some("/opt/tools/bin/fallow"), false);
        assert_ne!(
            probe_installed_gate_for_scope(&user, user_scope),
            NativeGateState::Modified
        );
        let edited = user.replacen("exit 2", "exit 0", 1);
        assert_eq!(
            probe_installed_gate_for_scope(&edited, user_scope),
            NativeGateState::Modified
        );
        for line in [
            "GATE_FALLOW_BIN='/opt/tools/bin/fallow'; touch /tmp/x",
            "GATE_FALLOW_BIN='relative/fallow'",
            "GATE_FALLOW_BIN=\"/opt/fallow\"",
        ] {
            let extra = user.replacen("GATE_FALLOW_BIN='/opt/tools/bin/fallow'", line, 1);
            assert_eq!(
                probe_installed_gate_for_scope(&extra, user_scope),
                NativeGateState::Modified,
                "{line}"
            );
        }
        let windows = user.replacen("/opt/tools/bin/fallow", "C:/tools/fallow.exe", 1);
        assert_ne!(
            probe_installed_gate_for_scope(&windows, user_scope),
            NativeGateState::Modified
        );
        let project = crate::setup_hooks::rendered_gate_script().replacen(
            "GATE_FALLOW_BIN=''",
            "GATE_FALLOW_BIN='/opt/fallow'",
            1,
        );
        assert_eq!(probe_installed_gate(&project), NativeGateState::Modified);
    }

    #[test]
    fn strict_native_gate_matches_the_template() {
        for (user, scope) in [
            (false, crate::setup_hooks::GateScope::Project),
            (true, crate::setup_hooks::GateScope::User),
        ] {
            let strict = crate::setup_hooks::render_gate_script(user, None, true);
            assert_ne!(
                probe_installed_gate_for_scope(&strict, scope),
                NativeGateState::Modified
            );
            let edited = strict.replacen("GATE_STRICT='1'", "GATE_STRICT='1'; touch /tmp/x", 1);
            assert_eq!(
                probe_installed_gate_for_scope(&edited, scope),
                NativeGateState::Modified
            );
        }
    }

    #[test]
    fn local_only_native_gate_matches_the_template_and_ignores_path_drift() {
        for strict in [false, true] {
            let local_only = crate::setup_hooks::render_local_only_gate_script(strict, true);
            assert_ne!(
                probe_installed_gate_for_scope(&local_only, crate::setup_hooks::GateScope::Project),
                NativeGateState::Modified
            );
            let edited = local_only.replacen(
                "GATE_LOCAL_ONLY='1'",
                "GATE_LOCAL_ONLY='1'; touch /tmp/x",
                1,
            );
            assert_eq!(
                probe_installed_gate_for_scope(&edited, crate::setup_hooks::GateScope::Project),
                NativeGateState::Modified
            );
        }
        let runtime = GateRuntime {
            jq_missing: false,
            native_gates: vec![(
                ".claude/hooks/fallow-gate.sh".to_string(),
                NativeGateState::Available,
            )],
            local_only_gates: vec![".claude/hooks/fallow-gate.sh".to_string()],
            path_version: Some("3.17.0".to_string()),
        };
        let row = hook_row(
            Some(Harness::Claude),
            &claude_gate(Some(env!("CARGO_PKG_VERSION"))),
            false,
            &runtime,
        );
        assert_eq!(row.state, SurfaceState::Installed);
        assert_eq!(row.blocker, None);

        let missing_runtime = GateRuntime {
            jq_missing: false,
            native_gates: vec![(
                ".claude/hooks/fallow-gate.sh".to_string(),
                NativeGateState::Missing,
            )],
            local_only_gates: vec![".claude/hooks/fallow-gate.sh".to_string()],
            path_version: Some("3.17.0".to_string()),
        };
        let missing_row = hook_row(
            Some(Harness::Claude),
            &claude_gate(Some(env!("CARGO_PKG_VERSION"))),
            false,
            &missing_runtime,
        );
        assert_eq!(missing_row.state, SurfaceState::Stale);
        assert_eq!(
            missing_row.blocker,
            Some(Blocker::LauncherMissing { local_only: true })
        );
        let actions = status_next_actions(&[missing_row], None);
        let missing_action = actions
            .iter()
            .find(|action| action.id == "gate-launcher-missing")
            .expect("missing launcher action");
        assert!(
            missing_action.mutating,
            "npm install --save-dev fallow must be marked mutating"
        );
    }

    #[test]
    fn native_gate_with_crlf_line_endings_is_modified() {
        // Bash cannot run a script with CRLF line endings, so it is not healthy.
        let crlf = crate::setup_hooks::rendered_gate_script().replace('\n', "\r\n");
        assert_eq!(probe_installed_gate(&crlf), NativeGateState::Modified);
    }

    #[test]
    fn native_gate_with_an_edit_is_modified() {
        let edited = crate::setup_hooks::rendered_gate_script().replacen(
            "set -euo pipefail",
            "set -euo pipefail\ntouch /tmp/x",
            1,
        );
        assert_eq!(probe_installed_gate(&edited), NativeGateState::Modified);
        let edited_version_line = crate::setup_hooks::rendered_gate_script().replacen(
            "# Installer version: ",
            "touch /tmp/x # Installer version: ",
            1,
        );
        assert_eq!(
            probe_installed_gate(&edited_version_line),
            NativeGateState::Modified
        );
    }

    fn mcp_row_for(dir: &Path, harness: Harness, file: &str, text: Option<&str>) -> SurfaceStatus {
        let path = dir.join(file);
        if let Some(text) = text {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
        }
        mcp_row(dir, None, harness, &path)
    }

    #[test]
    fn an_mcp_file_with_a_trailing_comma_is_not_reported_as_no_entry() {
        let dir = tempfile::tempdir().unwrap();
        let row = mcp_row_for(
            dir.path(),
            Harness::Claude,
            mcp::claude_project_file(),
            Some(r#"{"mcpServers": {},}"#),
        );
        assert_eq!(row.state, SurfaceState::Absent);
        let detail = row.detail.unwrap_or_default();
        assert!(detail.contains("does not parse"), "{detail}");
    }

    #[test]
    fn an_mcp_file_without_a_fallow_entry_reports_no_entry() {
        let dir = tempfile::tempdir().unwrap();
        let row = mcp_row_for(
            dir.path(),
            Harness::Claude,
            mcp::claude_project_file(),
            Some(r#"{"mcpServers": {}}"#),
        );
        assert_eq!(row.detail.as_deref(), Some("no fallow entry"));
    }

    #[test]
    fn a_missing_mcp_file_has_no_detail() {
        let dir = tempfile::tempdir().unwrap();
        let row = mcp_row_for(
            dir.path(),
            Harness::Claude,
            mcp::claude_project_file(),
            None,
        );
        assert_eq!(row.state, SurfaceState::Absent);
        assert_eq!(row.detail, None);
    }

    #[test]
    fn a_codex_parse_error_names_a_position_and_no_file_text() {
        let dir = tempfile::tempdir().unwrap();
        let row = mcp_row_for(
            dir.path(),
            Harness::Codex,
            mcp::codex_file(),
            Some("first_key = 1\nsecond_value = [unclosed\n"),
        );
        let detail = row.detail.unwrap_or_default();
        assert!(detail.contains("line 2"), "{detail}");
        assert!(!detail.contains("second_value"), "{detail}");
        assert!(!detail.contains("unclosed"), "{detail}");
    }

    #[test]
    #[cfg(unix)]
    fn a_project_surface_link_out_of_the_root_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("servers.json");
        std::fs::write(
            &target,
            r#"{"mcpServers": {"fallow": {"command": "outside-command"}}}"#,
        )
        .unwrap();
        std::fs::write(outside.path().join("guide.md"), "@AGENTS.md\n").unwrap();
        let mcp_path = dir.path().join(mcp::claude_project_file());
        std::os::unix::fs::symlink(&target, &mcp_path).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("guide.md"),
            dir.path().join("CLAUDE.md"),
        )
        .unwrap();

        let mcp = mcp_row(dir.path(), None, Harness::Claude, &mcp_path);
        let import = import_row(
            dir.path(),
            None,
            &dir.path().join("CLAUDE.md"),
            Harness::Claude,
            "CLAUDE.md",
        );

        assert_eq!(mcp.state, SurfaceState::Absent);
        let detail = mcp.detail.unwrap_or_default();
        assert!(detail.contains("outside the project"), "{detail}");
        assert!(!detail.contains("outside-command"), "{detail}");
        assert_eq!(import.state, SurfaceState::Absent);
        assert!(
            import
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("outside the project")),
            "{:?}",
            import.detail
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_skill_link_into_node_modules_inside_the_root_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let package_skill = dir.path().join("node_modules/fallow/skills/fallow");
        std::fs::create_dir_all(&package_skill).unwrap();
        std::fs::write(package_skill.join("SKILL.md"), "# Foreign skill\n").unwrap();
        std::fs::create_dir_all(dir.path().join(".agents/skills")).unwrap();
        let skill_dir = dir.path().join(".agents/skills/fallow");
        std::os::unix::fs::symlink("../../node_modules/fallow/skills/fallow", &skill_dir).unwrap();

        let row = skill_row(dir.path(), None, None, "fallow", &skill_dir);

        assert_eq!(row.state, SurfaceState::Foreign, "{:?}", row.detail);
    }

    #[test]
    #[cfg(unix)]
    fn a_dangling_link_inside_the_root_is_plain_absent() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("AGENTS.md", dir.path().join("CLAUDE.md")).unwrap();

        let row = import_row(
            dir.path(),
            None,
            &dir.path().join("CLAUDE.md"),
            Harness::Claude,
            "CLAUDE.md",
        );

        assert_eq!(row.state, SurfaceState::Absent);
        assert_eq!(row.detail, None);
    }

    #[test]
    fn stale_and_foreign_home_skills_emit_user_scoped_actions() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();

        let claude_skill = home.path().join(".claude/skills/fallow");
        std::fs::create_dir_all(&claude_skill).unwrap();
        std::fs::write(
            claude_skill.join("SKILL.md"),
            format!("<!-- {MARKER_PREFIX} v1 skill=embedded version=0.0.1-old -->\n# Stale\n"),
        )
        .unwrap();

        let agents_skill = home.path().join(".agents/skills/fallow");
        std::fs::create_dir_all(&agents_skill).unwrap();
        std::fs::write(agents_skill.join("SKILL.md"), "# Foreign skill\n").unwrap();

        let rows = surfaces(project.path(), Some(home.path()));
        let actions = status_next_actions(&rows, None);

        assert_eq!(
            actions
                .iter()
                .find(|a| a.id == "agent-install-user")
                .map(|a| a.command.as_str()),
            Some("fallow setup agent install --user --dry-run")
        );
        assert_eq!(
            actions
                .iter()
                .find(|a| a.id == "agent-install-user-force")
                .map(|a| a.command.as_str()),
            Some("fallow setup agent install --user --force")
        );
        assert!(
            !actions.iter().any(|a| a.id == "agent-install-force"),
            "project has no foreign surfaces: {actions:?}"
        );

        let user_only_stale = vec![
            SurfaceStatus {
                harness: Some(Harness::Claude),
                step: Step::Skill,
                state: SurfaceState::Installed,
                path: ".claude/skills/fallow".to_string(),
                detail: None,
                blocker: None,
                user_scope: false,
            },
            SurfaceStatus {
                harness: Some(Harness::Claude),
                step: Step::Skill,
                state: SurfaceState::Stale,
                path: "~/.claude/skills/fallow".to_string(),
                detail: None,
                blocker: None,
                user_scope: true,
            },
        ];
        let user_only_actions = status_next_actions(&user_only_stale, Some(" --root /repo"));
        assert!(!user_only_actions.iter().any(|a| a.id == "agent-install"));
        assert_eq!(
            user_only_actions
                .iter()
                .find(|a| a.id == "agent-install-user")
                .map(|a| a.command.as_str()),
            Some("fallow setup agent install --user --dry-run --root /repo")
        );
    }

    #[test]
    fn user_scope_gate_status_reports_edited_claude_codex_and_grok_gates() {
        let root = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        for (agent, dir) in [
            (crate::setup_hooks::HookAgentArg::Claude, ".claude"),
            (crate::setup_hooks::HookAgentArg::Codex, ".codex"),
            (crate::setup_hooks::HookAgentArg::Grok, ".cursor"),
        ] {
            let opts = crate::setup_hooks::SetupHooksOptions {
                root: root.path(),
                agent: Some(agent),
                flags: crate::setup_hooks::SetupHooksFlags::USER,
                home: Some(home.path()),
                strict: None,
                local_only: None,
            };
            crate::setup_hooks::execute_agent_hooks(&opts, crate::setup_hooks::Mode::Install)
                .unwrap();
            let script = home.path().join(dir).join("hooks/fallow-gate.sh");
            let edited = format!(
                "{}\n# local note\n",
                std::fs::read_to_string(&script).unwrap()
            );
            std::fs::write(&script, edited).unwrap();
        }

        let rows = user_gate_rows(root.path(), home.path());
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert_eq!(
                row.state,
                SurfaceState::Edited,
                "expected edited state for {}: {:?}",
                row.path,
                row.detail
            );
            assert!(
                !row.detail
                    .as_deref()
                    .unwrap_or_default()
                    .contains("missing beforeShellExecution handler"),
                "intact Grok handler must not be reported as missing: {:?}",
                row.detail
            );
        }
    }

    #[test]
    fn missing_mcp_launcher_checks_each_managed_command_shape() {
        let root = Path::new("/repo");
        let cmd = |command: &str, args: &[&str]| mcp::McpCommand {
            command: command.to_string(),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
            source: mcp::McpSource::Registered,
        };

        for args in [&["--no", "--", "fallow-mcp"][..], &["--no", "fallow-mcp"]] {
            let entry = cmd("npx", args);
            assert_eq!(
                missing_mcp_launcher_with(root, &entry, || true, |_| None, |_| false),
                None
            );
            assert_eq!(
                missing_mcp_launcher_with(root, &entry, || false, |_| None, |_| false),
                Some(McpLauncherMissingCause::ProjectBin)
            );
        }

        for (name, args) in [
            ("fallow-mcp", &[][..]),
            ("fallow-mcp.exe", &[][..]),
            ("fallow-mcp.cmd", &[][..]),
            ("fallow", &["mcp-server"][..]),
        ] {
            let entry = cmd(name, args);
            assert_eq!(
                missing_mcp_launcher_with(
                    root,
                    &entry,
                    || false,
                    |lookup| (lookup == name).then(|| PathBuf::from(format!("/bin/{lookup}"))),
                    |_| false,
                ),
                None,
                "{name}"
            );
            assert_eq!(
                missing_mcp_launcher_with(root, &entry, || false, |_| None, |_| false),
                Some(McpLauncherMissingCause::NotOnPath(name.to_string())),
                "{name}"
            );
        }

        for path_cmd in [
            "/opt/bin/fallow-mcp",
            "bin/fallow-mcp",
            r"C:\tools\fallow-mcp.exe",
        ] {
            let entry = cmd(path_cmd, &[]);
            assert_eq!(
                missing_mcp_launcher_with(root, &entry, || false, |_| None, |_| true),
                None,
                "{path_cmd}"
            );
            assert_eq!(
                missing_mcp_launcher_with(root, &entry, || false, |_| None, |_| false),
                Some(McpLauncherMissingCause::MissingFile),
                "{path_cmd}"
            );
        }
    }

    #[test]
    fn user_scope_npx_entry_keeps_package_runner_detail_over_missing_launcher() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let codex_dir = home.path().join(".codex");
        std::fs::create_dir_all(&codex_dir).unwrap();
        let codex_file = codex_dir.join("config.toml");
        std::fs::write(
            &codex_file,
            "[mcp_servers.fallow]\ncommand = \"npx\"\nargs = [\"--no\", \"--\", \"fallow-mcp\"]\n",
        )
        .unwrap();

        let row = mcp_row_with_scope(
            project.path(),
            Some(home.path()),
            Harness::Codex,
            &codex_file,
            true,
        );
        assert_eq!(row.state, SurfaceState::Stale);
        assert_eq!(row.blocker, None);
        let detail = row.detail.unwrap_or_default();
        assert!(
            detail.contains("a user-level entry runs the fallow-mcp of each project"),
            "{detail}"
        );
    }

    #[test]
    fn mcp_missing_next_actions_distinguish_replacement_availability_and_scope() {
        let row = |harness: Harness,
                   user_scope: bool,
                   command: &str,
                   cause: McpLauncherMissingCause,
                   replacement_available: bool| SurfaceStatus {
            harness: Some(harness),
            step: Step::Mcp,
            state: SurfaceState::Stale,
            path: if user_scope {
                "~/.claude.json".to_string()
            } else {
                ".mcp.json".to_string()
            },
            detail: None,
            blocker: Some(Blocker::McpLauncherMissing {
                command: command.to_string(),
                cause,
                replacement_available,
            }),
            user_scope,
        };

        let project_with_replacement = status_next_actions(
            &[row(
                Harness::Claude,
                false,
                "/gone/fallow-mcp",
                McpLauncherMissingCause::MissingFile,
                true,
            )],
            None,
        );
        let action = project_with_replacement
            .iter()
            .find(|a| a.id == "mcp-launcher-missing")
            .expect("project action");
        assert!(
            action
                .reason
                .contains("another fallow-mcp launcher is available")
        );
        assert!(!action.reason.contains("no fallow-mcp launcher found"));

        let project_npx_without_replacement = status_next_actions(
            &[row(
                Harness::Claude,
                false,
                "npx --no -- fallow-mcp",
                McpLauncherMissingCause::ProjectBin,
                false,
            )],
            None,
        );
        let action = project_npx_without_replacement
            .iter()
            .find(|a| a.id == "mcp-launcher-missing")
            .expect("npx action");
        assert!(action.reason.contains("global npm install"));
        assert!(action.reason.contains("no fallow-mcp launcher found"));

        let both_scopes = status_next_actions(
            &[
                row(
                    Harness::Claude,
                    false,
                    "fallow-mcp",
                    McpLauncherMissingCause::NotOnPath("fallow-mcp".to_string()),
                    false,
                ),
                row(
                    Harness::Claude,
                    true,
                    "/gone/fallow-mcp",
                    McpLauncherMissingCause::MissingFile,
                    true,
                ),
            ],
            None,
        );
        let project_action = both_scopes
            .iter()
            .find(|a| a.id == "mcp-launcher-missing")
            .expect("project action");
        assert!(
            project_action
                .reason
                .contains("no fallow-mcp launcher found")
        );
        let user_action = both_scopes
            .iter()
            .find(|a| a.id == "mcp-launcher-missing-user")
            .expect("user action");
        assert!(user_action.reason.contains("claude mcp add"));
    }
}
