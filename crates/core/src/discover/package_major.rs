//! The major version of a package that a directory of the project uses.

use std::path::Path;

/// The major version of `package` for the files in `dir`. The installed package
/// of the nearest folder decides, then the version range of the nearest
/// `package.json`. The search stops at `root`.
pub fn package_major(package: &str, dir: &Path, root: &Path) -> Option<u64> {
    let mut dir = Some(dir);
    while let Some(current) = dir.filter(|current| current.starts_with(root)) {
        let installed = current
            .join("node_modules")
            .join(package)
            .join("package.json");
        if let Some(version) =
            read_json(&installed).and_then(|json| json.get("version")?.as_str().map(str::to_owned))
        {
            return leading_major(&version);
        }
        if let Some(range) = read_json(&current.join("package.json")).and_then(|json| {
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

fn read_json(path: &Path) -> Option<serde_json::Value> {
    let source = fallow_io::read_guard::read_to_string_bounded(
        path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()?;
    serde_json::from_str(&source).ok()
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
}
