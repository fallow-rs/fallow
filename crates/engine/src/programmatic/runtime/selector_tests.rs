use super::*;
use crate::programmatic::ArchitectureFlags;

/// A project with one import cycle and one unused export.
fn architecture_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("src dir");
    write_json(
        root.join("package.json"),
        r#"{"name":"api-architecture","main":"src/index.ts"}"#,
    );
    std::fs::write(
        root.join("src/index.ts"),
        "import { a } from './a';\nconsole.log(a);\n",
    )
    .expect("entry");
    std::fs::write(
        root.join("src/a.ts"),
        "import { b } from './b';\nexport const a = b + 1;\nexport const unusedA = 1;\n",
    )
    .expect("a");
    std::fs::write(
        root.join("src/b.ts"),
        "import { a } from './a';\nexport const b = 1;\nexport const useA = () => a;\n",
    )
    .expect("b");
    project
}

#[test]
fn run_architecture_keeps_only_architecture_findings_and_its_own_envelope() {
    let project = architecture_project();
    let root = project.path();
    let output = run_architecture(&crate::programmatic::ArchitectureOptions {
        analysis: AnalysisOptions {
            explain: true,
            ..analysis_at(root)
        },
        ..crate::programmatic::ArchitectureOptions::default()
    })
    .expect("architecture run");
    let _: &fallow_output::runtime_output::ArchitectureOutput = &output.output;
    assert_eq!(output.results().circular_dependencies.len(), 1);
    assert!(output.results().unused_exports.is_empty());
    assert_eq!(
        output.output.schema_version.0,
        fallow_output::ARCHITECTURE_SCHEMA_VERSION
    );

    let json = crate::programmatic::runtime_json::serialize_architecture_programmatic_json(output)
        .expect("json");
    assert_eq!(json["kind"], "architecture");
    assert_eq!(
        json["schema_version"],
        fallow_output::ARCHITECTURE_SCHEMA_VERSION
    );
    assert_eq!(json["_meta"]["docs"], fallow_output::ARCHITECTURE_DOCS);
    assert!(json["_meta"]["rules"].get("unused-export").is_none());

    let policy_only = run_architecture(&crate::programmatic::ArchitectureOptions {
        analysis: analysis_at(root),
        flags: ArchitectureFlags::POLICY,
        ..crate::programmatic::ArchitectureOptions::default()
    })
    .expect("policy run");
    assert!(policy_only.results().circular_dependencies.is_empty());
}

#[test]
fn architecture_selectors_map_onto_the_dead_code_filters() {
    let all = crate::programmatic::ArchitectureOptions::default().dead_code_filters();
    assert!(
        all.contains(Selector::CircularDeps)
            && all.contains(Selector::ReExportCycles)
            && all.contains(Selector::PackageCycles)
    );
    assert!(all.contains(Selector::BoundaryViolations) && all.contains(Selector::PolicyViolations));
    assert!(!all.contains(Selector::UnusedExports) && !all.contains(Selector::UnusedFiles));

    let cycles = crate::programmatic::ArchitectureOptions {
        flags: ArchitectureFlags::CYCLES,
        ..crate::programmatic::ArchitectureOptions::default()
    }
    .dead_code_filters();
    assert!(
        cycles.contains(Selector::CircularDeps)
            && cycles.contains(Selector::ReExportCycles)
            && cycles.contains(Selector::PackageCycles)
    );
    assert!(
        !cycles.contains(Selector::BoundaryViolations)
            && !cycles.contains(Selector::PolicyViolations)
    );
}

fn requested_rule_off_project(config: &str) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("create src");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"fixture","private":true,"type":"module","main":"src/a.js",
            "dependencies":{"left-pad":"1.3.0"}}"#,
    )
    .expect("write package");
    std::fs::write(
        root.join("src/a.js"),
        "import { b } from './b.js';\nexport const a = b;\n",
    )
    .expect("write a");
    std::fs::write(
        root.join("src/b.js"),
        "import { a } from './a.js';\nexport const b = a;\n",
    )
    .expect("write b");
    std::fs::write(root.join(".fallowrc.json"), config).expect("write config");
    project
}

