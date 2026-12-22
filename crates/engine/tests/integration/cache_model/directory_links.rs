//! Warm equals cold after a change of a link that import resolution crosses.
//!
//! Discovery does not follow a directory link, so a link with another target
//! changes no discovered file (#6955). A file or a link loop can become such a
//! link, and a link inside a package store can change its target.

use std::os::unix::fs::symlink;
use std::path::Path;

use super::project::Project;

/// What replaces the link at [`Case::path`].
enum Change<'a> {
    Remove,
    Link(&'a str),
}

struct Case {
    name: &'static str,
    files: &'static [(&'static str, &'static str)],
    /// The links as path and target.
    links: &'static [(&'static str, &'static str)],
    path: &'static str,
    change: Change<'static>,
}

const MANIFEST: (&str, &str) = ("package.json", r#"{"name":"app","main":"src/index.ts"}"#);
const SOURCE: &str = "export const value = 1;\n";

const IMPORT: &[(&str, &str)] = &[
    MANIFEST,
    (
        "src/index.ts",
        "import { value } from '../linked/a';\nconsole.log(value);\n",
    ),
    ("first/a.ts", SOURCE),
    ("second/a.ts", SOURCE),
];

/// The alias comes from a `tsconfig.json` above the project root.
const TSCONFIG_FILES: &[(&str, &str)] = &[
    MANIFEST,
    (
        "../tsconfig.json",
        r#"{"compilerOptions":{"paths":{"@shared/*":["./project/shared/*"]}}}"#,
    ),
    ("tsconfig.json", r#"{"files":["./linked/index.ts"]}"#),
    (
        "src/index.ts",
        "import { value } from '@shared/a';\nconsole.log(value);\n",
    ),
    ("shared/a.ts", SOURCE),
    ("other/keep.txt", ""),
];

const WORKSPACE: &[(&str, &str)] = &[
    (
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    ),
    (
        "packages/app/package.json",
        r#"{"name":"app","main":"index.ts","dependencies":{"@demo/a":"*"}}"#,
    ),
    (
        "packages/app/index.ts",
        "import { value } from '@demo/a';\nconsole.log(value);\n",
    ),
    (
        "packages/a/package.json",
        r#"{"name":"@demo/a","main":"index.ts"}"#,
    ),
    ("packages/a/index.ts", SOURCE),
    (
        "packages/b/package.json",
        r#"{"name":"@demo/b","main":"index.ts"}"#,
    ),
    ("packages/b/index.ts", SOURCE),
    ("node_modules/@demo/keep", ""),
    ("node_modules/.pnpm/a@1/node_modules/@demo/keep", ""),
];

const CASES: &[Case] = &[
    Case {
        name: "import through a link with another target",
        files: IMPORT,
        links: &[("linked", "first")],
        path: "linked",
        change: Change::Link("second"),
    },
    Case {
        name: "import through a removed link",
        files: IMPORT,
        links: &[("linked", "first")],
        path: "linked",
        change: Change::Remove,
    },
    Case {
        name: "import through a chain of links",
        files: IMPORT,
        links: &[("linked", "next"), ("next", "first")],
        path: "next",
        change: Change::Link("second"),
    },
    Case {
        name: "alias through a link",
        files: &[
            MANIFEST,
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"paths":{"@linked/*":["./linked/*"]}}}"#,
            ),
            (
                "src/index.ts",
                "import { value } from '@linked/a';\nconsole.log(value);\n",
            ),
            ("first/a.ts", SOURCE),
            ("second/a.ts", SOURCE),
        ],
        links: &[("linked", "first")],
        path: "linked",
        change: Change::Link("second"),
    },
    Case {
        name: "ignored directory that becomes a link",
        files: &[
            MANIFEST,
            (
                "src/index.ts",
                "import { value } from '../dist/a';\nconsole.log(value);\n",
            ),
            ("dist/a.ts", SOURCE),
            ("first/a.ts", SOURCE),
        ],
        links: &[],
        path: "dist",
        change: Change::Link("first"),
    },
    Case {
        name: "tsconfig files entry through a link with another target",
        files: TSCONFIG_FILES,
        links: &[("linked", "src")],
        path: "linked",
        change: Change::Link("other"),
    },
    Case {
        name: "tsconfig files entry through a removed link",
        files: TSCONFIG_FILES,
        links: &[("linked", "src")],
        path: "linked",
        change: Change::Remove,
    },
    Case {
        name: "workspace package link in node_modules",
        files: WORKSPACE,
        links: &[("node_modules/@demo/a", "../../packages/a")],
        path: "node_modules/@demo/a",
        change: Change::Link("../../packages/b"),
    },
    Case {
        name: "package link inside the pnpm store",
        files: WORKSPACE,
        links: &[
            ("node_modules/@demo/a", "../.pnpm/a@1/node_modules/@demo/a"),
            (
                "node_modules/.pnpm/a@1/node_modules/@demo/a",
                "../../../../../packages/a",
            ),
        ],
        path: "node_modules/.pnpm/a@1/node_modules/@demo/a",
        change: Change::Link("../../../../../packages/b"),
    },
    Case {
        name: "file at the end of a package link in the pnpm store",
        files: &[
            WORKSPACE[0],
            WORKSPACE[1],
            WORKSPACE[2],
            WORKSPACE[3],
            WORKSPACE[4],
            WORKSPACE[5],
            WORKSPACE[6],
            WORKSPACE[7],
            ("node_modules/.pnpm/a@1/node_modules/@demo/a", ""),
        ],
        links: &[("node_modules/@demo/a", "../.pnpm/a@1/node_modules/@demo/a")],
        path: "node_modules/.pnpm/a@1/node_modules/@demo/a",
        change: Change::Link("../../../../../packages/b"),
    },
    Case {
        name: "file in the place of a package subpath",
        files: &[
            WORKSPACE[0],
            WORKSPACE[1],
            (
                "packages/app/index.ts",
                "import { value } from '@demo/a/sub';\nconsole.log(value);\n",
            ),
            WORKSPACE[3],
            WORKSPACE[4],
            WORKSPACE[5],
            WORKSPACE[6],
            (
                "node_modules/@demo/a/package.json",
                r#"{"name":"@demo/a","version":"1.0.0"}"#,
            ),
            ("node_modules/@demo/a/sub", ""),
        ],
        links: &[],
        path: "node_modules/@demo/a/sub",
        change: Change::Link("../../../packages/b"),
    },
    Case {
        name: "import through a link inside a package",
        files: &[
            MANIFEST,
            IMPORT[1],
            ("first/a.ts", SOURCE),
            ("second/a.ts", SOURCE),
            ("node_modules/demo/keep", ""),
        ],
        links: &[
            ("linked", "node_modules/demo/nested"),
            ("node_modules/demo/nested", "../../first"),
        ],
        path: "node_modules/demo/nested",
        change: Change::Link("../../second"),
    },
    Case {
        name: "tsconfig files entry through a link below .yarn",
        files: &[
            MANIFEST,
            TSCONFIG_FILES[1],
            TSCONFIG_FILES[2],
            TSCONFIG_FILES[3],
            ("shared/a.ts", SOURCE),
            ("other/keep.txt", ""),
            (".yarn/keep", ""),
        ],
        links: &[("linked", ".yarn/next"), (".yarn/next", "../src")],
        path: ".yarn/next",
        change: Change::Link("../other"),
    },
    Case {
        name: "import through a file that becomes a link",
        files: &[MANIFEST, IMPORT[1], ("linked", ""), ("first/a.ts", SOURCE)],
        links: &[],
        path: "linked",
        change: Change::Link("first"),
    },
    Case {
        name: "import through a link loop that becomes a link",
        files: IMPORT,
        links: &[("linked", "next"), ("next", "linked")],
        path: "linked",
        change: Change::Link("first"),
    },
    Case {
        name: "tsconfig files entry through a file that becomes a link",
        files: &[
            MANIFEST,
            TSCONFIG_FILES[1],
            TSCONFIG_FILES[2],
            TSCONFIG_FILES[3],
            ("shared/a.ts", SOURCE),
            ("linked", ""),
        ],
        links: &[],
        path: "linked",
        change: Change::Link("src"),
    },
    Case {
        name: "tsconfig files entry through a link loop that becomes a link",
        files: TSCONFIG_FILES,
        links: &[("linked", "next"), ("next", "linked")],
        path: "linked",
        change: Change::Link("src"),
    },
];

