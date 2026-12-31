//! `--trace-dependency` agrees with the unused devDependency report on plugin
//! tooling: a dependency the report credits traces as used and names why, and
//! a dependency the report flags traces as unused.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{fixture_path, parse_json, run_fallow, run_fallow_in_root};
use serde_json::{Value, json};

const FIXTURE: &str = "plugin-tooling-credit";
const TYPES_FIXTURE: &str = "types-package-credit";
const CATALOGUE_FIXTURE: &str = "catalogue-cli-credit";
const CATALOGUE_WORKSPACES_FIXTURE: &str = "catalogue-cli-credit-workspaces";
const OWN_PEER_FIXTURE: &str = "dev-dependency-listed-as-own-peer";
const NEAREST_MANIFEST_FIXTURE: &str = "root-dependency-nearest-manifest-credit";
const TYPE_AWARE_FIXTURE: &str = "type-aware-backend-credit";
const PRODUCTION_FIXTURE: &str = "production-dependency-trace-credit";
const OPTIONAL_FIXTURE: &str = "optional-plugin-tooling-with-config";
const JSX_RUNTIME_NEXT_FIXTURE: &str = "jsx-runtime-trace-credit";
const JSX_RUNTIME_TSCONFIG_FIXTURE: &str = "jsx-runtime-tsconfig-trace-credit";
const JSX_RUNTIME_VITEST_FIXTURE: &str = "jsx-runtime-vitest-trace-credit";
const JSX_RUNTIME_WORKSPACE_ISOLATION_FIXTURE: &str = "jsx-runtime-workspace-isolation";
const CONFIG_REFERENCE_FIXTURE: &str = "config-reference-trace-credit";
const CONFIG_PROVIDER_FIXTURE: &str = "config-provider-trace-credit";
const WORKSPACE_LINK_FIXTURE: &str = "workspace-link-trace-credit";
const CONFIG_REQUIREMENT_FIXTURE: &str = "config-requirement-trace-credit";
const IGNORED_WORKSPACE_FIXTURE: &str = "ignored-workspace-trace-credit";
const ICONIFY_FIXTURE: &str = "issue-608-iconify-credits";

fn trace(package: &str) -> Value {
    trace_in(FIXTURE, package)
}

