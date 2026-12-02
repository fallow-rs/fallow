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
fn a_tooling_dependency_without_evidence_traces_as_unused() {
    let karma = trace("karma");
    assert_eq!(karma["is_used"], false, "{karma:#}");
    assert!(karma.get("tooling_credit").is_none(), "{karma:#}");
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

/// A devDependency that the same manifest lists in `peerDependencies` is the
/// package's own peer. The trace credits it and names the manifest.
#[test]
fn an_own_peer_credit_names_the_manifest() {
    let react = trace_in(OWN_PEER_FIXTURE, "react");
    assert_eq!(react["is_used"], true, "{react:#}");
    assert_eq!(
        react["tooling_credit"],
        json!({ "reason": "own-peer", "config": "package.json" }),
        "{react:#}"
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
    let report = parse_json(&run_fallow_in_root(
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
}

/// The report flags a plain package in `dependencies` that no file imports,
/// so the production credits do not cover every name in that section.
#[test]
fn a_plain_unused_production_dependency_traces_as_unused() {
    let left_pad = trace_in(PRODUCTION_FIXTURE, "left-pad");
    assert_eq!(left_pad["is_used"], false, "{left_pad:#}");
    assert!(left_pad.get("tooling_credit").is_none(), "{left_pad:#}");
}

/// The report never credits plugin tooling in `optionalDependencies`, also
/// when the plugin finds its own config, so the trace gives no credit there.
#[test]
fn plugin_tooling_only_in_optional_dependencies_traces_as_unused() {
    let kit = trace_in(OPTIONAL_FIXTURE, "@sveltejs/kit");
    assert_eq!(kit["is_used"], false, "{kit:#}");
    assert!(kit.get("tooling_credit").is_none(), "{kit:#}");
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

#[test]
fn the_human_trace_explains_a_production_plugin_tooling_credit() {
    let output = run_fallow(
        "dead-code",
        PRODUCTION_FIXTURE,
        &[
            "--trace-dependency",
            "@sveltejs/kit",
            "--quiet",
            "--no-cache",
        ],
    );
    assert!(
        output.stderr.contains(
            "Credited as tooling of the sveltekit plugin: package.json lists it in dependencies."
        ),
        "{}",
        output.stderr
    );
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

/// The issue fixture has no SvelteKit config, so only the `$app` and
/// `./$types` imports keep `@sveltejs/kit` (issue #5019).
#[test]
fn the_trace_agrees_with_the_report_for_virtual_module_imports() {
    assert_trace_agrees_with_report("sveltekit-project");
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

#[test]
fn a_virtual_module_import_credit_names_the_importing_file() {
    let kit = trace_in("sveltekit-virtual-module-credit", "@sveltejs/kit");
    assert_eq!(kit["is_used"], true, "{kit:#}");
    assert_eq!(
        kit["tooling_credit"],
        json!({
            "reason": "virtual-module-import",
            "plugin": "sveltekit",
            "config": "packages/app/src/routes/+page.svelte",
            "reference": "$app/state"
        }),
        "{kit:#}"
    );
}
