//! Fixed-project positive controls for config, architecture, package
//! baselines, audit options and auxiliary commands.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::{Value, json};

use crate::invariants;
use crate::keys::{AuditKeys, FindingKey, KeySet, audit_keys, combined_keys, envelope_keys};
use crate::model::Materialized;
use crate::surfaces::{
    Analysis, McpPath, Scope, api_audit_with_options, api_decision_surface, api_envelope,
    api_feature_flags, api_keys, architecture_envelopes, architecture_keys, cli_analysis_envelope,
    cli_audit, cli_audit_with_args, cli_envelope, cli_keys, cli_save_baseline, mcp_audit,
    mcp_audit_with_args, mcp_bin, mcp_envelope, run_cli,
};
use crate::{
    BASE_REF, Project, all_surfaces, fixed_model, ids_sound_and_equal, lsp, lsp_counts_agree,
    lsp_counts_agree_with_options, save_baselines, surface_ids, with_server, with_typed_server,
    write_empty_dead_code_baseline,
};

// A command such as plugin-check can contain a retired command name.
#[test]
fn retired_commands_are_absent_from_the_cli_reference() {
    const RETIRED_COMMANDS: &[&str] = &[
        "check",
        "dupes",
        "review",
        "setup-hooks",
        "config-schema",
        "plugin-schema",
        "rule-pack-schema",
        "trace-error",
        "audit-cache",
    ];
    let output = crate::common::run_fallow_raw(&[
        "schema",
        "--cli-reference",
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let reference = crate::common::parse_json(&output);
    let commands = reference["commands"].as_array().unwrap();
    assert!(
        commands
            .iter()
            .any(|command| command["name"] == "dead-code")
    );
    for command in commands {
        let aliases = command["aliases"].as_array().unwrap();
        for name in std::iter::once(&command["name"]).chain(aliases) {
            let name = name.as_str().unwrap();
            assert!(
                !RETIRED_COMMANDS.contains(&name),
                "CLI exposes the retired command {name}"
            );
        }
    }
}

/// A fixed project that yields findings in every domain, so an empty key set
/// from a broken normalizer cannot pass as agreement. The same project also
/// proves that baselines and suppression comments remove findings: without
/// that proof, a run that ignores both would pass every I6 subset check.
#[test]
fn harness_sees_findings_in_every_domain() {
    let project = Project::new(&fixed_model(false), true);
    for analysis in Analysis::ALL {
        let keys = cli_keys(analysis, &project.root, &Scope::default(), None);
        assert!(
            !keys.is_empty(),
            "{analysis:?} reported no findings on the fixed project"
        );
        let api = api_keys(analysis, &project.root, &Scope::default());
        assert_eq!(
            keys, api,
            "{analysis:?} CLI and fallow_engine differ on the fixed project"
        );
    }
    for args in [
        vec![],
        vec![
            "audit".to_string(),
            "--base".to_string(),
            BASE_REF.to_string(),
        ],
    ] {
        let envelope = cli_envelope(&run_cli(&project.root, &args));
        assert!(
            !envelope_keys(&envelope).is_empty(),
            "the normalizer for {:?} saw no findings on the fixed project",
            envelope["kind"]
        );
    }
    assert_full_baseline_removes_findings(&project, &Analysis::ALL);
    assert_suppressions_remove_findings(&project);
}

/// Positive control of I6 for `architecture`. The comments of the generated
/// projects name no architecture rule, so this control has one that does.
#[test]
fn i6_control_baseline_and_suppression_remove_architecture_findings() {
    let with_first_line = |line: &str| {
        let mut files = all_architecture_kinds_files();
        files
            .head
            .entry("packages/a/src/cycle-a.ts".to_string())
            .and_modify(|source| *source = format!("{line}\n{source}"));
        Project::from_head_files(files)
    };
    let plain = with_first_line("// drift fixture line");
    assert_full_baseline_removes_findings(&plain, &[Analysis::Architecture]);

    let keys = |project: &Project| {
        cli_keys(
            Analysis::Architecture,
            &project.root,
            &Scope::default(),
            None,
        )
    };
    let without = keys(&plain);
    let with = keys(&with_first_line(
        "// fallow-ignore-file circular-dependency",
    ));
    let removed: Vec<(&str, &str)> = without
        .difference(&with)
        .map(|key| (key.kind.as_str(), key.path.as_str()))
        .collect();
    assert_eq!(
        removed,
        [(
            "circular_dependencies",
            "packages/a/src/cycle-a.ts -> packages/a/src/cycle-b.ts"
        )],
        "the comment must remove the import cycle and no other finding"
    );
    assert!(
        with.is_subset(&without),
        "the comment added a finding\n{}",
        invariants::diff("plain comment", &without, "suppression comment", &with)
    );
}

/// Baseline half of the I6 positive control.
fn assert_full_baseline_removes_findings(project: &Project, analyses: &[Analysis]) {
    let unscoped = Scope::default();
    for &analysis in analyses {
        let full = project
            .scratch
            .join(format!("{}-control.json", analysis.cli_command()));
        cli_save_baseline(analysis, &project.root, &full);
        let without = cli_keys(analysis, &project.root, &unscoped, None);
        let with = cli_keys(analysis, &project.root, &unscoped, Some(&full));
        assert!(
            with.is_subset(&without) && with.len() < without.len(),
            "baseline half of I6: a full {analysis:?} baseline removed no finding\n{}",
            invariants::diff("no baseline", &without, "full baseline", &with)
        );
        assert!(
            with.is_empty(),
            "baseline half of I6: a full {analysis:?} baseline kept findings\n{}",
            crate::keys::render(&with)
        );
    }
}

/// Suppression half of the I6 positive control.
fn assert_suppressions_remove_findings(plain: &Project) {
    let suppressed = Project::new_without_git(&fixed_model(true), true);
    let unscoped = Scope::default();
    for analysis in Analysis::ALL {
        let without = cli_keys(analysis, &plain.root, &unscoped, None);
        let with = invariants::without_suppression_reports(&cli_keys(
            analysis,
            &suppressed.root,
            &unscoped,
            None,
        ));
        assert_suppressed_keys_removed(&format!("{analysis:?}"), analysis, &without, &with);
    }
    let combined = |project: &Project| combined_keys(&cli_envelope(&run_cli(&project.root, &[])));
    let without = combined(plain);
    let with = combined(&suppressed);
    for (analysis, without, with) in [
        (Analysis::DeadCode, &without.dead_code, &with.dead_code),
        (
            Analysis::Duplication,
            &without.duplication,
            &with.duplication,
        ),
        (Analysis::Health, &without.health, &with.health),
    ] {
        let with = invariants::without_suppression_reports(with);
        assert_suppressed_keys_removed(&format!("combined {analysis:?}"), analysis, without, &with);
    }
}

fn assert_suppressed_keys_removed(
    context: &str,
    analysis: Analysis,
    without: &KeySet,
    with: &KeySet,
) {
    assert!(
        with.is_subset(without),
        "suppression half of I6: suppression comments added {context} findings\n{}",
        invariants::diff("plain comments", without, "suppression comments", with)
    );
    let marked = suppressed_keys(analysis);
    let unexpected: KeySet = without
        .difference(with)
        .filter(|key| !marked.iter().any(|mark| mark.matches(key)))
        .cloned()
        .collect();
    assert!(
        unexpected.is_empty(),
        "suppression half of I6: suppression comments removed {context} findings that no comment marks\n{}",
        crate::keys::render(&unexpected)
    );
    for marked in marked {
        assert!(
            without.iter().any(|key| marked.matches(key)),
            "suppression half of I6: the {context} run without comments has no {marked:?} finding\n{}",
            crate::keys::render(without)
        );
        let kept: KeySet = with
            .iter()
            .filter(|key| marked.matches(key))
            .cloned()
            .collect();
        assert!(
            kept.is_empty(),
            "suppression half of I6: a suppression comment did not remove the {context} finding {marked:?}\n{}",
            crate::keys::render(&kept)
        );
    }
}

/// A finding that [`fixed_model`] marks with a suppression comment.
#[derive(Debug)]
struct MarkedFinding {
    kind: &'static str,
    file: &'static str,
    symbol: &'static str,
}

impl MarkedFinding {
    fn matches(&self, key: &FindingKey) -> bool {
        key.kind == self.kind
            && key.path.split(" -> ").any(|path| path == self.file)
            && (self.symbol.is_empty() || key.symbol == self.symbol)
    }
}

/// The findings that `fixed_model(true)` marks with a suppression comment.
fn suppressed_keys(analysis: Analysis) -> &'static [MarkedFinding] {
    const DEAD_CODE: &[MarkedFinding] = &[
        MarkedFinding {
            kind: "unused_exports",
            file: "src/f0.ts",
            symbol: "e0x0",
        },
        MarkedFinding {
            kind: "unused_files",
            file: "src/f3.ts",
            symbol: "",
        },
    ];
    const DUPLICATION: &[MarkedFinding] = &[
        MarkedFinding {
            kind: crate::keys::DUPLICATION_KIND,
            file: "src/f1.ts",
            symbol: "",
        },
        MarkedFinding {
            kind: crate::keys::DUPLICATION_KIND,
            file: "src/f2.ts",
            symbol: "",
        },
    ];
    const HEALTH: &[MarkedFinding] = &[MarkedFinding {
        kind: crate::keys::COMPLEXITY_KIND,
        file: "src/f0.ts",
        symbol: "branchy0",
    }];
    match analysis {
        Analysis::DeadCode => DEAD_CODE,
        Analysis::Duplication => DUPLICATION,
        Analysis::Health => HEALTH,
        Analysis::Architecture => &[],
    }
}

/// Compare the three cycle rules, the three boundary rules and the
/// dependency policy across the CLI, API, MCP and language server.
#[test]
#[ignore = "needs the fallow-mcp and fallow-lsp binaries; run with: cargo build -p fallow-cli -p fallow-mcp -p fallow-lsp --bin fallow-mcp --bin fallow-lsp --test drift && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i14_and_i2_control_covers_all_architecture_kinds() {
    mcp_bin();
    lsp::lsp_bin();
    let project = Project::from_head_files(all_architecture_kinds_files());

    // I14 checks the rule ownership of flat and grouped reports.
    for grouped in [false, true] {
        let group_by: &[&str] = if grouped {
            &["--group-by", "directory"]
        } else {
            &[]
        };
        let mut arch_args = vec!["architecture".to_string()];
        arch_args.extend(group_by.iter().map(|arg| (*arg).to_string()));
        let architecture = run_cli(&project.root, &arch_args);

        let mut dead_args = vec!["dead-code".to_owned()];
        dead_args.extend(group_by.iter().map(|arg| (*arg).to_string()));
        let dead_code = run_cli(&project.root, &dead_args);
        cli_envelope(&dead_code);
        project
            .explain(invariants::i14_separate_reports(
                &architecture,
                &dead_code,
                grouped,
            ))
            .unwrap_or_else(|err| panic!("all-architecture I14 (grouped={grouped}): {err}"));
    }

    // I2 + I10: CLI, `fallow_engine::programmatic::run_architecture`, MCP Typed and MCP CliFallback
    // agree on keys and finding ids, and every architecture category is present.
    let empty_baseline = write_empty_dead_code_baseline(&project.scratch);
    let envelopes =
        with_server(|server| architecture_envelopes(server, &project.root, &empty_baseline, None));
    let keyed = architecture_keys(&envelopes);
    for required_kind in [
        "circular_dependencies",
        "re_export_cycles",
        "package_cycles",
        "boundary_violations",
        "boundary_coverage_violations",
        "boundary_call_violations",
        "policy_violations",
    ] {
        assert!(
            keyed[0].1.iter().any(|key| key.kind == required_kind),
            "all-architecture control is missing {required_kind}:\n{}",
            crate::keys::render(&keyed[0].1)
        );
    }
    project
        .explain(invariants::surfaces_agree(
            "all-architecture finding sets differ",
            &keyed,
        ))
        .unwrap_or_else(|err| panic!("{err}"));
    project
        .explain(ids_sound_and_equal(
            "all-architecture",
            &surface_ids(&envelopes),
        ))
        .unwrap_or_else(|err| panic!("{err}"));

    // I15: LSP counts agree with the bare CLI run for all architecture categories.
    let counts = lsp_counts_agree("all-architecture control", &project, false, &[])
        .unwrap_or_else(|err| panic!("{err}"));
    assert!(
        counts["circularDependencies"] >= 1
            && counts["reExportCycles"] >= 1
            && counts["packageCycles"] >= 1
            && counts["boundaryViolations"] >= 1
            && counts["boundaryCoverageViolations"] >= 1
            && counts["boundaryCallViolations"] >= 1
            && counts["policyViolations"] >= 1,
        "LSP missed an architecture category count: {counts:?}"
    );
}