fn trace_in(fixture: &str, package: &str) -> Value {
    parse_json(&run_fallow(
        "dead-code",
        fixture,
        &[
            "--trace-dependency",
            package,
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    ))
}

#[test]
fn a_plugin_config_credit_names_the_config_file() {
    let c8 = trace("c8");
    assert_eq!(c8["is_used"], true, "{c8:#}");
    assert_eq!(
        c8["tooling_credit"],
        json!({ "reason": "plugin-config", "plugin": "c8", "config": ".c8rc.json" }),
        "{c8:#}"
    );
}

#[test]
fn a_plugin_reference_credit_names_the_invoked_package() {
    let companion = trace("ts-mocha");
    assert_eq!(companion["is_used"], true, "{companion:#}");
    assert_eq!(
        companion["tooling_credit"],
        json!({ "reason": "plugin-reference", "plugin": "mocha", "reference": "mocha" }),
        "{companion:#}"
    );
}

#[test]
fn plugin_tooling_without_evidence_names_the_plugin() {
    let karma = trace("karma");
    assert_eq!(karma["is_used"], false, "{karma:#}");
    assert!(karma.get("tooling_credit").is_none(), "{karma:#}");
    assert_eq!(
        karma["tooling_without_evidence"],
        json!(["karma"]),
        "{karma:#}"
    );

    let companion = trace("ts-mocha");
    assert!(
        companion.get("tooling_without_evidence").is_none(),
        "{companion:#}"
    );
}

#[test]
fn a_hook_invocation_traces_as_a_script_reference() {
    let syncpack = trace("syncpack");
    assert_eq!(syncpack["is_used"], true, "{syncpack:#}");
    assert_eq!(syncpack["used_in_scripts"], true, "{syncpack:#}");
    assert!(syncpack.get("tooling_credit").is_none(), "{syncpack:#}");
}

#[test]
fn type_package_credits_name_their_evidence() {
    let node = trace_in(TYPES_FIXTURE, "@types/node");
    assert_eq!(node["is_used"], true, "{node:#}");
    assert_eq!(
        node["tooling_credit"],
        json!({ "reason": "ambient-types" }),
        "{node:#}"
    );

    let react = trace_in(TYPES_FIXTURE, "@types/react");
    assert_eq!(
        react["tooling_credit"],
        json!({ "reason": "types-target", "reference": "react" }),
        "{react:#}"
    );

    let geojson = trace_in(TYPES_FIXTURE, "@types/geojson");
    assert_eq!(
        geojson["tooling_credit"],
        json!({ "reason": "types-target", "reference": "geojson" }),
        "{geojson:#}"
    );

    let ws = trace_in(TYPES_FIXTURE, "@types/ws");
    assert_eq!(
        ws["tooling_credit"],
        json!({ "reason": "types-config" }),
        "{ws:#}"
    );

    let uuid = trace_in(TYPES_FIXTURE, "@types/uuid");
    assert_eq!(uuid["is_used"], false, "{uuid:#}");
    assert!(uuid.get("tooling_credit").is_none(), "{uuid:#}");
}

#[test]
fn catalogue_credits_name_their_evidence() {
    let sass = trace_in(CATALOGUE_FIXTURE, "sass");
    assert_eq!(sass["is_used"], true, "{sass:#}");
    assert_eq!(
        sass["tooling_credit"],
        json!({ "reason": "known-tooling" }),
        "{sass:#}"
    );

    let jscpd = trace_in(CATALOGUE_FIXTURE, "jscpd");
    assert_eq!(
        jscpd["tooling_credit"],
        json!({ "reason": "known-tooling-config", "config": ".jscpd.json" }),
        "{jscpd:#}"
    );

    let lint_staged = trace_in(CATALOGUE_FIXTURE, "lint-staged");
    assert_eq!(lint_staged["is_used"], true, "{lint_staged:#}");

    let tsx = trace_in(CATALOGUE_FIXTURE, "tsx");
    assert_eq!(tsx["is_used"], false, "{tsx:#}");
    assert!(tsx.get("tooling_credit").is_none(), "{tsx:#}");
}

/// A config file or a package.json key in a sibling workspace does not
/// configure a tool that another manifest declares, so the trace gives no
/// credit, as the report does.
#[test]
fn a_sibling_workspace_config_gives_no_catalogue_credit() {
    let madge = trace_in(CATALOGUE_WORKSPACES_FIXTURE, "madge");
    assert_eq!(madge["is_used"], false, "{madge:#}");
    assert!(madge.get("tooling_credit").is_none(), "{madge:#}");
    assert_eq!(madge["unused_in"], json!(["package.json"]), "{madge:#}");

    let jscpd = trace_in(CATALOGUE_WORKSPACES_FIXTURE, "jscpd");
    assert_eq!(jscpd["is_used"], false, "{jscpd:#}");
    assert!(jscpd.get("tooling_credit").is_none(), "{jscpd:#}");
    assert_eq!(
        jscpd["unused_in"],
        json!(["packages/a/package.json"]),
        "{jscpd:#}"
    );
}

/// A devDependency that the same manifest lists as a peer, also only in
/// `peerDependenciesMeta`, is the package's own peer. The trace credits it and
/// names the manifest.
#[test]
fn an_own_peer_credit_names_the_manifest() {
    let react = trace_in(OWN_PEER_FIXTURE, "react");
    assert_eq!(react["is_used"], true, "{react:#}");
    assert_eq!(
        react["tooling_credit"],
        json!({ "reason": "own-peer", "config": "package.json" }),
        "{react:#}"
    );

    let pg = trace_in(OWN_PEER_FIXTURE, "pg");
    assert_eq!(pg["is_used"], true, "{pg:#}");
    assert_eq!(
        pg["tooling_credit"],
        json!({ "reason": "own-peer", "config": "package.json" }),
        "{pg:#}"
    );

    let left_pad = trace_in(OWN_PEER_FIXTURE, "left-pad");
    assert_eq!(left_pad["is_used"], false, "{left_pad:#}");
    assert_eq!(
        left_pad["unused_in"],
        json!(["package.json"]),
        "{left_pad:#}"
    );

    let react_dom = trace_in(OWN_PEER_FIXTURE, "react-dom");
    assert_eq!(react_dom["is_used"], true, "{react_dom:#}");
    assert_eq!(
        react_dom["tooling_credit"],
        json!({ "reason": "own-peer", "config": "packages/lib/package.json" }),
        "{react_dom:#}"
    );

    let is_odd = trace_in(OWN_PEER_FIXTURE, "is-odd");
    assert_eq!(is_odd["is_used"], false, "{is_odd:#}");
    assert_eq!(
        is_odd["unused_in"],
        json!(["packages/lib/package.json"]),
        "{is_odd:#}"
    );
}

/// An import credits the nearest manifest that installs the package. The
/// trace names each manifest that the report flags, also when a file imports
/// the package.
#[test]
fn the_trace_names_each_manifest_the_report_flags() {
    let shared = trace_in(NEAREST_MANIFEST_FIXTURE, "shared-runtime");
    assert_eq!(shared["is_used"], true, "{shared:#}");
    assert_eq!(
        shared["unused_in"],
        json!(["package.json", "packages/tool/package.json"]),
        "{shared:#}"
    );

    let fallback = trace_in(NEAREST_MANIFEST_FIXTURE, "fallback-lib");
    assert_eq!(fallback["is_used"], true, "{fallback:#}");
    assert!(fallback.get("unused_in").is_none(), "{fallback:#}");
}

#[test]
fn the_human_trace_names_each_manifest_the_report_flags() {
    let output = run_fallow(
        "dead-code",
        NEAREST_MANIFEST_FIXTURE,
        &["--trace-dependency", "tool-lib", "--quiet", "--no-cache"],
    );
    assert!(
        output.stderr.contains("Reported unused in:"),
        "{}",
        output.stderr
    );
    assert!(
        output.stderr.contains("-> package.json"),
        "{}",
        output.stderr
    );
}

fn assert_trace_agrees_with_report(fixture: &str) {
    let root = fixture_path(fixture);
    let report = crate::common::parse_analysis(&run_fallow_in_root(
        "dead-code",
        &root,
        &["--format", "json", "--quiet", "--no-cache"],
    ));
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("package.json")).expect("read package.json"),
    )
    .expect("parse package.json");
    let mut any_reported = false;
    for (section, findings) in [
        ("dependencies", "unused_dependencies"),
        ("devDependencies", "unused_dev_dependencies"),
        ("optionalDependencies", "unused_optional_dependencies"),
    ] {
        let reported: Vec<&str> = report[findings]
            .as_array()
            .expect("findings array")
            .iter()
            .map(|dep| dep["package_name"].as_str().expect("package name"))
            .collect();
        any_reported |= !reported.is_empty();
        let Some(declared) = manifest[section].as_object() else {
            continue;
        };
        for name in declared.keys() {
            let traced = trace_in(fixture, name);
            assert_eq!(
                traced["is_used"].as_bool(),
                Some(!reported.contains(&name.as_str())),
                "trace and report disagree on {name} in {section} of {fixture}: reported {reported:?}, trace {traced:#}"
            );
        }
    }
    assert!(any_reported, "the fixture must report something");
}

