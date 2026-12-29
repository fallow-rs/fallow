#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow fix` must keep the meaning of the code that it keeps.
//!
//! The drift guard runs `fix --plan` on a copy of each fixture with a planned
//! source fix, undoes the changes outside the source files, and analyzes the
//! result again. Each fixer is covered when it
//! has one fixture. The guard asserts that each edited file still parses,
//! that the fix adds no `unresolved-import` finding, that each kept enum
//! member keeps its constant value, and that the findings of the applied
//! fixes are gone.
//!
//! The regression tests cover the known shapes: a removed enum member that
//! shifts the value of a kept member (issue #4963), a removed name of an
//! export list whose import stays (issue #4833), and a removed `export` of a
//! declaration that also exports a name in use (issue #4659).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use fallow_config::{
    CommandKind, EnvSnapshot, OutputFormat, PlannedAnalysis, RunInputs, SelectionInput, Surface,
};
use fallow_engine::change_scope::PackageBaselineCache;
use fallow_engine::fix_plan::confidence::FixScope;
use fallow_engine::programmatic::{self, FixMode, FixRequest, FixStop, ProgrammaticError};
use fallow_engine::resolved_run;
use fallow_types::sourced::{Given, Origin};
use oxc_ast::ast::{
    BinaryOperator, Class, Expression, TSEnumDeclaration, TSEnumMemberName, UnaryOperator,
};
use oxc_ast_visit::Visit;
use oxc_span::SourceType;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::{
    CommandOutput, copy_fixture_tree, fixture_path, parse_analysis, run_fallow_in_root,
    run_fallow_raw_with_type_aware_sidecar,
};

/// The fixtures whose name starts with this prefix run with the type-aware
/// sidecar, because the class member fixer needs its evidence.
const TYPE_AWARE_PREFIX: &str = "type-aware-";

/// The fix entry types of the source fixers.
const SOURCE_FIX_TYPES: [&str; 3] = ["remove_export", "remove_enum_member", "remove_class_member"];

/// The extensions of the files that the guard parses.
const SCRIPT_EXTENSIONS: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// The extensions of the files that the source fixers edit.
const SOURCE_EXTENSIONS: [&str; 11] = [
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue", "svelte", "astro",
];

/// The bytes of each file under `root` that is not a source file, by path.
fn other_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if entry.file_name() != ".fallow" {
                    pending.push(path);
                }
                continue;
            }
            let source = path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| SOURCE_EXTENSIONS.contains(&extension));
            if !source && let Ok(bytes) = std::fs::read(&path) {
                files.insert(path, bytes);
            }
        }
    }
    files
}

/// Undo each change of `fix` outside the source files: the dependency and
/// config fixers have their own tests, and a removed dependency can turn off
/// a framework plugin, which changes the analysis of the source files.
fn restore_other_files(root: &Path, before: &BTreeMap<PathBuf, Vec<u8>>) {
    for path in other_files(root).keys() {
        if !before.contains_key(path) {
            std::fs::remove_file(path).unwrap();
        }
    }
    for (path, bytes) in before {
        std::fs::write(path, bytes).unwrap();
    }
}

/// The text of each script file under `root`, by path relative to `root`.
fn script_files(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if name == "node_modules" || name == ".fallow" || name == ".git" {
                continue;
            }
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let script = path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| SCRIPT_EXTENSIONS.contains(&extension));
            if script && let Ok(text) = std::fs::read_to_string(&path) {
                files.insert(path.strip_prefix(root).unwrap().to_path_buf(), text);
            }
        }
    }
    files
}

/// A constant value of an enum member.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Number(f64),
    Text(String),
}

/// The constant value of each enum member of a text, keyed by the enum
/// name, the position among the enums of that name, and the member name.
/// The facts of one text that the guard compares.
struct FileFacts {
    /// The constant value of each enum member, keyed by the enum name, the
    /// position among the enums of that name, and the member name.
    values: BTreeMap<(String, usize, String), Value>,
    /// The number of members of each `(class or enum name, member key)`.
    members: BTreeMap<(String, String), usize>,
    /// The names of the references without a declaration.
    unresolved: BTreeSet<String>,
}

/// The facts of a text. `None` when the parse fails.
fn file_facts(path: &Path, text: &str) -> Option<FileFacts> {
    let source_type = SourceType::from_path(path).ok()?;
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, text, source_type).parse();
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        return None;
    }
    let mut collector = EnumValues {
        text,
        ..EnumValues::default()
    };
    collector.visit_program(&parsed.program);
    let semantic = oxc_semantic::SemanticBuilder::new().build(&parsed.program);
    let unresolved = semantic
        .semantic
        .scoping()
        .root_unresolved_references()
        .keys()
        .map(ToString::to_string)
        .collect();
    Some(FileFacts {
        values: collector.values,
        members: collector.members,
        unresolved,
    })
}

/// The constant enum values of a text. `None` when the parse fails.
fn enum_values(path: &Path, text: &str) -> Option<BTreeMap<(String, usize, String), Value>> {
    file_facts(path, text).map(|facts| facts.values)
}

#[derive(Default)]
struct EnumValues<'t> {
    text: &'t str,
    values: BTreeMap<(String, usize, String), Value>,
    members: BTreeMap<(String, String), usize>,
    seen: BTreeMap<String, usize>,
}

