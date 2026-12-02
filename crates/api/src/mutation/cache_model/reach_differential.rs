//! The differential test of the reach selection rule (issue #5545).
//!
//! For each generated project (see [`super::reach_gen`]), the test:
//!
//! 1. writes the project before the change and runs it with
//!    `--reach-selection on`, which writes the reach record of each test
//!    file;
//! 2. applies the change, and runs the mutants of `src/core.ts` with
//!    `--reach-selection on`, so the record of step 1 can drop test files;
//! 3. runs the same mutants with reach selection off, with no cache and with
//!    the kill matrix, so the dry run runs each test file and each mutant
//!    runs each covering test.
//!
//! The oracle: a dropped test file fails no test of the full run and covers
//! no mutant of it. A mutant that runs while a module loads (a static
//! mutant) runs in each test file that loads the module, so for such a
//! mutant a dropped file must not kill it. Each mutant has the same status
//! in both runs, where a kill and a timeout count as the same verdict.
//!
//! Each run mutates `src/core.ts` only. A wrong drop that changes only the
//! verdict of a mutant of another module stays out of view.
//!
//! PR CI runs [`PR_SEEDS`] and the named projects of [`REGRESSIONS`]. For a
//! wide search, set `FALLOW_MUTATION_REACH_MODEL_SEEDS=<count>` and run the
//! ignored test `reach_seed_sweep`. `FALLOW_MUTATION_REACH_MODEL_SEED_START`
//! sets the first seed number. A failing seed prints the smallest project
//! that still fails: the minimizer removes test files and exports one at a
//! time while the oracle still fails.
//! A seed whose project covers no mutant after the change gives the oracle
//! nothing to compare, so the wide search skips it.
//!
//! Two ignored probes print a verdict with no minimization:
//! `reach_regression_probe` for each named project, and `reach_seed_probe`
//! for each seed number of `FALLOW_MUTATION_REACH_MODEL_PROBE` (a comma
//! list). With `FALLOW_MUTATION_REACH_MODEL_DUMP=<dir>`, the seed probe only
//! writes both versions of each project to `<dir>/<seed>-<version>`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use fallow_output::{MutantStatus, MutationIncompleteReason, MutationReport};

use super::project::vitest_package;
use super::reach_gen::{self, Barrel, Form, Item, Kind, Reader, Shape, Source, Spec};
use crate::mutation::{MutationRunOptions, MutationRunScope, ReachSelectionMode};
use crate::{AnalysisOptions, run_mutation};

/// The seeds of the generated projects in PR CI. Each one fails when the
/// fix of one known wrong drop is taken out: seed 20 a getter that reads
/// `this` in a mock (#5543), seed 25 `arguments` in a `function` callback of
/// `import()` (#5517), seed 29 a mock factory parameter with another name
/// (#5517), and seed 32 a getter on the `__proto__` of a mock (#5543).
const PR_SEEDS: [u64; 4] = [0x5eac_0014, 0x5eac_0019, 0x5eac_001d, 0x5eac_0020];

/// The file that each run mutates.
const CORE: &str = "src/core.ts";

/// The facts of one mutant in one run.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mutant {
    status: MutantStatus,
    /// True for a mutant that runs while its module loads.
    at_load: bool,
    /// The test files of the covering tests.
    covering: BTreeSet<String>,
    /// The test files of the killing tests.
    killing: BTreeSet<String>,
    /// The file, the line and the replacement, for the report.
    label: String,
}

/// The test file of a test id: the part before `::`.
fn file_of(test_id: &str) -> String {
    test_id
        .split_once("::")
        .map_or(test_id, |(file, _)| file)
        .to_owned()
}

fn mutants(report: &MutationReport) -> BTreeMap<String, Mutant> {
    report
        .mutants
        .iter()
        .map(|mutant| {
            let label = format!(
                "{}:{} {}",
                mutant.location.file,
                mutant.location.line,
                mutant
                    .location
                    .change
                    .as_ref()
                    .map_or_else(String::new, |change| format!(
                        "{:?} -> {:?}",
                        change.from, change.to
                    ))
            );
            (
                mutant.location.mutant_id.clone(),
                Mutant {
                    status: mutant.status,
                    at_load: mutant.static_mutant,
                    covering: mutant.covering_tests.iter().map(|id| file_of(id)).collect(),
                    killing: mutant
                        .killing_tests
                        .iter()
                        .chain(&mutant.killed_by)
                        .map(|id| file_of(id))
                        .collect(),
                    label,
                },
            )
        })
        .collect()
}