fn remove(path: &Path) {
    if path.is_symlink() || path.is_file() {
        std::fs::remove_file(path).expect("remove link or file");
    } else {
        std::fs::remove_dir_all(path).expect("remove directory");
    }
}

/// The entry itself is a link, so no directory above it changes.
const LISTED_LINK_FILES: &[(&str, &str)] = &[
    MANIFEST,
    TSCONFIG_FILES[1],
    (
        "tsconfig.json",
        r#"{"files":["./node_modules/demo/listed"]}"#,
    ),
    TSCONFIG_FILES[3],
    ("shared/a.ts", SOURCE),
    ("node_modules/demo/keep", ""),
];

/// Runs one case, and returns true when the warm run gives a stale result.
fn is_stale(
    name: &str,
    files: &[(&str, &str)],
    links: &[(&str, &str)],
    changed: &str,
    change: &Change<'_>,
) -> bool {
    let project = Project::new(files);
    for (path, target) in links {
        symlink(target, project.path(path)).expect("link");
    }
    let before = project.observe_warm();
    assert_eq!(before, project.observe_cold(), "{name}");
    assert_eq!(
        project.resolved_specifiers(),
        0,
        "{name}: an unchanged project keeps the graph cache"
    );

    let path = project.path(changed);
    if path.symlink_metadata().is_ok() {
        remove(&path);
    }
    if let Change::Link(target) = change {
        symlink(target, &path).expect("link");
    }
    let cold = project.observe_cold();
    assert_ne!(before, cold, "{name}: the change must change the result");
    project.observe_warm() != cold
}