impl<'a> Visit<'a> for EnumValues<'_> {
    fn visit_class(&mut self, it: &Class<'a>) {
        let name = it
            .id
            .as_ref()
            .map_or_else(String::new, |id| id.name.to_string());
        for element in &it.body.body {
            let span = element
                .property_key()
                .map_or_else(|| oxc_span::GetSpan::span(element), oxc_span::GetSpan::span);
            let key = self
                .text
                .get(span.start as usize..span.end as usize)
                .unwrap_or_default()
                .to_owned();
            *self.members.entry((name.clone(), key)).or_default() += 1;
        }
        oxc_ast_visit::walk::walk_class(self, it);
    }

    fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
        let name = it.id.name.to_string();
        let position = *self
            .seen
            .entry(name.clone())
            .and_modify(|n| *n += 1)
            .or_insert(0);
        let mut known: BTreeMap<String, Value> = BTreeMap::new();
        let mut next = Some(Value::Number(0.0));
        for member in &it.body.members {
            let key = match &member.id {
                TSEnumMemberName::Identifier(id) => id.name.to_string(),
                TSEnumMemberName::String(text) | TSEnumMemberName::ComputedString(text) => text
                    .value
                    .as_str()
                    .map_or_else(|| text.value.display().to_string(), str::to_owned),
                TSEnumMemberName::ComputedTemplateString(_) => continue,
            };
            let value = match &member.initializer {
                Some(initializer) => constant(initializer, &name, &known),
                None if it.declare && !it.r#const => None,
                None => next.clone(),
            };
            next = match &value {
                Some(Value::Number(number)) => Some(Value::Number(number + 1.0)),
                _ => None,
            };
            *self.members.entry((name.clone(), key.clone())).or_default() += 1;
            if let Some(value) = value {
                known.insert(key.clone(), value.clone());
                self.values.insert((name.clone(), position, key), value);
            }
        }
    }
}

/// The value of a constant enum expression: literals, signs, references to
/// earlier members, and the arithmetic and bitwise operators.
fn constant(
    expression: &Expression<'_>,
    enumeration: &str,
    known: &BTreeMap<String, Value>,
) -> Option<Value> {
    let number = |expression: &Expression<'_>| match constant(expression, enumeration, known)? {
        Value::Number(number) => Some(number),
        Value::Text(_) => None,
    };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "bitwise operators work on 32-bit integers"
    )]
    let int = |value: f64| value as i64 as i32;
    match expression {
        Expression::NumericLiteral(literal) => Some(Value::Number(literal.value)),
        Expression::StringLiteral(literal) => Some(Value::Text(literal.value.as_str()?.to_owned())),
        Expression::ParenthesizedExpression(inner) => {
            constant(&inner.expression, enumeration, known)
        }
        Expression::Identifier(identifier) => known.get(identifier.name.as_str()).cloned(),
        Expression::StaticMemberExpression(member) => match &member.object {
            Expression::Identifier(object) if object.name == enumeration => {
                known.get(member.property.name.as_str()).cloned()
            }
            _ => None,
        },
        Expression::UnaryExpression(unary) => {
            let value = number(&unary.argument)?;
            match unary.operator {
                UnaryOperator::UnaryNegation => Some(Value::Number(-value)),
                UnaryOperator::UnaryPlus => Some(Value::Number(value)),
                UnaryOperator::BitwiseNot => Some(Value::Number(f64::from(!int(value)))),
                _ => None,
            }
        }
        Expression::BinaryExpression(binary) => {
            if binary.operator == BinaryOperator::Addition
                && let (Some(Value::Text(left)), Some(Value::Text(right))) = (
                    constant(&binary.left, enumeration, known),
                    constant(&binary.right, enumeration, known),
                )
            {
                return Some(Value::Text(format!("{left}{right}")));
            }
            let (left, right) = (number(&binary.left)?, number(&binary.right)?);
            let shift = |value: f64| (int(value) & 31).cast_unsigned();
            let value = match binary.operator {
                BinaryOperator::Addition => left + right,
                BinaryOperator::Subtraction => left - right,
                BinaryOperator::Multiplication => left * right,
                BinaryOperator::Division => left / right,
                BinaryOperator::Remainder => left % right,
                BinaryOperator::Exponential => left.powf(right),
                BinaryOperator::ShiftLeft => f64::from(int(left).wrapping_shl(shift(right))),
                BinaryOperator::ShiftRight => f64::from(int(left).wrapping_shr(shift(right))),
                BinaryOperator::BitwiseOR => f64::from(int(left) | int(right)),
                BinaryOperator::BitwiseAnd => f64::from(int(left) & int(right)),
                BinaryOperator::BitwiseXOR => f64::from(int(left) ^ int(right)),
                _ => return None,
            };
            Some(Value::Number(value))
        }
        _ => None,
    }
}

/// The `(path, specifier)` pair of each unresolved import of a report.
fn unresolved_imports(report: &serde_json::Value) -> Vec<(String, String)> {
    let mut imports: Vec<(String, String)> = report["unresolved_imports"]
        .as_array()
        .map_or_default(|items| {
            items
                .iter()
                .map(|item| {
                    (
                        item["path"].as_str().unwrap_or_default().replace('\\', "/"),
                        item["specifier"].as_str().unwrap_or_default().to_owned(),
                    )
                })
                .collect()
        });
    imports.sort();
    imports
}

/// True when the report still has the finding of the applied fix entry.
fn finding_remains(report: &serde_json::Value, fix: &serde_json::Value) -> bool {
    let same = |item: &serde_json::Value, keys: &[(&str, &str)]| {
        item["path"]
            .as_str()
            .map(|path| path.replace('\\', "/"))
            .as_deref()
            == fix["path"].as_str()
            && keys
                .iter()
                .all(|(item_key, fix_key)| item[*item_key] == fix[*fix_key])
    };
    let any = |list: &str, keys: &[(&str, &str)]| {
        report[list]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| same(item, keys)))
    };
    match fix["type"].as_str() {
        Some("remove_export") => {
            any("unused_exports", &[("export_name", "name")])
                || any("unused_types", &[("export_name", "name")])
        }
        Some("remove_enum_member") => any(
            "unused_enum_members",
            &[("parent_name", "parent"), ("member_name", "name")],
        ),
        Some("remove_class_member") => any(
            "unused_class_members",
            &[("parent_name", "parent"), ("member_name", "name")],
        ),
        _ => false,
    }
}