/// Every declared dependency, devDependency and optional dependency traces as
/// unused exactly when the report flags it.
#[test]
fn the_trace_agrees_with_the_report_for_every_declared_dependency() {
    assert_trace_agrees_with_report(FIXTURE);
    assert_trace_agrees_with_report(TYPES_FIXTURE);
    assert_trace_agrees_with_report(CATALOGUE_FIXTURE);
    assert_trace_agrees_with_report(OWN_PEER_FIXTURE);
    assert_trace_agrees_with_report(PRODUCTION_FIXTURE);
    assert_trace_agrees_with_report(OPTIONAL_FIXTURE);
    assert_trace_agrees_with_report(JSX_RUNTIME_NEXT_FIXTURE);
    assert_trace_agrees_with_report(JSX_RUNTIME_TSCONFIG_FIXTURE);
    assert_trace_agrees_with_report(JSX_RUNTIME_VITEST_FIXTURE);
    assert_trace_agrees_with_report(CONFIG_REFERENCE_FIXTURE);
    assert_trace_agrees_with_report(CONFIG_PROVIDER_FIXTURE);
    assert_trace_agrees_with_report(WORKSPACE_LINK_FIXTURE);
    assert_trace_agrees_with_report(CONFIG_REQUIREMENT_FIXTURE);
    assert_trace_agrees_with_report(IGNORED_WORKSPACE_FIXTURE);
    assert_trace_agrees_with_report(ICONIFY_FIXTURE);
}

