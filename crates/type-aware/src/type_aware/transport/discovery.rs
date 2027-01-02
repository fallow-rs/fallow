//! Trusted discovery and canonicalization of the version-matched companion.

use super::*;
use fallow_engine::companion_install;
use fallow_engine::type_aware_setup::{installed_bundles, select_bundle, store_root};

/// Find the companion for this version or the newest compatible installation.
pub(super) fn find_setup_companion(store: &Path) -> Option<PathBuf> {
    let bundles = installed_bundles(store);
    let selected = select_bundle(
        &bundles,
        env!("CARGO_PKG_VERSION"),
        TYPE_AWARE_PROTOCOL_VERSION,
    )?;
    find_sidecar_in(&selected.dir)
}

pub(super) fn canonicalize_root(root: &Path) -> Result<PathBuf, TypeAwareError> {
    dunce::canonicalize(root).map_err(|err| {
        TypeAwareError::from(format!(
            "failed to resolve project root {}: {err}",
            root.display()
        ))
    })
}

/// A failed sidecar discovery.
#[derive(Debug)]
pub(super) struct DiscoveryError {
    pub(super) message: String,
    /// True when no sidecar file exists where discovery looked. False when a
    /// file exists but its path does not resolve.
    pub(super) not_found: bool,
}

impl DiscoveryError {
    fn not_found(message: String) -> Self {
        Self {
            message,
            not_found: true,
        }
    }
}

impl From<String> for DiscoveryError {
    fn from(message: String) -> Self {
        Self {
            message,
            not_found: false,
        }
    }
}

/// A companion that discovery found, and where.
#[derive(Debug)]
pub(super) struct Discovered {
    pub(super) path: PathBuf,
    /// True when the companion comes from the `fallow setup type-aware setup`
    /// directory.
    pub(super) from_setup_directory: bool,
    /// True when `FALLOW_TYPE_AWARE_BIN` names the companion.
    pub(super) from_override: bool,
}

impl Discovered {
    pub(super) fn target(&self) -> SidecarTarget<'_> {
        SidecarTarget {
            path: &self.path,
            from_override: self.from_override,
        }
    }
}

pub(super) fn discover_type_aware_sidecar(root: &Path) -> Result<Discovered, DiscoveryError> {
    let current_exe = std::env::current_exe().ok();
    let store = store_root();
    discover_type_aware_sidecar_from(
        non_empty_env("FALLOW_TYPE_AWARE_BIN").as_deref(),
        current_exe.as_deref(),
        store.as_deref(),
        Some(root),
    )
}

/// Discovery order: `FALLOW_TYPE_AWARE_BIN`, then the sibling of the active
/// executable, then the `fallow setup type-aware setup` directory.
pub(super) fn discover_type_aware_sidecar_from(
    override_value: Option<&str>,
    current_exe: Option<&Path>,
    setup_store: Option<&Path>,
    project_root: Option<&Path>,
) -> Result<Discovered, DiscoveryError> {
    if let Some(value) = override_value {
        let path = PathBuf::from(value);
        if path.is_file() {
            return canonical_sidecar_path(&path)
                .map(|path| Discovered {
                    path,
                    from_setup_directory: false,
                    from_override: true,
                })
                .map_err(DiscoveryError::from);
        }
        return Err(DiscoveryError::not_found(format!(
            "FALLOW_TYPE_AWARE_BIN is set to {value}, but no file exists there. Point it at a trusted {SIDECAR_BINARY} executable."
        )));
    }

    if let Some(path) = current_exe.and_then(find_installed_sidecar) {
        return Ok(Discovered {
            path,
            from_setup_directory: false,
            from_override: false,
        });
    }

    if let Some(path) = setup_store.and_then(find_setup_companion) {
        return Ok(Discovered {
            path,
            from_setup_directory: true,
            from_override: false,
        });
    }

    Err(DiscoveryError::not_found(format!(
        "Type-aware sidecar `{SIDECAR_BINARY}` was not found {}. {} The Fallow binary itself does not search project node_modules or PATH. The normal command still works without --type-aware.",
        searched_locations(cfg!(windows)),
        missing_sidecar_install_hint(project_root, current_exe)
    )))
}

/// The locations that discovery names in its error. No setup bundle exists
/// for Windows, so the Windows text does not point to the setup directory.
pub(super) fn searched_locations(windows: bool) -> &'static str {
    if windows {
        "next to the active Fallow executable"
    } else {
        "next to the active Fallow executable or in the `fallow setup type-aware setup` directory"
    }
}

/// How to get a companion that speaks the protocol of this Fallow build.
pub fn protocol_mismatch_hint() -> String {
    format!(
        "Run `fallow setup type-aware setup` to install the companion of this Fallow version, or install `{SIDECAR_BINARY}@{}` from npm.",
        env!("CARGO_PKG_VERSION")
    )
}