fn dead_code(root: &Path, type_aware: bool) -> serde_json::Value {
    parse_analysis(&run(
        root,
        type_aware,
        "dead-code",
        &["--format", "json", "--quiet"],
    ))
}

/// The edited files that no longer parse, the kept enum members whose
/// constant value changed, the kept class and enum members that are gone,
/// and the new references without a declaration. A member is kept unless an
/// applied fix entry names it, or names its whole class or enum.
fn file_problems(
    name: &str,
    (files_before, files_after): (&BTreeMap<PathBuf, String>, &BTreeMap<PathBuf, String>),
    applied: &[serde_json::Value],
) -> Vec<String> {
    let mut problems = Vec::new();
    for (path, before) in files_before {
        let Some(after) = files_after.get(path) else {
            continue;
        };
        if after == before {
            continue;
        }
        let Some(facts_before) = file_facts(path, before) else {
            continue;
        };
        let display = path.display();
        let Some(facts_after) = file_facts(path, after) else {
            problems.push(format!("{name}: {display} does not parse after the fix"));
            continue;
        };
        for (key, value) in &facts_after.values {
            if let Some(old) = facts_before.values.get(key)
                && old != value
            {
                problems.push(format!(
                    "{name}: {display} changes {}.{} from {old:?} to {value:?}",
                    key.0, key.2
                ));
            }
        }
        let relative = path.to_string_lossy().replace('\\', "/");
        let entries: Vec<&serde_json::Value> = applied
            .iter()
            .filter(|fix| fix["path"].as_str() == Some(relative.as_str()))
            .collect();
        for ((container, member), count) in &facts_before.members {
            let targeted = entries
                .iter()
                .filter(|fix| {
                    // The parent of a class member entry is the name that the
                    // analysis gives the class, such as the variable of a
                    // class expression, so only the member name must match.
                    fix["name"].as_str() == Some(member.as_str())
                        && (fix["type"] == "remove_class_member"
                            || fix["parent"].as_str() == Some(container.as_str()))
                })
                .count();
            let whole = entries.iter().any(|fix| {
                fix["type"] == "remove_export" && fix["name"].as_str() == Some(container.as_str())
            });
            let now = facts_after
                .members
                .get(&(container.clone(), member.clone()))
                .copied()
                .unwrap_or_default();
            if !whole && now + targeted < *count {
                problems.push(format!(
                    "{name}: {display} loses the kept member {container}.{member}"
                ));
            }
        }
        for reference in facts_after.unresolved.difference(&facts_before.unresolved) {
            problems.push(format!(
                "{name}: {display} has a new reference without a declaration: `{reference}`"
            ));
        }
    }
    problems
}

/// Run `subcommand` on `root`, with the type-aware sidecar when `type_aware`.
fn run(root: &Path, type_aware: bool, subcommand: &str, args: &[&str]) -> CommandOutput {
    if !type_aware {
        let mut full = vec!["--threads", "1"];
        full.extend_from_slice(args);
        return run_fallow_in_root(subcommand, root, &full);
    }
    let root_arg = root.to_string_lossy();
    let mut full = vec![
        subcommand,
        "--root",
        &root_arg,
        "--threads",
        "1",
        "--type-aware",
    ];
    full.extend_from_slice(args);
    run_fallow_raw_with_type_aware_sidecar(&full)
}

fn has_planned_source_fix_cli(source: &Path, type_aware: bool) -> bool {
    let preview = run(
        source,
        type_aware,
        "fix",
        &["--dry-run", "--no-cache", "--format", "json", "--quiet"],
    );
    let Ok(preview) = serde_json::from_str::<serde_json::Value>(&preview.stdout) else {
        return false;
    };
    preview["fixes"].as_array().is_some_and(|fixes| {
        fixes.iter().any(|fix| {
            fix["type"]
                .as_str()
                .is_some_and(|kind| SOURCE_FIX_TYPES.contains(&kind))
                && fix["skipped"] != true
        })
    })
}

/// Use the CLI for type-aware fixtures so the sidecar has the same environment.
fn has_planned_source_fix(source: &Path, type_aware: bool) -> bool {
    if type_aware {
        return has_planned_source_fix_cli(source, true);
    }
    let mut inputs = RunInputs::new(
        Surface::Cli,
        EnvSnapshot::none().with_cwd(source.to_path_buf()),
        CommandKind::Fix,
        SelectionInput::Single(PlannedAnalysis::DeadCode),
    );
    inputs.root = Some(Given {
        value: source.to_path_buf(),
        origin: Origin::Flag("--root"),
    });
    inputs.threads = Some(Given {
        value: 1,
        origin: Origin::Flag("--threads"),
    });
    inputs.no_cache = Some(Given {
        value: true,
        origin: Origin::Flag("--no-cache"),
    });
    inputs.output = OutputFormat::Json;
    inputs.quiet = true;
    let Ok(resolved) = resolved_run::resolve_run(&inputs) else {
        return false;
    };
    let resolved_run::AnalysisSlot::Runs(runnable) = resolved.analysis(PlannedAnalysis::DeadCode)
    else {
        return false;
    };
    let config = runnable.config();
    if config.type_aware.enabled {
        return has_planned_source_fix_cli(source, true);
    }
    let baselines = PackageBaselineCache::default();
    let scope = FixScope::default();
    let reload = || {
        Err(ProgrammaticError::new(
            "reload is not used during dry-run preview",
            2,
        ))
    };
    let request = FixRequest {
        run: runnable,
        config,
        config_path: None,
        mode: FixMode::Preview,
        output: OutputFormat::Json,
        no_create_config: false,
        scope: &scope,
        workspace: None,
        diff: None,
        changed_since: |_, _| None,
        report_baselines: |_| {},
        baselines: &baselines,
        seed: |_| String::new(),
        reload: &reload,
        refine: |_, _, _| Ok(()),
        stop: FixStop::default(),
    };
    let Ok(output) = programmatic::fix::run(&request) else {
        return false;
    };
    output.fixes.iter().any(|fix| {
        fix["type"]
            .as_str()
            .is_some_and(|kind| SOURCE_FIX_TYPES.contains(&kind))
            && fix["skipped"] != true
    })
}