/// A package that a plugin config names traces as used, with the plugin and
/// the config file, as the report credits it (issue #6228).
#[test]
fn a_config_reference_names_the_plugin_and_the_config() {
    let tsx = trace_in(CONFIG_REFERENCE_FIXTURE, "tsx");
    assert_eq!(tsx["is_used"], true, "{tsx:#}");
    assert_eq!(
        tsx["tooling_credit"],
        json!({ "reason": "config-reference", "plugin": "mocha", "config": ".mocharc.json" }),
        "{tsx:#}"
    );
    let provider = trace_in(CONFIG_PROVIDER_FIXTURE, "@effect/tsgo");
    assert_eq!(
        provider["tooling_credit"],
        json!({
            "reason": "config-reference",
            "config": "tsconfig.json",
            "reference": "@effect/language-service"
        }),
        "{provider:#}"
    );
}

/// The report credits the tooling of an active plugin in `dependencies`
/// without a config file or a script reference, so the trace names that
/// credit and the declaring manifest (issue #5250).
#[test]
fn a_production_plugin_tooling_dependency_traces_as_used() {
    let kit = trace_in(PRODUCTION_FIXTURE, "@sveltejs/kit");
    assert_eq!(kit["is_used"], true, "{kit:#}");
    assert_eq!(
        kit["tooling_credit"],
        json!({
            "reason": "plugin-dependency",
            "plugin": "sveltekit",
            "config": "package.json"
        }),
        "{kit:#}"
    );
}

/// The report never flags an implicit dependency, such as `react-dom` or an
/// `@types/` package, in `dependencies`, so the trace names that credit.
#[test]
fn an_implicit_production_dependency_traces_as_used() {
    for package in ["react-dom", "@types/node"] {
        let traced = trace_in(PRODUCTION_FIXTURE, package);
        assert_eq!(traced["is_used"], true, "{package}: {traced:#}");
        assert_eq!(
            traced["tooling_credit"],
            json!({ "reason": "implicit-dependency", "config": "package.json" }),
            "{package}: {traced:#}"
        );
    }
}

/// Fallow loads the type-aware backend packages at run time. No script or
/// import names them, so the catalogue credits them by name. See #3873.
#[test]
fn the_type_aware_backend_packages_are_credited_as_tooling() {
    for package in ["tsrs", "fallow-type-aware"] {
        let traced = trace_in(TYPE_AWARE_FIXTURE, package);
        assert_eq!(traced["is_used"], true, "{package}: {traced:#}");
        assert_eq!(
            traced["tooling_credit"],
            json!({ "reason": "known-tooling" }),
            "{package}: {traced:#}"
        );
    }
    assert_trace_agrees_with_report(TYPE_AWARE_FIXTURE);
}

/// The credit names the first importing file in path order, whichever kind
/// of virtual module it imports.
#[test]
fn a_virtual_module_import_credit_takes_the_first_file_in_path_order() {
    let kit = trace_in("sveltekit-project", "@sveltejs/kit");
    assert_eq!(
        kit["tooling_credit"],
        json!({
            "reason": "virtual-module-import",
            "plugin": "sveltekit",
            "config": "src/routes/(app)/(admin)/+layout.server.ts",
            "reference": "./$types"
        }),
        "{kit:#}"
    );
}

/// The automatic JSX runtime credits `react` when a file contains JSX and no
/// runtime pragma, so the trace names the JSX file and the setting that
/// selects the automatic runtime (issue #5738).
#[test]
fn automatic_jsx_runtime_credits_name_the_jsx_file_and_setting() {
    let next_react = trace_in(JSX_RUNTIME_NEXT_FIXTURE, "react");
    assert_eq!(next_react["is_used"], true, "{next_react:#}");
    assert_eq!(
        next_react["tooling_credit"],
        json!({
            "reason": "jsx-runtime",
            "plugin": "nextjs",
            "config": "package.json",
            "reference": "src/app/page.tsx"
        }),
        "{next_react:#}"
    );

    let tsconfig_react = trace_in(JSX_RUNTIME_TSCONFIG_FIXTURE, "react");
    assert_eq!(tsconfig_react["is_used"], true, "{tsconfig_react:#}");
    assert_eq!(
        tsconfig_react["tooling_credit"],
        json!({
            "reason": "jsx-runtime",
            "plugin": "typescript",
            "config": "tsconfig.json",
            "reference": "src/Button.tsx"
        }),
        "{tsconfig_react:#}"
    );

    let vitest_react = trace_in(JSX_RUNTIME_VITEST_FIXTURE, "react");
    assert_eq!(vitest_react["is_used"], true, "{vitest_react:#}");
    assert_eq!(
        vitest_react["tooling_credit"],
        json!({
            "reason": "jsx-runtime",
            "plugin": "vitest",
            "config": "vitest.config.js",
            "reference": "src/widget.test.jsx"
        }),
        "{vitest_react:#}"
    );
}

