//! The major version of a package that a project uses.

use std::path::Path;

/// The major of `package` for the project in `dir`. The installed version wins
/// over the declared range, and a nearer directory wins over its parents, up to
/// `root`. `None` when neither gives a major.
pub fn package_major(package: &str, dir: &Path, root: &Path) -> Option<u64> {
    let dirs: Vec<&Path> = dir
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .collect();
    let scope = fallow_config::project_scope_base(root);
    dirs.iter()
        .find_map(|dir| installed_major(package, &scope, dir))
        .or_else(|| dirs.iter().find_map(|dir| declared_major(package, dir)))
}

/// Whether the files in `dir` use a Vue that renders `<tr is="Row">` as a
/// component. Vue 3 does not. Vue 2 and the `@vue/compat` build of Vue 3 do.
/// `true` when the version is unknown.
pub fn vue_renders_native_is(dir: &Path, root: &Path) -> bool {
    let uses_compat = dir
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .any(|dir| {
            declared_range(VUE_COMPAT, dir).is_some()
                || declared_range("vue", dir).is_some_and(|range| range.contains(VUE_COMPAT))
        });
    // A Nuxt project gets Vue from Nuxt, and Nuxt 3 is the first with Vue 3.
    uses_compat
        || !["vue", "nuxt"]
            .iter()
            .any(|package| package_major_is_at_least(package, dir, root, 3))
}

const VUE_COMPAT: &str = "@vue/compat";

/// Whether each version of `package` that the files in `dir` can use has at
/// least the major `major`. `false` when the version is unknown.
pub(super) fn package_major_is_at_least(
    package: &str,
    dir: &Path,
    root: &Path,
    major: u64,
) -> bool {
    let dirs: Vec<&Path> = dir
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .collect();
    let scope = fallow_config::project_scope_base(root);
    let version = dirs
        .iter()
        .find_map(|dir| installed_version(&scope, dir, package))
        .or_else(|| dirs.iter().find_map(|dir| declared_range(package, dir)));
    version.is_some_and(|range| range_starts_at(&range, major))
}

/// Whether each alternative of a version range has a lower bound with at least
/// the major `major`. A range without a lower bound, such as `<4`, has not.
pub(super) fn range_starts_at(range: &str, major: u64) -> bool {
    range.split("||").all(|part| {
        let part = part.trim();
        // `npm:other-name@^4.0.0` and `workspace:^4.0.0`.
        let part = part.rsplit_once('@').map_or(part, |(_, version)| version);
        let part = part.strip_prefix("workspace:").unwrap_or(part);
        let version = part.trim_start_matches(['^', '~', '=', '>', 'v', ' ']);
        version.starts_with(|c: char| c.is_ascii_digit())
            && leading_major(version).is_some_and(|lowest| lowest >= major)
    })
}

fn installed_major(package: &str, scope: &Path, dir: &Path) -> Option<u64> {
    leading_major(&installed_version(scope, dir, package)?)
}

/// The version of the package that is installed below `dir`. The manifest
/// read is bounded and must resolve inside the project scope base `scope`.
pub(super) fn installed_version(scope: &Path, dir: &Path, package: &str) -> Option<String> {
    let manifest = dir.join("node_modules").join(package).join("package.json");
    let Ok(source) = fallow_config::PackageJson::read_source_in_scope(scope, &manifest) else {
        crate::discover::project_read::record_traced_missing(&manifest);
        return None;
    };
    crate::discover::project_read::record_traced_file_bytes(&manifest, source.as_bytes());
    let value: serde_json::Value = serde_json::from_str(&source).ok()?;
    Some(value.get("version")?.as_str()?.to_owned())
}

fn declared_major(package: &str, dir: &Path) -> Option<u64> {
    let range = declared_range(package, dir)?;
    range_max_major(package, &range)
}

fn declared_range(package: &str, dir: &Path) -> Option<String> {
    let manifest = dir.join("package.json");
    let Ok(pkg) = fallow_config::PackageJson::load(&manifest) else {
        crate::discover::project_read::record_traced_missing(&manifest);
        return None;
    };
    crate::discover::project_read::record_traced_file(&manifest);
    [
        &pkg.dependencies,
        &pkg.dev_dependencies,
        &pkg.peer_dependencies,
        &pkg.optional_dependencies,
    ]
    .into_iter()
    .flatten()
    .find_map(|deps| deps.get(package).cloned())
}

/// The highest major that a version range admits, or `None` when the range
/// has no upper major, such as `>=4`, `*`, `latest` or `catalog:`.
pub(super) fn range_max_major(package: &str, range: &str) -> Option<u64> {
    let range = range
        .strip_prefix("npm:")
        .and_then(|range| range.strip_prefix(package)?.strip_prefix('@'))
        .unwrap_or(range);
    let mut max = None;
    for alternative in range.split("||") {
        let alternative = alternative.trim();
        // A hyphen range such as `3 - 5` includes its second version.
        let alternative = alternative.rsplit(" - ").next().unwrap_or(alternative);
        let upper = match alternative.split_once('<') {
            Some((lower, bound)) => {
                let upper = upper_bound_major(bound)?;
                let next = upper.saturating_add(1);
                Some(if is_prerelease_of_major(lower, next) {
                    next
                } else {
                    upper
                })
            }
            None => None,
        };
        let major = if alternative.starts_with(['>', '<']) {
            upper?
        } else {
            let major = leading_major(alternative)?;
            upper.map_or(major, |upper| major.min(upper))
        };
        max = max.max(Some(major));
    }
    max
}

