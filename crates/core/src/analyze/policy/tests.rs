use rustc_hash::{FxHashMap, FxHashSet};
use std::path::PathBuf;

use fallow_config::{
    ConfigGlobs, ConfigOverride, EffectKind, FallowConfig, OutputFormat, PartialRulesConfig,
    ResolvedConfig, RulePackDef, RulePackRule, RulePackRuleKind, RulesConfig, Severity,
};
use fallow_types::extract::{
    CalleeUse, DynamicImportInfo, ExportInfo, ExportName, ImportInfo, ImportedName, ModuleInfo,
    ReExportInfo, RequireCallInfo, VisibilityTag,
};
use fallow_types::results::{PolicyRuleKind, PolicyViolationSeverity, SuppressionOrigin};

use crate::discover::{DiscoveredFile, EntryPoint, EntryPointSource, FileId};
use crate::graph::ModuleGraph;
use crate::resolve::ResolvedModule;
use crate::suppress::SuppressionContext;

use super::{
    PolicyAnalysisInput, compile_rules, find_policy_violations as find_policy_violations_raw,
};

fn rule(id: &str, kind: RulePackRuleKind) -> RulePackRule {
    RulePackRule {
        id: id.to_string(),
        kind,
        callees: Vec::new(),
        specifiers: Vec::new(),
        allow_names: Vec::new(),
        deny_names: Vec::new(),
        match_subpaths: true,
        effects: Vec::new(),
        exports: Vec::new(),
        factories: Vec::new(),
        allowed_files: Vec::new(),
        unique_kinds: None,
        strict_provenance: false,
        no_exported_provers: None,
        no_proof_forging: None,
        proof_types: Vec::new(),
        proof_kinds: Vec::new(),
        ignore_type_only: false,
        files: Vec::new(),
        exclude: Vec::new(),
        zones: Vec::new(),
        message: None,
        severity: None,
    }
}

fn banned_call(id: &str, callees: &[&str]) -> RulePackRule {
    RulePackRule {
        callees: callees.iter().map(ToString::to_string).collect(),
        ..rule(id, RulePackRuleKind::BannedCall)
    }
}

fn banned_import(id: &str, specifiers: &[&str]) -> RulePackRule {
    RulePackRule {
        specifiers: specifiers.iter().map(ToString::to_string).collect(),
        ..rule(id, RulePackRuleKind::BannedImport)
    }
}

fn banned_effect(id: &str, effects: &[EffectKind]) -> RulePackRule {
    RulePackRule {
        effects: effects.to_vec(),
        ..rule(id, RulePackRuleKind::BannedEffect)
    }
}

fn banned_export(id: &str, exports: &[&str]) -> RulePackRule {
    RulePackRule {
        exports: exports.iter().map(ToString::to_string).collect(),
        ..rule(id, RulePackRuleKind::BannedExport)
    }
}

fn pack(rules: Vec<RulePackRule>) -> RulePackDef {
    RulePackDef {
        schema: None,
        version: 1,
        name: "team-policy".to_string(),
        description: None,
        rules,
    }
}

/// Rule ids whose compiled file and zone scope applies to `rel_path`.
fn applying_rule_ids(config: &ResolvedConfig, rel_path: &str) -> Vec<String> {
    let zone = config.boundaries.classify_zone(rel_path);
    compile_rules(config, std::path::Path::new(""))
        .iter()
        .filter(|rule| rule.applies_to(rel_path, zone))
        .map(|rule| rule.rule.id.clone())
        .collect()
}

#[test]
fn compiled_rules_honor_rule_file_scope() {
    let mut scoped = banned_call("no-domain-process", &["child_process.*"]);
    scoped.files = vec!["src/domain/**".to_string()];
    scoped.exclude = vec!["src/domain/generated/**".to_string()];
    let global = banned_import("no-moment", &["moment"]);
    let config = make_config(
        PathBuf::from("/project"),
        vec![pack(vec![scoped, global])],
        Severity::Error,
    );

    assert_eq!(
        applying_rule_ids(&config, "src/domain/user.ts"),
        vec!["no-domain-process", "no-moment"]
    );
    assert_eq!(
        applying_rule_ids(&config, "src/domain/generated/user.ts"),
        vec!["no-moment"]
    );
}

#[test]
fn compiled_rules_honor_rule_zone_scope() {
    let mut domain_only = banned_effect("pure-domain", &[EffectKind::Network]);
    domain_only.zones = vec!["domain".to_owned()];
    let global = banned_import("no-moment", &["moment"]);
    let mut config = make_config(
        PathBuf::from("/project"),
        vec![pack(vec![domain_only, global])],
        Severity::Error,
    );
    config.boundaries = fallow_config::BoundaryConfig {
        zones: vec![
            fallow_config::BoundaryZone {
                name: "domain".to_owned(),
                patterns: vec!["src/domain/**".to_owned()],
                auto_discover: Vec::new(),
                root: None,
                public_files: vec![],
            },
            fallow_config::BoundaryZone {
                name: "app".to_owned(),
                patterns: vec!["src/app/**".to_owned()],
                auto_discover: Vec::new(),
                root: None,
                public_files: vec![],
            },
        ],
        ..fallow_config::BoundaryConfig::default()
    }
    .resolve();

    assert_eq!(
        applying_rule_ids(&config, "src/domain/user.ts"),
        vec!["pure-domain", "no-moment"]
    );
    assert_eq!(
        applying_rule_ids(&config, "src/app/page.ts"),
        vec!["no-moment"]
    );
}

fn make_config(root: PathBuf, packs: Vec<RulePackDef>, master: Severity) -> ResolvedConfig {
    let mut config = FallowConfig {
        rules: RulesConfig {
            policy_violation: master,
            ..RulesConfig::default()
        },
        ..Default::default()
    }
    .resolve(root, OutputFormat::Human, 1, true, true, None);
    // Packs are normally loaded from disk inside `resolve()`; tests inject
    // parsed packs directly.
    config.rule_packs = packs;
    config
}

fn build_graph(root: &std::path::Path, file_names: &[&str]) -> ModuleGraph {
    let files: Vec<DiscoveredFile> = file_names
        .iter()
        .enumerate()
        .map(|(i, name)| DiscoveredFile {
            id: FileId(u32::try_from(i).expect("test file count fits u32")),
            path: root.join(name),
            size_bytes: 100,
        })
        .collect();

    let entry_points: Vec<EntryPoint> = files
        .iter()
        .map(|f| EntryPoint {
            path: f.path.clone(),
            source: EntryPointSource::ManualEntry,
        })
        .collect();

    let resolved: Vec<ResolvedModule> = files
        .iter()
        .map(|f| ResolvedModule {
            file_id: f.id,
            path: f.path.clone(),
            exports: vec![].into(),
            re_exports: vec![],
            resolved_imports: vec![],
            resolved_dynamic_imports: vec![],
            resolved_dynamic_patterns: vec![],
            member_accesses: vec![].into(),
            semantic_facts: std::sync::Arc::default(),
            whole_object_uses: std::sync::Arc::default(),
            has_cjs_exports: false,
            has_angular_component_template_url: false,
            unused_import_bindings: FxHashSet::default(),
            type_referenced_import_bindings: vec![],
            value_referenced_import_bindings: vec![],
            namespace_object_aliases: vec![],
            exported_factory_returns: std::sync::Arc::default(),
            exported_factory_return_object_shapes: std::sync::Arc::default(),
            type_member_types: std::sync::Arc::default(),
            missing_export_targets: vec![],
            resolved_augmentations: Vec::new(),
            multiline_statement_spans: Box::default(),
        })
        .collect();

    ModuleGraph::build(&resolved, &entry_points, &files)
}

