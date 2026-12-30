//! Map a package manifest entry in a build output directory to its source file.
//!
//! Entry point discovery (`fallow-core`) and the public API entry set
//! (`fallow-engine`) share these helpers, so both apply the same rule.

use std::path::{Component, Path, PathBuf};

use fallow_types::path_util::is_absolute_path_any_platform;

use super::fallbacks::{is_declaration_file_name, output_source_stem};
use super::types::{MISSING_ONLY_OUTPUT_DIRS, OUTPUT_DIRS};
use crate::read_trace::TracedPath;

/// Map an output directory entry to its same-stem source file.
///
/// Given `base=/project/packages/ui` and `entry=./dist/utils.js`, this tries
/// `/project/packages/ui/src/utils.<ext>` for each extension in
/// `source_extensions`, then `src/utils/index.<ext>`. A declaration output
/// such as `dist/utils.d.ts` maps to `src/utils.<ext>`. A path prefix between
/// the package root and the output directory stays: `./modules/dist/utils.js`
/// maps to `modules/src/utils.ts`.
///
/// `OUTPUT_DIRS` decide first. A `lib/` entry (`MISSING_ONLY_OUTPUT_DIRS`)
/// maps only when the entry target is absent. The target is present when the
/// filesystem probe finds a file and `is_discovered` accepts that file. Thus a
/// hand-written `lib/` file in the analyzed file set stays the entry, and a
/// `lib/` build output that `.gitignore` or `ignorePatterns` excludes maps to
/// `src/`.
///
/// The first rule maps an entry that is the `main` or `module` file of a
/// nested `package.json` to the `source` file of that manifest.
///
/// The probe and `is_discovered` run only for a `lib/` entry that has a
/// same-stem source file, and for an entry outside `OUTPUT_DIRS` that a
/// nested manifest names. Other entries never call `is_discovered`, so a
/// caller can build an expensive lookup on first use.
pub fn output_entry_to_source_path(
    base: &Path,
    entry: &str,
    source_extensions: &[&str],
    is_discovered: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    output_entry_to_source_path_where(
        base,
        entry,
        source_extensions,
        |path| path.traced_is_file(),
        is_discovered,
    )
}

/// [`output_entry_to_source_path`] with `is_file` as the test of each
/// candidate file, such as a test that also checks the candidate against the
/// project root.
pub fn output_entry_to_source_path_where(
    base: &Path,
    entry: &str,
    source_extensions: &[&str],
    is_file: impl Fn(&Path) -> bool,
    is_discovered: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(source) =
        nested_manifest_source_path(base, entry, source_extensions, &is_file, &is_discovered)
    {
        return Some(source);
    }
    output_dir_to_source_path(base, entry, OUTPUT_DIRS, source_extensions, &is_file).or_else(|| {
        let resolved = base.join(entry);
        if is_bare_missing_only_dir(&resolved) {
            return None;
        }
        let source = output_dir_to_source_path(
            base,
            entry,
            MISSING_ONLY_OUTPUT_DIRS,
            source_extensions,
            &is_file,
        )?;
        let target_present = probed_entry_target(&resolved, source_extensions, &is_file)
            .is_some_and(|target| is_discovered(&target));
        (!target_present).then_some(source)
    })
}

/// Map an entry that is the `main` or `module` file of a nested
/// `package.json` to the `source` file of that manifest.
///
/// A sub-path package, such as `compat/` in a root `exports` map, can have
/// its own `package.json` without being a workspace member. Its build reads
/// `source` and writes `main` and `module`, so the root target
/// `./compat/dist/compat.mjs` comes from `compat/src/index.js`. The nearest
/// manifest with a `source` field between `base` and the entry decides. A
/// manifest without `source`, such as a `{"type":"commonjs"}` marker in
/// `dist/cjs/`, does not stop the search. The manifest in `base` does not take
/// part: package entry discovery reads its `source` field.
///
/// A target in an `OUTPUT_DIRS` directory of the package always maps. Another
/// target maps only when the filesystem probe finds no file or `is_discovered`
/// rejects the file, the same rule as for a `lib/` entry.
fn nested_manifest_source_path(
    base: &Path,
    entry: &str,
    source_extensions: &[&str],
    is_file: &dyn Fn(&Path) -> bool,
    is_discovered: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let entry_path = plain_relative_path(entry)?;
    let (package_dir, package_json, source) = entry_path
        .ancestors()
        .skip(1)
        .take_while(|dir| !dir.as_os_str().is_empty())
        .find_map(|dir| {
            let manifest = base.join(dir).join("package.json");
            if !is_file(&manifest) {
                return None;
            }
            let package_json = fallow_config::PackageJson::load_inside(base, &manifest).ok()?;
            let source = package_json.source.as_deref()?.to_owned();
            Some((dir, package_json, source))
        })?;
    let source = plain_relative_path(&source)?;
    let in_package = entry_path.strip_prefix(package_dir).ok()?;
    let names_entry = [package_json.main.as_deref(), package_json.module.as_deref()]
        .into_iter()
        .flatten()
        .filter_map(plain_relative_path)
        .any(|field| field == in_package);
    if !names_entry {
        return None;
    }
    let in_output_dir = in_package.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|name| OUTPUT_DIRS.contains(&name))
    });
    if !in_output_dir
        && probed_entry_target(&base.join(&entry_path), source_extensions, is_file)
            .is_some_and(|target| is_discovered(&target))
    {
        return None;
    }
    probed_entry_target(
        &base.join(package_dir).join(source),
        source_extensions,
        is_file,
    )
}