/// The problems that `fix --plan` gives on a copy of the fixture at `source`.
/// `None` when the fixture has no planned source fix. Also gives the type of
/// each applied fix entry.
fn check_fixture(source: &Path) -> Option<(Vec<String>, Vec<String>)> {
    let name = source.file_name()?.to_string_lossy().to_string();
    let type_aware = name.starts_with(TYPE_AWARE_PREFIX);

    // The preview checks excluded consumers up to the Git root. Run both
    // steps on the same copy so other fixtures cannot affect the result.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    copy_fixture_tree(source, root);
    if !has_planned_source_fix(root, type_aware) {
        return None;
    }

    let files_before = script_files(root);
    let others_before = other_files(root);
    let report_before = dead_code(root, type_aware);
    let mut args = vec!["--format", "json", "--quiet"];
    if type_aware {
        args.push("--type-aware");
    }
    let applied = crate::common::apply_fix_plan(root, &args);
    restore_other_files(root, &others_before);
    let Ok(applied) = serde_json::from_str::<serde_json::Value>(&applied.stdout) else {
        return Some((
            vec![format!(
                "{name}: `fix --plan` gave no JSON: {}",
                applied.stderr
            )],
            Vec::new(),
        ));
    };
    let files_after = script_files(root);
    let report_after = dead_code(root, type_aware);

    let applied_fixes: Vec<serde_json::Value> = applied["fixes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|fix| fix["applied"] == true)
        .cloned()
        .collect();
    let mut problems = file_problems(&name, (&files_before, &files_after), &applied_fixes);
    let unresolved_before = unresolved_imports(&report_before);
    for import in unresolved_imports(&report_after) {
        if !unresolved_before.contains(&import) {
            problems.push(format!("{name}: new unresolved import {import:?}"));
        }
    }
    let mut kinds = Vec::new();
    for fix in applied["fixes"].as_array().into_iter().flatten() {
        if fix["applied"] != true {
            continue;
        }
        kinds.push(fix["type"].as_str().unwrap_or_default().to_owned());
        if finding_remains(&report_after, fix) {
            problems.push(format!("{name}: the finding of {fix} remains"));
        }
    }
    Some((problems, kinds))
}

/// The guard must check enough fixtures to cover each source fixer. A lower
/// count means that the fixtures or the preview changed, and the guard no
/// longer checks what it claims to check.
const MIN_CHECKED_FIXTURES: usize = 20;

#[test]
fn fix_output_keeps_program_meaning() {
    let mut fixtures: Vec<PathBuf> = std::fs::read_dir(fixture_path(""))
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    fixtures.sort();
    let workers = std::env::var("RAYON_NUM_THREADS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&count| count > 0)
        .unwrap_or_else(|| {
            std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
        })
        .min(fixtures.len().max(1));
    let _ = fallow_engine::thread_pool::try_init_rayon_pool(workers);
    let next = AtomicUsize::new(0);
    let checked: Vec<(Vec<String>, Vec<String>)> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let fixtures = &fixtures;
            let next = &next;
            handles.push(
                std::thread::Builder::new()
                    .stack_size(fallow_engine::thread_pool::WORKER_STACK_SIZE)
                    .spawn_scoped(scope, move || {
                        fallow_engine::thread_pool::register_thread_stack(
                            fallow_engine::thread_pool::WORKER_STACK_SIZE,
                        );
                        let mut local = Vec::new();
                        loop {
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            let Some(fixture) = fixtures.get(index) else {
                                break;
                            };
                            if let Some(result) = check_fixture(fixture) {
                                local.push(result);
                            }
                        }
                        local
                    })
                    .unwrap(),
            );
        }
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap())
            .collect()
    });
    assert!(
        checked.len() >= MIN_CHECKED_FIXTURES,
        "only {} fixtures have a planned source fix",
        checked.len()
    );
    for kind in SOURCE_FIX_TYPES {
        assert!(
            checked
                .iter()
                .any(|(_, kinds)| kinds.iter().any(|seen| seen == kind)),
            "no fixture applies a `{kind}` fix"
        );
    }
    let problems: Vec<String> = checked
        .into_iter()
        .flat_map(|(problems, _)| problems)
        .collect();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

fn apply_plan(root: &Path) {
    let output = crate::common::apply_fix_plan(root, &["--format", "json", "--quiet"]);
    assert!(output.code == 0 || output.code == 1, "{}", output.stderr);
}

const PACKAGE: &str =
    r#"{ "name": "meaning", "version": "1.0.0", "type": "module", "main": "src/index.ts" }"#;

