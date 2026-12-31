//! Load the manifest of a peer that is installed beside its host package, and
//! decide which installed files may be read.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use fallow_io::snapshot_checkout::{CheckoutPath, checkout_path};

use super::PackageJson;

impl PackageJson {
    /// Load the manifest of the package `peer` that is installed in the same
    /// `node_modules` directory as the installed package with the manifest
    /// `host`. The result also has the path of the manifest.
    ///
    /// The isolated layout of pnpm and Bun links only the direct dependencies
    /// into the `node_modules` of the project. The other packages that `host`
    /// needs are beside its resolved directory, for example in
    /// `node_modules/.pnpm/<host>@<version>/node_modules`.
    ///
    /// `scope` is the project scope base, as [`Self::load_in_scope`] takes it.
    /// The resolved host and the resolved peer must each be a place that
    /// [`Self::load_in_scope`] accepts for an installed package. The caller
    /// checks that `peer` is a package name without a `..` segment.
    ///
    /// The result is `None` when no such package is installed.
    #[must_use]
    pub fn load_beside(
        scope: &Path,
        host: &Path,
        peer: &str,
    ) -> Option<(PathBuf, Result<Self, String>)> {
        let resolved_host = fallow_io::canonical_cache::canonicalize(host).ok()?;
        let resolved_host = match installed_place(scope, host, &resolved_host)? {
            Cow::Borrowed(_) => resolved_host,
            Cow::Owned(base_version) => base_version,
        };
        let modules = resolved_host
            .ancestors()
            .find(|dir| dir.file_name().is_some_and(|name| name == "node_modules"))?;
        // The host can be a workspace package of a project that is itself below
        // a `node_modules` directory. That directory is not an install of the
        // project.
        let is_project_install = modules.starts_with(scope)
            || fallow_io::global_store::links_dir(&resolved_host).is_some()
            || checkout_path(scope, modules).is_some();
        if !is_project_install {
            return None;
        }
        let manifest = modules.join(peer).join("package.json");
        if !manifest.is_file() {
            return None;
        }
        let loaded = Self::load_installed_at(scope, &manifest);
        Some((manifest, loaded))
    }

    fn load_installed_at(scope: &Path, manifest: &Path) -> Result<Self, String> {
        let target =
            fallow_io::canonical_cache::canonicalize(manifest).map_err(|e| e.to_string())?;
        let place = installed_place(scope, manifest, &target).ok_or_else(|| {
            format!(
                "refusing to read {}: it resolves to a location outside the project",
                manifest.display()
            )
        })?;
        let content = fallow_io::read_guard::read_to_string_bounded(
            &place,
            fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
        )
        .map_err(|e| e.to_string())?;
        Self::parse_named(manifest, &content)
    }
}

/// The place to read the installed file `path` from when it resolves to
/// `target`, or `None` when `target` is outside the project scope base `base`
/// and is not a package of a global store (see `manifest_location`).
pub(super) fn installed_place<'p>(
    base: &Path,
    path: &'p Path,
    target: &Path,
) -> Option<Cow<'p, Path>> {
    if target.starts_with(base) || fallow_io::global_store::is_package_file(path, target) {
        return Some(Cow::Borrowed(path));
    }
    match checkout_path(base, target)? {
        CheckoutPath::Shared { .. } => Some(Cow::Borrowed(path)),
        CheckoutPath::BaseVersion(place) => Some(Cow::Owned(place)),
    }
}