/// Return `path` without `.` segments, or `None` when it has a root, a
/// prefix, or a `..` segment, or no segment at all.
fn plain_relative_path(path: &str) -> Option<PathBuf> {
    let mut plain = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(name) => plain.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!plain.as_os_str().is_empty()).then_some(plain)
}

/// Return the first `index.<ext>` file in the directory `resolved`.
pub fn directory_index_entry(resolved: &Path, source_extensions: &[&str]) -> Option<PathBuf> {
    source_extensions
        .iter()
        .map(|ext| resolved.join(format!("index.{ext}")))
        .find(|candidate| candidate.traced_is_file())
}

/// Return candidate source directories in order of preference.
/// For `dist/esm/tools`, try `src/esm/tools` first, then `src/tools`.
/// A package directory named `build` above `dist` stays in the path.
pub fn output_source_dirs<'a>(
    directory: &'a Path,
    dir_lists: &[&[&str]],
) -> impl Iterator<Item = PathBuf> + use<'a> {
    let is_output = |dir: &Path| {
        dir.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| dir_lists.iter().any(|dirs| dirs.contains(&name)))
    };
    let is_format =
        |name: &std::ffi::OsStr| matches!(name.to_str(), Some("esm" | "cjs" | "es" | "commonjs"));
    let output = directory
        .ancestors()
        .find(|dir| is_output(dir))
        .and_then(|dir| {
            let mut root = dir;
            while root.file_name().is_some_and(is_format)
                && let Some(parent) = root.parent().filter(|parent| is_output(parent))
            {
                root = parent;
            }
            let suffix = directory.strip_prefix(root).ok()?;
            // An absolute import can name a package such as `packages/build`
            // that publishes its files directly under `esm`.
            let package_source = if is_absolute_path_any_platform(directory) && root != dir {
                Some(
                    dir.with_file_name("src")
                        .join(directory.strip_prefix(dir).ok()?),
                )
            } else {
                None
            };
            Some((root, suffix, package_source))
        });
    output
        .into_iter()
        .flat_map(move |(root, suffix, package_source)| {
            let mut parts = suffix.components();
            let flat = parts
                .next()
                .filter(|part| is_format(part.as_os_str()))
                .map(|_| parts.as_path());
            std::iter::once(suffix)
                .chain(flat)
                .map(move |path| root.with_file_name("src").join(path))
                .chain(package_source)
        })
}

/// Map an output entry to a source file with the same stem.
fn output_dir_to_source_path(
    base: &Path,
    entry: &str,
    dirs: &[&str],
    source_extensions: &[&str],
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let entry = Path::new(entry);
    let entry = entry.strip_prefix(".").unwrap_or(entry);
    let file_name = entry.file_name()?.to_str()?;
    let stem = output_source_stem(file_name);
    output_source_dirs(entry.parent()?, &[dirs]).find_map(|dir| {
        let source_dir = base.join(dir);
        let same_stem = source_extensions
            .iter()
            .map(|ext| source_dir.join(format!("{stem}.{ext}")));
        // A copied hand-written declaration keeps its name in `src/`.
        let declaration = is_declaration_file_name(file_name).then(|| source_dir.join(file_name));
        // Bundlers that name an output after its source directory emit
        // `dist/core.mjs` from `src/core/index.ts`.
        let directory_index = source_extensions
            .iter()
            .map(|ext| source_dir.join(stem).join(format!("index.{ext}")));

        same_stem
            .chain(declaration)
            .chain(directory_index)
            .find(|candidate| is_file(candidate))
    })
}

/// Return `true` when `path` ends in a missing-only output directory, such as
/// `./lib`. Such an entry has no file to map to a same-stem source file.
fn is_bare_missing_only_dir(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| MISSING_ONLY_OUTPUT_DIRS.contains(&name))
}

