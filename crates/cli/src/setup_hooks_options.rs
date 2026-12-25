use std::path::{Path, PathBuf};

/// Agent target for generated hook artifacts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum HookAgentArg {
    /// Claude Code: project-level `.claude/settings.json` + hook script.
    Claude,
    /// Codex: `.codex/hooks.json` PreToolUse gate + hook script, plus a
    /// routing block in `AGENTS.md`.
    Codex,
    /// Grok Build (formerly Cursor) uses beforeShellExecution in `.cursor/hooks.json`.
    Grok,
}

fallow_types::flag_set! {
    /// Flags for [`SetupHooksOptions`].
    pub struct SetupHooksFlags {
        DRY_RUN,
        FORCE,
        USER,
        GITIGNORE_CLAUDE,
        UNINSTALL,
    }
}

/// CLI options for `fallow setup hooks install --target agent`.
#[derive(Clone)]
pub struct SetupHooksOptions<'a> {
    pub root: &'a Path,
    pub agent: Option<HookAgentArg>,
    /// Flags for this request.
    pub(crate) flags: SetupHooksFlags,
    /// Home directory for `--user` targets; `None` reads `$HOME`.
    pub home: Option<&'a Path>,
    /// Strict mode of the gate script: `Some(true)` for `--strict`,
    /// `Some(false)` for `--no-strict`, `None` keeps the value of an existing
    /// fallow-written script (off for a new script).
    pub strict: Option<bool>,
    /// Local-only mode of a project-scope gate script: `Some(true)` for
    /// `--local-only`, `Some(false)` for `--no-local-only`, `None` keeps the
    /// value of an existing fallow-written script (off for a new script).
    pub local_only: Option<bool>,
}

impl SetupHooksOptions<'_> {
    /// Base directory for harness files: the home directory under `--user`,
    /// otherwise the project root.
    pub(super) fn scope_base(&self) -> Result<PathBuf, String> {
        if !self.flags.contains(SetupHooksFlags::USER) {
            return Ok(self.root.to_path_buf());
        }
        // A unit test that falls back to `$HOME` writes into the real home
        // directory of the developer.
        #[cfg(test)]
        assert!(
            self.home.is_some(),
            "user scope in a unit test: pass an explicit home"
        );
        self.home
            .map(Path::to_path_buf)
            .or_else(|| fallow_process::HostPaths::from_env().home)
            .ok_or_else(|| {
                "Cannot resolve user home directory; unset --user or set $HOME (or %USERPROFILE% on Windows).".to_string()
            })
    }
}