fn module(file_id: u32, callee_uses: Vec<CalleeUse>, imports: Vec<ImportInfo>) -> ModuleInfo {
    ModuleInfo {
        imports,
        callee_uses,
        ..ModuleInfo::empty(FileId(file_id))
    }
}

fn callee(path: &str, span_start: u32) -> CalleeUse {
    CalleeUse {
        callee_path: path.to_string(),
        span_starts: vec![span_start],
        is_new: false,
        root_local: false,
    }
}

fn new_callee(path: &str, span_start: u32) -> CalleeUse {
    CalleeUse {
        is_new: true,
        ..callee(path, span_start)
    }
}

fn export(name: ExportName, is_type_only: bool, span_start: u32) -> ExportInfo {
    ExportInfo::new(
        name,
        is_type_only,
        oxc_span::Span::new(span_start, span_start + 1),
    )
}

fn import(source: &str, imported: ImportedName, local: &str, is_type_only: bool) -> ImportInfo {
    ImportInfo::new(source.to_string(), imported, local.to_string())
        .with_spans(
            oxc_span::Span::new(0, 10),
            oxc_span::Span::new(0, 10),
            oxc_span::Span::default(),
        )
        .with_type_only(is_type_only)
}

fn require_call(source: &str, local: Option<&str>, destructured: &[&str]) -> RequireCallInfo {
    RequireCallInfo {
        source: source.to_string(),
        span: oxc_span::Span::new(0, 10),
        source_span: oxc_span::Span::new(0, 10),
        destructured_names: destructured.iter().map(ToString::to_string).collect(),
        destructured_locals: destructured
            .iter()
            .map(|name| (name.to_string(), name.to_string()))
            .collect(),
        local_name: local.map(ToString::to_string),
        is_type_only: false,
    }
}

fn find_policy_violations(
    graph: &ModuleGraph,
    modules: &[ModuleInfo],
    config: &ResolvedConfig,
    suppressions: &SuppressionContext<'_>,
    line_offsets_by_file: &super::super::LineOffsetsMap<'_>,
) -> Vec<fallow_types::results::PolicyViolation> {
    find_policy_violations_raw(PolicyAnalysisInput {
        graph,
        modules,
        resolved_modules: &[],
        config,
        workspaces: &[],
        pkg: None,
        declared_deps: &FxHashSet::default(),
        suppressions,
        line_offsets_by_file,
    })
}

#[test]
fn banned_call_fires_on_written_path_with_line_col() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_call("no-console", &["console.*"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(0, vec![callee("console.log", 25)], Vec::new())];
    let suppressions = SuppressionContext::empty();
    let offsets: Vec<u32> = vec![0, 10, 20, 30];
    let mut line_offsets = FxHashMap::default();
    line_offsets.insert(FileId(0), offsets.as_slice());

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);

    assert_eq!(violations.len(), 1);
    let v = &violations[0];
    assert!(v.path.ends_with("src/app.ts"));
    assert_eq!(v.line, 3);
    assert_eq!(v.col, 5);
    assert_eq!(v.pack, "team-policy");
    assert_eq!(v.rule_id, "no-console");
    assert_eq!(v.kind, PolicyRuleKind::BannedCall);
    assert_eq!(v.matched, "console.log");
    assert_eq!(v.severity, PolicyViolationSeverity::Warn);
}

#[test]
fn banned_call_matches_import_resolved_canonical_path() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_call("no-exec", &["child_process.*"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    // import { execSync } from "node:child_process"; execSync(...)
    let modules = vec![module(
        0,
        vec![callee("execSync", 0)],
        vec![import(
            "node:child_process",
            ImportedName::Named("execSync".to_string()),
            "execSync",
            false,
        )],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].matched, "execSync");
}

#[test]
fn banned_call_matches_new_form_and_reports_new_prefix() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_call("no-clock", &["Date"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        vec![new_callee("Date", 0), callee("Date", 10)],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    let matched: Vec<&str> = violations.iter().map(|v| v.matched.as_str()).collect();
    assert_eq!(matched, vec!["new Date", "Date"]);
}

#[test]
fn banned_call_matches_globalthis_prefix_without_breaking_explicit_rules() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_call(
            "no-nondeterminism",
            &["Math.random", "window.alert", "fetch", "Date"],
        )])],
        Severity::Error,
    );
    let graph = build_graph(&root, &["src/sim.ts"]);
    let modules = vec![module(
        0,
        vec![
            callee("globalThis.Math.random", 0),
            callee("globalThis.window.alert", 10),
            callee("globalThis.fetch", 20),
            new_callee("globalThis.Date", 30),
            callee("globalThis.globalThis.Math.random", 40),
            callee("window.Math.random", 50),
            callee("self.Math.random", 60),
            callee("global.Math.random", 70),
            callee("foo.globalThis.Math.random", 80),
            callee("globalThis", 90),
        ],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    let matched: Vec<&str> = violations.iter().map(|v| v.matched.as_str()).collect();
    assert_eq!(
        matched,
        vec![
            "globalThis.Math.random",
            "globalThis.window.alert",
            "globalThis.fetch",
            "new globalThis.Date",
            "globalThis.globalThis.Math.random",
        ]
    );

    let explicit_config = make_config(
        root,
        vec![pack(vec![banned_call("no-globalthis", &["globalThis.*"])])],
        Severity::Error,
    );
    let explicit_modules = vec![module(
        0,
        vec![
            callee("globalThis.Math.random", 0),
            callee("Math.random", 10),
        ],
        Vec::new(),
    )];
    let explicit_violations = find_policy_violations(
        &graph,
        &explicit_modules,
        &explicit_config,
        &suppressions,
        &line_offsets,
    );
    let explicit_matched: Vec<&str> = explicit_violations
        .iter()
        .map(|v| v.matched.as_str())
        .collect();
    assert_eq!(explicit_matched, vec!["globalThis.Math.random"]);
}

#[test]
fn banned_effect_ignores_new_form() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect(
            "no-process",
            &[EffectKind::Process],
        )])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    // The call form of `Function` is the positive control for this rule.
    let modules = vec![module(
        0,
        vec![new_callee("Function", 0), callee("Function", 10)],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    let matched: Vec<&str> = violations.iter().map(|v| v.matched.as_str()).collect();
    assert_eq!(matched, vec!["process: Function"]);
}

/// The security catalogue has rows for calls that can use too much memory or
/// CPU time on untrusted input. Such a call has no process effect
/// (fallow-rs/fallow#6902).
#[test]
fn banned_effect_ignores_calls_that_only_build_a_value() {
    let callees = [
        "Str.repeat",
        "text.padStart",
        "text.padEnd",
        "Array",
        "RegExp",
        "Buffer.alloc",
        "Buffer.allocUnsafe",
        "eval",
    ];
    let callees = callees
        .iter()
        .zip(0..)
        .map(|(path, offset)| callee(path, offset * 10))
        .collect();
    assert_eq!(
        banned_effect_matches(EffectKind::Process, module(0, callees, Vec::new())),
        vec!["process: eval"]
    );
}

#[test]
fn banned_effect_matches_catalogue_effect() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect(
            "no-network",
            &[EffectKind::Network],
        )])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(0, vec![callee("fetch", 0)], Vec::new())];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);

    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].kind, PolicyRuleKind::BannedEffect);
    assert_eq!(violations[0].matched, "network: fetch");
}

