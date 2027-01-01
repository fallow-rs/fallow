//! The contract of each registry rule with `rules`, `overrides`, the findings
//! gate, saved baselines and `baselines prune`.
//!
//! [`contract`] has no wildcard arm, so a new rule does not compile here before
//! it has a contract. Each test then runs the example project of the rule with
//! every other rule off, so a failure names the rule and the broken promise.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use fallow_output::explain::examples::{ExampleFile, rule_examples};
use fallow_output::explain::{all_rules, bare_rule_id, rule_command};
use fallow_output::{BaselineMode, BaselineScopeReasons, ScopeReason};
use fallow_types::results::AnalysisResults;
use fallow_types::rules::{RULES, Rule};
use fallow_types::semantic::SemanticAnalysisIdentity;
use serde_json::{Value, json};

use crate::baseline::{
    BaselineData, BaselineFile, BaselinePrune, BaselineSettings, DuplicationBaselineData,
    HealthBaselineData, prune_dead_code_baseline, prune_duplication_baseline,
    prune_health_baseline,
};
use crate::duplication::DuplicationReport;
use crate::programmatic::{
    AnalysisOptions, ArchitectureOptions, AuditOptions, BaselinePaths, ComplexityFlags,
    ComplexityOptions, DeadCodeOptions, DuplicationOptions, SecurityFlags, SecurityOptions,
    run_architecture, run_audit, run_dead_code, run_duplication, run_health, run_security,
    serialize_architecture_programmatic_json, serialize_audit_programmatic_json,
    serialize_dead_code_programmatic_json, serialize_duplication_programmatic_json,
    serialize_health_programmatic_json, serialize_security_programmatic_json,
};

/// What an `overrides` entry does to a finding of the rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Overrides {
    /// The entry sets the severity of the findings in the matching files.
    PerFile,
    /// The same, but the finding keeps the highest severity of its files, so
    /// the entry must match each of them.
    EachFile,
    /// Only the top-level severity counts. A run reports the entry as
    /// `override-rule-ineffective`.
    ProjectLevel,
}

/// What `--fail-on-findings` does to a `warn` finding. `--ci` sets the same
/// option.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Strict {
    /// The run fails.
    Blocks,
    /// The run passes, for the given reason.
    StaysAdvisory(&'static str),
}

/// The baseline section that holds the findings of the rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Saved {
    Entries,
    /// A baseline does not hide the finding, for the given reason.
    Never(&'static str),
}