#[test]
fn a_changed_directory_link_gives_the_cache_free_result() {
    let stale: Vec<&str> = CASES
        .iter()
        .filter(|case| is_stale(case.name, case.files, case.links, case.path, &case.change))
        .map(|case| case.name)
        .collect();
    assert!(stale.is_empty(), "stale warm results: {stale:#?}");
}

#[test]
fn a_repaired_link_at_a_tsconfig_files_entry_gives_the_cache_free_result() {
    let listed = "node_modules/demo/listed";
    let repaired = Change::Link("../../src/index.ts");
    for (name, links) in [
        ("dangling link", &[(listed, "missing")][..]),
        (
            "link loop",
            &[(listed, "back"), ("node_modules/demo/back", "listed")],
        ),
    ] {
        assert!(
            !is_stale(name, LISTED_LINK_FILES, links, listed, &repaired),
            "{name}: stale warm result"
        );
    }
}

/// No lockfile changes when a user repairs a path inside an install.
#[test]
fn a_repaired_path_in_an_install_gives_the_cache_free_result() {
    let mut stale = Vec::new();
    for dir in [
        "node_modules",
        "node_modules/demo",
        "node_modules/.pnpm/p/node_modules/demo",
        ".pnpm/p/node_modules/demo",
    ] {
        let broken = format!("{dir}/broken");
        let back = format!("{dir}/back");
        let keep = format!("{dir}/keep");
        let up = "../".repeat(dir.split('/').count());
        let import = format!("import {{ value }} from '../{broken}/a';\nconsole.log(value);\n");
        let tsconfig = format!(r#"{{"files":["./{broken}/index.ts"]}}"#);
        let by_import = [MANIFEST, ("src/index.ts", &*import), ("first/a.ts", SOURCE)];
        let by_tsconfig = [
            MANIFEST,
            TSCONFIG_FILES[1],
            ("tsconfig.json", &*tsconfig),
            TSCONFIG_FILES[3],
            ("shared/a.ts", SOURCE),
        ];
        for (entry, files, target) in [
            ("import", &by_import[..], format!("{up}first")),
            ("tsconfig", &by_tsconfig[..], format!("{up}src")),
        ] {
            let loop_links = [(&*broken, "back"), (&*back, "broken")];
            let dangling = [(&*broken, "missing")];
            for (kind, file, links) in [
                ("file", &*broken, &[][..]),
                ("loop", &*keep, &loop_links[..]),
                ("dangling link", &*keep, &dangling[..]),
            ] {
                let name = format!("{entry}: {kind} at {broken}");
                let files = [files, &[(file, "")]].concat();
                if is_stale(&name, &files, links, &broken, &Change::Link(&target)) {
                    stale.push(name);
                }
            }
        }
    }
    assert!(stale.is_empty(), "stale warm results: {stale:#?}");
}

/// `npm link`, `yarn link` and a manual `ln -s` change no lockfile and no
/// install marker.
#[test]
fn a_new_package_link_in_node_modules_gives_the_cache_free_result() {
    const TARGET: (&str, &str) = ("packages/six/src/sub.ts", SOURCE);
    let manifest = (
        "package.json",
        r#"{"name":"root","private":true,"main":"src/index.ts","workspaces":["packages/*"]}"#,
    );
    let six = (
        "packages/six/package.json",
        r#"{"name":"@w/six","private":true}"#,
    );
    let app = (
        "packages/app/package.json",
        r#"{"name":"app","main":"index.ts"}"#,
    );
    let mut stale = Vec::new();
    for (name, importer, specifier, keep, link, target) in [
        (
            "package",
            "src/index.ts",
            "aliased",
            "node_modules/keep/package.json",
            "node_modules/aliased",
            "../packages/six",
        ),
        (
            "scoped package",
            "src/index.ts",
            "@demo/aliased",
            "node_modules/@demo/keep/package.json",
            "node_modules/@demo/aliased",
            "../../packages/six",
        ),
        (
            "new scope",
            "src/index.ts",
            "@demo/aliased",
            "node_modules/keep/package.json",
            "node_modules/@demo",
            "../scope",
        ),
        (
            "package of a workspace",
            "packages/app/index.ts",
            "aliased",
            "packages/app/node_modules/keep/package.json",
            "packages/app/node_modules/aliased",
            "../../six",
        ),
    ] {
        let import =
            format!("import {{ value }} from '{specifier}/src/sub';\nconsole.log(value);\n");
        let files = [
            manifest,
            six,
            app,
            TARGET,
            ("src/index.ts", "console.log(1);\n"),
            ("packages/app/index.ts", "console.log(1);\n"),
            ("scope/keep.txt", ""),
            (keep, r#"{"name":"keep"}"#),
        ];
        let files: Vec<_> = files
            .into_iter()
            .map(|(path, content)| {
                if path == importer {
                    (path, import.as_str())
                } else {
                    (path, content)
                }
            })
            .collect();
        let links = [("scope/aliased", "../packages/six")];
        if is_stale(name, &files, &links, link, &Change::Link(target)) {
            stale.push(name);
        }
    }
    assert!(stale.is_empty(), "stale warm results: {stale:#?}");
}

/// The resolver checks `foo.css` as a file for an import of `foo`, and as a
/// package directory for an import of `foo.css/theme`.
#[test]
fn a_new_link_of_a_package_named_like_an_extension_probe_gives_the_cache_free_result() {
    const IMPORTS: &str = r##"{"name":"root","private":true,"main":"src/index.ts","workspaces":["packages/*"],"imports":{"#theme":"foo.css/src/sub"}}"##;
    let mut stale = Vec::new();
    for (specifier, neighbor, link, target) in [
        (
            "foo.css/src/sub",
            "foo",
            "node_modules/foo.css",
            "../packages/six",
        ),
        (
            "@demo/foo.css/src/sub",
            "@demo/foo",
            "node_modules/@demo/foo.css",
            "../../packages/six",
        ),
        ("#theme", "foo", "node_modules/foo.css", "../packages/six"),
    ] {
        let importer = format!(
            "import '{neighbor}';\nimport {{ value }} from '{specifier}';\nconsole.log(value);\n"
        );
        let files = [
            ("package.json", IMPORTS),
            (
                "packages/six/package.json",
                r#"{"name":"@w/six","private":true}"#,
            ),
            ("packages/six/src/sub.ts", SOURCE),
            ("src/index.ts", importer.as_str()),
            ("node_modules/@demo/keep/package.json", r#"{"name":"keep"}"#),
        ];
        if is_stale(specifier, &files, &[], link, &Change::Link(target)) {
            stale.push(specifier);
        }
    }
    assert!(stale.is_empty(), "stale warm results: {stale:#?}");
}
