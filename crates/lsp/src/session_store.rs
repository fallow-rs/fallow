//! Long-lived editor analysis sessions, one per project root.
//!
//! A run takes the session of each project root out of the store, walks the
//! project again, and parses only the files that changed. It puts the session
//! back when it finishes or is cancelled. A change to a config input marks
//! the store stale, and the next run then loads each session again. A kept
//! session also loads again when one of its config files or other config
//! inputs changed, because a config file that a user names or extends, a
//! plugin file that the config names, and a rule pack can have any name.

use std::path::{Path, PathBuf};

use crate::editor::EditorAnalysisSession;
use fallow_config::RunInputs;
use fallow_engine::programmatic::run::ResolvedRun;
use rustc_hash::FxHashMap;

/// Set to `0`, `false`, `off` or `no` to load a new session on each run, as
/// the server did before sessions lived across runs.
pub const SESSION_REUSE_ENV: &str = "FALLOW_LSP_REUSE_SESSION";

/// Whether the value of [`SESSION_REUSE_ENV`] keeps session reuse on.
#[must_use]
pub fn session_reuse_allowed(value: Option<&str>) -> bool {
    !value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "no"
        )
    })
}

pub use fallow_config::{SESSION_INPUT_FILE_NAMES, is_session_input_file as session_input_file};

/// Glob patterns for local YAML files declared by `pnpm-workspace.yaml`
/// `include:` directives under `root` (including targets that do not exist yet).
#[must_use]
pub fn pnpm_include_watched_globs(root: Option<&Path>) -> Vec<String> {
    let Some(root) = root else {
        return Vec::new();
    };
    fallow_config::pnpm_workspace_include_paths(root)
        .into_iter()
        .map(|relative| format!("**/{}", relative.to_string_lossy().replace('\\', "/")))
        .collect()
}

/// Whether `path` matches a `pnpm-workspace.yaml` `include:` target under `root`.
#[must_use]
pub fn is_pnpm_include_file(root: Option<&Path>, path: &Path) -> bool {
    let Some(root) = root else {
        return false;
    };
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let canonical_path = dunce::canonicalize(path).ok();
    fallow_config::pnpm_workspace_include_paths(root)
        .into_iter()
        .any(|relative| {
            let direct = root.join(&relative);
            let under_canon_root = canonical_root.join(&relative);
            path == direct
                || path == under_canon_root
                || canonical_path
                    .as_ref()
                    .is_some_and(|canon| dunce::canonicalize(&direct).ok().as_ref() == Some(canon))
        })
}

/// The run inputs that shape the config of a session, without the
/// environment snapshot. A run reuses a session only for the same key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionKey {
    pub config_path: Option<PathBuf>,
    pub allow_remote_extends: Option<bool>,
    pub code_config: Option<fallow_config::CodeConfigTrust>,
    pub production: Option<bool>,
    pub package_baselines: Option<bool>,
    pub type_aware: fallow_config::TypeAwareInputs,
}

impl SessionKey {
    /// The key of the session of `inputs`. The editor translator sets no
    /// other input of the run.
    #[must_use]
    pub fn of(inputs: &RunInputs) -> Self {
        Self {
            config_path: inputs.config_path.as_ref().map(|given| given.value.clone()),
            allow_remote_extends: inputs
                .allow_remote_extends
                .as_ref()
                .map(|given| given.value),
            code_config: inputs.code_config.as_ref().map(|given| given.value),
            production: inputs.production.as_ref().map(|given| given.value),
            package_baselines: inputs.package_baselines.as_ref().map(|given| given.value),
            type_aware: inputs.type_aware.clone(),
        }
    }
}

/// The config inputs of a session: the resolved run that the session opened
/// from. See [`ResolvedRun::sources_changed`].
#[derive(Debug, Default)]
pub struct ConfigSources {
    run: Option<Box<ResolvedRun>>,
}

impl ConfigSources {
    /// The config inputs of the session of `run`.
    #[must_use]
    pub fn of(run: ResolvedRun) -> Self {
        Self {
            run: Some(Box::new(run)),
        }
    }

    /// Whether a config input changed since the session loaded, or changed
    /// while it loaded. No run means no input.
    #[must_use]
    pub fn changed(&self) -> bool {
        self.run.as_ref().is_some_and(|run| run.sources_changed())
    }