fn all_architecture_kinds_files() -> Materialized {
    let config = r#"{
  "boundaries": {
    "zones": [
      { "name": "domain", "patterns": ["packages/a/src/domain/**"] },
      { "name": "app", "patterns": ["packages/a/src/app/**"] }
    ],
    "rules": [
      { "from": "domain", "allow": ["domain"] },
      { "from": "app", "allow": ["app", "domain"] }
    ],
    "coverage": { "requireAllFiles": true },
    "calls": {
      "forbidden": [
        { "from": "domain", "callee": ["child_process.*"] }
      ]
    }
  },
  "bannedDependencies": {
    "legacy-ban": "use native alternative"
  }
}"#;
    let files: BTreeMap<String, String> = [
        (
            "package.json",
            r#"{"name":"arch-root","private":true,"workspaces":["packages/*"]}"#,
        ),
        (".fallowrc.json", config),
        (
            "packages/a/package.json",
            r#"{"name":"@arch/a","type":"module","main":"src/index.ts","exports":{"./*":"./src/*.ts"},"dependencies":{"@arch/b":"workspace:*","legacy-ban":"1.0.0"}}"#,
        ),
        (
            "packages/b/package.json",
            r#"{"name":"@arch/b","type":"module","exports":{"./*":"./src/*.ts"},"dependencies":{"@arch/a":"workspace:*"}}"#,
        ),
        (
            "packages/a/src/index.ts",
            "import \"./cycle-a\";\nimport \"./re-a\";\nimport \"./domain/model\";\nimport \"./app/service\";\nimport \"./pkg-a\";\nexport {};\n",
        ),
        (
            "packages/a/src/cycle-a.ts",
            "import { cb } from \"./cycle-b\";\nexport const ca = cb + 1;\n",
        ),
        (
            "packages/a/src/cycle-b.ts",
            "import { ca } from \"./cycle-a\";\nexport const cb = ca + 1;\n",
        ),
        (
            "packages/a/src/re-a.ts",
            "export { rb } from \"./re-b\";\nexport const ra = 1;\n",
        ),
        (
            "packages/a/src/re-b.ts",
            "export { ra } from \"./re-a\";\nexport const rb = 2;\n",
        ),
        (
            "packages/a/src/app/service.ts",
            "export const appHelper = () => 1;\n",
        ),
        (
            "packages/a/src/domain/model.ts",
            "import { exec } from \"node:child_process\";\nimport { appHelper } from \"../app/service\";\nexport const runDomain = (cmd: string) => { exec(cmd); return appHelper(); };\n",
        ),
        (
            "packages/a/src/pkg-a.ts",
            "import { pkgB } from \"@arch/b/pkg-b\";\nexport const pkgA = () => pkgB();\n",
        ),
        (
            "packages/a/src/shared.ts",
            "export const shared = () => 1;\n",
        ),
        (
            "packages/b/src/pkg-b.ts",
            "import { shared } from \"@arch/a/shared\";\nexport const pkgB = () => shared();\n",
        ),
    ]
    .into_iter()
    .map(|(path, content)| (path.to_string(), content.to_string()))
    .collect();
    Materialized {
        base: files.clone(),
        head: files,
        renames: Vec::new(),
    }
}