/// A project of one spec on disk.
struct Disk {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Disk {
    fn new(vitest: &Path, files: &BTreeMap<String, String>) -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let root = dunce::canonicalize(dir.path()).expect("root");
        for (path, text) in files {
            write(&root, path, text);
        }
        fs::create_dir_all(root.join("node_modules")).expect("dir");
        std::os::unix::fs::symlink(vitest, root.join("node_modules/vitest")).expect("symlink");
        Self { _dir: dir, root }
    }

    /// Replaces the files of `before` with the files of `after`.
    fn change(&self, before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) {
        for path in before.keys().filter(|path| !after.contains_key(*path)) {
            fs::remove_file(self.root.join(path)).expect("remove");
        }
        for (path, text) in after {
            if before.get(path) != Some(text) {
                write(&self.root, path, text);
            }
        }
    }

    fn run(&self, scope: &str, reach: ReachSelectionMode) -> Result<MutationReport, String> {
        let full = reach == ReachSelectionMode::Off;
        // The record run needs only its dry run, so one mutant is enough.
        let record = scope != CORE;
        let options = MutationRunOptions {
            analysis: AnalysisOptions {
                root: Some(self.root.clone()),
                no_cache: full,
                ..AnalysisOptions::default()
            },
            scope: MutationRunScope::Paths(vec![PathBuf::from(scope)]),
            allow_dirty: true,
            concurrency: Some(1),
            kill_matrix: full,
            max_mutants: record.then_some(1),
            reach_selection: reach,
            ..MutationRunOptions::default()
        };
        let report = run_mutation(&options).map_err(|error| format!("{error:?}"))?;
        if !report.errors.is_empty() {
            return Err(format!("the run has errors: {:#?}", report.errors));
        }
        Ok(report)
    }
}

fn write(root: &Path, path: &str, text: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().expect("parent")).expect("dir");
    fs::write(&target, text).expect("write");
}

/// The result of the oracle for one spec.
enum Verdict {
    /// The runs agree. The count of dropped test files shows the power of
    /// the spec.
    Agree {
        dropped: usize,
        kept: BTreeMap<String, usize>,
        /// The first cause of each kept test file, for a probe.
        kept_by: Vec<String>,
    },
    /// A wrong drop or a status difference.
    Differ(String),
    /// The generator or the run failed, not the rule.
    Broken(String),
    /// The full run covers no mutant, so the runs agree on nothing that the
    /// rule decides. The wide search skips such a seed.
    Vacuous(String),
}

impl Verdict {
    /// One line for a probe.
    fn summary(&self) -> String {
        match self {
            Self::Agree {
                dropped,
                kept,
                kept_by,
            } => format!("agree: dropped {dropped}, kept {kept:?}, first causes {kept_by:?}"),
            Self::Differ(problems) => format!("DIFFER: {problems}"),
            Self::Broken(error) => format!("BROKEN: {error}"),
            Self::Vacuous(reason) => format!("VACUOUS: {reason}"),
        }
    }
}

/// The verdict of runs that agree, with the counts of the selection.
fn agree(dropped: usize, selection: fallow_output::MutationReachSelectionOutput) -> Verdict {
    Verdict::Agree {
        dropped,
        kept: selection.kept,
        kept_by: selection
            .kept_by
            .iter()
            .map(|cause| {
                format!(
                    "{} {} {:?} via {:?} rule {:?}",
                    cause.reason, cause.file, cause.name, cause.via, cause.rule
                )
            })
            .collect(),
    }
}

