//! Warm equals cold after a change of a link that import resolution crosses.
//!
//! Discovery does not follow a directory link, so a link with another target
//! changes no discovered file (#6955). A file or a link loop can become such a
//! link, and a link inside a package store can change its target.

use std::os::unix::fs::symlink;
use std::path::Path;

use fallow_engine::session::AnalysisSession;

use super::project::Project;

/// What replaces the link at [`Case::path`].
enum Change {
    Remove,
    Link(&'static str),
}

struct Case {
    name: &'static str,
    files: &'static [(&'static str, &'static str)],
    /// The links as path and target.
    links: &'static [(&'static str, &'static str)],
    path: &'static str,
    change: Change,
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

/// The count of resolved specifiers in one warm run. The graph cache is in
/// use when it is zero.
fn resolved_specifiers(project: &Project) -> u64 {
    AnalysisSession::from_resolved_config(project.config(false))
        .expect("session")
        .analyze_dead_code_with_artifacts(false, true)
        .expect("analysis")
        .timings
        .expect("timings")
        .counters
        .resolve_specifier_calls
}

fn remove(path: &Path) {
    if path.is_symlink() || path.is_file() {
        std::fs::remove_file(path).expect("remove link or file");
    } else {
        std::fs::remove_dir_all(path).expect("remove directory");
    }
}

#[test]
fn a_changed_directory_link_gives_the_cache_free_result() {
    let mut stale = Vec::new();
    for case in CASES {
        let project = Project::new(case.files);
        for (path, target) in case.links {
            symlink(target, project.path(path)).expect("link");
        }
        let before = project.observe_warm();
        assert_eq!(before, project.observe_cold(), "{}", case.name);
        assert_eq!(
            resolved_specifiers(&project),
            0,
            "{}: an unchanged project keeps the graph cache",
            case.name
        );

        let path = project.path(case.path);
        remove(&path);
        if let Change::Link(target) = case.change {
            symlink(target, &path).expect("link");
        }
        let cold = project.observe_cold();
        assert_ne!(
            before, cold,
            "{}: the change must change the result",
            case.name
        );
        if project.observe_warm() != cold {
            stale.push(case.name);
        }
    }
    assert!(stale.is_empty(), "stale warm results: {stale:#?}");
}