fn collect_three_surface_envelopes(
    analysis: Analysis,
    project: &Project,
    scope: &Scope,
) -> [(String, Value); 3] {
    [
        (
            "CLI".to_string(),
            cli_analysis_envelope(analysis, &project.root, scope, None),
        ),
        (
            "fallow_engine".to_string(),
            api_envelope(analysis, &project.root, scope),
        ),
        (
            "MCP Typed".to_string(),
            with_typed_server(|server| {
                mcp_envelope(
                    server,
                    McpPath::Typed,
                    analysis,
                    &project.root,
                    scope,
                    &project.scratch,
                )
            }),
        ),
    ]
}

/// Positive control of I2, I6 and I10 for the `baselines` config section and
/// `--no-baseline` across CLI, `fallow_engine` and MCP Typed.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i6_control_config_baselines_and_no_baseline_agree_across_surfaces() {
    mcp_bin();
    let source = Project::new_without_git(&fixed_model(false), true);
    let mask = [true, false];
    let saved_partials = Analysis::ALL.map(|analysis| {
        let (_, partial_path) = save_baselines(analysis, &source, &mask);
        std::fs::read_to_string(&partial_path).expect("read saved partial baseline")
    });

    let mut files = fixed_model(false).materialize(true);
    let config = r#"{
  "baselines": {
    "dead_code": "dead-code-baseline.json",
    "duplication": "duplication-baseline.json",
    "health": "health-baseline.json"
  }
}"#;
    files
        .head
        .insert(".fallowrc.json".to_string(), config.to_string());
    files.head.insert(
        "dead-code-baseline.json".to_string(),
        saved_partials[0].clone(),
    );
    files.head.insert(
        "duplication-baseline.json".to_string(),
        saved_partials[1].clone(),
    );
    files.head.insert(
        "health-baseline.json".to_string(),
        saved_partials[2].clone(),
    );
    let project = Project::from_head_files(files);

    let default_scope = Scope::default();
    let no_baseline_scope = Scope {
        no_baseline: true,
        ..Scope::default()
    };

    for analysis in Analysis::ALL {
        let unbaselined_keys = cli_keys(analysis, &source.root, &default_scope, None);

        // With `baselines.*` active: CLI, `fallow_engine` and MCP Typed all hide
        // the exact same findings without falling back to the CLI.
        let active_envelopes = collect_three_surface_envelopes(analysis, &project, &default_scope);
        let active_keys: Vec<(String, KeySet)> = active_envelopes
            .iter()
            .map(|(label, env)| (label.clone(), analysis.keys(env)))
            .collect();
        assert!(
            active_keys[0].1.len() < unbaselined_keys.len(),
            "{analysis:?} config baseline hid no finding:\n{}",
            invariants::diff(
                "unbaselined",
                &unbaselined_keys,
                "config baseline",
                &active_keys[0].1
            )
        );
        project
            .explain(invariants::surfaces_agree(
                &format!("{analysis:?} with config baselines"),
                &active_keys,
            ))
            .unwrap_or_else(|err| panic!("{err}"));
        if analysis == Analysis::DeadCode {
            project
                .explain(ids_sound_and_equal(
                    "dead-code with config baseline",
                    &surface_ids(&active_envelopes),
                ))
                .unwrap_or_else(|err| panic!("{err}"));
        }

        // With `--no-baseline`: every surface restores the full finding set.
        let restored_envelopes =
            collect_three_surface_envelopes(analysis, &project, &no_baseline_scope);
        let restored_keys: Vec<(String, KeySet)> = restored_envelopes
            .iter()
            .map(|(label, env)| (label.clone(), analysis.keys(env)))
            .collect();
        assert_eq!(
            restored_keys[0].1, unbaselined_keys,
            "{analysis:?} --no-baseline did not restore the full finding set"
        );
        project
            .explain(invariants::surfaces_agree(
                &format!("{analysis:?} with --no-baseline"),
                &restored_keys,
            ))
            .unwrap_or_else(|err| panic!("{err}"));
    }
}