#[test]
fn banned_effect_ignores_browser_api_queries_while_flagging_database_calls() {
    // Standard browser and WebExtension `.query()` APIs must not classify as
    // `database` (#6607), while database `.query` / `.execute` calls stay
    // reported, including on local receivers named `browser` or `chrome`.
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect(
            "no-database",
            &[EffectKind::Database],
        )])],
        Severity::Error,
    );
    let callees = |names: &[&str]| {
        names
            .iter()
            .enumerate()
            .map(|(idx, name)| callee(name, u32::try_from(idx * 10).unwrap_or(0)))
            .collect()
    };
    let graph = build_graph(&root, &["src/extension.ts", "src/db.ts"]);
    let modules = vec![
        module(
            0,
            callees(&[
                "chrome.tabs.query",
                "browser.tabs.query",
                "chrome.tabGroups.query",
                "browser.tabGroups.query",
                "navigator.permissions.query",
                "navigator.locks.query",
                "globalThis.chrome.tabs.query",
                "window.browser.tabs.query",
                "self.navigator.permissions.query",
                "document.querySelector",
            ]),
            Vec::new(),
        ),
        module(
            1,
            callees(&[
                "db.query",
                "pool.execute",
                "this.db.query",
                "chromeDb.query",
                "browser.query",
                "browser.db.execute",
                "chrome.db.query",
            ]),
            Vec::new(),
        ),
    ];
    let violations = find_policy_violations(
        &graph,
        &modules,
        &config,
        &SuppressionContext::empty(),
        &FxHashMap::default(),
    );
    let matched: Vec<&str> = violations.iter().map(|v| v.matched.as_str()).collect();
    assert_eq!(
        matched,
        vec![
            "database: db.query",
            "database: pool.execute",
            "database: this.db.query",
            "database: chromeDb.query",
            "database: browser.query",
            "database: browser.db.execute",
            "database: chrome.db.query",
        ]
    );
}

#[test]
fn banned_effect_ignores_webextension_package_imports_while_flagging_pg() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect(
            "no-database",
            &[EffectKind::Database],
        )])],
        Severity::Error,
    );
    let graph = build_graph(
        &root,
        &["src/polyfill.ts", "src/polyfill.cjs", "src/shadowed-pg.ts"],
    );
    let mut cjs_polyfill = module(1, vec![callee("ext.tabs.query", 0)], Vec::new());
    cjs_polyfill
        .require_calls
        .push(require_call("webextension-polyfill", Some("ext"), &[]));
    let modules = vec![
        module(
            0,
            vec![
                callee("browser.tabs.query", 0),
                callee("ext.tabs.query", 10),
                callee("wxtBrowser.tabs.query", 20),
            ],
            vec![
                import(
                    "webextension-polyfill",
                    ImportedName::Default,
                    "browser",
                    false,
                ),
                import("webextension-polyfill", ImportedName::Default, "ext", false),
                import(
                    "wxt/browser",
                    ImportedName::Named("browser".to_owned()),
                    "wxtBrowser",
                    false,
                ),
            ],
        ),
        cjs_polyfill,
        module(
            2,
            vec![callee("browser.query", 0)],
            vec![import("pg", ImportedName::Default, "browser", false)],
        ),
    ];
    let violations = find_policy_violations(
        &graph,
        &modules,
        &config,
        &SuppressionContext::empty(),
        &FxHashMap::default(),
    );
    let matched: Vec<&str> = violations.iter().map(|v| v.matched.as_str()).collect();
    assert_eq!(matched, vec!["database: browser.query"]);
}

#[test]
fn banned_effect_ignores_a_call_of_an_assignment_sink_path() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect("no-dom", &[EffectKind::Dom])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    // The catalogue knows `*.innerHTML` only as an assignment target, so a call of a
    // method with that name has no DOM effect.
    let modules = vec![module(
        0,
        vec![
            callee("view.innerHTML", 0),
            callee("this.view.innerHTML", 10),
        ],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty(), "{violations:?}");
}

#[test]
fn banned_effect_classifies_a_this_rooted_field_chain() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect(
            "no-network",
            &[EffectKind::Network],
        )])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        vec![callee("this.res.setHeader", 0), callee("res.setHeader", 10)],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    let matched: Vec<&str> = violations.iter().map(|v| v.matched.as_str()).collect();
    assert_eq!(
        matched,
        vec!["network: this.res.setHeader", "network: res.setHeader"]
    );
}

#[test]
fn banned_effect_matches_the_exported_name_of_an_aliased_import() {
    // A provenance row matches the exported name of an aliased named import
    // (#5597). `load` calls `unserialize`; the local `unserialize` calls
    // `serialize`, which has no effect.
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect(
            "no-process",
            &[EffectKind::Process],
        )])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        vec![callee("load", 0), callee("unserialize", 10)],
        vec![
            import(
                "node-serialize",
                ImportedName::Named("unserialize".to_owned()),
                "load",
                false,
            ),
            import(
                "node-serialize",
                ImportedName::Named("serialize".to_owned()),
                "unserialize",
                false,
            ),
        ],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    let matched: Vec<&str> = violations.iter().map(|v| v.matched.as_str()).collect();
    assert_eq!(matched, vec!["process: load"]);
}

#[test]
fn banned_effect_honors_rule_zone_scope() {
    let root = PathBuf::from("/tmp/policy-test");
    let mut rule = banned_effect("pure-domain", &[EffectKind::Network]);
    rule.zones = vec!["domain".to_owned()];
    let mut config = make_config(root.clone(), vec![pack(vec![rule])], Severity::Warn);
    config.boundaries = fallow_config::BoundaryConfig {
        zones: vec![
            fallow_config::BoundaryZone {
                name: "domain".to_owned(),
                patterns: vec!["src/domain/**".to_owned()],
                auto_discover: Vec::new(),
                root: None,
                public_files: vec![],
            },
            fallow_config::BoundaryZone {
                name: "app".to_owned(),
                patterns: vec!["src/app/**".to_owned()],
                auto_discover: Vec::new(),
                root: None,
                public_files: vec![],
            },
        ],
        ..fallow_config::BoundaryConfig::default()
    }
    .resolve();
    let graph = build_graph(&root, &["src/domain/a.ts", "src/app/b.ts"]);
    let modules = vec![
        module(0, vec![callee("fetch", 0)], Vec::new()),
        module(1, vec![callee("fetch", 0)], Vec::new()),
    ];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);

    assert_eq!(violations.len(), 1);
    assert!(violations[0].path.ends_with("src/domain/a.ts"));
    assert_eq!(violations[0].matched, "network: fetch");
}