    /// A named tsconfig can disappear while the session is cached.
    pub fn validate_projects(&self) -> Result<(), String> {
        if let Some(run) = &self.run {
            let settings = run.type_aware().map_err(|error| error.message())?;
            run.validate_type_aware_projects(settings)?;
        }
        Ok(())
    }

    /// The notices of the run of the session. A run that reuses the kept
    /// session logs them again, as it logs the `loaded config` line.
    #[must_use]
    pub fn notices(&self) -> &[fallow_config::WorkspaceDiagnostic] {
        self.run.as_ref().map_or(&[], |run| run.notices())
    }
}

/// Memory that a session counts toward the store limit.
pub trait SessionSize {
    fn retained_bytes(&self) -> u64;
}

impl SessionSize for EditorAnalysisSession {
    fn retained_bytes(&self) -> u64 {
        self.retained_bytes_estimate()
    }
}

/// A session that [`EditorSessionStore::take`] took out of the store.
#[derive(Debug)]
pub enum TakenSession<S> {
    /// The session was kept for the same settings. It comes with its config
    /// inputs, so the caller can see if they changed.
    SameSettings(S, ConfigSources),
    /// The session was kept for other settings. The caller writes its parse
    /// cache outside the store lock and loads a new session.
    OtherSettings(S),
}

/// A session kept between runs, with the settings and config files that it
/// loaded with.
#[derive(Debug)]
struct KeptSession<S> {
    key: SessionKey,
    sources: ConfigSources,
    session: S,
    /// The estimated memory of the session when the store took it.
    retained_bytes: u64,
}

/// The default limit on the estimated memory of all kept sessions. It is
/// the same limit as the store of parsed modules of the MCP server.
pub const DEFAULT_MAX_KEPT_SESSION_BYTES: u64 =
    fallow_engine::warm_parse::DEFAULT_MAX_RETAINED_BYTES;

/// The sessions of the project roots, kept between runs.
#[derive(Debug)]
pub struct EditorSessionStore<S = EditorAnalysisSession> {
    enabled: bool,
    /// A config input changed since the sessions loaded.
    stale: bool,
    /// The limit on the estimated memory of all kept sessions. A session
    /// that goes over the limit is not kept, so each run loads its session.
    max_retained_bytes: u64,
    sessions: FxHashMap<PathBuf, KeptSession<S>>,
}

impl<S> Default for EditorSessionStore<S> {
    fn default() -> Self {
        Self {
            enabled: false,
            stale: false,
            max_retained_bytes: DEFAULT_MAX_KEPT_SESSION_BYTES,
            sessions: FxHashMap::default(),
        }
    }
}

impl<S: SessionSize> EditorSessionStore<S> {
    /// A store that keeps sessions between runs when `enabled`, and else
    /// drops each session after its run.
    #[must_use]
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    /// Set the limit on the estimated memory of all kept sessions.
    #[cfg(test)]
    #[must_use]
    const fn with_max_retained_bytes(mut self, max_retained_bytes: u64) -> Self {
        self.max_retained_bytes = max_retained_bytes;
        self
    }

    /// Turn reuse on or off. Turning it off returns the kept sessions, so the
    /// caller can write their parse cache.
    pub fn set_enabled(&mut self, enabled: bool) -> Vec<S> {
        self.enabled = enabled;
        if enabled {
            return Vec::new();
        }
        self.drain()
    }

    /// A config input changed. The next run loads each session again.
    pub fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// Return the kept sessions when a config input changed since they
    /// loaded, and forget them. Also forget the roots that a run no longer
    /// analyzes. The caller writes the parse cache of the returned sessions
    /// outside the store lock.
    pub fn retire(&mut self, project_roots: &[PathBuf]) -> Vec<S> {
        if std::mem::take(&mut self.stale) {
            return self.drain();
        }
        let gone: Vec<PathBuf> = self
            .sessions
            .keys()
            .filter(|root| !project_roots.contains(root))
            .cloned()
            .collect();
        gone.into_iter()
            .filter_map(|root| self.sessions.remove(&root).map(|kept| kept.session))
            .collect()
    }

    /// Take the session of `project_root` out of the store for one run.
    pub fn take(&mut self, project_root: &Path, key: &SessionKey) -> Option<TakenSession<S>> {
        let kept = self.sessions.remove(project_root)?;
        Some(if kept.key == *key {
            TakenSession::SameSettings(kept.session, kept.sources)
        } else {
            TakenSession::OtherSettings(kept.session)
        })
    }