fn requested_rule_off_entries(json: &serde_json::Value) -> Vec<(String, String)> {
    json["workspace_diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["kind"] == "requested-rule-off")
        .map(|entry| {
            (
                entry["rule"].as_str().unwrap_or_default().to_owned(),
                entry["flag"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

fn requested(rule: &str, flag: &str) -> Vec<(String, String)> {
    vec![(rule.to_owned(), flag.to_owned())]
}

/// The typed route reports the selector that the CLI reports for the same
/// request. The CLI tests hold the same expected values.
#[test]
fn programmatic_dead_code_reports_a_requested_rule_that_is_off_like_the_cli() {
    let project = requested_rule_off_project(
        r#"{"rules":{"unused-dependencies":"off","stale-suppressions":"off",
            "private-type-leaks":"off","require-suppression-reason":"error"}}"#,
    );
    let root = project.path();
    let entries = |selection: Selection<SelectorSet>, production: bool| {
        requested_rule_off_entries(
            &dead_code_json(&DeadCodeOptions {
                analysis: AnalysisOptions {
                    production,
                    production_override: production.then_some(true),
                    ..analysis_at(root)
                },
                selection,
                ..DeadCodeOptions::default()
            })
            .expect("dead-code succeeds"),
        )
    };
    assert!(entries(Selection::Default, false).is_empty());
    assert_eq!(
        entries(
            Selection::Only(SelectorSet::empty().with(Selector::UnusedDeps)),
            false,
        ),
        requested("unused-dependencies", "--unused-deps")
    );
    assert_eq!(
        entries(
            Selection::Only(SelectorSet::empty().with(Selector::UnusedDeps)),
            true,
        ),
        requested("unused-dependencies", "--unused-deps"),
        "production mode stays silent about the two rules it forces off"
    );
    assert_eq!(
        entries(
            Selection::Only(SelectorSet::empty().with(Selector::StaleSuppressions)),
            false,
        ),
        requested("stale-suppressions", "--stale-suppressions")
    );
    assert!(
        entries(
            Selection::Only(SelectorSet::empty().with(Selector::PrivateTypeLeaks)),
            false,
        )
        .is_empty(),
        "the filter turns the rule on"
    );
}

#[test]
fn every_registered_filter_flag_maps_to_itself_on_the_typed_route() {
    for flag in fallow_types::issue_meta::DEAD_CODE_FILTER_FLAGS
        .iter()
        .copied()
    {
        let selector = fallow_types::issue_meta::MCP_ISSUE_TYPE_FLAGS
            .iter()
            .find_map(|&(name, mapped)| (mapped == flag).then_some(name))
            .unwrap_or_else(|| panic!("{flag} has no registry selector"));
        let selected = Selector::from_registry_selector(selector).expect(selector);
        assert_eq!(selected.filter_flag(), Some(flag));
    }
}

#[test]
fn programmatic_family_runners_keep_a_requested_rule_that_is_off() {
    let project = requested_rule_off_project(
        r#"{"rules":{"circular-dependencies":"off","boundary-violation":"off"}}"#,
    );
    let root = project.path();
    let circular = serialize_circular_dependencies_programmatic_json(
        run_circular_dependencies(&DeadCodeOptions {
            analysis: analysis_at(root),
            selection: Selection::Only(SelectorSet::empty().with(Selector::CircularDeps)),
            ..DeadCodeOptions::default()
        })
        .expect("circular run"),
    )
    .expect("circular json");
    assert_eq!(
        requested_rule_off_entries(&circular),
        requested("circular-dependencies", "--circular-deps")
    );
    let boundary = serialize_boundary_violations_programmatic_json(
        run_boundary_violations(&DeadCodeOptions {
            analysis: analysis_at(root),
            selection: Selection::Only(SelectorSet::empty().with(Selector::BoundaryViolations)),
            ..DeadCodeOptions::default()
        })
        .expect("boundary run"),
    )
    .expect("boundary json");
    assert_eq!(
        requested_rule_off_entries(&boundary),
        requested("boundary-violation", "--boundary-violations")
    );
}

#[test]
fn programmatic_architecture_reads_the_selectors_not_the_filters() {
    let project = requested_rule_off_project(r#"{"rules":{"circular-dependencies":"off"}}"#);
    let root = project.path();
    let entries = |cycles: bool| {
        requested_rule_off_entries(
            &crate::programmatic::runtime_json::serialize_architecture_programmatic_json(
                run_architecture(&crate::programmatic::ArchitectureOptions {
                    analysis: analysis_at(root),
                    flags: ArchitectureFlags::empty().with_value(ArchitectureFlags::CYCLES, cycles),
                    ..crate::programmatic::ArchitectureOptions::default()
                })
                .expect("architecture run"),
            )
            .expect("architecture json"),
        )
    };
    assert!(entries(false).is_empty(), "no selector asks for nothing");
    assert_eq!(
        entries(true),
        requested("circular-dependencies", "--cycles")
    );
}

#[test]
fn dead_code_selectors_match_the_host_matrix() {
    for row in &fallow_types::rules::RULES {
        if let Some(id) = row.hosts.api.binding() {
            assert_eq!(Selector::from_id(id), row.selector, "{}", row.code);
        }
    }
}
