//! The package names that the install settings of a project refer to.
//!
//! An override value of the form `$name` takes the version that the root
//! manifest declares for `name`. A `patchedDependencies` entry names an
//! installed package. A dependency that only such a setting names has no
//! import, but the install needs its declaration.

use std::path::{Path, PathBuf};

use crate::declared_package_manager::{
    DeclaredPackageManager, PackageJsonOverrideReads, pnpm_workspace_overrides_ignored,
};
use crate::{
    PackageJson, PackageManager, PnpmWorkspaceDoc, PnpmWorkspaceInclude, read_pnpm_include_file,
    read_pnpm_workspace, split_pkg_and_selector,
};

/// The settings of a root `package.json` and a `pnpm-workspace.yaml` that
/// refer to a package by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallReferences {
    /// The names in override values of the form `$name`.
    pub override_values: Vec<String>,
    /// The entries of the pnpm `patchedDependencies`. pnpm stops when no
    /// installed package matches an entry. Bun has the same setting at the top
    /// level of `package.json`, but it only warns, so its entries are not here.
    pub patches: Vec<PatchedDependency>,
}

/// One entry of `patchedDependencies`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchedDependency {
    /// The key as written, for example `is-odd@3.0.1`.
    pub key: String,
    /// The package name of the key.
    pub package_name: String,
    /// The version or range of the key, for example `3.0.1`.
    pub version: Option<String>,
    /// The file that holds the entry, relative to the directory of the
    /// settings.
    pub file: PathBuf,
}

impl InstallReferences {
    /// Read the references from the `package.json` in `dir`, from the
    /// `pnpm-workspace.yaml` beside it and from the files that its `include`
    /// names. A source that is missing or does not parse gives no references.
    #[must_use]
    pub fn read(dir: &Path) -> Self {
        let manifest = PackageJson::read_source(&dir.join("package.json")).ok();
        let workspace_yaml = read_pnpm_workspace(dir);
        Self::from_sources(manifest.as_deref(), workspace_yaml.as_deref(), |path| {
            read_pnpm_include_file(dir, path).map(|(_, source)| source)
        })
    }

    /// Read the settings that the package manager of `packageManager` reads.
    /// When the field names no package manager or no version, each place
    /// counts, because a dependency that a stale entry names is not certainly
    /// unused.
    fn from_sources(
        manifest: Option<&str>,
        workspace_yaml: Option<&str>,
        read_include: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let manifest: serde_json::Value = manifest
            .and_then(|source| serde_json::from_str(source).ok())
            .unwrap_or_default();
        let mut references = Self::default();
        references.add_manifest(&manifest);
        let declared = DeclaredPackageManager::from_manifest(&manifest);
        if declared.is_none_or(|declared| declared.kind == PackageManager::Pnpm)
            && let Some(doc) = workspace_yaml.and_then(|it| PnpmWorkspaceDoc::parse(it).ok())
        {
            let has_overrides = pnpm_workspace_overrides_ignored(&manifest).is_none();
            let file = Path::new("pnpm-workspace.yaml");
            references.add_workspace_doc(&doc, file, None, has_overrides);
            for include in doc.includes() {
                if let Some(included) =
                    read_include(&include.path).and_then(|it| PnpmWorkspaceDoc::parse(&it).ok())
                {
                    let file = Path::new(&include.path);
                    references.add_workspace_doc(&included, file, Some(include), has_overrides);
                }
            }
        }
        references
    }

