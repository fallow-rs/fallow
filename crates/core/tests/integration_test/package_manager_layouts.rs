//! One project gives the same findings in each package manager layout.
//!
//! The repository installs its own packages hoisted, so the other tests and
//! the CI runs do not reach the layouts that link packages from a store
//! (issues #8134 and #8156). Each [`Layout`] writes the directories,
//! links and bin shims that the package manager writes for the same project.
//! The shapes come from installs with pnpm 12.31.0, Bun 1.4.3 and Yarn 4.17.1.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use fallow_types::output_dead_code::ReachabilityCaveat;

use super::common::create_config;

/// The findings of the project in every layout. Each line that names an
/// `idle` package is the positive control for a credit of the same rule.
const EXPECTED: &[&str] = &[
    "unlisted transitive",
    "unused dev eslint-plugin-idle",
    "unused dev idle-cli",
    "unused idle-dep",
    "unused idle-ui-dep",
];

/// Marks a finding of a package with an installed manifest that Fallow did not
/// read (issue #8156).
const INCOMPLETE_PEERS: &str = " (incomplete peers)";

struct Package {
    name: &'static str,
    /// The fields of the manifest after `name` and `version`.
    fields: &'static str,
    /// The source of `index.js`.
    source: &'static str,
    /// The packages that an isolated layout links beside this package.
    beside: &'static [&'static str],
}

const fn package(
    name: &'static str,
    fields: &'static str,
    source: &'static str,
    beside: &'static [&'static str],
) -> Package {
    Package {
        name,
        fields,
        source,
        beside,
    }
}