#[test]
fn issue_4963_fix_keeps_the_value_of_each_kept_enum_member() {
    let dir = tempfile::tempdir().unwrap();
    let level = "export enum Level {\n  Low,\n  Medium,\n  High,\n}\n";
    write_files(
        dir.path(),
        &[
            ("package.json", PACKAGE),
            ("src/level.ts", level),
            (
                "src/index.ts",
                "import { Level } from './level';\nconsole.log(Level.Medium, Level.High);\n",
            ),
        ],
    );
    apply_plan(dir.path());
    let path = Path::new("level.ts");
    let before = enum_values(path, level).unwrap();
    let after_text = std::fs::read_to_string(dir.path().join("src/level.ts")).unwrap();
    let after = enum_values(path, &after_text).unwrap();
    for member in ["Medium", "High"] {
        let key = ("Level".to_owned(), 0, member.to_owned());
        assert_eq!(after.get(&key), before.get(&key), "{after_text}");
    }
}

#[test]
fn issue_4833_fix_never_leaves_the_import_of_a_removed_export_list_name() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/index.ts",
                "import { used } from './barrel';\n\nused();\n",
            ),
            (
                "src/barrel.ts",
                "import { a } from './a';\nimport { used } from './used';\n\nexport { a, used };\n",
            ),
            ("src/a.ts", "export function a() {}\n"),
            ("src/used.ts", "export function used() {}\n"),
        ],
    );
    apply_plan(dir.path());
    let barrel = std::fs::read_to_string(dir.path().join("src/barrel.ts")).unwrap();
    let imports_a = barrel.contains("import { a }");
    let exports_a = barrel.contains("export { a");
    assert_eq!(imports_a, exports_a, "{barrel}");
}

#[test]
fn issue_4659_fix_keeps_the_export_of_a_destructured_name_in_use() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/store.ts",
                "const source = { a: 1, b: 2 };\nexport const { a, b } = source;\n",
            ),
            (
                "src/index.ts",
                "import { b } from './store';\nconsole.log(b);\n",
            ),
        ],
    );
    apply_plan(dir.path());
    let store = std::fs::read_to_string(dir.path().join("src/store.ts")).unwrap();
    assert!(store.contains("export const { a, b }"), "{store}");
}

#[test]
fn fix_strips_only_export_when_unused_enum_has_side_effecting_initializer() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/startup.ts",
                "function installAdapter(): number {\n  return 1;\n}\nexport enum StartupMarker {\n  Installed = installAdapter(),\n}\nexport function boot() {}\n",
            ),
            (
                "src/index.ts",
                "import { boot } from './startup';\nboot();\n",
            ),
        ],
    );
    apply_plan(dir.path());
    let startup = std::fs::read_to_string(dir.path().join("src/startup.ts")).unwrap();
    assert!(!startup.contains("export enum StartupMarker"), "{startup}");
    assert!(startup.contains("enum StartupMarker"), "{startup}");
    assert!(
        startup.contains("Installed = installAdapter()"),
        "{startup}"
    );
}

#[test]
fn fix_keeps_unused_enum_member_with_side_effecting_initializer() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/registry.ts",
                "function installAdapter(): number {\n  return 99;\n}\nexport enum Registry {\n  Used = 1,\n  UnusedPure = 2,\n  SideEffect = installAdapter(),\n}\n",
            ),
            (
                "src/index.ts",
                "import { Registry } from './registry';\nconsole.log(Registry.Used);\n",
            ),
        ],
    );
    apply_plan(dir.path());
    let registry = std::fs::read_to_string(dir.path().join("src/registry.ts")).unwrap();
    assert!(!registry.contains("UnusedPure"), "{registry}");
    assert!(
        registry.contains("SideEffect = installAdapter()"),
        "{registry}"
    );
}

#[test]
fn fix_removes_unused_enum_with_pure_constant_expressions() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/flags.ts",
                "export enum Flags {\n  Read = 1 << 0,\n  Write = 1 << 1,\n  ReadWrite = Read | Write,\n  All = Flags.Read | Flags.Write,\n}\nexport function boot() {}\n",
            ),
            ("src/index.ts", "import { boot } from './flags';\nboot();\n"),
        ],
    );
    apply_plan(dir.path());
    let flags = std::fs::read_to_string(dir.path().join("src/flags.ts")).unwrap();
    assert!(!flags.contains("Flags"), "{flags}");

    let split_dir = tempfile::tempdir().unwrap();
    write_files(
        split_dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/flags.ts",
                "export\nenum Flags {\n  Read = 1 << 0,\n}\nexport function boot() {}\n",
            ),
            ("src/index.ts", "import { boot } from './flags';\nboot();\n"),
        ],
    );
    apply_plan(split_dir.path());
    let split_flags = std::fs::read_to_string(split_dir.path().join("src/flags.ts")).unwrap();
    assert!(!split_flags.contains("Flags"), "{split_flags}");
}