    /// Whether a session of `project_root` is kept for the same settings.
    #[must_use]
    pub fn keeps(&self, project_root: &Path, key: &SessionKey) -> bool {
        self.sessions
            .get(project_root)
            .is_some_and(|kept| kept.key == *key)
    }

    /// Keep the session of `project_root` for the next run. Returns the
    /// session when the store does not keep it, so the caller can write its
    /// parse cache. The store does not keep a session that puts the
    /// estimated memory of all kept sessions over the limit.
    pub fn put(
        &mut self,
        project_root: &Path,
        key: SessionKey,
        sources: ConfigSources,
        session: S,
    ) -> Option<S> {
        if !self.enabled || self.stale {
            return Some(session);
        }
        let retained_bytes = session.retained_bytes();
        let other_roots_bytes: u64 = self
            .sessions
            .iter()
            .filter(|(root, _)| root.as_path() != project_root)
            .map(|(_, kept)| kept.retained_bytes)
            .sum();
        if other_roots_bytes.saturating_add(retained_bytes) > self.max_retained_bytes {
            return Some(session);
        }
        self.sessions
            .insert(
                project_root.to_path_buf(),
                KeptSession {
                    key,
                    sources,
                    session,
                    retained_bytes,
                },
            )
            .map(|replaced| replaced.session)
    }

    /// Whether the store keeps sessions between runs.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    #[cfg(test)]
    pub(crate) fn kept_session_count(&self) -> usize {
        self.sessions.len()
    }

    /// Forget every kept session and return them.
    pub fn drain(&mut self) -> Vec<S> {
        self.sessions
            .drain()
            .map(|(_, kept)| kept.session)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SessionKey {
        SessionKey::default()
    }

    fn session(root: &Path) -> EditorAnalysisSession {
        EditorAnalysisSession::load_default(root)
    }

    #[test]
    fn reuse_is_on_unless_the_env_value_turns_it_off() {
        assert!(session_reuse_allowed(None));
        assert!(session_reuse_allowed(Some("1")));
        assert!(session_reuse_allowed(Some("on")));
        for off in ["0", "false", "OFF", " no "] {
            assert!(!session_reuse_allowed(Some(off)), "{off}");
        }
    }

    #[test]
    fn config_inputs_mark_a_session_stale_and_sources_do_not() {
        for input in [
            "package.json",
            "tsconfig.app.json",
            "pnpm-workspace.yaml",
            "deno.jsonc",
            ".fallowrc.json",
            "fallow.toml",
        ] {
            assert!(session_input_file(Path::new(input)), "{input}");
        }
        for source in ["index.ts", "types.d.ts", "App.vue", "styles.css"] {
            assert!(!session_input_file(Path::new(source)), "{source}");
        }
    }

    #[test]
    fn config_sources_see_an_edit_to_an_extended_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");
        std::fs::create_dir_all(root.join(".git")).expect("git marker");
        let base = root.join("base.json");
        std::fs::write(root.join(".fallowrc.json"), r#"{"extends":"./base.json"}"#)
            .expect("config");
        std::fs::write(&base, r#"{"entry":["a.ts"]}"#).expect("base");
        let inputs = crate::run_inputs::run_inputs(
            &crate::initialization::LspInitializationOptions::default(),
            &root,
            fallow_config::EnvSnapshot::none(),
        );

        let sources = ConfigSources::of(
            fallow_engine::programmatic::run::resolve_run(&inputs).expect("the run resolves"),
        );
        assert!(!sources.changed());
        std::fs::write(&base, r#"{"entry":["b.ts"]}"#).expect("same-size edit");
        assert!(sources.changed());
        assert!(!ConfigSources::default().changed());
    }

    #[test]
    fn a_kept_session_serves_the_same_root_and_settings_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let mut store = EditorSessionStore::new(true);

        assert!(
            store
                .put(root, key(), ConfigSources::default(), session(root))
                .is_none()
        );
        let other = SessionKey {
            production: Some(true),
            ..key()
        };
        assert!(
            matches!(
                store.take(root, &other),
                Some(TakenSession::OtherSettings(_))
            ),
            "the settings differ, and the caller gets the session to write its parse cache"
        );
        assert!(store.take(root, &key()).is_none(), "the store forgot it");
        assert!(
            store
                .put(root, key(), ConfigSources::default(), session(root))
                .is_none()
        );
        assert!(matches!(
            store.take(root, &key()),
            Some(TakenSession::SameSettings(..))
        ));
        assert!(store.take(root, &key()).is_none(), "a run takes it out");
    }

    #[test]
    fn a_disabled_store_keeps_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut store = EditorSessionStore::default();

        assert!(
            store
                .put(
                    dir.path(),
                    key(),
                    ConfigSources::default(),
                    session(dir.path())
                )
                .is_some()
        );
        assert!(store.take(dir.path(), &key()).is_none());
    }

    #[test]
    fn a_store_turned_off_returns_the_session_of_a_later_run() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let mut store = EditorSessionStore::new(true);
        assert!(
            store
                .put(root, key(), ConfigSources::default(), session(root))
                .is_none()
        );

        assert_eq!(store.set_enabled(false).len(), 1);
        assert!(
            store
                .put(root, key(), ConfigSources::default(), session(root))
                .is_some(),
            "a run that finishes after shutdown writes its own parse cache"
        );
    }