/// The highest major below the bound of a `<` comparator, given the text after
/// the `<`: 5 for `<6`, 6 for `<6.2` and for `<=6`.
fn upper_bound_major(bound: &str) -> Option<u64> {
    let (bound, inclusive) = bound
        .strip_prefix('=')
        .map_or((bound, false), |bound| (bound, true));
    let version = bound.trim_start().split([' ', '-', '+']).next()?;
    let major = leading_major(version)?;
    let starts_a_major = version
        .split('.')
        .skip(1)
        .all(|part| matches!(part, "0" | "x" | "X" | "*"));
    if inclusive || !starts_a_major {
        return Some(major);
    }
    major.checked_sub(1)
}

/// Whether the lower bound of a range is a prerelease of `major`.0.0. npm then
/// admits only prereleases of that major: `>=5.0.0-alpha.0 <5.0.0` admits
/// `5.0.0-beta.1` and no release of 4.
fn is_prerelease_of_major(lower: &str, major: u64) -> bool {
    lower
        .trim_start_matches(['>', '^', '~', '=', 'v', ' '])
        .starts_with(&format!("{major}.0.0-"))
}

/// The major of a version or of a `^`, `~`, `=` or `v` prefixed range.
fn leading_major(version: &str) -> Option<u64> {
    let digits: String = version
        .trim_start_matches(['^', '~', '=', 'v', ' '])
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_starts_at_a_major_only_with_a_lower_bound() {
        for range in [
            "4.1.0",
            "^4",
            ">= 4.0 <6",
            "^5 || ^4.1",
            "npm:fork@~4.2",
            "workspace:^4.0.0",
        ] {
            assert!(range_starts_at(range, 4), "{range}");
        }
        for range in [
            "^3.4", "<4", "<=4.0", "^4 || ^3", "latest", "*", "npm:fork", "catalog:", "",
        ] {
            assert!(!range_starts_at(range, 4), "{range}");
        }
    }

    #[test]
    fn vitest_range_max_major_reads_the_upper_major() {
        assert_eq!(range_max_major("vitest", "^4.0.0"), Some(4));
        assert_eq!(range_max_major("vitest", "~4.1.11"), Some(4));
        assert_eq!(range_max_major("vitest", "4.x"), Some(4));
        assert_eq!(range_max_major("vitest", "^4.0.0 || ^5.0.0"), Some(5));
        assert_eq!(range_max_major("vitest", "npm:vitest@^3.2.0"), Some(3));
        assert_eq!(range_max_major("vitest", ">=3 <4"), Some(3));
        assert_eq!(range_max_major("vitest", ">=3.1.0 <4.0.0-0"), Some(3));
        assert_eq!(range_max_major("vitest", ">=3 <4.2.0"), Some(4));
        assert_eq!(range_max_major("vitest", ">= 3 <= 4"), Some(4));
        assert_eq!(range_max_major("vitest", ">=4.0.0 <5.0.0"), Some(4));
        assert_eq!(range_max_major("vitest", ">=4.0.0-beta.1 <5.0.0"), Some(4));
        assert_eq!(range_max_major("vitest", ">=5.0.0-alpha.0 <5.0.0"), Some(5));
        assert_eq!(
            range_max_major("vitest", "^5.0.0-alpha.0 <5.0.0-rc.1"),
            Some(5)
        );
        assert_eq!(range_max_major("vitest", "^3.2.0 <5"), Some(3));
        assert_eq!(range_max_major("vitest", "3 - 5"), Some(5));
        assert_eq!(range_max_major("vitest", "^2 || 3.1 - 4.2.0"), Some(4));
        assert_eq!(range_max_major("vitest", "^3.0.0 || >=4"), None);
        assert_eq!(range_max_major("vitest", ">=4"), None);
        assert_eq!(range_max_major("vitest", "latest"), None);
        assert_eq!(range_max_major("vitest", "catalog:"), None);
        assert_eq!(range_max_major("vitest", "*"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_package_outside_the_project_does_not_decide() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("app");
        let write = |path: &str, text: &str| {
            let path = temp.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "app/package.json",
            r#"{"dependencies":{"inside":"^3.0.0","outside":"^3.0.0"}}"#,
        );
        for package in ["app/node_modules/.store/inside", "store/outside"] {
            write(&format!("{package}/package.json"), r#"{"version":"4.0.0"}"#);
            let target = temp.path().join(package);
            let link = root.join("node_modules").join(target.file_name().unwrap());
            std::os::unix::fs::symlink(target, link).unwrap();
        }

        assert_eq!(package_major("inside", &root, &root), Some(4));
        assert_eq!(package_major("outside", &root, &root), Some(3));
    }
}