#[test]
fn banned_effect_honors_catalogue_enabler() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect("no-dom", &[EffectKind::Dom])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        vec![callee("BrowserWindow", 0)],
        vec![import(
            "electron",
            ImportedName::Named("BrowserWindow".to_string()),
            "BrowserWindow",
            false,
        )],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let without_electron = find_policy_violations_raw(PolicyAnalysisInput {
        graph: &graph,
        modules: &modules,
        resolved_modules: &[],
        config: &config,
        workspaces: &[],
        pkg: None,
        declared_deps: &FxHashSet::default(),
        suppressions: &suppressions,
        line_offsets_by_file: &line_offsets,
    });
    assert!(without_electron.is_empty());

    let declared_deps = FxHashSet::from_iter(["electron".to_string()]);
    let with_electron = find_policy_violations_raw(PolicyAnalysisInput {
        graph: &graph,
        modules: &modules,
        resolved_modules: &[],
        config: &config,
        workspaces: &[],
        pkg: None,
        declared_deps: &declared_deps,
        suppressions: &suppressions,
        line_offsets_by_file: &line_offsets,
    });
    assert_eq!(with_electron.len(), 1);
    assert_eq!(with_electron[0].matched, "dom: BrowserWindow");
}

#[test]
fn banned_effect_honors_catalogue_import_provenance() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect(
            "no-crypto",
            &[EffectKind::Crypto],
        )])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let crypto_module = module(
        0,
        vec![callee("crypto.verify", 0)],
        vec![import(
            "node:crypto",
            ImportedName::Namespace,
            "crypto",
            false,
        )],
    );
    let crypto_violations = find_policy_violations(
        &graph,
        &[crypto_module],
        &config,
        &suppressions,
        &line_offsets,
    );
    assert!(crypto_violations.is_empty());

    let jwt_module = module(
        0,
        vec![callee("jwt.verify", 0)],
        vec![import("jsonwebtoken", ImportedName::Default, "jwt", false)],
    );
    let jwt_violations =
        find_policy_violations(&graph, &[jwt_module], &config, &suppressions, &line_offsets);
    assert_eq!(jwt_violations.len(), 1);
    assert_eq!(jwt_violations[0].matched, "crypto: jwt.verify");
}

#[test]
fn banned_effect_honors_commonjs_import_provenance() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect(
            "no-crypto",
            &[EffectKind::Crypto],
        )])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.cjs"]);
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();
    let mut module = module(0, vec![callee("crypto.createHash", 0)], Vec::new());
    module
        .require_calls
        .push(require_call("node:crypto", Some("crypto"), &[]));

    let violations =
        find_policy_violations(&graph, &[module], &config, &suppressions, &line_offsets);

    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].matched, "crypto: crypto.createHash");
}

#[test]
fn banned_call_ignores_same_named_local_without_matching_import() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_call("no-exec", &["child_process.exec"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    // A local function `exec` with no child_process import: written path
    // `exec` does not match `child_process.exec`, and no canonical path
    // exists.
    let modules = vec![module(0, vec![callee("exec", 0)], Vec::new())];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());
}

#[test]
fn banned_import_matches_segment_aware_specifiers() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_import("no-moment", &["moment"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        Vec::new(),
        vec![
            import("moment", ImportedName::Default, "moment", false),
            import("moment/locale/nl", ImportedName::SideEffect, "", false),
            import("moment-timezone", ImportedName::Default, "momentTz", false),
        ],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    let matched: Vec<&str> = violations.iter().map(|v| v.matched.as_str()).collect();
    assert_eq!(matched, vec!["moment", "moment/locale/nl"]);
    assert!(
        violations
            .iter()
            .all(|v| v.kind == PolicyRuleKind::BannedImport)
    );
}

#[test]
fn banned_import_trailing_star_matches_deep_imports_only() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_import(
            "no-ui-deep-imports",
            &["@org/ui/*", "lodash"],
        )])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        Vec::new(),
        vec![
            import("@org/ui", ImportedName::Default, "ui", false),
            import(
                "@org/ui/internal/a",
                ImportedName::Default,
                "internal",
                false,
            ),
            import("@org/ui-kit", ImportedName::Default, "kit", false),
            import("lodash", ImportedName::Default, "_", false),
            import("lodash/fp", ImportedName::Default, "fp", false),
        ],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    let matched: Vec<&str> = violations.iter().map(|v| v.matched.as_str()).collect();
    assert_eq!(matched, vec!["@org/ui/internal/a", "lodash", "lodash/fp"]);
}

#[test]
fn banned_export_flags_default_and_prefix_matches() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_export(
            "no-domain-exports",
            &["default", "internal*"],
        )])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/domain.ts"]);
    let mut module = module(0, Vec::new(), Vec::new());
    module.exports = vec![
        export(ExportName::Default, false, 0),
        export(ExportName::Named("internalHelper".to_owned()), false, 12),
        export(ExportName::Named("publicHelper".to_owned()), false, 24),
    ]
    .into();
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &[module], &config, &suppressions, &line_offsets);

    assert_eq!(violations.len(), 2);
    assert_eq!(violations[0].kind, PolicyRuleKind::BannedExport);
    assert_eq!(
        violations
            .iter()
            .map(|violation| violation.matched.as_str())
            .collect::<Vec<_>>(),
        vec!["default", "internalHelper"]
    );
}

#[test]
fn banned_export_can_ignore_type_only_exports() {
    let root = PathBuf::from("/tmp/policy-test");
    let mut rule = banned_export("no-internal-types", &["Internal*"]);
    rule.ignore_type_only = true;
    let config = make_config(root.clone(), vec![pack(vec![rule])], Severity::Warn);
    let graph = build_graph(&root, &["src/domain.ts"]);
    let mut module = module(0, Vec::new(), Vec::new());
    module.exports = vec![
        export(ExportName::Named("InternalType".to_owned()), true, 0),
        export(ExportName::Named("InternalValue".to_owned()), false, 12),
    ]
    .into();
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &[module], &config, &suppressions, &line_offsets);

    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].matched, "InternalValue");
}

