//! The major version of a package that a project uses.

use std::path::Path;

/// The major of `package` for the project in `dir`. The installed version wins
/// over the declared range, and a nearer directory wins over its parents, up to
/// `root`. `None` when neither gives a major.
pub(super) fn package_major(package: &str, dir: &Path, root: &Path) -> Option<u64> {
    let dirs: Vec<&Path> = dir
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .collect();
    let scope = fallow_config::project_scope_base(root);
    dirs.iter()
        .find_map(|dir| installed_major(package, &scope, dir))
        .or_else(|| dirs.iter().find_map(|dir| declared_major(package, dir)))
}

/// The major that is installed below `dir`. The manifest read is bounded and
/// must resolve inside the project scope base `scope`.
fn installed_major(package: &str, scope: &Path, dir: &Path) -> Option<u64> {
    let manifest = dir.join("node_modules").join(package).join("package.json");
    let source = fallow_config::PackageJson::read_source_in_scope(scope, &manifest).ok()?;
    let value: serde_json::Value = serde_json::from_str(&source).ok()?;
    leading_major(value.get("version")?.as_str()?)
}

fn declared_major(package: &str, dir: &Path) -> Option<u64> {
    let pkg = fallow_config::PackageJson::load(&dir.join("package.json")).ok()?;
    let range = [
        &pkg.dependencies,
        &pkg.dev_dependencies,
        &pkg.peer_dependencies,
        &pkg.optional_dependencies,
    ]
    .into_iter()
    .flatten()
    .find_map(|deps| deps.get(package))?;
    range_max_major(package, range)
}

/// The highest major that a version range admits, or `None` when the range
/// has no upper major, such as `>=4`, `*`, `latest` or `catalog:`.
fn range_max_major(package: &str, range: &str) -> Option<u64> {
    let range = range
        .strip_prefix("npm:")
        .and_then(|range| range.strip_prefix(package)?.strip_prefix('@'))
        .unwrap_or(range);
    let mut max = None;
    for alternative in range.split("||") {
        let alternative = alternative.trim();
        if alternative.starts_with('>') {
            return None;
        }
        let major = leading_major(alternative)?;
        max = max.max(Some(major));
    }
    max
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
    fn vitest_range_max_major_reads_the_upper_major() {
        assert_eq!(range_max_major("vitest", "^4.0.0"), Some(4));
        assert_eq!(range_max_major("vitest", "~4.1.11"), Some(4));
        assert_eq!(range_max_major("vitest", "4.x"), Some(4));
        assert_eq!(range_max_major("vitest", "^4.0.0 || ^5.0.0"), Some(5));
        assert_eq!(range_max_major("vitest", "npm:vitest@^3.2.0"), Some(3));
        assert_eq!(range_max_major("vitest", ">=4"), None);
        assert_eq!(range_max_major("vitest", "latest"), None);
        assert_eq!(range_max_major("vitest", "catalog:"), None);
        assert_eq!(range_max_major("vitest", "*"), None);
    }
}