    /// The settings in `package.json`. npm and Bun read `overrides`. Bun reads
    /// `resolutions` only without `overrides`. pnpm 10 and earlier read
    /// `resolutions` and the `pnpm` field.
    fn add_manifest(&mut self, manifest: &serde_json::Value) {
        let declared = DeclaredPackageManager::from_manifest(manifest);
        let kind = declared.map(|declared| declared.kind);
        let pnpm_major = declared.and_then(DeclaredPackageManager::pnpm_major);
        let pnpm_reads_manifest = matches!(kind, None | Some(PackageManager::Pnpm))
            && PackageJsonOverrideReads::for_pnpm_major(pnpm_major).pnpm_overrides;
        let overrides = manifest.get("overrides");
        let reads_resolutions = match kind {
            Some(PackageManager::Npm) => false,
            Some(PackageManager::Bun) => overrides.is_none(),
            Some(PackageManager::Yarn) => true,
            None | Some(PackageManager::Pnpm) => pnpm_reads_manifest,
        };
        let reads_overrides =
            matches!(kind, None | Some(PackageManager::Npm | PackageManager::Bun));
        for (reads, section) in [
            (reads_overrides, overrides),
            (reads_resolutions, manifest.get("resolutions")),
            (pnpm_reads_manifest, manifest.pointer("/pnpm/overrides")),
        ] {
            if reads && let Some(section) = section {
                self.add_override_values(section);
            }
        }
        if pnpm_reads_manifest
            && let Some(section) = manifest
                .pointer("/pnpm/patchedDependencies")
                .and_then(serde_json::Value::as_object)
        {
            for key in section.keys() {
                self.add_patch(key, Path::new("package.json"));
            }
        }
    }

    /// The settings in `pnpm-workspace.yaml`, or in a `file` that its `include`
    /// names.
    fn add_workspace_doc(
        &mut self,
        doc: &PnpmWorkspaceDoc,
        file: &Path,
        include: Option<&PnpmWorkspaceInclude>,
        has_overrides: bool,
    ) {
        let selects =
            |section, key: &str| include.is_none_or(|include| include.selects(section, key));
        if has_overrides {
            for entry in &doc.overrides().entries {
                if let Some(value) = &entry.raw_value
                    && selects("overrides", &entry.raw_key)
                {
                    self.add_override_value(value);
                }
            }
        }
        for key in doc.patched_dependencies() {
            if selects("patchedDependencies", key) {
                self.add_patch(key, file);
            }
        }
    }

    /// npm nests the overrides of a parent package in an object.
    fn add_override_values(&mut self, section: &serde_json::Value) {
        match section {
            serde_json::Value::String(value) => self.add_override_value(value),
            serde_json::Value::Object(entries) => {
                for value in entries.values() {
                    self.add_override_values(value);
                }
            }
            _ => {}
        }
    }

    fn add_override_value(&mut self, value: &str) {
        if let Some(name) = value.trim().strip_prefix('$')
            && !name.is_empty()
            && !self.override_values.iter().any(|known| known == name)
        {
            self.override_values.push(name.to_owned());
        }
    }