#[test]
fn fix_handles_shadowed_globals_and_same_line_mixed_enum_members() {
    let shadowed_dir = tempfile::tempdir().unwrap();
    write_files(
        shadowed_dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/shadowed.ts",
                "const Infinity: unknown = { valueOf() { return 1; } };\nexport enum StartupMarker {\n  Installed = +(Infinity as number),\n}\nexport function boot() { return Infinity; }\n",
            ),
            (
                "src/index.ts",
                "import { boot } from './shadowed';\nboot();\n",
            ),
        ],
    );
    apply_plan(shadowed_dir.path());
    let shadowed = std::fs::read_to_string(shadowed_dir.path().join("src/shadowed.ts")).unwrap();
    assert!(shadowed.contains("enum StartupMarker"), "{shadowed}");
    assert!(
        !shadowed.contains("export enum StartupMarker"),
        "{shadowed}"
    );

    let same_line_dir = tempfile::tempdir().unwrap();
    write_files(
        same_line_dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/one.ts",
                "function init(): number { return 1; }\nexport enum OneLine { Used = 1, Plain = 2, Setup = init() }\n",
            ),
            (
                "src/index.ts",
                "import { OneLine } from './one';\nconsole.log(OneLine.Used);\n",
            ),
        ],
    );
    let output =
        crate::common::apply_fix_plan(same_line_dir.path(), &["--format", "json", "--quiet"]);
    let report = parse_analysis(&output);
    let one = std::fs::read_to_string(same_line_dir.path().join("src/one.ts")).unwrap();
    assert!(one.contains("Used = 1"), "{one}");
    assert!(!one.contains("Plain"), "{one}");
    assert!(one.contains("Setup = init()"), "{one}");
    let fixes = report["fixes"].as_array().unwrap();
    let plain_reported = fixes.iter().any(|fix| {
        fix["type"] == "remove_enum_member"
            && fix["parent"] == "OneLine"
            && fix["name"] == "Plain"
            && fix["applied"] == true
    });
    let setup_kept = fixes.iter().any(|fix| {
        fix["type"] == "remove_enum_member"
            && fix["parent"] == "OneLine"
            && fix["name"] == "Setup"
            && fix["applied"] == false
            && fix["skip_reason"] == "no_safe_edit"
    });
    assert!(plain_reported, "{report}");
    assert!(setup_kept, "{report}");

    let split_impure_dir = tempfile::tempdir().unwrap();
    write_files(
        split_impure_dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/split.ts",
                "function init(): number { return 1; }\nexport\nenum StartupMarker {\n  Installed = init(),\n}\nexport function boot() {}\n",
            ),
            ("src/index.ts", "import { boot } from './split';\nboot();\n"),
        ],
    );
    apply_plan(split_impure_dir.path());
    let split_impure =
        std::fs::read_to_string(split_impure_dir.path().join("src/split.ts")).unwrap();
    assert!(
        !split_impure.contains("export\nenum StartupMarker"),
        "{split_impure}"
    );
    assert!(
        split_impure.contains("enum StartupMarker"),
        "{split_impure}"
    );
    assert!(
        split_impure.contains("Installed = init()"),
        "{split_impure}"
    );
}

#[test]
fn fix_keeps_pure_enum_members_referenced_by_kept_initializers() {
    let dep_dir = tempfile::tempdir().unwrap();
    write_files(
        dep_dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/registry.ts",
                "function register(v: number): number { return v; }\nconst Seed = 99;\nexport enum Registry {\n  Seed = 2,\n  Unused = 3,\n  Init = register(Seed),\n  Offset = 1 << 4,\n  Used,\n}\nexport function readSeed() { return Seed; }\n",
            ),
            (
                "src/index.ts",
                "import { Registry, readSeed } from './registry';\nconsole.log(Registry.Used, readSeed());\n",
            ),
        ],
    );
    apply_plan(dep_dir.path());
    let registry = std::fs::read_to_string(dep_dir.path().join("src/registry.ts")).unwrap();
    assert!(registry.contains("Seed = 2"), "{registry}");
    assert!(!registry.contains("Unused"), "{registry}");
    assert!(registry.contains("Init = register(Seed)"), "{registry}");
    assert!(registry.contains("Offset = 1 << 4"), "{registry}");
    assert!(registry.contains("Used"), "{registry}");

    let comment_dir = tempfile::tempdir().unwrap();
    write_files(
        comment_dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/comment.ts",
                "function init(): number { return 1; }\nexport/* keep */enum StartupMarker {\n  Installed = init(),\n}\nexport function boot() {}\n",
            ),
            (
                "src/index.ts",
                "import { boot } from './comment';\nboot();\n",
            ),
        ],
    );
    apply_plan(comment_dir.path());
    let commented = std::fs::read_to_string(comment_dir.path().join("src/comment.ts")).unwrap();
    assert!(!commented.contains("export/* keep */enum"), "{commented}");
    assert!(
        commented.contains("/* keep */enum StartupMarker"),
        "{commented}"
    );
}

#[test]
fn fix_keeps_module_evaluation_order_when_a_later_import_loads_the_module() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            ("package.json", PACKAGE),
            ("src/index.ts", "import { run } from './barrel';\nrun();\n"),
            (
                "src/barrel.ts",
                "export { unused } from './setup';\nimport './consumer';\nimport './setup';\nexport function run() {}\n",
            ),
            ("src/setup.ts", "export const unused = 1;\n"),
            ("src/consumer.ts", "export {};\n"),
        ],
    );
    apply_plan(dir.path());
    let barrel = std::fs::read_to_string(dir.path().join("src/barrel.ts")).unwrap();
    assert!(!barrel.contains("unused"), "{barrel}");
    assert!(barrel.starts_with("import './setup';"), "{barrel}");
    let first_setup = barrel.find("'./setup'").unwrap();
    let consumer = barrel.find("'./consumer'").unwrap();
    assert!(first_setup < consumer, "{barrel}");

    let mixed_dir = tempfile::tempdir().unwrap();
    write_files(
        mixed_dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/index.ts",
                "import { run, type Kept } from './barrel';\nconst x: Kept = 1;\nrun(x);\n",
            ),
            (
                "src/barrel.ts",
                "export { unused, type Kept } from './setup';\nimport './consumer';\nexport { alsoUnused } from './setup';\nexport function run(_v: number) {}\n",
            ),
            (
                "src/setup.ts",
                "export const unused = 1;\nexport const alsoUnused = 2;\nexport type Kept = number;\n",
            ),
            ("src/consumer.ts", "export {};\n"),
        ],
    );
    apply_plan(mixed_dir.path());
    let mixed_barrel = std::fs::read_to_string(mixed_dir.path().join("src/barrel.ts")).unwrap();
    assert!(!mixed_barrel.contains("unused"), "{mixed_barrel}");
    assert!(!mixed_barrel.contains("alsoUnused"), "{mixed_barrel}");
    assert!(mixed_barrel.contains("type Kept"), "{mixed_barrel}");
    let mixed_setup = mixed_barrel.find("import './setup';").unwrap();
    let mixed_consumer = mixed_barrel.find("import './consumer';").unwrap();
    assert!(mixed_setup < mixed_consumer, "{mixed_barrel}");
}