/// Positive control of I8, I10 and I15 for per-package baselines
/// (`workspaces.changedSince`) and `--no-package-baselines`.
#[test]
#[ignore = "needs the fallow-mcp and fallow-lsp binaries; run with: cargo build -p fallow-cli -p fallow-mcp -p fallow-lsp --bin fallow-mcp --bin fallow-lsp --test drift && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i8_control_package_baselines_and_no_package_baselines_agree() {
    mcp_bin();
    lsp::lsp_bin();
    let project = Project::from_files(package_baselines_files());

    let active_scope = Scope::default();
    let disabled_scope = Scope {
        no_package_baselines: true,
        ..Scope::default()
    };

    // Active per-package baseline: `pkg-a` hides its unchanged unused export
    // while keeping its changed unused export and `pkg-b`'s full findings.
    let active_envelopes = crate::surface_envelopes(Analysis::DeadCode, &project, &active_scope);
    let active_keys = crate::surface_keys(Analysis::DeadCode, &active_envelopes);
    assert!(
        active_envelopes[0].1["package_baselines"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "CLI did not record package_baselines: {}",
        active_envelopes[0].1
    );
    assert!(
        active_keys[0].1.iter().any(|key| key.symbol == "changedA"),
        "pkg-a changed export must stay: {:?}",
        active_keys[0].1
    );
    assert!(
        !active_keys[0]
            .1
            .iter()
            .any(|key| key.symbol == "oldUnusedA"),
        "pkg-a unchanged export must be filtered: {:?}",
        active_keys[0].1
    );
    assert!(
        active_keys[0].1.iter().any(|key| key.symbol == "unusedB"),
        "pkg-b has no package baseline and must keep its finding: {:?}",
        active_keys[0].1
    );
    project
        .explain(invariants::surfaces_agree(
            "dead-code with workspaces.changedSince",
            &active_keys,
        ))
        .unwrap_or_else(|err| panic!("{err}"));
    project
        .explain(ids_sound_and_equal(
            "dead-code with workspaces.changedSince",
            &surface_ids(&active_envelopes),
        ))
        .unwrap_or_else(|err| panic!("{err}"));

    // `--no-package-baselines` restores `oldUnusedA` on every surface.
    let disabled_envelopes =
        crate::surface_envelopes(Analysis::DeadCode, &project, &disabled_scope);
    let disabled_keys = crate::surface_keys(Analysis::DeadCode, &disabled_envelopes);
    assert!(
        disabled_keys[0]
            .1
            .iter()
            .any(|key| key.symbol == "oldUnusedA"),
        "--no-package-baselines must restore pkg-a's unchanged export: {:?}",
        disabled_keys[0].1
    );
    project
        .explain(invariants::surfaces_agree(
            "dead-code with --no-package-baselines",
            &disabled_keys,
        ))
        .unwrap_or_else(|err| panic!("{err}"));
    project
        .explain(ids_sound_and_equal(
            "dead-code with --no-package-baselines",
            &surface_ids(&disabled_envelopes),
        ))
        .unwrap_or_else(|err| panic!("{err}"));

    // I15: LSP counts agree with CLI both when `workspaces.changedSince` is
    // active and when `initializationOptions.packageBaselines = false` disables
    // it, restoring `oldUnusedA`.
    let active_lsp = lsp_counts_agree("workspaces.changedSince control", &project, false, &[])
        .unwrap_or_else(|err| panic!("{err}"));
    let disabled_lsp = lsp_counts_agree_with_options(
        "workspaces.changedSince disabled in LSP",
        &project,
        &json!({ "packageBaselines": false }),
        &["--no-package-baselines"],
    )
    .unwrap_or_else(|err| panic!("{err}"));
    assert!(
        disabled_lsp.get("unusedExports").copied().unwrap_or(0)
            > active_lsp.get("unusedExports").copied().unwrap_or(0),
        "LSP packageBaselines=false must restore filtered unused exports: \
         active={active_lsp:?}, disabled={disabled_lsp:?}"
    );
}