/// Runs the three runs of `spec` and compares them.
fn check(vitest: &Path, spec: &Spec) -> Verdict {
    let (before, after) = (spec.files(0), spec.files(1));
    let disk = Disk::new(vitest, &before);
    let record = match disk.run("src", ReachSelectionMode::On) {
        Ok(report) => report,
        Err(error) => return Verdict::Broken(format!("record run: {error}")),
    };
    if record
        .completion
        .reasons
        .contains(&MutationIncompleteReason::BaselineFailure)
    {
        return Verdict::Broken(format!(
            "a test fails before the change, so the generator wrote a wrong expected value: {:#?}",
            record.baseline_failures
        ));
    }
    let recorded = record
        .cache
        .as_ref()
        .and_then(|cache| cache.reach_selection.as_ref())
        .map_or(0, |reach| reach.recorded);
    if recorded == 0 {
        return Verdict::Broken("the record run recorded no test file".to_owned());
    }
    disk.change(&before, &after);
    let on = match disk.run(CORE, ReachSelectionMode::On) {
        Ok(report) => report,
        Err(error) => return Verdict::Broken(format!("run with reach selection: {error}")),
    };
    let full = match disk.run(CORE, ReachSelectionMode::Off) {
        Ok(report) => report,
        Err(error) => return Verdict::Broken(format!("full run: {error}")),
    };
    let Some(selection) = on
        .cache
        .as_ref()
        .and_then(|cache| cache.reach_selection.clone())
        .filter(|selection| selection.disabled.is_none())
    else {
        return Verdict::Broken(
            "the run with reach selection has no selection or a disabled one".to_owned(),
        );
    };
    let dropped: BTreeSet<String> = selection.dropped_files.iter().cloned().collect();
    let failing: BTreeSet<String> = full
        .baseline_failures
        .iter()
        .filter_map(|failure| {
            failure
                .file
                .clone()
                .or_else(|| failure.test_id.as_deref().map(file_of))
        })
        .collect();
    let tests: BTreeSet<String> = after
        .keys()
        .filter(|path| path.ends_with(".test.ts"))
        .cloned()
        .collect();
    if let Some(unknown) = dropped.difference(&tests).next() {
        return Verdict::Broken(format!(
            "the dropped test file {unknown} is not a test file of the project, so the oracle compares nothing"
        ));
    }
    if spec.breaks && failing.is_empty() {
        return Verdict::Broken(
            "the change of the project must make a test fail, and none fails".to_owned(),
        );
    }
    if !spec.breaks && !failing.is_empty() && failing.intersection(&dropped).next().is_none() {
        return Verdict::Broken(format!(
            "a test fails after the change, so the generator wrote a change that does not keep the value: {failing:?}"
        ));
    }
    let (on, full) = (mutants(&on), mutants(&full));
    let mut problems = problems(&dropped, &failing, &on, &full);
    // A change that breaks each loader leaves no covered mutant. The check of
    // the failing test files then gives the power. Any problem still counts
    // as a difference, so only a project with nothing to compare is vacuous.
    if problems.is_empty() && !spec.breaks && observes_nothing(&full) {
        return Verdict::Vacuous(
            "no test of the full run covers or kills a mutant, so the oracle compares nothing"
                .to_owned(),
        );
    }
    if problems.is_empty() {
        agree(dropped.len(), selection)
    } else {
        let _ = writeln!(
            problems,
            "dropped test files: {}",
            dropped.into_iter().collect::<Vec<_>>().join(", ")
        );
        Verdict::Differ(problems)
    }
}

/// True when no test of `full` covers or kills a mutant. A static mutant can
/// have a killing test file and no covering test, so both sets count.
fn observes_nothing(full: &BTreeMap<String, Mutant>) -> bool {
    full.values()
        .all(|mutant| mutant.covering.is_empty() && mutant.killing.is_empty())
}

/// True when two statuses give the same verdict. A timeout and a kill both
/// detect the mutant, and the test time under load decides which one a run
/// gives. A survivor against a timeout stays a difference: a dropped test
/// file can be the test that hangs on the mutant.
fn same_verdict(left: MutantStatus, right: MutantStatus) -> bool {
    left == right
        || matches!(
            (left, right),
            (MutantStatus::Killed, MutantStatus::Timeout)
                | (MutantStatus::Timeout, MutantStatus::Killed)
        )
}

/// The oracle: each dropped test file that fails in the full run, covers a
/// mutant of it, or kills a static mutant of it, and each mutant with
/// another status in the two runs.
fn problems(
    dropped: &BTreeSet<String>,
    failing: &BTreeSet<String>,
    on: &BTreeMap<String, Mutant>,
    full: &BTreeMap<String, Mutant>,
) -> String {
    let mut problems = String::new();
    for file in failing.intersection(dropped) {
        let _ = writeln!(
            problems,
            "dropped test file {file} fails in the full run after the change"
        );
    }
    for (id, mutant) in full {
        let observers = if mutant.at_load {
            &mutant.killing
        } else {
            &mutant.covering
        };
        for file in observers.intersection(dropped) {
            let verb = if mutant.at_load { "kills" } else { "covers" };
            let _ = writeln!(
                problems,
                "dropped test file {file} {verb} mutant {id} ({})",
                mutant.label
            );
        }
        match on.get(id) {
            Some(other) if !same_verdict(other.status, mutant.status) => {
                let _ = writeln!(
                    problems,
                    "mutant {id} ({}) is {:?} with reach selection and {:?} in the full run",
                    mutant.label, other.status, mutant.status
                );
            }
            Some(_) => {}
            None => {
                let _ = writeln!(problems, "mutant {id} is missing with reach selection");
            }
        }
    }
    for id in on.keys().filter(|id| !full.contains_key(*id)) {
        let _ = writeln!(problems, "mutant {id} is missing in the full run");
    }
    problems
}