#[derive(Clone, Copy)]
enum Contract {
    Gated {
        overrides: Overrides,
        strict: Strict,
        saved: Saved,
        /// A rule that must be on for this rule to have a finding.
        needs: Option<&'static str>,
    },
    /// The rule has no severity gate, for the given reason.
    Inventory(&'static str),
}

const fn gated(overrides: Overrides, strict: Strict, saved: Saved) -> Contract {
    Contract::Gated {
        overrides,
        strict,
        saved,
        needs: None,
    }
}

const fn needs(rule: &'static str) -> Contract {
    Contract::Gated {
        overrides: Overrides::PerFile,
        strict: Strict::Blocks,
        saved: Saved::Entries,
        needs: Some(rule),
    }
}

const NOT_COMPLEXITY: Saved =
    Saved::Never("the health section saves complexity, CRAP and file length findings only");

#[expect(
    clippy::too_many_lines,
    reason = "one match lists each rule, so the compiler finds a rule without a contract"
)]
fn contract(rule: Rule) -> Contract {
    use Overrides::{EachFile, PerFile, ProjectLevel};
    use Saved::{Entries, Never};
    use Strict::{Blocks, StaysAdvisory};
    match rule {
        Rule::UnusedFile
        | Rule::UnusedExport
        | Rule::UnusedType
        | Rule::PrivateTypeLeak
        | Rule::DeprecatedExportInUse
        | Rule::UnusedEnumMember
        | Rule::UnusedClassMember
        | Rule::UnusedProtectedClassMember
        | Rule::TestOnlyExport
        | Rule::TestOnlyFile
        | Rule::LowSignalTest
        | Rule::UnusedNamespaceMember
        | Rule::UnusedStoreMember
        | Rule::UnresolvedImport
        | Rule::DuplicateExportAlias
        | Rule::UnprovidedInject
        | Rule::UnrenderedComponent
        | Rule::UnusedComponentProp
        | Rule::AbsentComponentProp
        | Rule::ConstantParameter
        | Rule::UnusedReturnKey
        | Rule::UnusedFrozenObjectMember
        | Rule::UnusedArgumentKey
        | Rule::AbsentComponentSlot
        | Rule::AbsentComponentListener
        | Rule::UnusedComponentEmit
        | Rule::UnusedComponentInput
        | Rule::UnusedComponentOutput
        | Rule::UnusedSvelteEvent
        | Rule::UnusedServerAction
        | Rule::UnusedLoadDataKey
        | Rule::UnusedEffectLayer
        | Rule::UnusedTaggedError
        | Rule::UnproducedCatchTag
        | Rule::EmptyCatalogGroup
        | Rule::UnresolvedCatalogReference
        | Rule::UnusedDependencyOverride
        | Rule::MisconfiguredDependencyOverride
        | Rule::MissingUniqueConstraint
        | Rule::BoundaryViolation
        | Rule::BoundaryCoverage
        | Rule::BoundaryCallViolation
        | Rule::PolicyViolation
        | Rule::InvalidClientExport
        | Rule::MixedClientServerBarrel
        | Rule::MisplacedDirective
        | Rule::WriteOutsideTransaction
        | Rule::RouteCollision
        | Rule::DynamicSegmentNameConflict
        | Rule::MissingSuppressionReason
        | Rule::HighCyclomaticComplexity
        | Rule::HighCognitiveComplexity
        | Rule::HighCrapScore
        | Rule::LongFile => gated(PerFile, Blocks, Entries),

        Rule::CircularDependency | Rule::PackageCycle | Rule::CodeDuplication => {
            gated(EachFile, Blocks, Entries)
        }

        // The rule counts the exports that a namespace hides from `unused-export`.
        Rule::NamespaceEscape
        // The marker of the example names `unused-export`.
        | Rule::StaleSuppression => needs("unused-export"),

        Rule::UnusedDependency
        | Rule::UnusedDevDependency
        | Rule::UnusedOptionalDependency
        | Rule::UnlistedDependency
        | Rule::UnlistedBinary
        | Rule::TypeOnlyDependency
        | Rule::TestOnlyDependency
        | Rule::DevDependencyInProduction
        | Rule::UnusedCatalogEntry
        | Rule::DuplicateExport
        | Rule::ReExportCycle
        | Rule::UnconsumedWorkspaceExport
        | Rule::UnusedPackageImport
        | Rule::MissingPackageTarget => gated(ProjectLevel, Blocks, Entries),

        Rule::PropDrilling | Rule::ThinWrapper | Rule::DuplicatePropShape => gated(
            PerFile,
            StaysAdvisory("a component structure warning is a review hint"),
            Entries,
        ),

        Rule::InvalidSuppressionMarker => gated(
            PerFile,
            Blocks,
            Never("the duplication section saves clone groups only"),
        ),

        Rule::UntestedFile | Rule::UntestedExport | Rule::InvalidThresholdOverride => {
            gated(PerFile, Blocks, NOT_COMPLEXITY)
        }

        Rule::CssTokenDrift
        | Rule::CssDuplicateBlock
        | Rule::CssSelectorComplexity
        | Rule::CssDeadSurface
        | Rule::CssBrokenReference => gated(
            PerFile,
            StaysAdvisory("a styling warning is a design hint"),
            NOT_COMPLEXITY,
        ),

        Rule::WeakenedTest
        | Rule::AddedSuppression
        | Rule::TestOnlyBranch
        | Rule::DivergedCloneSibling
        | Rule::AddedDependency
        | Rule::DroppedMappedColumn => gated(
            PerFile,
            StaysAdvisory("a risk of the change itself is a question for the reviewer"),
            Never("the base commit is the comparison, so no finding is old"),
        ),

        Rule::ClientServerLeak
        | Rule::ServerOnlyImport
        | Rule::AngularTrustedHtml
        | Rule::CleartextTransport
        | Rule::CodeInjection
        | Rule::CommandInjection
        | Rule::DangerousHtml
        | Rule::DeprecatedCipher
        | Rule::DomDocumentWrite
        | Rule::DynamicModuleLoad
        | Rule::DynamicRegex
        | Rule::ElectronUnsafeWebpreferences
        | Rule::HardcodedSecret
        | Rule::HeaderInjection
        | Rule::InsecureCookie
        | Rule::InsecureRandomness
        | Rule::InsecureTempFile
        | Rule::JqueryHtml
        | Rule::JwtAlgNone
        | Rule::JwtVerifyMissingAlgorithms
        | Rule::LlmCallInjection
        | Rule::MassAssignment
        | Rule::MysqlMultipleStatements
        | Rule::NextjsOpenRedirect
        | Rule::NosqlInjection
        | Rule::OpenRedirect
        | Rule::PathTraversal
        | Rule::PermissiveCors
        | Rule::PostmessageWildcardOrigin
        | Rule::PrototypePollution
        | Rule::ReactRouterOpenRedirect
        | Rule::RedosRegex
        | Rule::RemixOpenRedirect
        | Rule::ResourceAmplification
        | Rule::RouteSendFile
        | Rule::SecretPiiLog
        | Rule::SecretToNetwork
        | Rule::SqlInjection
        | Rule::Ssrf
        | Rule::Ssti
        | Rule::TemplateEscapeBypass
        | Rule::TlsValidationDisabled
        | Rule::UnsafeBufferAlloc
        | Rule::UnsafeDeserialization
        | Rule::WeakCrypto
        | Rule::WebviewInjection
        | Rule::WorldWritablePermission
        | Rule::XpathInjection
        | Rule::Xxe
        | Rule::ZipSlip => gated(
            PerFile,
            Blocks,
            Never("`security --gate` compares with a git base instead of a saved file"),
        ),

        Rule::SharedState => Contract::Inventory("`architecture --shared-state` lists state"),
        Rule::FeatureFlag => Contract::Inventory("`fallow flags` lists the flags in the code"),
    }
}