fn package_baselines_files() -> Materialized {
    let base: BTreeMap<String, String> = [
        (
            "package.json",
            r#"{"name":"pkg-base-root","private":true,"workspaces":["packages/*"]}"#,
        ),
        (
            ".fallowrc.json",
            r#"{"workspaces":{"changedSince":{"packages/a":"HEAD~1"}}}"#,
        ),
        (
            "packages/a/package.json",
            r#"{"name":"pkg-a","private":true,"type":"module","main":"src/index.ts"}"#,
        ),
        (
            "packages/b/package.json",
            r#"{"name":"pkg-b","private":true,"type":"module","main":"src/index.ts"}"#,
        ),
        (
            "packages/a/src/index.ts",
            "import \"./old\";\nimport \"./touched\";\nexport {};\n",
        ),
        ("packages/a/src/old.ts", "export const oldUnusedA = 1;\n"),
        ("packages/a/src/touched.ts", "export const baseA = 1;\n"),
        ("packages/b/src/index.ts", "import \"./b\";\nexport {};\n"),
        ("packages/b/src/b.ts", "export const unusedB = 1;\n"),
    ]
    .into_iter()
    .map(|(path, content)| (path.to_string(), content.to_string()))
    .collect();
    let mut head = base.clone();
    head.insert(
        "packages/a/src/touched.ts".to_string(),
        "export const baseA = 1;\nexport const changedA = 2;\n".to_string(),
    );
    Materialized {
        base,
        head,
        renames: Vec::new(),
    }
}

fn assert_audit_surfaces_agree(
    project: &Project,
    label: &str,
    cli_extra: &[&str],
    mcp_extra: &Value,
    api_opts: &fallow_engine::programmatic::AuditOptions,
) -> String {
    let root = &project.root;
    let mut cli_fallback_extra = mcp_extra.clone();
    cli_fallback_extra["explain_skipped"] = json!(true);
    let cli = audit_keys(&cli_audit_with_args(root, cli_extra));
    let verdict = cli.verdict.clone();
    let results: [(String, AuditKeys); 4] = [
        ("CLI".to_string(), cli),
        (
            "MCP Typed".to_string(),
            audit_keys(&with_typed_server(|server| {
                mcp_audit_with_args(server, root, mcp_extra)
            })),
        ),
        (
            "MCP CliFallback".to_string(),
            audit_keys(&with_server(|server| {
                mcp_audit_with_args(server, root, &cli_fallback_extra)
            })),
        ),
        (
            "fallow_engine".to_string(),
            audit_keys(&api_audit_with_options(api_opts)),
        ),
    ];
    project
        .explain(invariants::i5_audit_surfaces_agree(&results))
        .unwrap_or_else(|err| panic!("audit ({label}): {err}"));
    verdict
}