/// The smaller specs of `spec`: one test file less, or one export less that
/// no test file reads and that the change does not touch.
fn smaller(spec: &Spec) -> Vec<Spec> {
    let mut out = Vec::new();
    if spec.readers.len() > 1 {
        for index in 0..spec.readers.len() {
            let mut next = spec.clone();
            next.readers.remove(index);
            out.push(next);
        }
    }
    let read: BTreeSet<&str> = spec.readers.iter().map(|reader| reader.item).collect();
    let needed = |item: &Item| {
        read.contains(item.name)
            || item.forms[0] != item.forms[1]
            || spec.core.iter().any(|other| match other.kind {
                Kind::ThisFunc(flag) | Kind::DefaultParam(flag, _) => flag == item.name,
                _ => false,
            })
            || spec
                .other
                .iter()
                .any(|other| other.kind == Kind::ThisFunc(item.name))
    };
    for index in 0..spec.core.len() {
        if index > 1 && !needed(&spec.core[index]) {
            let mut next = spec.clone();
            next.core.remove(index);
            out.push(next);
        }
    }
    if spec.effect[0].is_some() && spec.effect[0] == spec.effect[1] {
        let mut next = spec.clone();
        next.effect = [None, None];
        out.push(next);
    }
    out
}

/// The smallest spec that still differs, found by a greedy search.
fn minimize(vitest: &Path, spec: &Spec) -> Spec {
    let mut current = spec.clone();
    'search: loop {
        for candidate in smaller(&current) {
            if matches!(check(vitest, &candidate), Verdict::Differ(_)) {
                current = candidate;
                continue 'search;
            }
        }
        return current;
    }
}

/// The text of `spec` for a failure report: the change, the files before
/// the change, and each file that the change touches.
fn describe(spec: &Spec) -> String {
    let (before, after) = (spec.files(0), spec.files(1));
    let mut text = format!("change: {}\n", spec.change);
    for (path, content) in &before {
        if matches!(
            path.as_str(),
            "package.json" | ".gitignore" | "tsconfig.json"
        ) {
            continue;
        }
        let _ = write!(text, "\n--- {path}\n{content}");
    }
    for (path, content) in &after {
        if before.get(path) != Some(content) {
            let _ = write!(text, "\n--- {path} (after the change)\n{content}");
        }
    }
    text
}

/// The failure of one project, with its text.
enum Failure {
    /// No test observes a mutant. The wide search counts such a seed and
    /// goes on.
    Vacuous(String),
    /// The runs differ, or the generator or a run failed.
    Other(String),
}

/// The failure of `spec`, or `None` when the runs agree. With `minimize`,
/// the text of a difference also gives the smallest project that still
/// differs. A minimization runs up to about a hundred checks.
fn failure(vitest: &Path, name: &str, spec: &Spec, minimize: bool) -> Option<Failure> {
    let text = match check(vitest, spec) {
        Verdict::Agree { .. } => return None,
        Verdict::Vacuous(reason) => {
            return Some(Failure::Vacuous(format!(
                "{name}: VACUOUS: {reason}\n{}",
                describe(spec)
            )));
        }
        Verdict::Broken(error) => format!("{name}: BROKEN: {error}\n{}", describe(spec)),
        Verdict::Differ(problems) if !minimize => format!(
            "{name}: the run with reach selection differs from the full run:\n{problems}\n{}",
            describe(spec)
        ),
        Verdict::Differ(problems) => {
            let small = self::minimize(vitest, spec);
            let small_problems = match check(vitest, &small) {
                Verdict::Differ(problems) => problems,
                other => other.summary(),
            };
            format!(
                "{name}: the run with reach selection differs from the full run:\n{problems}\nThe smallest project that differs:\n{small_problems}\n{}",
                describe(&small)
            )
        }
    };
    Some(Failure::Other(text))
}