/// Why an override that cannot turn on the rule gives no
/// `override-rule-ineffective` entry in a run of the command of the rule.
fn silent_when_off(case: &Case) -> Option<&'static str> {
    match case.rule {
        Rule::UntestedFile
        | Rule::UntestedExport
        | Rule::CssTokenDrift
        | Rule::CssDuplicateBlock
        | Rule::CssSelectorComplexity
        | Rule::CssDeadSurface
        | Rule::CssBrokenReference => {
            Some("`fallow health` has no entry of this kind, `fallow dead-code` has it")
        }
        Rule::StaleSuppression => {
            Some("the entry works in `fallow duplication`, which checks its own markers")
        }
        _ => None,
    }
}

/// The configurable registry rows that are not a [`Rule`], with the test that
/// holds their contract.
const ROWS_OUTSIDE_THE_ENUM: &[(&str, &str)] = &[(
    "introduced-clone-group",
    "crates/cli/tests/integration/audit_introduced_clone_rule_tests.rs",
)];

const fn file(path: &'static str, code: &'static str) -> ExampleFile {
    ExampleFile {
        path,
        code,
        hidden: false,
    }
}

/// Projects for the rules without a published example.
const LOCAL_EXAMPLES: &[(Rule, &[ExampleFile])] = &[
    (
        Rule::UnlistedBinary,
        &[
            file("package.json", r#"{"name":"app","main":"src/index.ts"}"#),
            file("node_modules/.keep", ""),
            file(
                "src/index.ts",
                "import { execSync } from 'node:child_process';\nexecSync('ghost-lint --check');\n",
            ),
        ],
    ),
    (
        Rule::ServerOnlyImport,
        &[
            file(
                "package.json",
                r#"{"name":"app","dependencies":{"next":"15.0.0","react":"19.0.0"}}"#,
            ),
            file(
                "app/page.tsx",
                "'use client';\nimport { read } from '../lib/read';\nexport default function Page() {\n  return <p>{read()}</p>;\n}\n",
            ),
            file(
                "lib/read.ts",
                "import 'server-only';\nexport const read = () => 'value';\n",
            ),
        ],
    ),
];

struct Case {
    rule: Rule,
    command: &'static str,
    args: &'static [&'static str],
    base: &'static [ExampleFile],
    files: &'static [ExampleFile],
    overrides: Overrides,
    strict: Strict,
    saved: Saved,
    needs: Option<&'static str>,
}

impl Case {
    const fn code(&self) -> &'static str {
        self.rule.descriptor().code
    }
}

