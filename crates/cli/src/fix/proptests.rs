//! Model the files a user sees between preview, approval and the next analysis.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;

use fallow_config::CommandKind;
use fallow_engine::fix_plan::content_hash;
use fallow_engine::programmatic::{SessionDeadCode, run_dead_code};
use fallow_engine::resolved_run::Runnable;
use proptest::prelude::*;

use super::*;

#[derive(Clone, Copy, Debug)]
enum Step {
    DryRun,
    Apply,
    ExternalEdit(usize),
    ApplyAgain,
    Check,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        Just(Step::DryRun),
        Just(Step::Apply),
        (0..3usize).prop_map(Step::ExternalEdit),
        Just(Step::ApplyAgain),
        Just(Step::Check),
    ]
}

type Files = BTreeMap<String, String>;

struct Model {
    current: Files,
    fixed: Files,
    unused: Vec<(String, String)>,
    newline: &'static str,
}

impl Model {
    // Module zero defines the names. Each later module re-exports the live
    // name and the unused names whose chains reach it.
    fn new(barrels: usize, depths: &[usize], newline: &'static str) -> Self {
        let mut current = Files::new();
        let mut fixed = Files::new();
        let mut unused = Vec::new();
        for i in 0..=barrels {
            let path = format!("m{i}.ts");
            let live = if i == 0 {
                format!("export const live: number = 1;{newline}")
            } else {
                format!("export {{ live }} from './m{}';{newline}", i - 1)
            };
            let mut before = live.clone();
            let mut after = live;
            for (id, depth) in depths.iter().enumerate() {
                if i > *depth {
                    continue;
                }
                let name = format!("spare{id}");
                unused.push((path.clone(), name.clone()));
                if i == 0 {
                    let declaration = format!("function {name}() {{}}{newline}");
                    before.push_str("export ");
                    before.push_str(&declaration);
                    after.push_str(&declaration);
                } else {
                    write!(before, "export {{ {name} }} from './m{}';{newline}", i - 1).unwrap();
                }
            }
            current.insert(path.clone(), before);
            fixed.insert(path, after);
        }
        let entry =
            format!("import {{ live }} from './m{barrels}';{newline}console.log(live);{newline}");
        current.insert("index.ts".into(), entry.clone());
        fixed.insert("index.ts".into(), entry);
        Self {
            current,
            fixed,
            unused,
            newline,
        }
    }

    fn edit(&mut self, root: &Path, target: usize, id: usize) {
        let path = format!("m{}.ts", target % (self.current.len() - 1));
        let name = format!("external{id}");
        let line = format!("const {name} = 'café';{}", self.newline);
        let text = self.current.get_mut(&path).unwrap();
        text.push_str("export ");
        text.push_str(&line);
        fs::write(root.join(&path), text).unwrap();
        self.fixed.get_mut(&path).unwrap().push_str(&line);
        self.unused.push((path, name));
    }

    fn check(&self, run: Runnable<'_>) {
        let session = run.open_session();
        let results = run_dead_code(SessionDeadCode::findings(&session))
            .unwrap()
            .results;
        assert!(results.unresolved_imports.is_empty());
        let mut found: Vec<_> = results
            .unused_exports
            .into_iter()
            .map(|finding| {
                let export = finding.export;
                (
                    fallow_types::path_util::display_relative(&run.config().root, &export.path),
                    export.export_name,
                )
            })
            .collect();
        found.sort();
        let mut expected = self.unused.clone();
        expected.sort();
        assert_eq!(found, expected);
    }

    fn preview(&self, run: Runnable<'_>, saved: &Path) {
        let preview = fix(run, FixMode::PreviewForApproval).unwrap();
        assert_eq!(preview.exit_code, 0);
        assert_eq!(preview.fixes.len(), self.unused.len());
        for (path, name) in &self.unused {
            assert!(preview.fixes.iter().any(|fix| {
                fix["path"] == *path && fix["name"] == *name && fix.get("skipped").is_none()
            }));
        }
        let plan = preview.plan.as_ref().unwrap();
        let mut replay = self.current.clone();
        for file in &plan.files {
            let text = replay.get_mut(&file.path).unwrap();
            assert_eq!(file.content_hash, content_hash(text.as_bytes()));
            assert!(!file.edits.is_empty());
            let mut end = text.len();
            for edit in file.edits.iter().rev() {
                assert!(edit.end <= end);
                text.replace_range(edit.start..edit.end, &edit.text);
                end = edit.start;
            }
            assert_eq!(file.result_hash, content_hash(text.as_bytes()));
        }
        assert_eq!(replay, self.fixed);
        if self.unused.is_empty() {
            assert!(plan.files.is_empty());
        }
        fs::write(saved, serde_json::to_vec(&preview.report()).unwrap()).unwrap();
    }