/// Positive control of I5 for audit options (`--gate all`, `--worsened`,
/// `--gate-test-files` / `--no-gate-test-files`, `--workspace`, `--production`)
/// and the MCP CLI-fallback path (`explain_skipped: true`).
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i5_control_audit_options_and_cli_fallback_agree_across_surfaces() {
    mcp_bin();
    let project = Project::from_files(audit_options_control_files());
    let root = &project.root;

    let base_api_options = || fallow_engine::programmatic::AuditOptions {
        analysis: fallow_engine::programmatic::AnalysisOptions {
            root: Some(root.clone()),
            no_cache: true,
            explain: true,
            ..fallow_engine::programmatic::AnalysisOptions::default()
        },
        base: Some(BASE_REF.to_string()),
        min_invocations_hot: 100,
        ..fallow_engine::programmatic::AuditOptions::default()
    };

    // 1. `--gate-test-files` vs `--no-gate-test-files` scoped to `pkg-a`
    //    (where only `app.test.ts` changed): the verdict must flip on the newly
    //    introduced complex test function, and all surfaces must agree.
    let mut gate_test_verdicts = Vec::new();
    for (flag, json_val, opt_val) in [
        ("--gate-test-files", true, Some(true)),
        ("--no-gate-test-files", false, Some(false)),
    ] {
        let mut opts = base_api_options();
        opts.analysis.workspace = Some(vec!["pkg-a".to_string()]);
        opts.gate_test_files = opt_val;
        let verdict = assert_audit_surfaces_agree(
            &project,
            flag,
            &["--workspace", "pkg-a", flag],
            &json!({ "workspace": "pkg-a", "gate_test_files": json_val }),
            &opts,
        );
        gate_test_verdicts.push(verdict);
    }
    assert_ne!(
        gate_test_verdicts[0], gate_test_verdicts[1],
        "--gate-test-files vs --no-gate-test-files must change the verdict: {gate_test_verdicts:?}"
    );

    assert_worsened_flag_flips_verdict(&project, &base_api_options);

    // 3. `--gate all`, `--workspace pkg-a`, and `--production`.
    let scenarios: [(
        &str,
        &[&str],
        Value,
        fallow_engine::programmatic::AuditOptions,
    ); 3] = [
        (
            "gate=all",
            &["--gate", "all"],
            json!({ "gate": "all" }),
            fallow_engine::programmatic::AuditOptions {
                gate: Some(fallow_config::AuditGate::All),
                ..base_api_options()
            },
        ),
        (
            "workspace=pkg-a",
            &["--workspace", "pkg-a"],
            json!({ "workspace": "pkg-a" }),
            fallow_engine::programmatic::AuditOptions {
                analysis: fallow_engine::programmatic::AnalysisOptions {
                    workspace: Some(vec!["pkg-a".to_string()]),
                    ..base_api_options().analysis
                },
                ..base_api_options()
            },
        ),
        (
            "production=true",
            &["--production"],
            json!({ "production": true }),
            fallow_engine::programmatic::AuditOptions {
                analysis: fallow_engine::programmatic::AnalysisOptions {
                    production: true,
                    production_override: Some(true),
                    ..base_api_options().analysis
                },
                production: true,
                ..base_api_options()
            },
        ),
    ];

    for (label, cli_extra, mcp_extra, api_opts) in scenarios {
        assert_audit_surfaces_agree(&project, label, cli_extra, &mcp_extra, &api_opts);
    }
}

/// `--worsened warn` vs `--worsened error` under `--gate new-only` scoped to
/// `pkg-b` (where an already-complex function grows more complex): `warn` must
/// warn and `error` must fail, with every surface agreeing.
fn assert_worsened_flag_flips_verdict(
    project: &Project,
    base_api_options: &impl Fn() -> fallow_engine::programmatic::AuditOptions,
) {
    let mut verdicts = Vec::new();
    for (mode, api_mode) in [
        ("warn", fallow_config::AuditWorsened::Warn),
        ("error", fallow_config::AuditWorsened::Error),
    ] {
        let mut opts = base_api_options();
        opts.analysis.workspace = Some(vec!["pkg-b".to_string()]);
        opts.gate = Some(fallow_config::AuditGate::NewOnly);
        opts.worsened = Some(api_mode);
        let verdict = assert_audit_surfaces_agree(
            project,
            &format!("gate=new-only worsened={mode}"),
            &[
                "--workspace",
                "pkg-b",
                "--gate",
                "new-only",
                "--worsened",
                mode,
            ],
            &json!({ "workspace": "pkg-b", "gate": "new-only", "worsened": mode }),
            &opts,
        );
        verdicts.push(verdict);
    }
    assert_eq!(
        verdicts,
        vec!["warn".to_string(), "fail".to_string()],
        "--worsened warn vs error under --gate new-only must flip the verdict: {verdicts:?}"
    );
}

fn render_branchy_function(name: &str, steps: usize) -> String {
    let mut source = format!(
        "export function {name}(a: number, b: number, c: number): number {{\n  let r = 0;\n"
    );
    for step in 0..steps {
        let _ = writeln!(
            source,
            "  if (a > {step} && b < {step}) {{ if (c === {step}) {{ r += {step}; }} else {{ r -= {step}; }} }}"
        );
    }
    let _ = writeln!(source, "  return r;\n}}\nconsole.log({name}(1, 2, 3));");
    source
}

fn audit_options_control_files() -> Materialized {
    let complex_test = render_branchy_function("branchyHelper", 12);
    let base_complex_b = render_branchy_function("worsenedComplex", 12);
    let head_complex_b = render_branchy_function("worsenedComplex", 16);

    let base: BTreeMap<String, String> = [
        (
            "package.json",
            r#"{"name":"audit-opts-root","private":true,"workspaces":["packages/*"]}"#,
        ),
        (
            ".fallowrc.json",
            r#"{"rules":{"high-cyclomatic-complexity":"error","high-cognitive-complexity":"error"}}"#,
        ),
        (
            "packages/a/package.json",
            r#"{"name":"pkg-a","private":true,"type":"module","main":"src/index.ts"}"#,
        ),
        (
            "packages/b/package.json",
            r#"{"name":"pkg-b","private":true,"type":"module","main":"src/index.ts"}"#,
        ),
        ("packages/a/src/index.ts", "export const okA = 1;\n"),
        (
            "packages/a/src/app.test.ts",
            "export const testPlaceholder = 1;\n",
        ),
        ("packages/b/src/index.ts", &base_complex_b),
    ]
    .into_iter()
    .map(|(path, content)| (path.to_string(), content.to_string()))
    .collect();

    let mut head = base.clone();
    head.insert("packages/a/src/app.test.ts".to_string(), complex_test);
    head.insert("packages/b/src/index.ts".to_string(), head_complex_b);
    Materialized {
        base,
        head,
        renames: Vec::new(),
    }
}