fn gated_cases() -> Vec<Case> {
    RULES
        .iter()
        .filter_map(|row| {
            let Contract::Gated {
                overrides,
                strict,
                saved,
                needs,
            } = contract(row.rule)
            else {
                return None;
            };
            let definition = all_rules()
                .find(|definition| bare_rule_id(definition) == row.code)
                .unwrap_or_else(|| panic!("{} has no explain entry", row.code));
            let example = rule_examples()
                .iter()
                .find(|example| example.rule == row.code);
            let local = LOCAL_EXAMPLES.iter().find(|(rule, _)| *rule == row.rule);
            let (args, base, files): (&[&str], &[ExampleFile], &[ExampleFile]) =
                match (example, local) {
                    (Some(example), None) => (example.args, example.base, example.files),
                    (None, Some((_, files))) => (&[], &[], files),
                    (Some(_), Some(_)) => panic!("{}: remove the local example", row.code),
                    (None, None) => panic!("{}: add an example project", row.code),
                };
            Some(Case {
                rule: row.rule,
                command: rule_command(definition),
                args,
                base,
                files,
                overrides,
                strict,
                saved,
                needs,
            })
        })
        .collect()
}

/// The typed findings that a baseline saves.
enum Findings {
    DeadCode(Box<AnalysisResults>, BaselineScopeReasons),
    Duplication(Box<DuplicationReport>, BaselineSettings),
    Health(Vec<fallow_output::ComplexityViolation>, BaselineSettings),
    /// The command reads no baseline.
    Unsaved,
}

impl Findings {
    fn save(&self, root: &Path) -> Value {
        let mut file = BaselineFile::default();
        match self {
            Self::DeadCode(results, scope) => {
                let data = BaselineData::from_results_with_identity(
                    results,
                    root,
                    SemanticAnalysisIdentity::syntactic(),
                );
                file.dead_code = Some(data.with_scope_reasons(*scope));
            }
            Self::Duplication(report, settings) => {
                let mut data = DuplicationBaselineData::from_report(report, root);
                data.settings = settings.clone();
                file.duplication = Some(data);
            }
            Self::Health(findings, settings) => {
                let mut data = HealthBaselineData::from_findings(findings, &[], &[], root);
                data.settings = settings.clone();
                file.health = Some(data);
            }
            Self::Unsaved => {}
        }
        serde_json::to_value(file).expect("a baseline serializes")
    }

    fn prune(&self, baseline: &Value, root: &Path) -> BaselinePrune {
        let content = baseline.to_string();
        match self {
            Self::DeadCode(results, scope) => prune_dead_code_baseline(
                &content,
                results,
                root,
                &SemanticAnalysisIdentity::syntactic(),
                BaselineMode::from_reasons(*scope),
            ),
            Self::Duplication(report, settings) => {
                prune_duplication_baseline(&content, report, settings)
            }
            Self::Health(findings, settings) => {
                prune_health_baseline(&content, findings, root, settings)
            }
            Self::Unsaved => panic!("the command has no baseline to prune"),
        }
        .expect("the prune accepts a baseline of the same run")
    }
}

/// Entries that no finding of the example matches, in the sections and
/// categories that `saved` uses.
fn with_foreign_entries(saved: &Value, keep: bool) -> Value {
    // A clone key ends with a hash and an instance count, so only a digit of
    // the hash can change.
    let foreign = |section: &str, key: &str| {
        if section == "duplication" {
            let (hash, count) = key.rsplit_once(':').expect("a clone key has a count");
            let digit = if hash.ends_with('0') { '1' } else { '0' };
            format!("{}{digit}:{count}", &hash[..hash.len() - 1])
        } else {
            format!("{key}-of-another-finding")
        }
    };
    let mut file = saved.clone();
    for section in ["dead_code", "duplication", "health"] {
        let Some(fields) = file.get_mut(section).and_then(Value::as_object_mut) else {
            continue;
        };
        for (name, field) in fields {
            match field {
                Value::Array(keys) if name != "scope_reasons" => {
                    let added: Vec<Value> = keys
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|key| json!(foreign(section, key)))
                        .collect();
                    if !keep {
                        keys.clear();
                    }
                    keys.extend(added);
                }
                Value::Object(entries)
                    if name == "identity_finding_counts" || name == "anchors" =>
                {
                    let added: Vec<(String, Value)> = entries
                        .iter()
                        .map(|(key, count)| (foreign(section, key), count.clone()))
                        .collect();
                    if !keep {
                        entries.clear();
                    }
                    entries.extend(added);
                }
                _ => {}
            }
        }
    }
    file
}