/// A JSX file in one workspace does not credit an unused `react` declared only
/// in a sibling workspace without JSX.
#[test]
fn a_jsx_file_does_not_credit_a_sibling_workspace_declaration() {
    let react = trace_in(JSX_RUNTIME_WORKSPACE_ISOLATION_FIXTURE, "react");
    assert_eq!(react["is_used"], false, "{react:#}");
    assert!(react.get("tooling_credit").is_none(), "{react:#}");
    assert_eq!(
        react["unused_in"],
        json!(["packages/other/package.json"]),
        "{react:#}"
    );
}

fn write_temp_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().expect("temp project");
    for (relative, content) in files {
        let path = dir.path().join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create parent dirs");
        std::fs::write(&path, content).expect("write fixture file");
    }
    dir
}

/// The compiled code of a component file imports the framework runtime. The
/// trace names the first reachable component in path order. An unreachable
/// component gives no credit, the same as in the unused-dependency report.
#[test]
fn a_component_runtime_credit_names_the_component_file() {
    for (package, extension) in [("vue", "vue"), ("svelte", "svelte")] {
        let manifest = format!(
            r#"{{"name":"component-runtime","private":true,"main":"src/index.ts","dependencies":{{"{package}":"*"}}}}"#
        );
        let component = |name: &str| format!("src/{name}.{extension}");
        let trace_with_entry = |entry: &str| {
            let project = write_temp_project(&[
                ("package.json", &manifest),
                ("src/index.ts", entry),
                (&component("Unreached"), "<p>unreached</p>\n"),
                (&component("Widget"), "<p>widget</p>\n"),
                (&component("Zebra"), "<p>zebra</p>\n"),
            ]);
            parse_json(&run_fallow_in_root(
                "dead-code",
                project.path(),
                &[
                    "--trace-dependency",
                    package,
                    "--format",
                    "json",
                    "--quiet",
                    "--no-cache",
                ],
            ))
        };

        let credited = trace_with_entry(&format!(
            "import Zebra from './Zebra.{extension}';\nimport Widget from './Widget.{extension}';\nconsole.log(Zebra, Widget);\n"
        ));
        assert_eq!(credited["is_used"], true, "{credited:#}");
        assert_eq!(
            credited["tooling_credit"],
            json!({ "reason": "component-runtime", "reference": component("Widget") }),
            "{credited:#}"
        );

        let unused = trace_with_entry("console.log('no component');\n");
        assert_eq!(unused["is_used"], false, "{unused:#}");
        assert!(unused.get("tooling_credit").is_none(), "{unused:#}");
        assert_eq!(unused["unused_in"], json!(["package.json"]), "{unused:#}");
    }
}