#[test]
fn banned_import_covers_re_exports() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_import("no-moment", &["moment"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/barrel.ts"]);
    let mut m = module(0, Vec::new(), Vec::new());
    m.re_exports.push(ReExportInfo {
        source: "moment".to_string(),
        imported_name: "*".to_string(),
        exported_name: "*".to_string(),
        is_type_only: false,
        span: oxc_span::Span::new(0, 10),
        statement_span: oxc_span::Span::new(0, 0),
        source_span: oxc_span::Span::new(0, 0),
        visibility: VisibilityTag::None,
        expected_unused_reason: None,
    });
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations = find_policy_violations(&graph, &[m], &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
}

fn dynamic_import(
    source: &str,
    destructured: &[&str],
    is_speculative: bool,
    span_start: u32,
) -> DynamicImportInfo {
    DynamicImportInfo {
        source: source.to_string(),
        span: oxc_span::Span::new(span_start, span_start + 10),
        destructured_names: destructured.iter().map(ToString::to_string).collect(),
        destructured_locals: destructured
            .iter()
            .map(|name| (name.to_string(), name.to_string()))
            .collect(),
        local_name: None,
        is_speculative,
        value_escapes: false,
    }
}

#[test]
fn banned_import_covers_dynamic_imports_and_requires_and_skips_speculative() {
    let mut m = module(0, Vec::new(), Vec::new());
    m.dynamic_imports
        .push(dynamic_import("three/addons/GLTFLoader.js", &[], false, 0));
    m.dynamic_imports.push(dynamic_import(
        "three/addons/Destructured.js",
        &["A", "B"],
        false,
        20,
    ));
    m.dynamic_imports
        .push(dynamic_import("three/addons/Speculative.js", &[], true, 40));
    m.require_calls.push(require_call(
        "three/addons/Controls.js",
        None,
        &["OrbitControls", "TrackballControls"],
    ));

    assert_eq!(
        matched_values(banned_import("no-addons", &["three/addons/*"]), m),
        vec![
            "three/addons/Controls.js",
            "three/addons/GLTFLoader.js",
            "three/addons/Destructured.js",
        ]
    );
}

#[test]
fn banned_import_allow_names_maps_runtime_destructured_names_else_star() {
    let mut m = module(0, Vec::new(), Vec::new());
    m.dynamic_imports
        .push(dynamic_import("three", &["Vector3"], false, 0));
    m.dynamic_imports
        .push(dynamic_import("three", &["Vector3", "Mesh"], false, 20));
    m.dynamic_imports
        .push(dynamic_import("three", &[], false, 40));
    m.dynamic_imports
        .push(dynamic_import("three", &["Mesh"], true, 60));
    m.require_calls
        .push(require_call("three", None, &["Vector3"]));
    m.require_calls
        .push(require_call("three", None, &["Vector3", "Group"]));
    m.require_calls
        .push(require_call("three", Some("three"), &[]));

    assert_eq!(
        matched_values(banned_import_with_list(&["Vector3"]), m),
        vec!["three: Group", "three: *", "three: Mesh", "three: *",]
    );
}

#[test]
fn banned_import_ignore_type_only_skips_type_only_import_equals_require() {
    let mut rule = banned_import("no-three", &["three"]);
    rule.ignore_type_only = true;
    let mut type_only_req = require_call("three", Some("ThreeType"), &[]);
    type_only_req.is_type_only = true;
    let mut value_req = require_call("three", Some("three"), &[]);
    value_req.span = oxc_span::Span::new(20, 30);
    let mut m = module(0, Vec::new(), Vec::new());
    m.require_calls.push(type_only_req);
    m.require_calls.push(value_req);

    assert_eq!(matched_values(rule, m), vec!["three"]);
}

fn banned_import_with_list(names: &[&str]) -> RulePackRule {
    RulePackRule {
        allow_names: names.iter().map(ToString::to_string).collect(),
        ..banned_import("no-three", &["three"])
    }
}

fn re_export(imported: &str, exported: &str) -> ReExportInfo {
    ReExportInfo {
        source: "three".to_string(),
        imported_name: imported.to_string(),
        exported_name: exported.to_string(),
        is_type_only: false,
        span: oxc_span::Span::new(0, 10),
        statement_span: oxc_span::Span::new(0, 0),
        source_span: oxc_span::Span::new(0, 0),
        visibility: VisibilityTag::None,
        expected_unused_reason: None,
    }
}

fn matched_values(rule: RulePackRule, m: ModuleInfo) -> Vec<String> {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(root.clone(), vec![pack(vec![rule])], Severity::Warn);
    let graph = build_graph(&root, &["src/a.ts"]);
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();
    find_policy_violations(&graph, &[m], &config, &suppressions, &line_offsets)
        .into_iter()
        .map(|violation| violation.matched)
        .collect()
}

#[test]
fn allow_names_reports_only_sites_that_bind_no_listed_name() {
    let m = module(
        0,
        Vec::new(),
        vec![
            import(
                "three",
                ImportedName::Named("Vector3".to_string()),
                "V",
                false,
            ),
            import(
                "three",
                ImportedName::Named("Mesh".to_string()),
                "Vector3",
                false,
            ),
            import("three", ImportedName::Default, "D", false),
            import("three", ImportedName::Namespace, "T", false),
            import("three", ImportedName::SideEffect, "", false),
        ],
    );
    assert_eq!(
        matched_values(banned_import_with_list(&["Vector3"]), m),
        [
            "three: Mesh",
            "three: default",
            "three: *",
            "three: side-effect"
        ]
    );
}

#[test]
fn allow_names_star_forms_report_even_when_the_list_holds_the_star_text() {
    // Pack validation rejects this entry. The matcher must still not depend on
    // that check, because the re-export model spells a star as `*`.
    let mut m = module(
        0,
        Vec::new(),
        vec![import("three", ImportedName::Namespace, "T", false)],
    );
    m.re_exports.push(re_export("*", "*"));
    m.re_exports.push(re_export("*", "NS"));
    m.re_exports.push(re_export("Vector3", "Vector3"));
    assert_eq!(
        matched_values(banned_import_with_list(&["*", "Vector3"]), m),
        ["three: *", "three: *", "three: *"]
    );
}

#[test]
fn deny_names_reports_denied_and_star_forms_but_allows_other_names_and_side_effects() {
    let mut rule = rule("deny-run-sync", RulePackRuleKind::BannedImport);
    rule.specifiers = vec!["effect".to_owned()];
    rule.deny_names = vec!["runSync".to_owned(), "default".to_owned()];
    rule.match_subpaths = false;

    let m = module(
        0,
        Vec::new(),
        vec![
            import(
                "effect",
                ImportedName::Named("runSync".into()),
                "runSync",
                false,
            ),
            import(
                "effect",
                ImportedName::Named("Effect".into()),
                "Effect",
                false,
            ),
            import("effect", ImportedName::Default, "EffectDefault", false),
            import("effect", ImportedName::Namespace, "E", false),
            import("effect", ImportedName::SideEffect, "", false),
            // Subpath must NOT match when match_subpaths is false.
            import(
                "effect/Schema",
                ImportedName::Named("runSync".into()),
                "runSync",
                false,
            ),
        ],
    );
    assert_eq!(
        matched_values(rule, m),
        ["effect: runSync", "effect: default", "effect: *"]
    );
}

#[test]
fn allow_names_consumes_a_suppression_only_on_a_reported_site() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_import_with_list(&["Vector3"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/a.ts"]);
    let consumed = |name: &str| {
        let mut m = module(
            0,
            Vec::new(),
            vec![import(
                "three",
                ImportedName::Named(name.to_string()),
                name,
                false,
            )],
        );
        m.suppressions
            .push(fallow_types::suppress::Suppression::finding(
                1,
                1,
                crate::suppress::Rule::PolicyViolation,
            ));
        let modules = vec![m];
        let suppressions = SuppressionContext::new(&modules);
        let offsets: Vec<u32> = vec![0];
        let mut line_offsets = FxHashMap::default();
        line_offsets.insert(FileId(0), offsets.as_slice());
        let violations =
            find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
        assert!(violations.is_empty(), "{violations:?}");
        suppressions.used_count()
    };
    assert_eq!(consumed("Vector3"), 0, "an allowed site reports nothing");
    assert_eq!(consumed("Mesh"), 1, "a reported site consumes the comment");
}

#[test]
fn policy_finding_explains_the_list_only_for_a_rule_with_a_list() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![
            banned_import_with_list(&["Vector3"]),
            banned_import("no-moment", &["moment"]),
        ])],
        Severity::Warn,
    );
    let note = |rule_id: &str, matched: &str| {
        let finding = super::policy_finding(
            fallow_types::results::PolicyViolation {
                path: root.join("src/a.ts"),
                line: 1,
                col: 0,
                pack: "team-policy".to_string(),
                rule_id: rule_id.to_string(),
                kind: PolicyRuleKind::BannedImport,
                matched: matched.to_string(),
                severity: PolicyViolationSeverity::Warn,
                message: None,
            },
            &config,
        );
        let fallow_types::output::FindingAction::Fix(fix) = &finding.actions[0] else {
            panic!("first action is the fix");
        };
        fix.note.clone().expect("fix has a note")
    };
    assert!(
        note("no-three", "three: Mesh")
            .starts_with("Rule `team-policy/no-three` allows only listed names")
    );
    assert!(
        note("no-moment", "moment")
            .starts_with("Rule `team-policy/no-moment` from the configured rule packs bans")
    );
}