#[derive(Debug)]
struct Reported {
    severity: String,
    path: String,
}

struct Run {
    exit: u8,
    reported: Vec<Reported>,
    ineffective_override: bool,
    findings: Findings,
}

fn collect_reported(node: &Value, rule: &str, out: &mut Vec<Reported>) {
    match node {
        Value::Array(items) => {
            for item in items {
                collect_reported(item, rule, out);
            }
        }
        Value::Object(fields) => {
            if fields.get("rule").and_then(Value::as_str) == Some(rule)
                && let Some(severity) = fields.get("severity").and_then(Value::as_str)
            {
                let path = node
                    .pointer("/location/path")
                    .or_else(|| fields.get("path"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                out.push(Reported {
                    severity: severity.to_owned(),
                    path: path.to_owned(),
                });
            } else {
                for value in fields.values() {
                    collect_reported(value, rule, out);
                }
            }
        }
        _ => {}
    }
}

fn write_files(root: &Path, files: &[ExampleFile]) {
    for file in files {
        let path = root.join(file.path);
        std::fs::create_dir_all(path.parent().expect("a file has a parent")).expect("create dir");
        std::fs::write(path, file.code).expect("write example file");
    }
}

/// An example project on disk.
struct Project<'a> {
    case: &'a Case,
    dir: tempfile::TempDir,
}

/// One `rules` and `overrides` setting of the tested rule.
#[derive(Clone, Copy)]
struct Setting<'a> {
    severity: &'a str,
    overrides: Option<(&'a [String], &'a str)>,
    strict: bool,
    baseline: Option<&'a Value>,
}

const fn severity(severity: &str) -> Setting<'_> {
    Setting {
        severity,
        overrides: None,
        strict: false,
        baseline: None,
    }
}

impl<'a> Project<'a> {
    fn new(case: &'a Case) -> Self {
        let dir = tempfile::tempdir().expect("create temp dir");
        let project = Self { case, dir };
        let root = project.root();
        std::fs::create_dir(&root).expect("create project root");
        if !case.base.is_empty() {
            write_files(&root, case.base);
            crate::git_fixture::fixture_git(&root, &["init", "-q", "-b", "main"]);
            crate::git_fixture::fixture_git(&root, &["add", "-A"]);
            crate::git_fixture::fixture_git(&root, &["commit", "-q", "-m", "base"]);
        }
        write_files(&root, case.files);
        project
    }

    fn root(&self) -> PathBuf {
        dunce::canonicalize(self.dir.path())
            .expect("canonicalize temp dir")
            .join("project")
    }

    fn config(&self, setting: Setting<'_>) -> Value {
        let mut config = self
            .case
            .files
            .iter()
            .find(|file| file.path == ".fallowrc.json")
            .map_or_else(
                || json!({}),
                |file| serde_json::from_str(file.code).expect("the example config is JSON"),
            );
        let mut rules: serde_json::Map<String, Value> = RULES
            .iter()
            .filter(|row| !row.inventory)
            .map(|row| (row.code.to_owned(), json!("off")))
            .collect();
        if let Some(needs) = self.case.needs {
            rules.insert(needs.to_owned(), json!("warn"));
        }
        rules.insert(self.case.code().to_owned(), json!(setting.severity));
        config["rules"] = Value::Object(rules);
        if let Some((files, severity)) = setting.overrides {
            config["overrides"] =
                json!([{ "files": files, "rules": { self.case.code(): severity } }]);
        }
        config
    }

    fn run(&self, setting: Setting<'_>) -> Run {
        let root = self.root();
        let config = self.config(setting);
        std::fs::write(root.join(".fallowrc.json"), config.to_string()).expect("write config");
        if !self.case.base.is_empty() {
            // An audit reports a config that the change weakens, so the base
            // commit gets the same config.
            crate::git_fixture::fixture_git(&root, &["add", ".fallowrc.json"]);
            crate::git_fixture::fixture_git(&root, &["commit", "-q", "--amend", "--no-edit"]);
        }
        let mut analysis = AnalysisOptions {
            root: Some(root),
            no_cache: true,
            threads: Some(1),
            ..AnalysisOptions::default()
        };
        analysis.gates.fail_on_findings = setting.strict;
        if let Some(baseline) = setting.baseline {
            let path = self.dir.path().join("baseline.json");
            std::fs::write(&path, baseline.to_string()).expect("write baseline");
            analysis.gates.baselines = BaselinePaths {
                dead_code: Some(path.clone()),
                duplication: Some(path.clone()),
                health: Some(path),
            };
        }
        let (exit, json, findings) = self.run_command(analysis, &config, setting.strict);
        let mut reported = Vec::new();
        collect_reported(&json, self.case.code(), &mut reported);
        Run {
            exit,
            reported,
            ineffective_override: json.to_string().contains("override-rule-ineffective"),
            findings,
        }
    }