const PACKAGES: &[Package] = &[
    // `view-core` is listed and not imported: only the peer of `view-dom` uses it.
    package(
        "view-dom",
        r#","main":"index.js","dependencies":{"transitive":"1"},"peerDependencies":{"view-core":"*"}"#,
        "import 'transitive';",
        &["transitive", "view-core"],
    ),
    package("view-core", "", "", &[]),
    package("transitive", r#","main":"index.js""#, "", &[]),
    // `chart-theme` is not listed, so an isolated layout links it only beside
    // `chart`. Its peer `chart-tokens` is listed. Yarn does not install a peer
    // that the project does not list.
    package(
        "chart",
        r#","main":"index.js","peerDependencies":{"chart-theme":"*"}"#,
        "",
        &["chart-theme"],
    ),
    package(
        "chart-theme",
        r#","peerDependencies":{"chart-tokens":"*"}"#,
        "",
        &["chart-tokens"],
    ),
    package("chart-tokens", "", "", &[]),
    package("idle-dep", "", "", &[]),
    // The bin name differs from the package name.
    package("cow-cli", r#","bin":{"moo":"index.js"}"#, "", &[]),
    package("idle-cli", r#","bin":{"idle":"index.js"}"#, "", &[]),
    package("alpha-cli", r#","bin":{"shared":"index.js"}"#, "", &[]),
    package("zeta-cli", r#","bin":{"shared":"index.js"}"#, "", &[]),
    package("eslint", r#","bin":{"eslint":"index.js"}"#, "", &[]),
    // Only the source of the shared config names `eslint-plugin-style`.
    package(
        "eslint-config-team",
        r#","main":"index.js""#,
        "import style from 'eslint-plugin-style';\nexport default [{ plugins: { style } }];",
        &["eslint-plugin-style"],
    ),
    package("eslint-plugin-style", "", "", &[]),
    package("eslint-plugin-idle", "", "", &[]),
    // Used and listed only in the workspace package.
    package(
        "@scope/even",
        r#","main":"index.js","peerDependencies":{"@scope/number":"*"}"#,
        "export default () => true;",
        &["@scope/number"],
    ),
    package("@scope/number", "", "", &[]),
    package("idle-ui-dep", "", "", &[]),
];

const ROOT_DEPENDENCIES: &[&str] = &["view-dom", "view-core", "chart", "chart-tokens", "idle-dep"];
const ROOT_DEV_DEPENDENCIES: &[&str] = &[
    "cow-cli",
    "idle-cli",
    "eslint",
    "eslint-config-team",
    "eslint-plugin-style",
    "eslint-plugin-idle",
];
const SHARED_BIN_PACKAGES: &[&str] = &["alpha-cli", "zeta-cli"];
const UI_DEPENDENCIES: &[&str] = &["@scope/even", "@scope/number", "idle-ui-dep"];
/// The commands in `node_modules/.bin` and the package of each one.
const BINS: &[(&str, &str)] = &[
    ("moo", "cow-cli"),
    ("idle", "idle-cli"),
    ("shared", "alpha-cli"),
    ("eslint", "eslint"),
];

const BUN_HASH: &str = "0123456789abcdef";
const PNPM_HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    /// npm, Bun with `linker = "hoisted"`, and Yarn with
    /// `nodeLinker: node-modules`.
    Hoisted,
    /// pnpm with its default, `virtualStoreType: project`.
    Pnpm,
    /// pnpm with `virtualStoreType: global`.
    PnpmGlobalStore,
    /// Bun with `linker = "isolated"`.
    BunIsolated,
    /// Bun with `linker = "isolated"` and `globalStore = true`.
    BunGlobalStore,
    /// Yarn 4 with `nodeLinker: pnpm`.
    YarnPnpm,
}

const LAYOUTS: &[Layout] = &[
    Layout::Hoisted,
    Layout::Pnpm,
    Layout::PnpmGlobalStore,
    Layout::BunIsolated,
    Layout::BunGlobalStore,
    Layout::YarnPnpm,
];

impl Layout {
    fn expected(self) -> Vec<String> {
        let mut expected: Vec<String> = EXPECTED.iter().map(ToString::to_string).collect();
        if self == Self::YarnPnpm {
            // Nothing that is installed needs `chart-tokens`. `chart-theme` is
            // missing, so the peers of the root package are not complete.
            expected.push("unused chart-tokens".to_owned());
            for finding in &mut expected {
                if finding.starts_with("unused") && finding != "unused idle-ui-dep" {
                    finding.push_str(INCOMPLETE_PEERS);
                }
            }
        } else {
            // Two packages have the bin `shared`, and the command in
            // `node_modules/.bin` starts the one of `alpha-cli`.
            expected.push("unused dev zeta-cli".to_owned());
        }
        expected.sort();
        expected
    }
}

/// The directories of one install. The stores are beside the project.
struct Install {
    layout: Layout,
    root: PathBuf,
    outer: PathBuf,
}

impl Install {
    fn new(layout: Layout, outer: &Path) -> Self {
        Self {
            layout,
            root: outer.join("project"),
            outer: outer.to_path_buf(),
        }
    }

    /// The real directory of an installed package.
    fn package_dir(&self, name: &str) -> PathBuf {
        let modules = self.root.join("node_modules");
        let flat = name.replace('/', "+");
        match self.layout {
            Layout::Hoisted => modules.join(name),
            Layout::Pnpm => modules
                .join(format!(".pnpm/{flat}@1.0.0/node_modules"))
                .join(name),
            Layout::PnpmGlobalStore => {
                let entry = if name.starts_with('@') {
                    name.to_owned()
                } else {
                    format!("@/{name}")
                };
                self.outer
                    .join(format!(
                        "store/v11/links/{entry}/1.0.0/{PNPM_HASH}/node_modules"
                    ))
                    .join(name)
            }
            Layout::BunIsolated => modules
                .join(format!(".bun/{flat}@1.0.0/node_modules"))
                .join(name),
            Layout::BunGlobalStore => self
                .outer
                .join(format!("cache/links/{flat}@1.0.0-{BUN_HASH}/node_modules"))
                .join(name),
            Layout::YarnPnpm => {
                let flat = name.replace('/', "-");
                modules.join(format!(".store/{flat}-npm-1.0.0-0123456789/package"))
            }
        }
    }

    /// The `node_modules` directory that holds the packages beside `name`.
    fn beside_dir(&self, name: &str) -> PathBuf {
        let dir = self.package_dir(name);
        if self.layout == Layout::YarnPnpm {
            return dir.with_file_name("node_modules");
        }
        let depth = name.split('/').count();
        dir.ancestors().nth(depth).unwrap().to_path_buf()
    }

    /// The target of a link from the `node_modules` of the project.
    fn link_target(&self, name: &str) -> PathBuf {
        if self.layout != Layout::BunGlobalStore {
            return self.package_dir(name);
        }
        let entry = format!(".bun/{}@1.0.0", name.replace('/', "+"));
        self.root
            .join("node_modules")
            .join(entry)
            .join("node_modules")
            .join(name)
    }

    fn installs(&self, name: &str) -> bool {
        self.layout != Layout::YarnPnpm || name != "chart-theme"
    }

    fn write_packages(&self) {
        for package in PACKAGES.iter().filter(|p| self.installs(p.name)) {
            let dir = self.package_dir(package.name);
            let manifest = format!(
                r#"{{"name":"{}","version":"1.0.0"{}}}"#,
                package.name, package.fields
            );
            write(&dir.join("package.json"), &manifest);
            write(&dir.join("index.js"), package.source);
            if self.layout != Layout::Hoisted {
                let installed = package.beside.iter();
                for name in installed.filter(|name| self.installs(name)) {
                    let beside = self.beside_dir(package.name).join(name);
                    link(&self.package_dir(name), &beside);
                }
            }
            if self.layout == Layout::BunGlobalStore {
                let entry = self.link_target(package.name);
                let depth = package.name.split('/').count() + 1;
                let stored = dir.ancestors().nth(depth).unwrap();
                link(stored, entry.ancestors().nth(depth).unwrap());
            }
        }
        match self.layout {
            Layout::PnpmGlobalStore => {
                std::fs::create_dir_all(self.outer.join("store/v11/files")).unwrap();
                write(&self.outer.join("store/v11/index.db"), "");
            }
            Layout::BunGlobalStore => {
                write(&self.outer.join("cache/00d14661ecec629f.npm"), "");
            }
            _ => {}
        }
    }

    fn link_dependencies(&self, importer: &Path, names: &[&str]) {
        if self.layout == Layout::Hoisted {
            return;
        }
        for name in names {
            link(
                &self.link_target(name),
                &importer.join("node_modules").join(name),
            );
        }
    }

    /// Yarn with `nodeLinker: pnpm` writes no `node_modules/.bin`.
    fn has_bin_dir(&self) -> bool {
        self.layout != Layout::YarnPnpm
    }

    fn write_bins(&self) {
        let bin = self.root.join("node_modules/.bin");
        for (command, package) in BINS {
            match self.layout {
                Layout::YarnPnpm => {}
                Layout::Hoisted | Layout::BunIsolated | Layout::BunGlobalStore => link(
                    Path::new(&format!("../{package}/index.js")),
                    &bin.join(command),
                ),
                Layout::Pnpm | Layout::PnpmGlobalStore => {
                    let target = self.package_dir(package).join("index.js");
                    let base = if self.layout == Layout::Pnpm {
                        &self.root.join("node_modules")
                    } else {
                        &self.outer
                    };
                    let up = if self.layout == Layout::Pnpm {
                        ".."
                    } else {
                        "../../.."
                    };
                    let relative = target.strip_prefix(base).unwrap();
                    let shim = format!(
                        "#!/bin/sh\nexec node  \"$basedir_abs\"/'{up}/{}' \"$@\"\n# cmd-shim-target={}\n",
                        relative.display(),
                        target.display()
                    );
                    write(&bin.join(command), &shim);
                }
            }
        }
    }

    fn write_project(&self) {
        let mut dev = ROOT_DEV_DEPENDENCIES.to_vec();
        let mut scripts = r#""moo":"moo hello","lint":"eslint .""#.to_owned();
        if self.has_bin_dir() {
            dev.extend(SHARED_BIN_PACKAGES);
            scripts.push_str(r#","shared":"shared run""#);
        }
        let manifest = format!(
            r#"{{"name":"app","private":true,"type":"module","main":"src/index.js","workspaces":["packages/*"],"scripts":{{{scripts}}},"dependencies":{{"@repo/ui":"workspace:*",{}}},"devDependencies":{{{}}}}}"#,
            ranges(ROOT_DEPENDENCIES),
            ranges(&dev)
        );
        write(&self.root.join("package.json"), &manifest);
        write(
            &self.root.join("src/index.js"),
            "import 'view-dom';\nimport 'chart';\nimport 'transitive';\nimport { isEven } from '@repo/ui';\nconsole.log(isEven(2));\n",
        );
        write(
            &self.root.join("eslint.config.js"),
            "import team from 'eslint-config-team';\nexport default [...team];\n",
        );
        let ui = self.root.join("packages/ui");
        write(
            &ui.join("package.json"),
            &format!(
                r#"{{"name":"@repo/ui","type":"module","main":"src/index.js","dependencies":{{{}}}}}"#,
                ranges(UI_DEPENDENCIES)
            ),
        );
        write(
            &ui.join("src/index.js"),
            "import even from '@scope/even';\nexport const isEven = (value) => even(value);\n",
        );
        self.link_dependencies(&self.root, ROOT_DEPENDENCIES);
        self.link_dependencies(&self.root, &dev);
        self.link_dependencies(&ui, UI_DEPENDENCIES);
        link(&ui, &self.root.join("node_modules/@repo/ui"));
    }
}

fn ranges(names: &[&str]) -> String {
    let entries: Vec<_> = names
        .iter()
        .map(|name| format!(r#""{name}":"1.0.0""#))
        .collect();
    entries.join(",")
}

fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn link(target: &Path, link: &Path) {
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(target, link).unwrap();
}

fn caveat(caveats: &[ReachabilityCaveat]) -> &'static str {
    if caveats.contains(&ReachabilityCaveat::IncompletePeerDependencies) {
        INCOMPLETE_PEERS
    } else {
        ""
    }
}

fn findings(root: &Path) -> Vec<String> {
    let results = crate::run(&create_config(root.to_path_buf())).unwrap();
    let mut found = Vec::new();
    for finding in &results.unused_dependencies {
        let caveat = caveat(&finding.reachability_caveats);
        found.push(format!("unused {}{caveat}", finding.dep.package_name));
    }
    for finding in &results.unused_dev_dependencies {
        let caveat = caveat(&finding.reachability_caveats);
        found.push(format!("unused dev {}{caveat}", finding.dep.package_name));
    }
    for finding in &results.unlisted_dependencies {
        found.push(format!("unlisted {}", finding.dep.package_name));
    }
    for finding in &results.unresolved_imports {
        found.push(format!("unresolved {}", finding.import.specifier));
    }
    for finding in &results.unused_files {
        found.push(format!("unused file {}", finding.file.path.display()));
    }
    found.sort();
    found
}

#[test]
fn each_package_manager_layout_gives_the_same_findings() {
    let mut differences = Vec::new();
    for &layout in LAYOUTS {
        let dir = tempfile::tempdir().unwrap();
        let outer = dunce::canonicalize(dir.path()).unwrap();
        let install = Install::new(layout, &outer);
        install.write_packages();
        install.write_project();
        install.write_bins();

        let expected = layout.expected();
        let found = findings(&install.root);
        if found != expected {
            differences.push(format!(
                "{layout:?}: expected {expected:#?}, found {found:#?}"
            ));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