#[test]
fn ignore_type_only_skips_type_imports() {
    let root = PathBuf::from("/tmp/policy-test");
    let mut import_rule = banned_import("no-moment", &["moment"]);
    import_rule.ignore_type_only = true;
    let config = make_config(root.clone(), vec![pack(vec![import_rule])], Severity::Warn);
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        Vec::new(),
        vec![
            import(
                "moment",
                ImportedName::Named("Moment".to_string()),
                "Moment",
                true,
            ),
            import("moment", ImportedName::Default, "moment", false),
        ],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1, "only the value import should fire");
}

#[test]
fn type_only_imports_flagged_by_default() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_import("no-moment", &["moment"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        Vec::new(),
        vec![import(
            "moment",
            ImportedName::Named("Moment".to_string()),
            "Moment",
            true,
        )],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
}

#[test]
fn files_and_exclude_globs_scope_rules() {
    let root = PathBuf::from("/tmp/policy-test");
    let mut call_rule = banned_call("no-console", &["console.*"]);
    call_rule.files = vec!["src/**".to_string()];
    call_rule.exclude = vec!["src/tooling/**".to_string()];
    let config = make_config(root.clone(), vec![pack(vec![call_rule])], Severity::Warn);
    let graph = build_graph(
        &root,
        &["src/app.ts", "src/tooling/dev.ts", "scripts/build.ts"],
    );
    let modules = vec![
        module(0, vec![callee("console.log", 0)], Vec::new()),
        module(1, vec![callee("console.log", 0)], Vec::new()),
        module(2, vec![callee("console.log", 0)], Vec::new()),
    ];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert!(violations[0].path.ends_with("src/app.ts"));
}

#[test]
fn per_rule_severity_overrides_master() {
    let root = PathBuf::from("/tmp/policy-test");
    let mut error_rule = banned_call("no-console", &["console.*"]);
    error_rule.severity = Some(Severity::Error);
    let warn_rule = banned_import("no-moment", &["moment"]);
    let config = make_config(
        root.clone(),
        vec![pack(vec![error_rule, warn_rule])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        vec![callee("console.log", 0)],
        vec![import("moment", ImportedName::Default, "moment", false)],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 2);
    let by_rule: FxHashMap<&str, PolicyViolationSeverity> = violations
        .iter()
        .map(|v| (v.rule_id.as_str(), v.severity))
        .collect();
    assert_eq!(by_rule["no-console"], PolicyViolationSeverity::Error);
    assert_eq!(by_rule["no-moment"], PolicyViolationSeverity::Warn);
}

#[test]
fn rule_severity_off_disables_only_that_rule() {
    let root = PathBuf::from("/tmp/policy-test");
    let mut off_rule = banned_call("no-console", &["console.*"]);
    off_rule.severity = Some(Severity::Off);
    let live_rule = banned_call("no-fetch", &["fetch"]);
    let config = make_config(
        root.clone(),
        vec![pack(vec![off_rule, live_rule])],
        Severity::Error,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        vec![callee("console.log", 0), callee("fetch", 5)],
        Vec::new(),
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule_id, "no-fetch");
    assert_eq!(violations[0].severity, PolicyViolationSeverity::Error);
}

#[test]
fn per_file_override_off_is_a_kill_switch() {
    let root = PathBuf::from("/tmp/policy-test");
    let mut error_rule = banned_call("no-console", &["console.*"]);
    error_rule.severity = Some(Severity::Error);
    let mut config = FallowConfig {
        rules: RulesConfig {
            policy_violation: Severity::Warn,
            ..RulesConfig::default()
        },
        overrides: vec![ConfigOverride {
            files: vec!["src/legacy/**".to_string()],
            rules: PartialRulesConfig {
                policy_violation: Some(Severity::Off),
                ..PartialRulesConfig::default()
            },
        }],
        ..Default::default()
    }
    .resolve(root.clone(), OutputFormat::Human, 1, true, true, None);
    config.rule_packs = vec![pack(vec![error_rule])];

    let graph = build_graph(&root, &["src/legacy/old.ts", "src/app.ts"]);
    let modules = vec![
        module(0, vec![callee("console.log", 0)], Vec::new()),
        module(1, vec![callee("console.log", 0)], Vec::new()),
    ];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert!(violations[0].path.ends_with("src/app.ts"));
}

#[test]
fn line_and_file_suppressions_are_honored_and_consumed() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_call("no-console", &["console.*"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/line.ts", "src/file.ts"]);

    // line.ts: suppression on line 3 where the call sits.
    let mut line_module = module(0, vec![callee("console.log", 25)], Vec::new());
    line_module
        .suppressions
        .push(fallow_types::suppress::Suppression::finding(
            3,
            2,
            crate::suppress::Rule::PolicyViolation,
        ));
    line_module.line_offsets = vec![0, 10, 20, 30].into();

    // file.ts: file-wide suppression.
    let mut file_module = module(1, vec![callee("console.log", 0)], Vec::new());
    file_module
        .suppressions
        .push(fallow_types::suppress::Suppression::finding(
            0,
            1,
            crate::suppress::Rule::PolicyViolation,
        ));

    let modules = vec![line_module, file_module];
    let suppressions = SuppressionContext::new(&modules);
    let offsets: Vec<u32> = vec![0, 10, 20, 30];
    let mut line_offsets = FxHashMap::default();
    line_offsets.insert(FileId(0), offsets.as_slice());

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());

    let stale = suppressions.find_stale(&graph, &config);
    assert!(
        stale.is_empty(),
        "consumed policy suppressions must not be stale: {stale:?}"
    );
}

#[test]
fn scoped_policy_suppression_only_suppresses_matching_rule() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![
            banned_import("no-moment", &["moment"]),
            banned_import("no-moment-alt", &["moment"]),
        ])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let mut module = module(
        0,
        Vec::new(),
        vec![import("moment", ImportedName::Default, "moment", false)],
    );
    module
        .suppressions
        .push(fallow_types::suppress::Suppression::policy_rule(
            1,
            0,
            "team-policy",
            "no-moment",
        ));
    let modules = vec![module];
    let suppressions = SuppressionContext::new(&modules);
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule_id, "no-moment-alt");
    assert!(suppressions.find_stale(&graph, &config).is_empty());
}

#[test]
fn file_scoped_policy_suppression_only_suppresses_matching_rule() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![
            banned_import("no-moment", &["moment"]),
            banned_import("no-moment-alt", &["moment"]),
        ])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let mut module = module(
        0,
        Vec::new(),
        vec![import("moment", ImportedName::Default, "moment", false)],
    );
    module
        .suppressions
        .push(fallow_types::suppress::Suppression::policy_rule(
            0,
            1,
            "team-policy",
            "no-moment",
        ));
    let modules = vec![module];
    let suppressions = SuppressionContext::new(&modules);
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].rule_id, "no-moment-alt");
    assert!(suppressions.find_stale(&graph, &config).is_empty());
}

