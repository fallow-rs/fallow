//! The lockfiles at the project root that override analysis reads.

use super::*;

/// Parse `pnpm-lock.yaml`, `package-lock.json` / `npm-shrinkwrap.json`, and
/// `bun.lock` and collect package names from resolved package keys plus
/// dependency maps. Missing lockfiles preserve the package.json-only fallback.
/// An unreadable lockfile is different: a `pnpm-lock.yaml`, npm lockfile, or
/// text `bun.lock` that fails to parse, or a binary `bun.lockb`, fills `unreadable_lockfiles`
/// when no other lockfile parses to provide resolution ground truth. Callers
/// then skip unused analysis instead of flagging every transitive-only
/// override.
pub(super) fn collect_lockfile_packages(
    config: &ResolvedConfig,
    declared_manager: Option<PackageManagerKind>,
) -> LockfileResolution {
    let mut packages = FxHashSet::default();

    let pnpm_lock = project_file(&config.root, PNPM_LOCK_FILE);
    let has_pnpm_lock = pnpm_lock.is_some();
    let pnpm_lock_parsed = if let Some(path) = &pnpm_lock
        && let Some(raw_source) = read_lockfile(&config.root, path)
        && let Some(pnpm_packages) = collect_pnpm_lock_packages(&raw_source)
    {
        packages.extend(pnpm_packages);
        true
    } else {
        false
    };
    // npm renames package-lock.json to npm-shrinkwrap.json for publishable
    // packages; the format is identical and a shrinkwrap repo usually carries
    // no package-lock.json at all.
    let mut has_npm_lock = false;
    let mut npm_lock_parsed = false;
    let mut unparseable_npm_locks = Vec::new();
    for npm_lock_file in [NPM_LOCK_FILE, NPM_SHRINKWRAP_FILE] {
        let Some(npm_lock_path) = project_file(&config.root, npm_lock_file) else {
            continue;
        };
        has_npm_lock = true;
        // A lockfile that exists but cannot be read (for example non-UTF-8
        // bytes) gives no ground truth, the same as one that does not parse.
        if let Some(npm_packages) = read_lockfile(&config.root, &npm_lock_path)
            .and_then(|raw_source| collect_npm_lock_packages(&raw_source))
        {
            packages.extend(npm_packages);
            npm_lock_parsed = true;
        } else {
            unparseable_npm_locks.push(npm_lock_file);
        }
    }

    let bun_lock = project_file(&config.root, BUN_LOCK_FILE);
    let has_bun_lock = bun_lock.is_some();
    let bun_lock_parsed = if let Some(path) = &bun_lock
        && let Some(raw_source) = read_lockfile(&config.root, path)
        && let Some(bun_packages) = collect_bun_lock_packages(&raw_source)
    {
        packages.extend(bun_packages);
        true
    } else {
        false
    };
    let has_bun_lockb = project_file(&config.root, BUN_LOCKB_FILE).is_some();
    let has_yarn_lock = project_file(&config.root, YARN_LOCK_FILE).is_some();

    let presence = fallow_types::flag_set!(LockPresence {
        PNPM: has_pnpm_lock,
        BUN: has_bun_lock,
        BUN_BINARY: has_bun_lockb,
        NPM: has_npm_lock,
        YARN: has_yarn_lock,
    });

    // Any parseable lockfile is complete resolution ground truth on its own;
    // a stale leftover bun.lockb or a broken second lockfile must not
    // silently disable the analysis when one is present.
    let unreadable_lockfiles = if pnpm_lock_parsed || npm_lock_parsed || bun_lock_parsed {
        Vec::new()
    } else {
        unreadable_lockfiles(presence, unparseable_npm_locks)
    };

    LockfileResolution {
        packages,
        unreadable_lockfiles,
        transitive_hint: transitive_hint(declared_manager, presence),
    }
}

fallow_types::flag_set! {
    /// The lockfiles that exist at the root.
    struct LockPresence {
        PNPM,
        BUN,
        BUN_BINARY,
        NPM,
        YARN,
    }
}

/// The hint of an override that may target a transitive dependency. The
/// declared package manager decides first, then the lockfiles that exist.
fn transitive_hint(
    declared_manager: Option<PackageManagerKind>,
    presence: LockPresence,
) -> &'static str {
    match declared_manager {
        Some(PackageManagerKind::Bun) => HINT_MAY_BE_TRANSITIVE_BUN,
        Some(PackageManagerKind::Npm) => HINT_MAY_BE_TRANSITIVE_NPM,
        Some(PackageManagerKind::Yarn) => HINT_OVERRIDES_IGNORED_BY_YARN,
        None if presence.contains(LockPresence::PNPM) => HINT_MAY_BE_TRANSITIVE_PNPM,
        None if presence.contains(LockPresence::BUN)
            || presence.contains(LockPresence::BUN_BINARY) =>
        {
            HINT_MAY_BE_TRANSITIVE_BUN
        }
        None if presence.contains(LockPresence::NPM) => HINT_MAY_BE_TRANSITIVE_NPM,
        None if presence.contains(LockPresence::YARN) => HINT_OVERRIDES_IGNORED_BY_YARN,
        Some(PackageManagerKind::Pnpm) | None => HINT_MAY_BE_TRANSITIVE_PNPM,
    }
}