/// Positive control of surface parity for auxiliary commands: `flags`,
/// `suppressions`, `decision-surface` and `fix --dry-run`.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i2_control_auxiliary_commands_agree_across_surfaces() {
    mcp_bin();
    let project = Project::from_files(auxiliary_commands_files());
    let root = &project.root;
    let root_str = root.display().to_string();

    check_flags_parity(root, &root_str);
    check_suppressions_parity(root, &root_str);
    check_decision_surface_parity(root, &root_str);
    check_fix_preview_parity(root, &root_str);
}

fn check_flags_parity(root: &std::path::Path, root_str: &str) {
    let cli_flags = cli_envelope(&run_cli(root, &["flags".to_string()]));
    let mcp_flags = with_server(|server| {
        server.call_tool(
            "analyze",
            &json!({ "kind":"flags", "root": root_str, "no_cache": true }),
        )
    });
    let api_flags = api_feature_flags(root);
    let flag_keys = |env: &Value| -> Vec<(String, String, u64)> {
        let mut keys: Vec<_> = env["feature_flags"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| {
                (
                    f["flag_name"].as_str().unwrap_or_default().to_string(),
                    f["path"].as_str().unwrap_or_default().to_string(),
                    f["line"].as_u64().unwrap_or(0),
                )
            })
            .collect();
        keys.sort();
        keys
    };
    let expected = flag_keys(&cli_flags);
    assert!(
        !expected.is_empty(),
        "auxiliary control must detect a feature flag: {cli_flags}"
    );
    assert_eq!(flag_keys(&mcp_flags), expected, "MCP analyze flags differs");
    assert_eq!(
        flag_keys(&api_flags),
        expected,
        "fallow_engine feature_flags differs"
    );
}

fn check_suppressions_parity(root: &std::path::Path, root_str: &str) {
    let cli_supps = cli_envelope(&run_cli(
        root,
        &["project".to_string(), "suppressions".to_string()],
    ));
    let mcp_supps = with_server(|server| {
        server.call_tool(
            "project",
            &json!({ "kind":"suppressions", "root": root_str, "no_cache": true }),
        )
    });
    assert_eq!(
        cli_supps["files"], mcp_supps["files"],
        "CLI suppressions and MCP project suppressions differ"
    );
    assert!(
        cli_supps["summary"]["total"].as_u64().unwrap_or(0) >= 1,
        "auxiliary control must report at least one suppression: {cli_supps}"
    );
}