#[test]
fn stale_scoped_policy_suppression_preserves_full_token() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_import("no-moment", &["moment"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let mut module = module(0, Vec::new(), Vec::new());
    module
        .suppressions
        .push(fallow_types::suppress::Suppression::policy_rule(
            0,
            1,
            "team-policy",
            "removed-rule",
        ));
    let modules = vec![module];
    let suppressions = SuppressionContext::new(&modules);

    let stale = suppressions.find_stale(&graph, &config);
    assert_eq!(stale.len(), 1);
    assert!(matches!(
        &stale[0].origin,
        SuppressionOrigin::Comment {
            finding_kind: Some(token),
            is_file_level: true,
            kind_known: true,
            ..
        } if token == "policy-violation:team-policy/removed-rule"
    ));
}

#[test]
fn scoped_policy_suppression_is_dormant_when_master_is_off() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_import("no-moment", &["moment"])])],
        Severity::Off,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let mut module = module(0, Vec::new(), Vec::new());
    module
        .suppressions
        .push(fallow_types::suppress::Suppression::policy_rule(
            0,
            1,
            "team-policy",
            "no-moment",
        ));
    let modules = vec![module];
    let suppressions = SuppressionContext::new(&modules);

    assert!(suppressions.find_stale(&graph, &config).is_empty());
}

#[test]
fn scoped_policy_suppression_is_dormant_when_rule_is_off() {
    let root = PathBuf::from("/tmp/policy-test");
    let mut disabled_rule = banned_import("no-moment", &["moment"]);
    disabled_rule.severity = Some(Severity::Off);
    let config = make_config(
        root.clone(),
        vec![pack(vec![disabled_rule])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let mut module = module(0, Vec::new(), Vec::new());
    module
        .suppressions
        .push(fallow_types::suppress::Suppression::policy_rule(
            0,
            1,
            "team-policy",
            "no-moment",
        ));
    let modules = vec![module];
    let suppressions = SuppressionContext::new(&modules);

    assert!(suppressions.find_stale(&graph, &config).is_empty());
}

#[test]
fn no_packs_means_no_findings() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(root.clone(), Vec::new(), Severity::Error);
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(0, vec![callee("console.log", 0)], Vec::new())];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());
}

#[test]
fn message_is_carried_onto_findings() {
    let root = PathBuf::from("/tmp/policy-test");
    let mut call_rule = banned_call("no-console", &["console.*"]);
    call_rule.message = Some("Use the logger facade.".to_string());
    let config = make_config(root.clone(), vec![pack(vec![call_rule])], Severity::Warn);
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(0, vec![callee("console.log", 0)], Vec::new())];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert_eq!(
        violations[0].message.as_deref(),
        Some("Use the logger facade.")
    );
}

#[test]
fn scope_glob_single_star_stays_within_one_segment() {
    let globs = ConfigGlobs::compile(std::path::Path::new(""), &["src/*.ts".to_string()]);
    assert!(globs.is_match("src/a.ts"));
    assert!(!globs.is_match("src/nested/a.ts"));
}

/// Run one `banned-effect` rule over a module and return the matched texts.
fn banned_effect_matches(effect: EffectKind, module: ModuleInfo) -> Vec<String> {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_effect("no-effect", &[effect])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();
    find_policy_violations(&graph, &[module], &config, &suppressions, &line_offsets)
        .into_iter()
        .map(|violation| violation.matched)
        .collect()
}

#[test]
fn banned_effect_matches_a_named_node_module_import() {
    let module = module(
        0,
        vec![callee("exec", 0)],
        vec![import(
            "node:child_process",
            ImportedName::Named("exec".to_string()),
            "exec",
            false,
        )],
    );

    assert_eq!(
        banned_effect_matches(EffectKind::Shell, module),
        ["shell: exec"]
    );
}

fn local_callee(path: &str, span_start: u32) -> CalleeUse {
    CalleeUse {
        root_local: true,
        ..callee(path, span_start)
    }
}

#[test]
fn banned_effect_ignores_a_local_root_that_hides_an_import() {
    // `go` is a parameter at 0 and the React Router import at 10 (#6108).
    let module = module(
        0,
        vec![local_callee("go", 0), callee("go", 10)],
        vec![import(
            "react-router",
            ImportedName::Named("redirect".to_string()),
            "go",
            false,
        )],
    );

    assert_eq!(
        banned_effect_matches(EffectKind::Network, module),
        ["network: go"]
    );
}

#[test]
fn banned_effect_ignores_a_local_root_with_the_name_of_a_node_import() {
    let module = module(
        0,
        vec![local_callee("exec", 0)],
        vec![import(
            "node:child_process",
            ImportedName::Named("exec".to_string()),
            "exec",
            false,
        )],
    );

    assert!(banned_effect_matches(EffectKind::Shell, module).is_empty());
}