/// How to install the exact-version companion for each way to run Fallow.
/// The project command uses the package manager of `project_root` (npm when
/// no lockfile or `packageManager` field names one); the command is only shown.
/// A binary outside `node_modules` gets the `FALLOW_TYPE_AWARE_BIN` route,
/// because no npm launcher passes the companion to it. A pnpm project that
/// already has the companion gets the `pnpm exec` command.
pub(super) fn missing_sidecar_install_hint(
    project_root: Option<&Path>,
    current_exe: Option<&Path>,
) -> String {
    if companion_install::is_standalone_fallow_binary(current_exe) {
        return standalone_install_hint(cfg!(windows));
    }
    if project_root.is_some_and(|root| {
        companion_install::pnpm_exec_finds(root, SIDECAR_BINARY, env!("CARGO_PKG_VERSION"))
    }) {
        return format!(
            "This project has {SIDECAR_BINARY}@{}, but the active Fallow executable did not get it. With pnpm 12 (`extendNodePath: false`, or a Windows monorepo workspace package without a root `fallow` link), a direct call of `node_modules/.bin/fallow` does not pass the workspace package path. Run `{}` instead, or set FALLOW_TYPE_AWARE_BIN to a trusted executable path.",
            env!("CARGO_PKG_VERSION"),
            companion_install::PNPM_EXEC_FALLOW,
        );
    }
    let project_command = fallow_config::PackageManager::suggested_add_dev_command(
        project_root,
        &format!("{SIDECAR_BINARY}@{}", env!("CARGO_PKG_VERSION")),
    );
    format!(
        "For a project that has `fallow` as a devDependency, add the companion at the same version: `{project_command}`. For a global `fallow`, run `npm install --global {SIDECAR_BINARY}@{version}`. For npx, start both packages together: `npx -p fallow@{version} -p {SIDECAR_BINARY}@{version} fallow`, or set FALLOW_TYPE_AWARE_BIN to a trusted executable path.",
        version = env!("CARGO_PKG_VERSION")
    )
}

/// On Windows the npm launcher starts the companion through Node with a
/// script path, and `fallow setup type-aware setup` has no Windows bundle, so the
/// hint names only the npm install of Fallow there.
pub(super) fn standalone_install_hint(windows: bool) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let intro = "This Fallow binary is not the npm install (for example Homebrew or `cargo install`). No npm launcher passes the companion to it.";
    let npm_install = format!("`npm install --global fallow@{version} {SIDECAR_BINARY}@{version}`");
    if windows {
        return format!(
            "{intro} Install Fallow and the companion from npm: {npm_install}. Then run the `fallow` command of that install."
        );
    }
    format!(
        "{intro} Run `fallow setup type-aware setup` to download the signed companion of this version into your user directory. The companion needs Node.js 20 or later on PATH. Or set FALLOW_TYPE_AWARE_BIN to a trusted `{SIDECAR_BINARY}` executable."
    )
}

pub(super) fn canonical_sidecar_path(path: &Path) -> Result<PathBuf, String> {
    dunce::canonicalize(path).map_err(|err| {
        format!(
            "failed to resolve type-aware sidecar {}: {err}",
            path.display()
        )
    })
}

pub(super) fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key).ok().and_then(|value| {
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_owned())
    })
}

pub(super) fn find_installed_sidecar(current_exe: &Path) -> Option<PathBuf> {
    let current_exe = dunce::canonicalize(current_exe).ok()?;
    find_sidecar_in(current_exe.parent()?)
}

/// The companion executable directly inside `dir`: a regular file whose real
/// path stays in `dir`, so a link cannot point discovery somewhere else.
#[expect(
    clippy::filetype_is_file,
    reason = "security-sensitive sidecar discovery accepts regular files only"
)]
fn find_sidecar_in(dir: &Path) -> Option<PathBuf> {
    let install_dir = dunce::canonicalize(dir).ok()?;
    binary_names(SIDECAR_BINARY).into_iter().find_map(|name| {
        let candidate = install_dir.join(name);
        let metadata = candidate.symlink_metadata().ok()?;
        if !metadata.file_type().is_file() {
            return None;
        }
        let canonical = dunce::canonicalize(candidate).ok()?;
        (canonical.parent() == Some(install_dir.as_path())).then_some(canonical)
    })
}

fn binary_names(binary: &str) -> Vec<String> {
    if cfg!(windows) {
        vec![
            binary.to_owned(),
            format!("{binary}.exe"),
            format!("{binary}.cmd"),
            format!("{binary}.bat"),
        ]
    } else {
        vec![binary.to_owned()]
    }
}

/// The directories of the compiler package that the companion at `sidecar`
/// loads, found the way Node resolves `package` from the companion.
///
/// The list holds the resolved package directory, its enclosing
/// `node_modules` directories, and the resolved directory of each installed
/// platform package. It is the same set that the companion allows its checker
/// to read (see `compiler-dirs.mjs` of the companion). In a shared package
/// store, the platform package with the library files is not next to the
/// compiler. The list is empty when no package is found.
pub(super) fn companion_compiler_dirs(sidecar: &Path, package: &str) -> Vec<PathBuf> {
    let Some(package_dir) = dunce::canonicalize(sidecar)
        .ok()
        .and_then(|real| resolve_package_dir(real.parent()?, package))
    else {
        return Vec::new();
    };
    let mut dirs = vec![package_dir.clone()];
    dirs.extend(
        package_dir
            .ancestors()
            .skip(1)
            .take(2)
            .filter(|dir| dir.file_name() == Some(std::ffi::OsStr::new("node_modules")))
            .map(Path::to_path_buf),
    );
    for platform in optional_dependencies(&package_dir) {
        let Some(dir) = resolve_package_dir(&package_dir, &platform) else {
            continue;
        };
        if !dirs.iter().any(|known| dir.starts_with(known)) {
            dirs.push(dir);
        }
    }
    dirs
}

/// The resolved directory of `package`: the first `node_modules/<package>`
/// with a manifest at or above `start`.
fn resolve_package_dir(start: &Path, package: &str) -> Option<PathBuf> {
    start.ancestors().find_map(|dir| {
        let candidate = dir.join("node_modules").join(package);
        if !candidate.join("package.json").is_file() {
            return None;
        }
        dunce::canonicalize(&candidate).ok()
    })
}

/// The names in `optionalDependencies` of the manifest in `package_dir`.
fn optional_dependencies(package_dir: &Path) -> Vec<String> {
    fallow_config::PackageJson::load(&package_dir.join("package.json"))
        .ok()
        .and_then(|manifest| manifest.optional_dependencies)
        .map_or_default(|dependencies| dependencies.keys().cloned().collect())
}