    fn assert_disk(&self, root: &Path) {
        for (path, text) in &self.current {
            assert_eq!(
                &fs::read_to_string(root.join(path)).unwrap(),
                text,
                "{path}"
            );
        }
    }
}

fn fix(run: Runnable<'_>, mode: FixMode<'_>) -> Result<FixOutput, ProgrammaticError> {
    programmatic::fix::run(&FixRequest {
        run,
        config: run.config(),
        config_path: None,
        mode,
        output: OutputFormat::Json,
        no_create_config: true,
        scope: &FixScope::default(),
        workspace: None,
        diff: None,
        changed_since: |_, _| unreachable!(),
        report_baselines: |_| {},
        baselines: &fallow_engine::change_scope::PackageBaselineCache::new(),
        seed: approval::config_seed,
        refine: approval::refine,
        reload: &|| unreachable!(),
        stop: programmatic::FixStop::default(),
    })
}

fn exercise(mut model: Model, steps: &[Step]) {
    let dir = tempfile::tempdir().unwrap();
    let saved = dir.path().join("preview.json");
    let root = dir.path().join("project");
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"fix-chain","main":"index.ts"}"#,
    )
    .unwrap();
    for (path, text) in &model.current {
        fs::write(root.join(path), text).unwrap();
    }
    let resolved = crate::cli_production::benchmark_run(&root, CommandKind::Fix, 1).unwrap();
    let run = crate::cli_production::dead_code_runnable(&resolved, OutputFormat::Json).unwrap();
    let mut preview_at = None;
    let mut revision = 0;
    for step in steps {
        match *step {
            Step::DryRun => {
                model.preview(run, &saved);
                preview_at = Some(revision);
            }
            Step::ExternalEdit(target) => {
                revision += 1;
                model.edit(&root, target, revision);
            }
            Step::Apply | Step::ApplyAgain => {
                if preview_at.is_none() || matches!(step, Step::ApplyAgain) {
                    model.preview(run, &saved);
                    model.assert_disk(&root);
                    preview_at = Some(revision);
                }
                let approved = approval::read(&saved).unwrap();
                let result = fix(run, FixMode::Apply(&approved));
                if preview_at.take() == Some(revision) {
                    let output = result.unwrap();
                    assert_eq!(output.exit_code, 0);
                    assert_eq!(output.report().total_fixed, model.unused.len());
                    if model.unused.is_empty() {
                        assert!(output.recheck.is_none());
                    } else {
                        let recheck = output.recheck.unwrap();
                        assert!(recheck.remaining.is_empty());
                        assert_eq!(recheck.absent.len(), model.unused.len());
                    }
                    model.current.clone_from(&model.fixed);
                    model.unused.clear();
                } else {
                    assert!(matches!(result, Err(error) if error.exit_code == 2));
                }
            }
            Step::Check => model.check(run),
        }
        model.assert_disk(&root);
    }
}

proptest! {
    // Each case exercises all three graph sizes, with a fresh analysis at each step.
    #![proptest_config(ProptestConfig::with_cases(2))]
    #[test]
    #[cfg_attr(miri, ignore = "creates and rewrites a temporary TypeScript project")]
    fn fix_converges(
        graphs in prop::array::uniform3((
            prop::collection::vec(0..=2usize, 0..=2),
            any::<bool>(),
            prop::collection::vec(step(), 0..=5),
        )),
    ) {
        use Step::{Apply, ApplyAgain, Check, DryRun, ExternalEdit};
        for (barrels, (mut depths, crlf, steps)) in graphs.into_iter().enumerate() {
            depths.push(barrels);
            let model = Model::new(barrels, &depths, if crlf { "\r\n" } else { "\n" });
            let mut trace = vec![Check, DryRun, ExternalEdit(0), Apply];
            trace.extend(steps);
            trace.extend([DryRun, Apply, Check, ApplyAgain, Check]);
            exercise(model, &trace);
        }
    }
}