#[test]
fn banned_call_ignores_the_canonical_path_of_a_hidden_import() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_call("no-exec", &["child_process.*"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/app.ts"]);
    let modules = vec![module(
        0,
        vec![local_callee("execSync", 0)],
        vec![import(
            "node:child_process",
            ImportedName::Named("execSync".to_string()),
            "execSync",
            false,
        )],
    )];
    let suppressions = SuppressionContext::empty();
    let line_offsets = FxHashMap::default();

    let violations =
        find_policy_violations(&graph, &modules, &config, &suppressions, &line_offsets);
    assert!(violations.is_empty());
}

#[test]
fn banned_effect_matches_a_destructured_node_module_require() {
    let mut shell = module(0, vec![callee("execSync", 0)], Vec::new());
    shell
        .require_calls
        .push(require_call("child_process", None, &["execSync"]));
    let mut storage = module(0, vec![callee("unlinkSync", 0)], Vec::new());
    storage
        .require_calls
        .push(require_call("node:fs", None, &["unlinkSync"]));

    assert_eq!(
        banned_effect_matches(EffectKind::Shell, shell),
        ["shell: execSync"]
    );
    assert_eq!(
        banned_effect_matches(EffectKind::Storage, storage),
        ["storage: unlinkSync"]
    );
}

#[test]
fn banned_effect_matches_the_local_name_of_an_aliased_require() {
    let mut call = require_call("child_process", None, &["exec"]);
    call.destructured_locals = vec![("exec".to_string(), "run".to_string())];
    let mut aliased = module(0, vec![callee("run", 0)], Vec::new());
    aliased.require_calls.push(call.clone());
    let mut key_name = module(0, vec![callee("exec", 0)], Vec::new());
    key_name.require_calls.push(call);

    assert_eq!(
        banned_effect_matches(EffectKind::Shell, aliased),
        ["shell: run"]
    );
    assert!(banned_effect_matches(EffectKind::Shell, key_name).is_empty());
}

#[test]
fn banned_effect_ignores_a_local_with_the_name_of_a_node_module_member() {
    let module = module(0, vec![callee("exec", 0)], Vec::new());

    assert!(banned_effect_matches(EffectKind::Shell, module).is_empty());
}

#[test]
fn banned_effect_matches_fs_promises_on_a_module_import() {
    let module = module(
        0,
        vec![callee("fs.promises.rm", 0)],
        vec![import("node:fs", ImportedName::Default, "fs", false)],
    );

    assert_eq!(
        banned_effect_matches(EffectKind::Storage, module),
        ["storage: fs.promises.rm"]
    );
}

/// Issue #5164: a stale policy-rule marker gets no `next_line_kinds` hint,
/// because a finding-kind marker does not suppress a policy finding and the
/// hint would give the wrong advice.
#[test]
fn stale_policy_marker_names_no_other_kind() {
    let root = PathBuf::from("/tmp/policy-test");
    let config = make_config(
        root.clone(),
        vec![pack(vec![banned_call("no-console", &["console.*"])])],
        Severity::Warn,
    );
    let graph = build_graph(&root, &["src/line.ts"]);
    let mut line_module = module(0, Vec::new(), Vec::new());
    line_module
        .suppressions
        .push(fallow_types::suppress::Suppression::policy_rule(
            3,
            2,
            "team-policy",
            "no-console",
        ));
    let modules = vec![line_module];
    let suppressions = SuppressionContext::new(&modules);

    assert!(!suppressions.is_suppressed(FileId(0), 3, crate::suppress::Rule::UnusedExport));

    let stale = suppressions.find_stale(&graph, &config);
    assert_eq!(stale.len(), 1, "the policy marker is stale: {stale:?}");
    assert!(
        stale[0].next_line_kinds.is_empty(),
        "a policy marker must not name an issue kind: {:?}",
        stale[0].next_line_kinds
    );
}

/// Issue #5164: a kind whose rule is `off` gives no finding, so the stale
/// marker must not name it.
#[test]
fn stale_marker_does_not_name_a_kind_that_is_off() {
    let root = PathBuf::from("/tmp/policy-test");
    let mut config = make_config(root.clone(), Vec::new(), Severity::Warn);
    config.rules.unused_types = Severity::Off;
    let graph = build_graph(&root, &["src/line.ts"]);
    let mut line_module = module(0, Vec::new(), Vec::new());
    line_module
        .suppressions
        .push(fallow_types::suppress::Suppression::finding(
            3,
            2,
            crate::suppress::Rule::UnusedExport,
        ));
    let modules = vec![line_module];
    let suppressions = SuppressionContext::new(&modules);

    assert!(!suppressions.is_suppressed(FileId(0), 3, crate::suppress::Rule::UnusedType));
    assert!(!suppressions.is_suppressed(FileId(0), 3, crate::suppress::Rule::UnusedEnumMember));

    let stale = suppressions.find_stale(&graph, &config);
    assert_eq!(stale.len(), 1, "the marker is stale: {stale:?}");
    assert_eq!(
        stale[0].next_line_kinds,
        vec!["unused-enum-member".to_string()]
    );
}

/// The effect lookup with a scan of every catalogue row, as a reference for
/// [`super::effect_for_callee`].
fn effect_by_full_scan(
    module: &ModuleInfo,
    callee_path: &str,
    declared_deps: &FxHashSet<String>,
) -> Option<EffectKind> {
    let matchers = fallow_security::catalogue().matchers();
    let matches = |matcher: &fallow_security::Matcher,
                   path: &str,
                   alias: Option<&fallow_security::AliasedCallee<'_>>| {
        matches!(
            matcher.sink_shape,
            fallow_types::extract::SinkShape::Call
                | fallow_types::extract::SinkShape::MemberCall
                | fallow_types::extract::SinkShape::NewExpression
        ) && matcher.enabler_satisfied(declared_deps)
            && matcher.provenance_satisfied(
                module,
                path,
                fallow_security::ProvenanceBindings::ImportsAndRequires,
            )
            && matcher
                .first_matching_pattern(matcher.pattern_callee_path(path, alias))
                .is_some()
            && !matcher.is_imported_callee_excluded(module, path)
    };
    let alias = fallow_security::AliasedCallee::find(module, callee_path);
    if let Some(matcher) = matchers
        .iter()
        .find(|matcher| matches(matcher, callee_path, alias.as_ref()))
    {
        return Some(matcher.effect);
    }
    [
        super::super::boundary_calls::canonical_callee_path(module, callee_path),
        super::node_binding_callee_path(module, callee_path.into()),
    ]
    .into_iter()
    .flatten()
    .find_map(|path| {
        matchers
            .iter()
            .find(|matcher| matches(matcher, &path, None))
            .map(|matcher| matcher.effect)
    })
}

/// Modules that bind the leading identifier `head` of a catalogue path to
/// `source` in each supported way.
fn modules_binding(head: &str, source: &str) -> Vec<ModuleInfo> {
    let mut named_require = module(0, Vec::new(), Vec::new());
    named_require
        .require_calls
        .push(require_call(source, None, &[head]));
    let mut default_require = module(0, Vec::new(), Vec::new());
    default_require
        .require_calls
        .push(require_call(source, Some(head), &[]));
    vec![
        module(
            0,
            Vec::new(),
            vec![import(source, ImportedName::Default, head, false)],
        ),
        module(
            0,
            Vec::new(),
            vec![import(source, ImportedName::Namespace, "ns", false)],
        ),
        module(
            0,
            Vec::new(),
            vec![import(
                source,
                ImportedName::Named(head.to_owned()),
                head,
                false,
            )],
        ),
        module(
            0,
            Vec::new(),
            vec![import(
                source,
                ImportedName::Named(head.to_owned()),
                "aliased",
                false,
            )],
        ),
        module(
            0,
            Vec::new(),
            vec![import(
                source,
                ImportedName::Named(head.to_owned()),
                head,
                true,
            )],
        ),
        named_require,
        default_require,
    ]
}

/// The indexed lookup returns the effect of a full catalogue scan for paths
/// built from every catalogue pattern, under each import shape of the
/// provenance source and with and without the framework enablers.
#[test]
fn effect_lookup_agrees_with_a_full_catalogue_scan() {
    let catalogue = fallow_security::catalogue();
    let enablers: FxHashSet<String> = catalogue
        .matchers()
        .iter()
        .filter_map(|matcher| matcher.enabler.as_deref())
        .map(|enabler| match enabler.strip_suffix('/') {
            Some(scope) => format!("{scope}/plugin"),
            None => enabler.to_owned(),
        })
        .collect();
    let dep_sets = [FxHashSet::default(), enablers];
    let node_sources = ["node:fs", "node:fs/promises", "node:child_process", "fs"];

    let mut checked = 0_usize;
    let mut found = 0_usize;
    for matcher in catalogue.matchers() {
        for pattern in &matcher.callee_patterns {
            let raw = pattern.raw();
            let path = raw
                .strip_prefix("*.")
                .map_or_else(|| raw.to_owned(), |rest| format!("receiver.{rest}"));
            let path = path
                .strip_suffix(".*")
                .map_or_else(|| path.clone(), |rest| format!("{rest}.member"));
            let (head, rest) = path.split_once('.').unwrap_or((path.as_str(), ""));
            let rest = if rest.is_empty() {
                String::new()
            } else {
                format!(".{rest}")
            };
            let paths = [
                path.clone(),
                format!("deep.chain.{path}"),
                format!("ns.{path}"),
                format!("aliased{rest}"),
                format!("{path}.member"),
            ];
            let mut modules = vec![module(0, Vec::new(), Vec::new())];
            for source in matcher
                .import_provenance
                .as_deref()
                .into_iter()
                .chain(node_sources)
            {
                modules.extend(modules_binding(head, source));
            }
            for module in &modules {
                for path in &paths {
                    for deps in &dep_sets {
                        let expected = effect_by_full_scan(module, path, deps);
                        assert_eq!(
                            super::effect_for_callee(module, path.as_str(), deps),
                            expected,
                            "path {path} with imports {:?} and requires {:?}",
                            module.imports,
                            module.require_calls
                        );
                        checked += 1;
                        found += usize::from(expected.is_some());
                    }
                }
            }
        }
    }
    assert!(checked > 10_000, "the matrix checked only {checked} cases");
    assert!(found > 1_000, "the matrix found only {found} effects");
}