/// The lockfiles that exist but give no resolution data, when no lockfile
/// parsed.
fn unreadable_lockfiles(
    presence: LockPresence,
    unparseable_npm_locks: Vec<&'static str>,
) -> Vec<UnreadableLockfile> {
    let mut unreadable = Vec::new();
    if presence.contains(LockPresence::PNPM) {
        unreadable.push(UnreadableLockfile::Pnpm);
    }
    unreadable.extend(
        unparseable_npm_locks
            .into_iter()
            .map(UnreadableLockfile::Npm),
    );
    if presence.contains(LockPresence::BUN) {
        unreadable.push(UnreadableLockfile::BunText);
    } else if presence.contains(LockPresence::BUN_BINARY) {
        unreadable.push(UnreadableLockfile::BunBinary);
    }
    unreadable
}

/// Whether the repository installs with bun, which decides if the root
/// manifest's `resolutions` object is an override source. The corepack
/// `packageManager` field wins when it names a known manager; without one, a
/// `bun.lock` or `bun.lockb` at the root counts. A manifest naming npm, pnpm,
/// or yarn is never a bun repository, even next to a leftover bun lockfile,
/// mirroring the packageManager-first rule the transitive hint uses.
pub(super) fn uses_bun(
    declared_manager: Option<PackageManagerKind>,
    root: &std::path::Path,
) -> bool {
    match declared_manager {
        Some(PackageManagerKind::Bun) => true,
        Some(_) => false,
        None => {
            project_file(root, BUN_LOCK_FILE).is_some()
                || project_file(root, BUN_LOCKB_FILE).is_some()
        }
    }
}

/// The root file `name` when it is a file that resolves inside the read
/// scope of `root`. A lockfile or workspace file that links out of the scope
/// counts as missing, whether its target exists or not.
pub(super) fn project_file(root: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    let path = root.join(name);
    crate::discover::project_read::is_probed_project_file(root, &path).then_some(path)
}

/// The largest lockfile that override analysis reads. The lockfile of a
/// large monorepo can pass the default read limit of project files.
const MAX_LOCKFILE_BYTES: u64 = 512 * 1024 * 1024;

/// The text of the lockfile `path`. The read must stay inside the read
/// scope of `root`, so a link that changes after [`project_file`] checked it
/// still reads nothing outside the scope.
fn read_lockfile(root: &std::path::Path, path: &std::path::Path) -> Option<String> {
    fallow_io::read_guard::read_to_string_inside(
        &fallow_config::project_scope_base(root),
        path,
        MAX_LOCKFILE_BYTES,
    )
    .ok()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A lockfile that links out of the project is not read, so the
    /// result is the same whether its target exists or not.
    #[test]
    fn a_lockfile_that_links_out_of_the_project_is_not_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("project");
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("create root");
        std::fs::create_dir_all(&elsewhere).expect("create elsewhere");
        for name in [NPM_LOCK_FILE, PNPM_LOCK_FILE, BUN_LOCK_FILE] {
            std::os::unix::fs::symlink(elsewhere.join(name), root.join(name)).expect("link");
        }
        let config = fallow_config::FallowConfig::default().resolve(
            root.clone(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let summary = |resolution: LockfileResolution| {
            let mut packages: Vec<String> = resolution.packages.into_iter().collect();
            packages.sort();
            (
                packages,
                resolution.unreadable_lockfiles.len(),
                resolution.transitive_hint,
            )
        };
        let missing = summary(collect_lockfile_packages(&config, None));

        std::fs::write(
            elsewhere.join(NPM_LOCK_FILE),
            r#"{"lockfileVersion":3,"packages":{"":{},"node_modules/left-pad":{"version":"1.0.0"}}}"#,
        )
        .expect("write npm lock");
        std::fs::write(elsewhere.join(PNPM_LOCK_FILE), "not: [valid").expect("write pnpm lock");
        std::fs::write(elsewhere.join(BUN_LOCK_FILE), "{").expect("write bun lock");

        assert_eq!(summary(collect_lockfile_packages(&config, None)), missing);
        assert!(!uses_bun(None, &root));
    }
}