/// When Next.js is activated in a workspace manifest while `react` is declared
/// in the root manifest, the credit names the workspace manifest that enabled
/// Next.js, not the root manifest that declares `react`.
#[test]
fn a_nextjs_jsx_runtime_credit_names_the_workspace_manifest_enabling_nextjs() {
    let project = write_temp_project(&[
        (
            "package.json",
            r#"{"name":"root","private":true,"workspaces":["packages/*"],"dependencies":{"react":"^19.0.0"}}"#,
        ),
        (
            "packages/app/package.json",
            r#"{"name":"@fx/app","private":true,"dependencies":{"next":"^15.0.0"}}"#,
        ),
        (
            "packages/app/src/app/page.tsx",
            "export default function Page() { return <main />; }\n",
        ),
    ]);
    let react = parse_json(&run_fallow_in_root(
        "dead-code",
        project.path(),
        &[
            "--trace-dependency",
            "react",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    ));
    assert_eq!(react["is_used"], true, "{react:#}");
    assert_eq!(
        react["tooling_credit"],
        json!({
            "reason": "jsx-runtime",
            "plugin": "nextjs",
            "config": "packages/app/package.json",
            "reference": "packages/app/src/app/page.tsx"
        }),
        "{react:#}"
    );
}

/// A JSX file excluded by `--production` (via a `support`-role entry rule)
/// must not credit `react` in `--trace-dependency`, matching the production
/// unused-dependency report.
#[test]
fn a_production_excluded_jsx_file_does_not_credit_the_runtime_in_trace() {
    let project = write_temp_project(&[
        (
            "package.json",
            r#"{"name":"prod-jsx-support","private":true,"dependencies":{"react":"^19.0.0"}}"#,
        ),
        (
            "tsconfig.json",
            r#"{"compilerOptions":{"jsx":"react-jsx"}}"#,
        ),
        (
            ".fallowrc.json",
            r#"{"entry":["src/index.ts"],"framework":[{"name":"tools","detection":{"type":"fileExists","pattern":"tools/**/*.tsx"},"entryPoints":["tools/**/*.tsx"],"entryPointRole":"support"}]}"#,
        ),
        ("src/index.ts", "export const app = 1;\n"),
        (
            "tools/preview.tsx",
            "export function Preview() { return <div />; }\n",
        ),
    ]);

    // Positive control: without --production, the support JSX file credits react.
    let normal = crate::common::parse_analysis(&run_fallow_in_root(
        "dead-code",
        project.path(),
        &[
            "--trace-dependency",
            "react",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    ));
    assert_eq!(normal["is_used"], true, "{normal:#}");
    assert_eq!(
        normal["tooling_credit"],
        json!({
            "reason": "jsx-runtime",
            "plugin": "typescript",
            "config": "tsconfig.json",
            "reference": "tools/preview.tsx"
        }),
        "{normal:#}"
    );

    // Under --production, the support file is excluded, so report and trace agree it is unused.
    let prod_report = crate::common::parse_analysis(&run_fallow_in_root(
        "dead-code",
        project.path(),
        &["--production", "--format", "json", "--quiet", "--no-cache"],
    ));
    let unused: Vec<&str> = prod_report["unused_dependencies"]
        .as_array()
        .expect("unused_dependencies")
        .iter()
        .map(|dep| dep["package_name"].as_str().expect("package_name"))
        .collect();
    assert_eq!(unused, vec!["react"], "{prod_report:#}");

    let prod_trace = crate::common::parse_analysis(&run_fallow_in_root(
        "dead-code",
        project.path(),
        &[
            "--production",
            "--trace-dependency",
            "react",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    ));
    assert_eq!(prod_trace["is_used"], false, "{prod_trace:#}");
    assert!(prod_trace.get("tooling_credit").is_none(), "{prod_trace:#}");
    assert_eq!(
        prod_trace["unused_in"],
        json!(["package.json"]),
        "{prod_trace:#}"
    );
}

/// When a workspace lists `react` only in `peerDependencies`, the report
/// attributes its JSX credit to that workspace manifest rather than to an
/// ancestor root `dependencies` entry, so the trace must not credit the root
/// declaration either.
#[test]
fn a_peer_only_workspace_manifest_does_not_credit_an_ancestor_runtime_declaration() {
    let project = write_temp_project(&[
        (
            "package.json",
            r#"{"name":"root","private":true,"workspaces":["packages/*"],"dependencies":{"react":"^19.0.0"}}"#,
        ),
        (
            "packages/lib/package.json",
            r#"{"name":"@fx/lib","private":true,"peerDependencies":{"react":">=18"}}"#,
        ),
        (
            "packages/lib/tsconfig.json",
            r#"{"compilerOptions":{"jsx":"react-jsx"}}"#,
        ),
        (
            "packages/lib/src/index.tsx",
            "export function Card() { return <section />; }\n",
        ),
    ]);

    let report = crate::common::parse_analysis(&run_fallow_in_root(
        "dead-code",
        project.path(),
        &["--format", "json", "--quiet", "--no-cache"],
    ));
    let unused: Vec<&str> = report["unused_dependencies"]
        .as_array()
        .expect("unused_dependencies")
        .iter()
        .map(|dep| dep["package_name"].as_str().expect("package_name"))
        .collect();
    assert_eq!(unused, vec!["react"], "{report:#}");

    let trace = crate::common::parse_analysis(&run_fallow_in_root(
        "dead-code",
        project.path(),
        &[
            "--trace-dependency",
            "react",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ],
    ));
    assert_eq!(trace["is_used"], false, "{trace:#}");
    assert!(trace.get("tooling_credit").is_none(), "{trace:#}");
    assert_eq!(trace["unused_in"], json!(["package.json"]), "{trace:#}");
}