/// Return the file that the filesystem probe finds for `resolved`: the exact
/// file, then an extension variant, then a directory index.
fn probed_entry_target(
    resolved: &Path,
    source_extensions: &[&str],
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if is_file(resolved) {
        return Some(resolved.to_path_buf());
    }
    source_extensions
        .iter()
        .map(|ext| resolved.with_extension(ext))
        .chain(
            source_extensions
                .iter()
                .map(|ext| resolved.join(format!("index.{ext}"))),
        )
        .find(|candidate| is_file(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXTS: &[&str] = &["ts", "tsx", "js"];

    fn write(path: &Path) {
        std::fs::create_dir_all(path.parent().expect("parent directory")).expect("directory");
        std::fs::write(path, "export {};\n").expect("file");
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn nested_output_format_prefers_the_literal_source_path() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let root = dir.path();
        write(&root.join("ui/src/feature.ts"));
        write(&root.join("packages/build/src/feature.ts"));
        write(&root.join("ui/src/esm/feature.ts"));
        for (entry, expected) in [
            ("./ui/dist/esm/feature.js", "ui/src/esm/feature.ts"),
            ("./ui/dist/cjs/esm/feature.cjs", "ui/src/esm/feature.ts"),
            ("./ui/build/cjs/feature.d.cts", "ui/src/feature.ts"),
            ("./ui/dist/commonjs/feature.js", "ui/src/feature.ts"),
            (
                "./packages/build/dist/esm/feature.js",
                "packages/build/src/feature.ts",
            ),
        ] {
            assert_eq!(
                output_entry_to_source_path(root, entry, EXTS, |_| true),
                Some(root.join(expected))
            );
        }
        assert_eq!(
            output_entry_to_source_path(root, "ui/dist/custom/feature.js", EXTS, |_| true),
            None
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn missing_lib_entry_maps_to_source() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/index.ts"));

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./lib/index.mjs", EXTS, |_| true),
            Some(dir.path().join("src/index.ts"))
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn discovered_lib_entry_stays_the_entry() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/index.ts"));
        write(&dir.path().join("lib/index.js"));

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./lib/index.js", EXTS, |_| true),
            None
        );
        assert_eq!(
            output_entry_to_source_path(dir.path(), "./lib/index", EXTS, |_| true),
            None
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn undiscovered_lib_entry_on_disk_maps_to_source() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/index.ts"));
        write(&dir.path().join("lib/index.js"));

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./lib/index.js", EXTS, |_| false),
            Some(dir.path().join("src/index.ts"))
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn discovered_check_runs_only_for_lib_entry_with_source() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("index.js"));
        write(&dir.path().join("lib/other.js"));
        write(&dir.path().join("lib/index.js"));
        write(&dir.path().join("src/index.ts"));
        let calls = std::cell::Cell::new(0);
        let count = |_: &Path| {
            calls.set(calls.get() + 1);
            true
        };

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./index.js", EXTS, count),
            None
        );
        assert_eq!(
            output_entry_to_source_path(dir.path(), "./lib/other.js", EXTS, count),
            None
        );
        assert_eq!(calls.get(), 0, "no lib/ entry with a source file, no check");

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./lib/index.js", EXTS, count),
            None
        );
        assert_eq!(calls.get(), 1);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn bare_lib_entry_does_not_map() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/index.ts"));

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./lib", EXTS, |_| false),
            None
        );
    }

    /// A bundler that names each output after its source directory emits
    /// `dist/core.mjs` from `src/core/index.ts`.
    #[cfg_attr(miri, ignore)]
    #[test]
    fn output_file_maps_to_the_source_directory_index() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/core/index.ts"));

        for entry in ["./dist/core.mjs", "./dist/core.cjs", "dist/core.js"] {
            assert_eq!(
                output_entry_to_source_path(dir.path(), entry, EXTS, |_| true),
                Some(dir.path().join("src/core/index.ts")),
                "{entry}"
            );
        }
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn same_stem_source_file_wins_over_the_directory_index() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/core.ts"));
        write(&dir.path().join("src/core/index.ts"));

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./dist/core.mjs", EXTS, |_| true),
            Some(dir.path().join("src/core.ts"))
        );
    }

    /// The compiler emits `dist/core/index.d.ts` from `src/core/index.ts`.
    #[cfg_attr(miri, ignore)]
    #[test]
    fn declaration_output_maps_to_the_source_without_the_declaration_suffix() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/core/index.ts"));
        write(&dir.path().join("src/feature.port.ts"));

        for (entry, expected) in [
            ("./dist/core/index.d.ts", "src/core/index.ts"),
            ("./dist/core/index.d.mts", "src/core/index.ts"),
            ("./dist/core/index.d.cts", "src/core/index.ts"),
            ("./dist/feature.port.d.ts", "src/feature.port.ts"),
        ] {
            assert_eq!(
                output_entry_to_source_path(dir.path(), entry, EXTS, |_| true),
                Some(dir.path().join(expected)),
                "{entry}"
            );
        }
    }

    /// A package can copy a hand-written declaration file to the output
    /// directory unchanged.
    #[cfg_attr(miri, ignore)]
    #[test]
    fn declaration_output_keeps_a_hand_written_source_declaration() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/types.d.ts"));

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./dist/types.d.ts", EXTS, |_| true),
            Some(dir.path().join("src/types.d.ts"))
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn output_entry_without_a_source_does_not_map() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/other/index.ts"));

        for entry in ["./dist/core.mjs", "./dist/core/index.d.ts"] {
            assert_eq!(
                output_entry_to_source_path(dir.path(), entry, EXTS, |_| true),
                None,
                "{entry}"
            );
        }
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn output_dirs_map_without_the_discovered_check() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/utils.ts"));
        write(&dir.path().join("dist/utils.js"));

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./dist/utils.js", EXTS, |_| true),
            Some(dir.path().join("src/utils.ts"))
        );
    }

    fn write_manifest(path: &Path, json: &str) {
        std::fs::create_dir_all(path.parent().expect("parent directory")).expect("directory");
        std::fs::write(path, json).expect("manifest");
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn nested_manifest_main_maps_to_its_source() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/index.ts"));
        write(&dir.path().join("compat/src/index.js"));
        write_manifest(
            &dir.path().join("compat/package.json"),
            r#"{ "source": "src/index.js", "main": "dist/compat.mjs" }"#,
        );

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./compat/dist/compat.mjs", EXTS, |_| true),
            Some(dir.path().join("compat/src/index.js"))
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn nested_manifest_module_maps_to_its_source() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("hooks/src/main.ts"));
        write_manifest(
            &dir.path().join("hooks/package.json"),
            r#"{ "source": "./src/main.ts", "main": "dist/hooks.cjs", "module": "./dist/hooks.mjs" }"#,
        );

        assert_eq!(
            output_entry_to_source_path(dir.path(), "hooks/dist/hooks.mjs", EXTS, |_| true),
            Some(dir.path().join("hooks/src/main.ts"))
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn nested_manifest_without_a_matching_field_keeps_the_stem_rule() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("sub/src/x.ts"));
        write(&dir.path().join("sub/src/index.js"));
        write_manifest(
            &dir.path().join("sub/package.json"),
            r#"{ "source": "src/index.js", "main": "dist/other.mjs" }"#,
        );

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./sub/dist/x.js", EXTS, |_| true),
            Some(dir.path().join("sub/src/x.ts"))
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn nested_manifest_source_must_stay_in_the_package() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("src/index.js"));
        write_manifest(
            &dir.path().join("sub/package.json"),
            r#"{ "source": "../src/index.js", "main": "dist/x.mjs" }"#,
        );

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./sub/dist/x.mjs", EXTS, |_| true),
            None
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn analyzed_nested_main_outside_output_dirs_stays_the_entry() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("sub/index.js"));
        write(&dir.path().join("sub/src/index.ts"));
        write_manifest(
            &dir.path().join("sub/package.json"),
            r#"{ "source": "src/index.ts", "main": "index.js" }"#,
        );

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./sub/index.js", EXTS, |_| true),
            None
        );
        assert_eq!(
            output_entry_to_source_path(dir.path(), "./sub/index.js", EXTS, |_| false),
            Some(dir.path().join("sub/src/index.ts"))
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn manifest_without_source_does_not_hide_the_package_manifest() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("sub/src/index.ts"));
        write_manifest(
            &dir.path().join("sub/dist/cjs/package.json"),
            r#"{ "type": "commonjs" }"#,
        );
        write_manifest(
            &dir.path().join("sub/package.json"),
            r#"{ "source": "src/index.ts", "main": "dist/cjs/x.js" }"#,
        );

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./sub/dist/cjs/x.js", EXTS, |_| true),
            Some(dir.path().join("sub/src/index.ts"))
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn nested_main_out_of_the_package_names_no_entry() {
        let dir = tempfile::tempdir().expect("temporary directory");
        write(&dir.path().join("sub/src/index.ts"));
        write_manifest(
            &dir.path().join("sub/package.json"),
            r#"{ "source": "src/index.ts", "main": "../sub/dist/x.mjs" }"#,
        );

        assert_eq!(
            output_entry_to_source_path(dir.path(), "./sub/dist/x.mjs", EXTS, |_| true),
            None
        );
    }
}
