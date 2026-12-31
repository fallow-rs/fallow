//! `duplicate-export` for names that a framework reads through a file that
//! forwards them from another module (issue #8065).

use std::path::Path;

use super::common::create_config;

const PACKAGE_JSON: &str = r#"{"name":"app","private":true,"main":"src/index.ts","dependencies":{"next":"16.0.0","react":"19.0.0"}}"#;

fn write(root: &Path, path: &str, source: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    std::fs::write(path, source).expect("fixture file");
}

/// The duplicate export names of a Next.js project with two modules that
/// export `GET` and `parse`. `src/index.ts` imports both modules.
fn duplicates(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("project");
    let root = dir.path();
    write(root, "package.json", PACKAGE_JSON);
    write(
        root,
        "src/index.ts",
        "import * as a from '../modules/a/route';\nimport * as b from '../modules/b/route';\n\
         console.log(a.GET, a.parse, b.GET, b.parse);\n",
    );
    for module in ["a", "b"] {
        write(
            root,
            &format!("modules/{module}/route.ts"),
            &format!(
                "export const parse = () => '{module}';\nexport const GET = () => new Response(parse());\n"
            ),
        );
    }
    for (path, source) in files {
        write(root, path, source);
    }
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");
    let mut names: Vec<String> = results
        .duplicate_exports
        .iter()
        .map(|finding| finding.export.export_name.clone())
        .collect();
    names.sort();
    names
}

/// `parse` is a name of the project, so it stays a finding.
#[test]
fn a_name_that_a_route_file_forwards_is_not_a_duplicate() {
    assert_eq!(
        duplicates(&[
            (
                "app/api/a/route.ts",
                "export { GET } from '../../../modules/a/route';\n"
            ),
            (
                "app/api/b/route.ts",
                "import { GET } from '../../../modules/b/route';\nexport { GET };\n"
            ),
        ]),
        ["parse"]
    );
}

#[test]
fn a_barrel_between_the_route_file_and_the_module_is_not_a_duplicate() {
    assert_eq!(
        duplicates(&[
            ("modules/a/index.ts", "export { GET } from './route';\n"),
            ("modules/b/index.ts", "export * from './route';\n"),
            (
                "app/api/a/route.ts",
                "export { GET } from '../../../modules/a';\n"
            ),
            (
                "app/api/b/route.ts",
                "export { GET } from '../../../modules/b';\n"
            ),
        ]),
        ["parse"]
    );
}

/// Without a route file, or when the route file renames another export, no
/// framework sets the name `GET` of the modules.
#[test]
fn a_name_that_no_route_file_forwards_stays_a_duplicate() {
    assert_eq!(duplicates(&[]), ["GET", "parse"]);
    assert_eq!(
        duplicates(&[
            (
                "app/api/a/route.ts",
                "export { parse as GET } from '../../../modules/a/route';\n"
            ),
            (
                "app/api/b/route.ts",
                "export { parse as GET } from '../../../modules/b/route';\n"
            ),
        ]),
        ["GET", "parse"]
    );
}
