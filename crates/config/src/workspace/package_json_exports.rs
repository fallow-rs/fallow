//! Walkers over the `exports` map of a `package.json`.

use super::{PackageJson, has_dot_dot_segment, is_plain_dir_name};

impl PackageJson {
    /// Return whether `exports` holds a `"svelte"` condition at any depth.
    #[must_use]
    pub fn has_svelte_export_condition(&self) -> bool {
        self.exports
            .as_ref()
            .is_some_and(exports_has_svelte_condition)
    }

    /// Return whether this manifest declares a Svelte / `svelte-package`
    /// library: a top-level `svelte` field, a `"svelte"` condition inside
    /// `exports`, `@sveltejs/package` in any dependency map, or a
    /// `svelte-package` script.
    #[must_use]
    pub fn is_svelte_package(&self) -> bool {
        if self.svelte.is_some() || self.has_svelte_export_condition() {
            return true;
        }
        if [
            self.dependencies.as_ref(),
            self.dev_dependencies.as_ref(),
            self.peer_dependencies.as_ref(),
            self.optional_dependencies.as_ref(),
        ]
        .into_iter()
        .flatten()
        .any(|deps| deps.contains_key("@sveltejs/package"))
        {
            return true;
        }
        self.scripts
            .as_ref()
            .is_some_and(|scripts| scripts.values().any(|cmd| cmd.contains("svelte-package")))
    }
}

pub(super) fn extract_exports_subdirectories(exports: &serde_json::Value) -> Vec<String> {
    let Some(map) = exports.as_object() else {
        return Vec::new();
    };

    let skip_dirs = ["dist", "build", "out", "esm", "cjs", "lib", "node_modules"];
    let mut dirs = rustc_hash::FxHashSet::default();

    for key in map.keys().filter(|key| !has_dot_dot_segment(key)) {
        // A subpath key starts with `./`. The first segment must be one plain
        // directory name: no `\`, no `:`, and not empty.
        let Some(stripped) = key.strip_prefix("./") else {
            continue;
        };
        if let Some(first_segment) = stripped.split('/').next()
            && is_plain_dir_name(first_segment)
            && first_segment != "package.json"
            && !skip_dirs.contains(&first_segment)
        {
            dirs.insert(first_segment.to_owned());
        }
    }

    dirs.into_iter().collect()
}

fn exports_has_svelte_condition(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => map
            .iter()
            .any(|(key, val)| key == "svelte" || exports_has_svelte_condition(val)),
        serde_json::Value::Array(items) => items.iter().any(exports_has_svelte_condition),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::PackageJson;

    #[test]
    fn is_svelte_package_detects_manifest_signals() {
        let from_exports: PackageJson = serde_json::from_str(
            r#"{"name":"@acme/ui","exports":{".":{"types":"./dist/index.d.ts","svelte":"./dist/index.js"}}}"#,
        )
        .unwrap();
        assert!(from_exports.is_svelte_package());

        let from_top_level: PackageJson =
            serde_json::from_str(r#"{"name":"@acme/ui","svelte":"./dist/index.js"}"#).unwrap();
        assert_eq!(from_top_level.svelte.as_deref(), Some("./dist/index.js"));
        assert!(from_top_level.is_svelte_package());

        let from_dev_dep: PackageJson = serde_json::from_str(
            r#"{"name":"@acme/ui","devDependencies":{"@sveltejs/package":"^2.0.0"}}"#,
        )
        .unwrap();
        assert!(from_dev_dep.is_svelte_package());

        let from_script: PackageJson = serde_json::from_str(
            r#"{"name":"@acme/ui","scripts":{"package":"svelte-package -o dist"}}"#,
        )
        .unwrap();
        assert!(from_script.is_svelte_package());

        let plain: PackageJson = serde_json::from_str(
            r#"{"name":"@acme/plain","exports":{".":{"import":"./dist/index.js"}}}"#,
        )
        .unwrap();
        assert!(!plain.is_svelte_package());
    }
}