    fn run_command(
        &self,
        analysis: AnalysisOptions,
        config: &Value,
        strict: bool,
    ) -> (u8, Value, Findings) {
        let section = |name: &str| config.get(name).cloned().unwrap_or_else(|| json!({}));
        let production = config["production"] == true;
        let scope = BaselineScopeReasons::empty().insert_if(production, ScopeReason::Production);
        match self.case.command {
            "dead-code" => {
                let output = run_dead_code(&DeadCodeOptions {
                    analysis,
                    ..DeadCodeOptions::default()
                })
                .expect("dead-code runs");
                let findings = Findings::DeadCode(Box::new(output.results().clone()), scope);
                let exit = output.exit_code;
                let json = serialize_dead_code_programmatic_json(output).expect("serialize");
                (exit, json, findings)
            }
            "architecture" => {
                let output = run_architecture(&ArchitectureOptions {
                    analysis,
                    ..ArchitectureOptions::default()
                })
                .expect("architecture runs");
                let findings = Findings::DeadCode(Box::new(output.results().clone()), scope);
                let exit = output.exit_code;
                let json = serialize_architecture_programmatic_json(output).expect("serialize");
                (exit, json, findings)
            }
            "duplication" => duplication_run(analysis, &section("duplication"), production),
            "health" => health_run(analysis, &section("health"), production, self.case.args),
            "security" => {
                let output = run_security(&SecurityOptions {
                    analysis,
                    flags: SecurityFlags::CANDIDATES
                        .with_value(SecurityFlags::FAIL_ON_FINDINGS, strict),
                    ..SecurityOptions::default()
                })
                .expect("security runs");
                let exit = output.exit_code;
                let json = serialize_security_programmatic_json(output, None).expect("serialize");
                (exit, json, Findings::Unsaved)
            }
            "audit" => {
                let output = crate::thread_pool::in_audit_pool(|| {
                    run_audit(&AuditOptions {
                        analysis,
                        base: Some("HEAD".to_owned()),
                        fail_on_findings: strict.then_some(true),
                        ..AuditOptions::default()
                    })
                })
                .expect("audit runs");
                let exit = output.exit_code;
                let json = serialize_audit_programmatic_json(output).expect("serialize");
                (exit, json, Findings::Unsaved)
            }
            other => panic!("`{other}` has no runner in the matrix"),
        }
    }
}

fn duplication_run(
    analysis: AnalysisOptions,
    section: &Value,
    production: bool,
) -> (u8, Value, Findings) {
    let output = run_duplication(&DuplicationOptions {
        analysis,
        ..DuplicationOptions::default()
    })
    .expect("duplication runs");
    let config = serde_json::from_value(section.clone()).expect("config");
    let report = DuplicationReport {
        clone_groups: output
            .report()
            .clone_groups
            .iter()
            .map(|finding| finding.group.clone())
            .collect(),
        ..DuplicationReport::default()
    };
    let findings = Findings::Duplication(
        Box::new(report),
        BaselineSettings::duplication(&config, production),
    );
    let exit = output.exit_code;
    let json = serialize_duplication_programmatic_json(output).expect("serialize");
    (exit, json, findings)
}

fn health_run(
    analysis: AnalysisOptions,
    section: &Value,
    production: bool,
    args: &[&str],
) -> (u8, Value, Findings) {
    let mut flags = ComplexityFlags::default();
    if args.contains(&"--css") {
        flags = flags
            .with(ComplexityFlags::CSS)
            .with(ComplexityFlags::CSS_DEEP);
    }
    let output = run_health(&ComplexityOptions {
        analysis,
        flags,
        ..ComplexityOptions::default()
    })
    .expect("health runs");
    let config = serde_json::from_value(section.clone()).expect("config");
    let settings = BaselineSettings::health(
        &config,
        crate::health::HealthThresholdOverrides::default(),
        production,
        &SemanticAnalysisIdentity::syntactic(),
    );
    let findings = output
        .report
        .findings
        .iter()
        .map(|finding| finding.violation.clone())
        .collect();
    let exit = output.exit_code;
    let json = serialize_health_programmatic_json(output).expect("serialize");
    (exit, json, Findings::Health(findings, settings))
}