/// Checks `spec`. A difference panics with the smallest project that
/// still differs. A vacuous project also panics: a named project that
/// observes no mutant has lost the power that it was chosen for.
fn assert_agree(vitest: &Path, name: &str, spec: &Spec) {
    if let Some(Failure::Vacuous(text) | Failure::Other(text)) = failure(vitest, name, spec, true) {
        panic!("{text}");
    }
}

/// The failure text when more than half of the seeds of a wide search are
/// vacuous. A generator change that makes most projects vacuous then fails
/// the search, so the search cannot lose its power without notice.
fn vacuous_share_failure(vacuous: &[String], total: usize) -> Option<String> {
    (vacuous.len() * 2 > total).then(|| {
        format!(
            "{} of {total} seeds are vacuous, so the search compares too few projects: {}",
            vacuous.len(),
            vacuous.join(", ")
        )
    })
}

/// The text of a panic payload: a `panic!` with arguments gives a
/// `String`, and a literal message or an `expect` gives a `&str`.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
        })
        .unwrap_or_else(|| "the check panicked with a value that is not text".to_owned())
}

/// The count of failing seeds that a seed run minimizes. The other failing
/// seeds print the whole project, so one wrong rule cannot spend the time of
/// the scheduled job on minimization.
const MINIMIZED_FAILURES: usize = 2;

/// A named project that shows one known wrong drop when the fix of the
/// rule is taken out.
struct Regression {
    name: &'static str,
    /// The pull request or issue of the fix.
    fix: &'static str,
    spec: fn() -> Spec,
}

const PLAIN: [Option<Form>; 2] = [Some(Form::Plain), Some(Form::Plain)];

/// `core.ts` with a function, a number, and the flag `ready` that the
/// change adds. The barrel has one `export *`: with two, the rule keeps each
/// test file after a new export. `other.ts` holds `twice`, which reads
/// `this.ready`. The first test file reads only `twice`, so the reach record
/// drops it, and the rule keeps it alone as the loader of the mutant of
/// `ready` that it does not read. The test file of `reader` is the only test file that reads
/// `ready`, so a wrong drop of it changes the status of that mutant.
fn new_flag(reader: Shape, source: Source, item: &'static str) -> Spec {
    Spec {
        core: vec![
            Item {
                name: "addOne",
                kind: Kind::Func(1),
                forms: PLAIN,
            },
            Item {
                name: "limit",
                kind: Kind::Num(3),
                forms: PLAIN,
            },
            Item {
                name: "ready",
                kind: Kind::Flag,
                forms: [None, Some(Form::Plain)],
            },
        ],
        other: vec![Item {
            name: "twice",
            kind: Kind::ThisFunc("ready"),
            forms: PLAIN,
        }],
        barrel: Barrel::OneStar,
        readers: vec![
            Reader {
                shape: Shape::Named,
                source: Source::Barrel,
                item: "twice",
                order: 0,
            },
            Reader {
                shape: reader,
                source,
                item,
                order: 9,
            },
        ],
        effect: [None, None],
        change: "a new export ready".to_owned(),
        breaks: false,
        core_text: ["", ""],
        extra_files: Vec::new(),
        setup_mock: [None, None],
    }
}

/// [`new_flag`] with a flag that the change keeps, and `text` that the
/// change adds to the end of `core.ts`. Both test files read only `twice`.
fn new_text(before: &'static str, after: &'static str, change: &str) -> Spec {
    let mut spec = new_flag(Shape::Named, Source::Barrel, "twice");
    spec.core[2].forms = PLAIN;
    spec.core_text = [before, after];
    change.clone_into(&mut spec.change);
    spec.breaks = true;
    spec
}

/// `src/bridge.ts` forwards each export of `core.ts` and reads `ready`
/// through its own `exports` object, which a Vitest module has.
const BRIDGE: &str = "export * from \"./core\";\nexport function viaExports(x: number): number {\n  return (exports as Record<string, unknown>).ready === false ? -1 : x * 2;\n}\n";

/// A test file that imports `core.ts` itself and reads a re-export with no
/// mutant. A Vitest import of a module with a `then` export gives the value
/// of that `then`, so the test fails after the change.
const THEN_TEST: &str = "import { expect, test } from \"vitest\";\nimport { zero } from \"../src/core\";\n\ntest(\"reads zero\", () => {\n  expect(zero).toBe(0);\n});\n";

const BRIDGE_TEST: &str = "import { expect, test } from \"vitest\";\nimport { viaExports } from \"../src/bridge\";\n\ntest(\"reads ready through exports\", () => {\n  expect(viaExports(2)).toBe(4);\n});\n";