    fn add_patch(&mut self, key: &str, file: &Path) {
        if let Some((package_name, version)) = split_pkg_and_selector(key) {
            self.patches.push(PatchedDependency {
                key: key.to_owned(),
                package_name,
                version,
                file: file.to_path_buf(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_values_and_patches_of_each_source_are_references() {
        let references = InstallReferences::from_sources(
            Some(
                r#"{
                    "overrides": { "a": "$npm-flat", "b": { ".": "1.0.0", "c": "$@scope/npm-nested" } },
                    "resolutions": { "d": "$resolution", "e": "2.0.0" },
                    "pnpm": {
                        "overrides": { "f": "$pnpm-field", "g": "$npm-flat" },
                        "patchedDependencies": { "@scope/patched@1.2.3": "p.patch" }
                    }
                }"#,
            ),
            Some(
                "overrides:\n  ms: \"$ms\"\n  x: ^1.0.0\npatchedDependencies:\n  is-odd: p.patch\n",
            ),
            |_| None,
        );
        let mut names = references.override_values.clone();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "@scope/npm-nested",
                "ms",
                "npm-flat",
                "pnpm-field",
                "resolution"
            ]
        );
        let patches: Vec<_> = references
            .patches
            .iter()
            .map(|patch| {
                (
                    patch.key.as_str(),
                    patch.package_name.as_str(),
                    patch.version.as_deref(),
                    patch.file.to_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            patches,
            [
                (
                    "@scope/patched@1.2.3",
                    "@scope/patched",
                    Some("1.2.3"),
                    "package.json"
                ),
                ("is-odd", "is-odd", None, "pnpm-workspace.yaml"),
            ]
        );
    }

    fn override_values(manifest: &str, yaml: &str) -> Vec<String> {
        InstallReferences::from_sources(Some(manifest), Some(yaml), |_| None).override_values
    }

    #[test]
    fn a_declared_pnpm_version_decides_which_settings_count() {
        let yaml = "overrides:\n  y: \"$yaml\"\n";
        let manifest = |version: &str| {
            format!(
                r#"{{ "packageManager": "{version}", "overrides": {{ "n": "$npm" }}, "pnpm": {{ "overrides": {{ "f": "$field" }} }} }}"#
            )
        };
        assert_eq!(override_values(&manifest("pnpm@11.2.0"), yaml), ["yaml"]);
        assert_eq!(override_values(&manifest("pnpm@10.9.0"), yaml), ["field"]);
        // pnpm before 10.5.1 does not read the overrides of the YAML file.
        assert_eq!(override_values(&manifest("pnpm@10.5.0"), yaml), ["field"]);
        let without_overrides = r#"{ "packageManager": "pnpm@10.5.0" }"#;
        assert!(override_values(without_overrides, yaml).is_empty());
        assert_eq!(override_values(&manifest("npm@11.0.0"), yaml), ["npm"]);
        assert_eq!(
            override_values(&manifest("other@1.0.0"), yaml),
            ["npm", "field", "yaml"]
        );
        let bun = |overrides: &str| {
            format!(
                r#"{{ "packageManager": "bun@1.3.2", {overrides} "resolutions": {{ "r": "$bun" }} }}"#
            )
        };
        assert_eq!(override_values(&bun(""), yaml), ["bun"]);
        assert!(override_values(&bun(r#""overrides": {},"#), yaml).is_empty());
    }

    #[test]
    fn only_pnpm_reads_the_patches_of_the_pnpm_settings() {
        let yaml = "patchedDependencies:\n  a@1.0.0: a.patch\n";
        let count = |version: &str| {
            let manifest = format!(
                r#"{{ "packageManager": "{version}", "pnpm": {{ "patchedDependencies": {{ "b": "b.patch" }} }} }}"#
            );
            InstallReferences::from_sources(Some(&manifest), Some(yaml), |_| None)
                .patches
                .len()
        };
        assert_eq!(count("pnpm@10.9.0"), 2);
        assert_eq!(count("pnpm@11.2.0"), 1);
        assert_eq!(count("npm@11.0.0"), 0);
    }

    #[test]
    fn an_included_file_gives_the_sections_that_its_selectors_name() {
        let yaml = "include:\n  all.yaml: '*'\n  patches.yaml: patchedDependencies\n";
        let references = InstallReferences::from_sources(None, Some(yaml), |path| {
            Some(format!(
                "overrides:\n  a: \"${path}\"\npatchedDependencies:\n  {path}@1.0.0: p.patch\n"
            ))
        });
        assert_eq!(references.override_values, ["all.yaml"]);
        let files: Vec<_> = references.patches.iter().map(|patch| &patch.file).collect();
        assert_eq!(files, [Path::new("all.yaml"), Path::new("patches.yaml")]);
    }

    #[test]
    fn a_selector_of_one_entry_gives_only_that_entry() {
        for selector in ["overrides.ms", "overrides.rules.ms"] {
            let yaml = format!("include:\n  shared.yaml: {selector}\n");
            let references = InstallReferences::from_sources(None, Some(&yaml), |_| {
                Some("overrides:\n  ms: $ms\n  other: $other\n".to_owned())
            });
            assert_eq!(references.override_values, ["ms"], "{selector}");
        }
    }
}