fn check_decision_surface_parity(root: &std::path::Path, root_str: &str) {
    let cli_ds = cli_envelope(&run_cli(
        root,
        &[
            "audit".to_string(),
            "--decisions".to_string(),
            "--base".to_string(),
            BASE_REF.to_string(),
        ],
    ));
    let mcp_ds = with_typed_server(|server| {
        server.call_tool(
            "audit",
            &json!({ "kind":"decision-surface", "root": root_str, "base": BASE_REF, "no_cache": true }),
        )
    });
    let api_ds = api_decision_surface(root);
    let ds_keys = |env: &Value| -> Vec<(String, String)> {
        let mut keys: Vec<_> = env["decisions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| {
                (
                    d["signal_id"].as_str().unwrap_or_default().to_string(),
                    d["category"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        keys.sort();
        keys
    };
    let expected = ds_keys(&cli_ds);
    assert!(
        !expected.is_empty(),
        "auxiliary control must report at least one decision-surface signal: {cli_ds}"
    );
    assert!(
        expected
            .iter()
            .all(|(id, category)| !id.is_empty() && !category.is_empty()),
        "every decision-surface entry must carry signal_id and category: {expected:?}"
    );
    assert!(
        expected
            .iter()
            .any(|(_, category)| category == "dependency"),
        "auxiliary control must emit a dependency decision for added-dep: {expected:?}"
    );
    assert_eq!(
        ds_keys(&mcp_ds),
        expected,
        "MCP audit decision-surface differs"
    );
    assert_eq!(
        ds_keys(&api_ds),
        expected,
        "fallow_engine decision_surface differs"
    );
}

fn check_fix_preview_parity(root: &std::path::Path, root_str: &str) {
    let cli_fix = cli_envelope(&run_cli(
        root,
        &["fix".to_string(), "--dry-run".to_string()],
    ));
    let mcp_fix = with_server(|server| {
        server.call_tool(
            "fix_preview",
            &json!({ "root": root_str, "no_cache": true }),
        )
    });
    assert_eq!(
        cli_fix["fixes"], mcp_fix["fixes"],
        "CLI fix --dry-run and MCP fix_preview differ"
    );
    assert!(
        cli_fix["fixes"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "auxiliary control must have at least one planned fix: {cli_fix}"
    );
}

fn auxiliary_commands_files() -> Materialized {
    let base: BTreeMap<String, String> = [
        (
            "package.json",
            r#"{"name":"aux-fixture","private":true,"type":"module","main":"src/index.ts","dependencies":{"unused-dep":"1.0.0"}}"#,
        ),
        (
            "src/index.ts",
            "import { active } from \"./util\";\nif (process.env.FEATURE_ROLLOUT) {\n  console.log(active());\n}\nexport const publicApi = () => active();\n",
        ),
        (
            "src/util.ts",
            "// fallow-ignore-next-line unused-export\nexport const suppressedUnused = 1;\nexport const active = () => 42;\nexport const fixableUnused = 99;\n",
        ),
    ]
    .into_iter()
    .map(|(path, content)| (path.to_string(), content.to_string()))
    .collect();

    let mut head = base.clone();
    head.insert(
        "package.json".to_string(),
        r#"{"name":"aux-fixture","private":true,"type":"module","main":"src/index.ts","dependencies":{"unused-dep":"1.0.0","added-dep":"2.0.0"}}"#
            .to_string(),
    );
    head.insert(
        "src/index.ts".to_string(),
        "import { active } from \"./util\";\nif (process.env.FEATURE_ROLLOUT) {\n  console.log(active());\n}\nexport {};\n"
            .to_string(),
    );
    Materialized {
        base,
        head,
        renames: Vec::new(),
    }
}

/// Positive control of I5, I7 and I8 for project config: `overrides` and
/// `ignoreFindings`.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn config_controls_see_overrides_and_ignored_duplicates() {
    for (base, manifest, fails) in [("error", "warn", false), ("warn", "error", true)] {
        let project = Project::from_files(config_control_files(base, manifest));
        let context = format!("rules {base}, override for package.json {manifest}");

        let scoped = run_cli(
            &project.root,
            &[
                "dead-code".to_string(),
                "--changed-since".to_string(),
                BASE_REF.to_string(),
            ],
        );
        let scoped = cli_envelope(&scoped);
        assert!(
            scoped["unused_dependency_overrides"]
                .as_array()
                .is_some_and(|items| !items.is_empty()),
            "{context}: the scoped run reports no unused dependency override: {scoped}"
        );
        let dead_code_fails = invariants::stated_verdict(&scoped)
            .expect("dead-code states a verdict")
            .enforced_failure;
        assert_eq!(
            dead_code_fails, fails,
            "{context}: the override decides the dead-code verdict: {}",
            scoped["gate_outcomes"]
        );
        for gate in ["new-only", "all"] {
            let audit = cli_envelope(&run_cli(
                &project.root,
                &[
                    "audit".to_string(),
                    "--base".to_string(),
                    BASE_REF.to_string(),
                    "--gate".to_string(),
                    gate.to_string(),
                ],
            ));
            assert_eq!(
                audit["verdict"] == "fail",
                dead_code_fails,
                "{context}: `audit --gate {gate}` gives verdict {} for the findings that \
                 fail `dead-code --changed-since`: {}",
                audit["verdict"],
                scoped["gate_outcomes"]
            );
        }
        project
            .explain(invariants::i5_audit_surfaces_agree(&[
                ("CLI".to_string(), audit_keys(&cli_audit(&project.root))),
                (
                    "MCP Typed".to_string(),
                    audit_keys(&with_typed_server(|server| {
                        mcp_audit(server, &project.root)
                    })),
                ),
                (
                    "fallow_engine".to_string(),
                    audit_keys(&crate::surfaces::api_audit(&project.root)),
                ),
            ]))
            .unwrap_or_else(|err| panic!("{context}: {err}"));

        let is_duplicate = |key: &FindingKey| key.kind == "duplicate_exports";
        assert!(
            cli_keys(Analysis::DeadCode, &project.root, &Scope::default(), None)
                .iter()
                .any(is_duplicate),
            "{context}: the full run must report the duplicate export"
        );
        let changed = Scope {
            changed_since: Some(BASE_REF.to_string()),
            ..Scope::default()
        };
        let surfaces = all_surfaces(Analysis::DeadCode, &project, &changed);
        project
            .explain(invariants::surfaces_agree(
                "dead-code --changed-since",
                &surfaces,
            ))
            .unwrap_or_else(|err| panic!("{context}: {err}"));
        for (surface, keys) in &surfaces {
            assert!(
                !keys.iter().any(is_duplicate),
                "{context}: {surface} shows a duplicate export that only ignored files hold \
                 after --changed-since\n{}",
                crate::keys::render(keys)
            );
        }

        crate::check_all_verdict_commands(&project, &context);
    }
}

fn config_control_files(base: &str, manifest: &str) -> Materialized {
    let config = format!(
        r#"{{
  "rules": {{ "unused-dependency-override": "{base}", "duplicate-export": "warn" }},
  "overrides": [{{ "files": ["package.json"], "rules": {{ "unused-dependency-override": "{manifest}" }} }}],
  "ignoreFindings": ["src/x.ts", "src/y.ts"]
}}
"#
    );
    let package = |overrides: &str| {
        format!(
            r#"{{"name":"drift-config","private":true,"type":"module","main":"src/index.ts"{overrides}}}"#
        )
    };
    let mut base_files = BTreeMap::new();
    base_files.insert("package.json".to_string(), package(""));
    base_files.insert(".fallowrc.json".to_string(), config);
    base_files.insert(
        "src/index.ts".to_string(),
        "export * from \"./x\";\nexport * from \"./y\";\nexport * from \"./z\";\n".to_string(),
    );
    for name in ["x", "y", "z"] {
        base_files.insert(
            format!("src/{name}.ts"),
            "export const dup = 1;\n".to_string(),
        );
    }
    let mut head = base_files.clone();
    head.insert(
        "package.json".to_string(),
        package(r#","pnpm":{"overrides":{"@scope/legacy-pkg":"^1.0.0"}}"#),
    );
    for name in ["x", "y"] {
        head.insert(
            format!("src/{name}.ts"),
            "export const dup = 1;\nconsole.log(dup);\n".to_string(),
        );
    }
    Materialized {
        base: base_files,
        head,
        renames: Vec::new(),
    }
}