/// The projects of the known wrong drops. Each one fails when the fix of its
/// pull request is taken out. Five known wrong drops have no project, because
/// they cannot show under Vitest:
///
/// - module-level `this`, an alias of `createRequire` and a `declare`
///   binding of `require` need a CommonJS output;
/// - an alias of `Function` reaches a module only through a native
///   `import()`, outside the Vitest module runner;
/// - Vitest gives the first of two `export *` names with no error (#5530).
const REGRESSIONS: &[Regression] = &[
    Regression {
        name: "this in a call of a namespace member",
        fix: "#5536",
        spec: || new_flag(Shape::Namespace, Source::Barrel, "twice"),
    },
    Regression {
        name: "this in an optional call on an awaited import",
        fix: "#5543",
        spec: || new_flag(Shape::DynamicOptionalCall, Source::Barrel, "twice"),
    },
    Regression {
        name: "a getter that reads this in a mock",
        fix: "#5543",
        spec: || new_flag(Shape::MockGetterThis, Source::Core, "ready"),
    },
    Regression {
        name: "a getter on the __proto__ of a mock",
        fix: "#5543",
        spec: || new_flag(Shape::MockProtoGetter, Source::Core, "ready"),
    },
    Regression {
        name: "a mock factory parameter with another name",
        fix: "#5517",
        spec: || new_flag(Shape::MockHeld(1), Source::Core, "ready"),
    },
    Regression {
        name: "arguments in a function callback of import()",
        fix: "#5517",
        spec: || new_flag(Shape::DynamicArguments, Source::Barrel, "ready"),
    },
    Regression {
        name: "decorator metadata of a namespace member",
        fix: "#5517",
        spec: || {
            let mut spec = new_flag(Shape::DecoratorMetadata, Source::Barrel, "extra");
            spec.core.push(Item {
                name: "extra",
                kind: Kind::Func(4),
                forms: [None, Some(Form::Plain)],
            });
            "a new export ready and a new export extra".clone_into(&mut spec.change);
            spec
        },
    },
    Regression {
        name: "import equals require",
        fix: "#5517",
        spec: || new_flag(Shape::ImportEquals, Source::Core, "ready"),
    },
    Regression {
        name: "the exports object of a module",
        fix: "#5517",
        spec: || {
            let mut spec = new_flag(Shape::Text, Source::Core, BRIDGE_TEST);
            spec.extra_files.push(("src/bridge.ts", BRIDGE));
            spec
        },
    },
    Regression {
        name: "a new export then",
        fix: "#5517",
        spec: || {
            let mut spec = new_text(
                "export { zero } from \"./other.ts\";\n",
                "export { zero } from \"./other.ts\";\nexport function then(resolve: (value: unknown) => void): void {\n  resolve({});\n}\n",
                "a new export then, which a static import of core.ts awaits",
            );
            spec.readers[1] = Reader {
                shape: Shape::Text,
                source: Source::Core,
                item: THEN_TEST,
                order: 9,
            };
            spec
        },
    },
    Regression {
        name: "two exports of one name",
        fix: "#5517",
        spec: || {
            new_text(
                "export { zero as doubled } from \"./other.ts\";\n",
                "export { zero as doubled } from \"./other.ts\";\nexport const doubled = 1;\n",
                "a new export doubled, which a re-export of core.ts also gives",
            )
        },
    },
];

/// Checks the named projects of `REGRESSIONS[part * 4..]`, four at a time,
/// so nextest runs the parts in parallel.
fn run_regressions(part: usize) {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let filter = std::env::var("FALLOW_MUTATION_REACH_MODEL_REGRESSIONS").unwrap_or_default();
    for regression in REGRESSIONS
        .iter()
        .skip(part * 4)
        .take(4)
        .filter(|regression| regression.name.contains(filter.as_str()))
    {
        let name = format!("{} ({})", regression.name, regression.fix);
        assert_agree(&vitest, &name, &(regression.spec)());
    }
}

#[test]
fn named_projects_give_the_verdicts_of_a_full_run_part_1() {
    run_regressions(0);
}

#[test]
fn named_projects_give_the_verdicts_of_a_full_run_part_2() {
    run_regressions(1);
}

#[test]
fn named_projects_give_the_verdicts_of_a_full_run_part_3() {
    assert!(
        REGRESSIONS.len() <= 12,
        "add a part for each four named projects"
    );
    run_regressions(2);
}