/// Run `check` on each case, in parallel, and report every broken promise.
fn check_each(cases: &[Case], check: impl Fn(&Case, &mut Vec<String>) + Sync) {
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |count| count.get().min(8));
    let mut failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = std::iter::repeat_with(|| {
            scope.spawn(|| {
                let mut failures = Vec::new();
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let mut broken = Vec::new();
                    let checked = catch_unwind(AssertUnwindSafe(|| check(case, &mut broken)));
                    if checked.is_err() {
                        broken.push("the run panicked, see the message above".to_owned());
                    }
                    failures.extend(
                        broken
                            .into_iter()
                            .map(|promise| format!("{}: {promise}", case.code())),
                    );
                }
                failures
            })
        })
        .take(workers)
        .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("a worker catches each panic"))
            .collect()
    });
    failures.sort();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// Note a broken promise when the run has another result.
fn expect_run(broken: &mut Vec<String>, what: &str, run: &Run, reported: bool, exit: u8) {
    if run.reported.is_empty() == reported || run.exit != exit {
        broken.push(format!(
            "{what}: expected {} and exit {exit}, got {:?} and exit {}",
            if reported { "a finding" } else { "no finding" },
            run.reported,
            run.exit
        ));
    }
}

/// `fallow security` prints the risk of the candidate as its severity.
fn expect_severity(broken: &mut Vec<String>, what: &str, case: &Case, run: &Run, severity: &str) {
    if case.command != "security" && run.reported.iter().any(|found| found.severity != severity) {
        broken.push(format!(
            "{what}: expected `{severity}`, got {:?}",
            run.reported
        ));
    }
}

/// A glob that matches only `path`.
fn literal_glob(path: &str) -> String {
    path.chars().fold(String::new(), |mut glob, character| {
        if matches!(character, '[' | ']' | '{' | '}' | '*' | '?' | '!') {
            glob.extend(['[', character, ']']);
        } else {
            glob.push(character);
        }
        glob
    })
}

#[test]
fn each_configurable_registry_row_has_a_contract() {
    let registry: Value =
        serde_json::from_str(include_str!("../../../npm/fallow/rule-registry.json"))
            .expect("the registry is JSON");
    let outside: Vec<&str> = registry["rules"]
        .as_array()
        .expect("the registry has rules")
        .iter()
        .filter(|row| row["configurable"] == true)
        .filter_map(|row| row["id"].as_str())
        .filter(|id| Rule::from_code(id).is_none())
        .collect();
    let listed: Vec<&str> = ROWS_OUTSIDE_THE_ENUM.iter().map(|(id, _)| *id).collect();
    assert_eq!(outside, listed);
}

#[test]
fn inventories_are_the_only_rules_without_a_gate() {
    for row in &RULES {
        match contract(row.rule) {
            Contract::Inventory(reason) => {
                assert!(row.inventory && !reason.is_empty(), "{}", row.code);
            }
            Contract::Gated { .. } => assert!(!row.inventory, "{}", row.code),
        }
    }
}

#[test]
fn each_rule_honors_its_severity_and_the_findings_gate() {
    check_each(&gated_cases(), |case, broken| {
        let project = Project::new(case);
        let error = project.run(severity("error"));
        expect_run(broken, "error", &error, true, 1);
        expect_severity(broken, "error", case, &error, "error");
        let warn = project.run(severity("warn"));
        expect_run(broken, "warn", &warn, true, 0);
        expect_severity(broken, "warn", case, &warn, "warn");
        expect_run(broken, "off", &project.run(severity("off")), false, 0);
        let strict = project.run(Setting {
            strict: true,
            ..severity("warn")
        });
        let exit = match case.strict {
            Strict::Blocks => 1,
            Strict::StaysAdvisory(_) => 0,
        };
        expect_run(broken, "warn with --fail-on-findings", &strict, true, exit);
        let shown = if exit == 1 { "error" } else { "warn" };
        expect_severity(broken, "warn with --fail-on-findings", case, &strict, shown);
    });
}