#[test]
fn fix_keeps_module_load_across_removed_or_type_elided_earlier_imports() {
    let removed_import_dir = tempfile::tempdir().unwrap();
    write_files(
        removed_import_dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/index.js",
                "import { run } from './barrel.js';\nrun();\n",
            ),
            (
                "src/barrel.js",
                "/*\nimport './setup.js';\n*/\nimport { init } from './setup.js';\nexport { init };\nexport { unused } from './setup.js';\nexport function run() {}\n",
            ),
            (
                "src/setup.js",
                "export const init = 1;\nexport const unused = 2;\n",
            ),
        ],
    );
    apply_plan(removed_import_dir.path());
    let removed_barrel =
        std::fs::read_to_string(removed_import_dir.path().join("src/barrel.js")).unwrap();
    assert_eq!(
        removed_barrel,
        "/*\nimport './setup.js';\n*/\nimport './setup.js';\nexport function run() {}\n"
    );

    let type_elided_dir = tempfile::tempdir().unwrap();
    write_files(
        type_elided_dir.path(),
        &[
            ("package.json", PACKAGE),
            (
                "src/index.ts",
                "import { run } from './barrel';\nrun({ ok: true });\n",
            ),
            (
                "src/barrel.ts",
                "import {\n  SetupShape,\n} from './setup';\nimport {\n  unread,\n} from './setup';\nimport {} from './setup';\nfunction identity(SetupShape: number) { return SetupShape; }\nimport './consumer';\nexport { unused } from './setup';\nexport function run(_v: SetupShape) { return identity(1); }\n",
            ),
            (
                "src/setup.ts",
                "export interface SetupShape { ok: boolean }\nexport const unread = 0;\nexport const unused = 1;\n",
            ),
            ("src/consumer.ts", "export {};\n"),
        ],
    );
    apply_plan(type_elided_dir.path());
    let elided_barrel =
        std::fs::read_to_string(type_elided_dir.path().join("src/barrel.ts")).unwrap();
    assert_eq!(
        elided_barrel,
        "import {\n  SetupShape,\n} from './setup';\nimport {\n  unread,\n} from './setup';\nimport {} from './setup';\nfunction identity(SetupShape: number) { return SetupShape; }\nimport './consumer';\nimport './setup';\nexport function run(_v: SetupShape) { return identity(1); }\n"
    );
}

fn fix_json(root: &Path, dry_run: bool) -> serde_json::Value {
    let output = if dry_run {
        run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"])
    } else {
        crate::common::apply_fix_plan(root, &["--format", "json", "--quiet"])
    };
    parse_analysis(&output)
}

fn read(root: &Path, file: &str) -> String {
    std::fs::read_to_string(root.join(file)).unwrap()
}

#[test]
fn issue_6706_fix_keeps_a_file_a_module_when_it_removes_the_last_export() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", PACKAGE),
            (
                "src/index.ts",
                "import './a';\nimport './b';\nimport './c';\n",
            ),
            (
                "src/a.ts",
                "export const a = 1;\nconst helper = 'a';\nconsole.log(helper);\n",
            ),
            (
                "src/b.ts",
                "export const b = 1\nconst helper = 'b'\nconsole.log(helper)",
            ),
            (
                "src/c.ts",
                "import './a';\nexport const c = 1;\nconsole.log('c');\n",
            ),
        ],
    );
    let preview = fix_json(root, true);
    let marked: Vec<(&str, bool)> = preview["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|fix| {
            (
                fix["path"].as_str().unwrap(),
                fix["adds_module_marker"] == true,
            )
        })
        .collect();
    assert_eq!(
        marked,
        [("src/a.ts", true), ("src/b.ts", true), ("src/c.ts", false)]
    );

    apply_plan(root);
    assert_eq!(
        read(root, "src/a.ts"),
        "const a = 1;\nconst helper = 'a';\nconsole.log(helper);\nexport {};\n"
    );
    // A file without semicolons and without a last line ending keeps both.
    assert_eq!(
        read(root, "src/b.ts"),
        "const b = 1\nconst helper = 'b'\nconsole.log(helper)\nexport {}"
    );
    // The import keeps this file a module.
    assert_eq!(
        read(root, "src/c.ts"),
        "import './a';\nconst c = 1;\nconsole.log('c');\n"
    );
}

