//! The major version of a package that a directory of the project uses.

use std::path::Path;

use super::project_read::read_project_file;

/// The major version of `package` for the files in `dir`. The installed package
/// of the nearest folder decides, then the version range of the nearest
/// `package.json`. The search stops at `root`.
///
/// An installed package that resolves outside the read scope of `root`, such as
/// a link to a global store, counts as missing. Then the version range decides.
pub fn package_major(package: &str, dir: &Path, root: &Path) -> Option<u64> {
    let mut dir = Some(dir);
    while let Some(current) = dir.filter(|current| current.starts_with(root)) {
        let installed = current
            .join("node_modules")
            .join(package)
            .join("package.json");
        if let Some(version) = read_json(root, &installed)
            .and_then(|json| json.get("version")?.as_str().map(str::to_owned))
        {
            return leading_major(&version);
        }
        if let Some(range) = read_json(root, &current.join("package.json")).and_then(|json| {
            ["devDependencies", "dependencies", "peerDependencies"]
                .iter()
                .find_map(|section| json.get(section)?.get(package)?.as_str().map(str::to_owned))
        }) {
            return leading_major(&range);
        }
        dir = current.parent();
    }
    None
}

fn read_json(root: &Path, path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&read_project_file(root, path)?).ok()
}

/// The first number in a version or a simple range (`5.4.2`, `^5.4`,
/// `~5`, `>=5.0 <6`). `None` for a range without a number, such as
/// `workspace:*` or `latest`.
fn leading_major(text: &str) -> Option<u64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let digits: String = text[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::leading_major;

    #[test]
    fn leading_major_reads_versions_and_ranges() {
        assert_eq!(leading_major("5.4.2"), Some(5));
        assert_eq!(leading_major("^7.0.2"), Some(7));
        assert_eq!(leading_major(">=5.0 <6"), Some(5));
        assert_eq!(leading_major("workspace:*"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_package_outside_the_project_does_not_decide() {
        use super::package_major;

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