    #[test]
    fn a_stale_store_retires_every_session_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().to_path_buf();
        let mut store = EditorSessionStore::new(true);
        assert!(
            store
                .put(&root, key(), ConfigSources::default(), session(&root))
                .is_none()
        );

        store.mark_stale();
        assert!(
            store
                .put(&root, key(), ConfigSources::default(), session(&root))
                .is_some(),
            "a run that finishes after the change does not keep its session"
        );
        assert_eq!(store.retire(std::slice::from_ref(&root)).len(), 1);
        assert!(store.take(&root, &key()).is_none());
        assert!(
            store
                .put(&root, key(), ConfigSources::default(), session(&root))
                .is_none()
        );
        assert!(store.retire(std::slice::from_ref(&root)).is_empty());
    }

    fn parsed_session(root: &Path, name: &str) -> EditorAnalysisSession {
        std::fs::create_dir_all(root.join("src")).expect("source dir");
        std::fs::write(root.join("src").join(name), "export const value = 1;\n").expect("source");
        let session = session(root);
        session.prewarm(false).expect("parse");
        assert!(session.retained_bytes_estimate() > 0);
        session
    }

    #[test]
    fn a_session_over_the_memory_limit_is_not_kept() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let session = parsed_session(root, "index.ts");
        let estimate = session.retained_bytes_estimate();
        let mut store = EditorSessionStore::new(true).with_max_retained_bytes(estimate - 1);

        assert!(
            store
                .put(root, key(), ConfigSources::default(), session)
                .is_some(),
            "the caller gets the session back to write its parse cache"
        );
        assert!(
            store.take(root, &key()).is_none(),
            "the next run loads again"
        );
    }

    #[test]
    fn the_memory_limit_covers_the_sessions_of_all_roots() {
        let first = tempfile::tempdir().expect("first root");
        let second = tempfile::tempdir().expect("second root");
        let first_session = parsed_session(first.path(), "index.ts");
        let second_session = parsed_session(second.path(), "index.ts");
        let limit =
            first_session.retained_bytes_estimate() + second_session.retained_bytes_estimate() - 1;
        let mut store = EditorSessionStore::new(true).with_max_retained_bytes(limit);

        assert!(
            store
                .put(first.path(), key(), ConfigSources::default(), first_session)
                .is_none()
        );
        assert!(
            store
                .put(
                    second.path(),
                    key(),
                    ConfigSources::default(),
                    second_session
                )
                .is_some(),
            "the two sessions together are over the limit"
        );
        let replacement = parsed_session(first.path(), "index.ts");
        drop(store.put(first.path(), key(), ConfigSources::default(), replacement));
        assert!(
            matches!(
                store.take(first.path(), &key()),
                Some(TakenSession::SameSettings(..))
            ),
            "a session of the same root replaces the kept one, so only one of them counts"
        );
    }

    #[test]
    fn a_root_that_a_run_no_longer_analyzes_is_retired() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut store = EditorSessionStore::new(true);
        assert!(
            store
                .put(
                    dir.path(),
                    key(),
                    ConfigSources::default(),
                    session(dir.path())
                )
                .is_none()
        );

        assert_eq!(store.retire(&[]).len(), 1);
    }
}