#[test]
fn issue_6704_fix_adds_an_ignore_rule_only_for_a_duplicate_export_that_stays() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", PACKAGE),
            (".fallowrc.json", "{}\n"),
            (
                "src/index.ts",
                "import './a';\nimport './b';\nimport { kept } from './[x]/one';\nimport { kept as other } from './[y]/two';\nconsole.log(kept, other);\n",
            ),
            (
                "src/a.ts",
                "export const config = { name: 'a' };\nconsole.log(config);\n",
            ),
            (
                "src/b.ts",
                "export const config = { name: 'b' };\nconsole.log(config);\n",
            ),
            ("src/[x]/one.ts", "export const kept = 1;\n"),
            ("src/[y]/two.ts", "export const kept = 2;\n"),
        ],
    );
    // The removed `config` exports get no rule. The `kept` exports stay, and
    // their rules escape the brackets of the folder names (issue #6703).
    let expected_rules = serde_json::json!([
        { "file": "src/[[]x[]]/one.ts", "exports": ["kept"] },
        { "file": "src/[[]y[]]/two.ts", "exports": ["kept"] },
    ]);
    for dry_run in [true, false] {
        let report = fix_json(root, dry_run);
        let rules: Vec<&serde_json::Value> = report["fixes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|fix| fix["type"] == "add_ignore_exports")
            .map(|fix| &fix["entries"])
            .collect();
        assert_eq!(rules, [&expected_rules], "dry_run={dry_run}: {report}");
    }
    let config: serde_json::Value = serde_json::from_str(&read(root, ".fallowrc.json")).unwrap();
    assert_eq!(config["ignoreExports"], expected_rules);
    assert!(!read(root, "src/a.ts").contains("export const"));

    let after = run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);
    let after = parse_analysis(&after);
    assert_eq!(after["duplicate_exports"], serde_json::json!([]), "{after}");
}

#[test]
fn fix_ignore_rule_for_a_duplicate_export_keeps_other_unused_exports_visible() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", PACKAGE),
            (".fallowrc.json", "{}\n"),
            (
                "src/index.ts",
                "import { load, save } from './a.js';\nimport { load as loadB, save as saveB } from './b.js';\nconsole.log(load, save, loadB, saveB);\n",
            ),
            (
                "src/a.js",
                "export const load = () => 'a';\nexport const save = () => 'a';\n",
            ),
            (
                "src/b.js",
                "export const load = () => 'b';\nexport const save = () => 'b';\n",
            ),
        ],
    );
    let dead_code = || run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);

    let report = parse_analysis(&dead_code());
    let suggested: BTreeMap<&str, &serde_json::Value> = report["duplicate_exports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            (
                finding["export_name"].as_str().unwrap(),
                &finding["actions"][0]["value"],
            )
        })
        .collect();
    let rules = |names: &[&str]| {
        serde_json::json!([
            { "file": "src/a.js", "exports": names },
            { "file": "src/b.js", "exports": names },
        ])
    };
    assert_eq!(
        suggested,
        BTreeMap::from([("load", &rules(&["load"])), ("save", &rules(&["save"]))])
    );

    apply_plan(root);
    let config: serde_json::Value = serde_json::from_str(&read(root, ".fallowrc.json")).unwrap();
    assert_eq!(config["ignoreExports"], rules(&["load", "save"]));
    let clean = dead_code();
    assert_eq!(clean.code, 0, "{}", clean.stdout);
    assert_eq!(
        parse_analysis(&clean)["duplicate_exports"],
        serde_json::json!([])
    );

    // An unused export that is added later is still a finding.
    for (file, helper) in [("src/a.js", "helperA"), ("src/b.js", "helperB")] {
        let source = read(root, file);
        std::fs::write(
            root.join(file),
            format!("{source}export const {helper} = 1;\n"),
        )
        .unwrap();
    }
    let after = dead_code();
    assert_eq!(after.code, 1, "{}", after.stdout);
    let after = parse_analysis(&after);
    let unused: BTreeSet<&str> = after["unused_exports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["export_name"].as_str().unwrap())
        .collect();
    assert_eq!(unused, BTreeSet::from(["helperA", "helperB"]));
}

#[test]
fn issue_6707_fix_records_each_auto_fixable_finding_that_it_leaves() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_files(
        root,
        &[
            ("package.json", PACKAGE),
            (
                "src/index.ts",
                "import './barrel';\nimport './page';\nimport './doc.mdx';\nimport { k } from './lib';\nimport { E } from './enums';\nconsole.log(k, E.A);\n",
            ),
            // Fix edits an export list of an MDX file by its text, and has
            // no edit for an export declaration there.
            (
                "src/doc.mdx",
                "export const declared = 1;\nconst listed = 2;\nexport { listed };\n\n# Title\n",
            ),
            ("src/barrel.ts", "export * as ns from './lib';\n"),
            ("src/page.ts", "export default { title: 'page' };\n"),
            (
                "src/lib.ts",
                "export const k = 1;\nexport type T = { a: 1 };\nexport interface I { a: 1 }\n",
            ),
            (
                "src/enums.ts",
                "declare function sideEffect(): number;\nexport enum E { A = 1, B = sideEffect() }\n",
            ),
        ],
    );
    let report = run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);
    let report = parse_analysis(&report);
    let auto_fixable: BTreeMap<&str, bool> = report["unused_exports"]
        .as_array()
        .unwrap()
        .iter()
        .chain(report["unused_types"].as_array().unwrap())
        .map(|finding| {
            (
                finding["export_name"].as_str().unwrap(),
                finding["actions"][0]["auto_fixable"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        auto_fixable,
        BTreeMap::from([
            ("I", true),
            ("T", true),
            ("declared", false),
            ("default", false),
            ("listed", true),
            ("ns", false)
        ])
    );

    let fixed = fix_json(root, false);
    let entries: BTreeSet<(&str, &str, &str)> = fixed["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|fix| {
            (
                fix["type"].as_str().unwrap(),
                fix["name"].as_str().unwrap(),
                fix["skip_reason"].as_str().unwrap_or("applied"),
            )
        })
        .collect();
    assert_eq!(
        entries,
        BTreeSet::from([
            ("remove_enum_member", "B", "no_safe_edit"),
            ("remove_export", "I", "applied"),
            ("remove_export", "T", "applied"),
            ("remove_export", "listed", "applied"),
        ])
    );
    assert_eq!(fixed["skipped"], 1);
    assert_eq!(
        read(root, "src/lib.ts"),
        "export const k = 1;\ntype T = { a: 1 };\ninterface I { a: 1 }\n"
    );
}