#[test]
fn each_rule_honors_overrides_or_reports_them_as_ineffective() {
    check_each(&gated_cases(), |case, broken| {
        let project = Project::new(case);
        let reported_files: Vec<String> = project
            .run(severity("error"))
            .reported
            .iter()
            .map(|found| literal_glob(&found.path))
            .collect();
        let files = if case.overrides == Overrides::EachFile {
            vec!["**".to_owned()]
        } else {
            reported_files.clone()
        };
        let elsewhere = ["elsewhere/**".to_owned()];
        let overridden = |base, files, severity_in_files| {
            project.run(Setting {
                overrides: Some((files, severity_in_files)),
                ..severity(base)
            })
        };
        let off = overridden("error", &files, "off");
        let warn = overridden("error", &files, "warn");
        let error = overridden("warn", &files, "error");
        let other_file = overridden("error", &elsewhere, "off");
        expect_run(broken, "override of another file", &other_file, true, 1);
        // An override starts some detectors. The run must report each other
        // entry, unless `silent_when_off` has the reason.
        let started = overridden("off", &files, "error");
        let reported = !started.reported.is_empty();
        expect_run(
            broken,
            "override of a rule that is off",
            &started,
            reported,
            u8::from(reported),
        );
        let silent = !reported && !started.ineffective_override;
        if silent != silent_when_off(case).is_some() || (reported && started.ineffective_override) {
            broken.push(format!(
                "override of a rule that is off: reported {:?}, ineffective {}",
                started.reported, started.ineffective_override
            ));
        }
        if case.overrides == Overrides::EachFile {
            let one_file = overridden("error", &reported_files, "warn");
            expect_run(broken, "override of one file to warn", &one_file, true, 1);
        }
        match case.overrides {
            Overrides::PerFile | Overrides::EachFile => {
                expect_run(broken, "override to off", &off, false, 0);
                expect_run(broken, "override to warn", &warn, true, 0);
                expect_severity(broken, "override to warn", case, &warn, "warn");
                expect_run(broken, "override to error", &error, true, 1);
                expect_severity(broken, "override to error", case, &error, "error");
                if off.ineffective_override {
                    broken.push("a working override is reported as ineffective".to_owned());
                }
            }
            Overrides::ProjectLevel => {
                expect_run(broken, "project-level override to off", &off, true, 1);
                expect_run(broken, "project-level override to warn", &warn, true, 1);
                expect_run(broken, "project-level override to error", &error, true, 0);
                if !(off.ineffective_override && error.ineffective_override) {
                    broken.push("an ineffective override is not reported".to_owned());
                }
            }
        }
    });
}

#[test]
fn a_saved_baseline_hides_the_finding_and_prune_follows_it() {
    check_each(&gated_cases(), |case, broken| {
        let project = Project::new(case);
        let root = project.root();
        let found = project.run(severity("error"));
        let saved = found.findings.save(&root);
        let replay = |baseline: &Value| {
            project.run(Setting {
                baseline: Some(baseline),
                ..severity("error")
            })
        };
        if let Saved::Never(_) = case.saved {
            if !matches!(found.findings, Findings::Unsaved) {
                expect_run(broken, "replay without entries", &replay(&saved), true, 1);
            }
            return;
        }
        expect_run(broken, "replay", &replay(&saved), false, 0);
        let others = with_foreign_entries(&saved, false);
        expect_run(
            broken,
            "replay with other entries",
            &replay(&others),
            true,
            1,
        );

        let mut expect_pruned = |what: &str, prune: BaselinePrune, expected: &Value| {
            let content = prune.content.map(|content| {
                serde_json::from_str::<Value>(&content).expect("a pruned baseline is JSON")
            });
            if content.as_ref() != Some(expected) {
                broken.push(format!("{what}: got {content:?}, expected {expected}"));
            }
        };
        let both = with_foreign_entries(&saved, true);
        expect_pruned(
            "prune with the finding",
            found.findings.prune(&both, &root),
            &saved,
        );
        let fixed = project.run(severity("off")).findings;
        expect_pruned(
            "prune without the finding",
            fixed.prune(&saved, &root),
            &fixed.save(&root),
        );
        if found.findings.prune(&saved, &root).content.is_some() {
            broken.push("a prune changed a baseline without stale entries".to_owned());
        }
    });
}
