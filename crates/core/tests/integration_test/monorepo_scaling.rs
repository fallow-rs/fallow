//! End-to-end accuracy test for a synthetic Nx-style monorepo.
//!
//! Combines two historical monorepo shapes in one pipeline run:
//! - Issue #8183: each package has a `project.json` and a `tsconfig.json` that
//!   extends a shared `tsconfig.base.json` containing all workspace `paths`.
//! - Issue #5196: each package enables the Next.js plugin, duplicating
//!   workspace-prefixed `used_exports` rules across every package.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use crate::common::{analyze, create_config};

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Build an offline Nx-style monorepo with `package_count` packages.
///
/// Every package has:
/// - `project.json` and `package.json` with `next` in `devDependencies`;
/// - `tsconfig.json` extending `../../tsconfig.base.json` with all `N` path aliases;
/// - `app/page.tsx` exporting Next.js `default` and `metadata` plus an unused
///   `deadPageHelper` positive control;
/// - `src/lib.ts` exporting `liveValue` (imported through the inherited alias)
///   and an unused `deadLibHelper` positive control;
/// - `src/use.ts` importing the next package through its inherited alias.
fn build_nx_next_monorepo(root: &Path, package_count: usize) {
    write(
        root,
        "package.json",
        r#"{"name":"mono-scale","private":true,"main":"main.ts","workspaces":["libs/*"]}"#,
    );

    let mut paths_entries = Vec::with_capacity(package_count);
    let mut main_imports = String::new();
    for i in 0..package_count {
        paths_entries.push(format!(
            r#"      "@mono/pkg-{i:03}": ["libs/pkg-{i:03}/src/lib.ts"]"#
        ));
        writeln!(&mut main_imports, "import './libs/pkg-{i:03}/src/use';").unwrap();
    }
    write(root, "main.ts", &main_imports);
    write(
        root,
        "tsconfig.base.json",
        &format!(
            "{{\n  \"compilerOptions\": {{\n    \"baseUrl\": \".\",\n    \"paths\": {{\n{}\n    }}\n  }}\n}}\n",
            paths_entries.join(",\n")
        ),
    );

    for i in 0..package_count {
        let dir = format!("libs/pkg-{i:03}");
        let next = (i + 1) % package_count;
        write(
            root,
            &format!("{dir}/project.json"),
            &format!(r#"{{"name":"pkg-{i:03}","root":"{dir}","sourceRoot":"{dir}/src"}}"#),
        );
        write(
            root,
            &format!("{dir}/package.json"),
            &format!(
                r#"{{"name":"@mono/pkg-{i:03}","private":true,"devDependencies":{{"next":"^15.0.0"}}}}"#
            ),
        );
        write(
            root,
            &format!("{dir}/tsconfig.json"),
            r#"{"extends":"../../tsconfig.base.json","compilerOptions":{"jsx":"preserve"}}"#,
        );
        write(
            root,
            &format!("{dir}/app/page.tsx"),
            &format!(
                "export const metadata = {{ title: 'Pkg {i:03}' }};\n\
                 export default function Page() {{ return {i}; }}\n\
                 export const deadPageHelper = {i};\n"
            ),
        );
        write(
            root,
            &format!("{dir}/src/lib.ts"),
            &format!(
                "export const liveValue = {i};\n\
                 export const deadLibHelper = {i};\n"
            ),
        );
        write(
            root,
            &format!("{dir}/src/use.ts"),
            &format!(
                "import {{ liveValue }} from '@mono/pkg-{next:03}';\n\
                 console.log(liveValue);\n"
            ),
        );
    }
}

#[test]
fn nx_monorepo_with_inherited_aliases_and_plugin_used_exports_stays_accurate() {
    const PACKAGES: usize = 40;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    build_nx_next_monorepo(root, PACKAGES);

    let config = create_config(root.to_path_buf());
    let results = analyze(&config).unwrap();

    assert!(
        results.unresolved_imports.is_empty(),
        "every inherited tsconfig alias must resolve: {:?}",
        results.unresolved_imports
    );
    assert!(
        results.unused_files.is_empty(),
        "all workspace files and Next.js pages must be reachable: {:?}",
        results.unused_files
    );

    let actual_unused: BTreeSet<(String, String)> = results
        .unused_exports
        .iter()
        .map(|item| {
            let rel = item
                .export
                .path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (rel, item.export.export_name.clone())
        })
        .collect();

    let mut expected_unused = BTreeSet::new();
    for i in 0..PACKAGES {
        expected_unused.insert((
            format!("libs/pkg-{i:03}/app/page.tsx"),
            "deadPageHelper".to_string(),
        ));
        expected_unused.insert((
            format!("libs/pkg-{i:03}/src/lib.ts"),
            "deadLibHelper".to_string(),
        ));
    }

    assert_eq!(
        actual_unused, expected_unused,
        "Next.js default/metadata and alias-imported liveValue must be credited while dead helpers stay reported"
    );
}