/// Checks each seed. With `skip_vacuous`, a vacuous seed is no failure, but
/// more than half vacuous seeds fail the run.
fn run_seeds(seeds: impl IntoIterator<Item = u64>, skip_vacuous: bool) {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let mut failures: Vec<String> = Vec::new();
    let mut vacuous: Vec<String> = Vec::new();
    let mut total = 0;
    for seed in seeds {
        total += 1;
        let spec = reach_gen::generate(seed);
        let name = format!("seed {seed:#x}");
        let minimize = failures.len() < MINIMIZED_FAILURES;
        match std::panic::catch_unwind(|| failure(&vitest, &name, &spec, minimize)) {
            Ok(None) => {}
            Ok(Some(Failure::Vacuous(_))) if skip_vacuous => vacuous.push(name),
            Ok(Some(Failure::Vacuous(text) | Failure::Other(text))) => failures.push(text),
            Err(payload) => failures.push(format!("{name}: {}", panic_text(&*payload))),
        }
    }
    failures.extend(vacuous_share_failure(&vacuous, total));
    assert!(
        failures.is_empty(),
        "{} seeds failed:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

fn mutant(status: MutantStatus, covering: &[&str]) -> Mutant {
    Mutant {
        status,
        at_load: false,
        covering: covering.iter().map(|file| (*file).to_owned()).collect(),
        killing: BTreeSet::new(),
        label: "src/core.ts:1".to_owned(),
    }
}

#[test]
fn a_kill_against_a_timeout_is_no_difference_but_a_survivor_is() {
    let full = BTreeMap::from([
        (
            "a".to_owned(),
            mutant(MutantStatus::Killed, &["test/a.test.ts"]),
        ),
        (
            "b".to_owned(),
            mutant(MutantStatus::Timeout, &["test/a.test.ts"]),
        ),
    ]);
    let none = BTreeSet::new();
    let on = BTreeMap::from([
        (
            "a".to_owned(),
            mutant(MutantStatus::Timeout, &["test/a.test.ts"]),
        ),
        (
            "b".to_owned(),
            mutant(MutantStatus::Killed, &["test/a.test.ts"]),
        ),
    ]);
    assert_eq!(problems(&none, &none, &on, &full), "");
    let on = BTreeMap::from([
        (
            "a".to_owned(),
            mutant(MutantStatus::Killed, &["test/a.test.ts"]),
        ),
        (
            "b".to_owned(),
            mutant(MutantStatus::Survived, &["test/a.test.ts"]),
        ),
    ]);
    let text = problems(&none, &none, &on, &full);
    assert!(text.contains("mutant b"), "{text}");
}

#[test]
fn a_dropped_file_that_covers_a_mutant_is_a_difference() {
    let full = BTreeMap::from([(
        "a".to_owned(),
        mutant(MutantStatus::Killed, &["test/a.test.ts"]),
    )]);
    let dropped = BTreeSet::from(["test/a.test.ts".to_owned()]);
    let text = problems(&dropped, &BTreeSet::new(), &full, &full);
    assert!(
        text.contains("dropped test file test/a.test.ts covers mutant a"),
        "{text}"
    );
}

#[test]
fn a_killing_test_of_a_static_mutant_is_an_observation() {
    let uncovered = BTreeMap::from([("a".to_owned(), mutant(MutantStatus::NoCoverage, &[]))]);
    assert!(observes_nothing(&uncovered));
    let mut killed = mutant(MutantStatus::Killed, &[]);
    killed.at_load = true;
    killed.killing.insert("test/a.test.ts".to_owned());
    assert!(!observes_nothing(&BTreeMap::from([(
        "a".to_owned(),
        killed
    )])));
    let covered = BTreeMap::from([(
        "a".to_owned(),
        mutant(MutantStatus::Survived, &["test/a.test.ts"]),
    )]);
    assert!(!observes_nothing(&covered));
}

#[test]
fn a_wide_search_fails_when_most_seeds_are_vacuous() {
    let seeds = |count: usize| (0..count).map(|n| format!("seed {n}")).collect::<Vec<_>>();
    assert_eq!(vacuous_share_failure(&[], 0), None);
    assert_eq!(vacuous_share_failure(&seeds(1), 2), None);
    let text = vacuous_share_failure(&seeds(2), 3).expect("2 of 3 vacuous seeds fail");
    assert!(text.starts_with("2 of 3 seeds are vacuous"), "{text}");
    assert!(text.ends_with("seed 0, seed 1"), "{text}");
    assert!(vacuous_share_failure(&seeds(1), 1).is_some());
}

#[test]
fn a_panic_gives_its_text_also_for_a_literal_message() {
    let literal = std::panic::catch_unwind(|| panic!("a literal")).unwrap_err();
    assert_eq!(panic_text(&*literal), "a literal");
    let formatted = std::panic::catch_unwind(|| panic!("{} text", "a formatted")).unwrap_err();
    assert_eq!(panic_text(&*formatted), "a formatted text");
}

/// Each seed of [`PR_SEEDS`] keeps the reader shape that makes it fail when
/// the fix of its known wrong drop is taken out. A change of the generator
/// that moves these shapes must pick new seeds.
#[test]
fn each_pr_seed_keeps_its_reader_shape() {
    let shapes = [
        Shape::MockGetterThis,
        Shape::DynamicArguments,
        Shape::MockHeld(2),
        Shape::MockProtoGetter,
    ];
    for (seed, shape) in PR_SEEDS.into_iter().zip(shapes) {
        let spec = reach_gen::generate(seed);
        assert!(
            spec.readers.iter().any(|reader| reader.shape == shape),
            "seed {seed:#x} has no {shape:?} reader: {:?}",
            spec.readers
        );
    }
}

#[test]
fn generated_projects_give_the_verdicts_of_a_full_run() {
    run_seeds(PR_SEEDS, false);
}

/// The seeds of #5700, whose project covers no mutant after the change. A
/// change of the generator that moves them must pick new seeds.
const VACUOUS_SEEDS: [u64; 2] = [0x5eac_0aa3, 0x5eac_0acc];

#[test]
fn a_seed_that_covers_no_mutant_is_vacuous() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    for seed in VACUOUS_SEEDS {
        let verdict = check(&vitest, &reach_gen::generate(seed));
        assert!(
            matches!(verdict, Verdict::Vacuous(_)),
            "seed {seed:#x}: {}",
            verdict.summary()
        );
    }
}

/// The wide search. It is too slow for PR CI.
#[test]
#[ignore = "wide seed search; set FALLOW_MUTATION_REACH_MODEL_SEEDS"]
fn reach_seed_sweep() {
    let number = |name: &str, default: u64| {
        std::env::var(name).map_or(default, |value| {
            value
                .parse()
                .unwrap_or_else(|_| panic!("{name} must be a number, got {value:?}"))
        })
    };
    let count = number("FALLOW_MUTATION_REACH_MODEL_SEEDS", 20);
    let start = number("FALLOW_MUTATION_REACH_MODEL_SEED_START", 0);
    run_seeds((start..start + count).map(|n| 0x5eac_0000 + n), true);
}

/// Prints the verdict of each named project, with no minimization. The
/// power check runs it with the fix of a known wrong drop taken out.
#[test]
#[ignore = "a probe of the named projects"]
#[expect(clippy::print_stderr, reason = "the probe prints each verdict")]
fn reach_regression_probe() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    for regression in REGRESSIONS {
        let verdict = check(&vitest, &(regression.spec)());
        eprintln!(
            "regression {} ({}): {}",
            regression.name,
            regression.fix,
            verdict.summary()
        );
    }
}

/// Prints the verdict of each seed of `FALLOW_MUTATION_REACH_MODEL_PROBE`, a
/// comma list, with no minimization.
#[test]
#[ignore = "a probe of single seeds"]
#[expect(clippy::print_stderr, reason = "the probe prints each verdict")]
fn reach_seed_probe() {
    let Some(vitest) = vitest_package() else {
        return;
    };
    let list = std::env::var("FALLOW_MUTATION_REACH_MODEL_PROBE").unwrap_or_default();
    for seed in list.split(',').filter_map(|n| n.trim().parse::<u64>().ok()) {
        let spec = reach_gen::generate(0x5eac_0000 + seed);
        if let Ok(dump) = std::env::var("FALLOW_MUTATION_REACH_MODEL_DUMP") {
            for version in 0..2 {
                let root = Path::new(&dump).join(format!("{seed}-{version}"));
                for (path, text) in spec.files(version) {
                    write(&root, &path, &text);
                }
            }
            continue;
        }
        let started = std::time::Instant::now();
        let verdict = check(&vitest, &spec);
        eprintln!(
            "seed {seed}: {} ms | {} | {}",
            started.elapsed().as_millis(),
            spec.change,
            verdict.summary()
        );
    }
}
