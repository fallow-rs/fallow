use super::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::similar_code::{
    EmbeddingBatch, EmbeddingBatchVector, EmbeddingSession, EmbeddingSessionFactory,
};

#[test]
fn ignore_glob_single_star_stays_within_one_segment() {
    let set = build_ignore_set(&["src/*.ts".to_string()]).unwrap();
    assert!(set.is_match("src/a.ts"));
    assert!(!set.is_match("src/nested/a.ts"));
}

#[derive(Default)]
struct FakeProviderState {
    spawns: usize,
    batches: usize,
    complete_batches: Option<usize>,
}

struct FakeEmbeddingSession {
    state: Arc<Mutex<FakeProviderState>>,
    dimensions: usize,
}

impl EmbeddingSession for FakeEmbeddingSession {
    #[expect(
        clippy::unwrap_in_result,
        reason = "test helper: a panic fails the test"
    )]
    fn embed(&mut self, functions: &[(u32, &str)]) -> Result<EmbeddingBatch, String> {
        let should_return_partial = {
            let mut state = self.state.lock().unwrap();
            state.batches += 1;
            state
                .complete_batches
                .is_some_and(|limit| state.batches > limit)
        };
        if should_return_partial {
            return Ok(EmbeddingBatch {
                vectors: Vec::new(),
                inference_ms: 0.0,
                problem: Some("fixture provider returned a bounded partial batch".to_owned()),
            });
        }
        let vectors = functions
            .iter()
            .map(|(key, _)| {
                let mut values = vec![0.0; self.dimensions];
                values[0] = 1.0;
                EmbeddingBatchVector {
                    key: *key,
                    values,
                    truncated: false,
                }
            })
            .collect();
        Ok(EmbeddingBatch {
            vectors,
            inference_ms: 0.25,
            problem: None,
        })
    }
}

struct FakeEmbeddingFactory {
    state: Arc<Mutex<FakeProviderState>>,
    dimensions: usize,
}

impl EmbeddingSessionFactory for FakeEmbeddingFactory {
    #[expect(
        clippy::unwrap_in_result,
        reason = "test helper: a panic fails the test"
    )]
    fn spawn(&mut self) -> Result<Box<dyn EmbeddingSession>, String> {
        self.state.lock().unwrap().spawns += 1;
        Ok(Box::new(FakeEmbeddingSession {
            state: Arc::clone(&self.state),
            dimensions: self.dimensions,
        }))
    }
}

struct FixtureEmbedder {
    provider_cache_dir: PathBuf,
    run_timeout: Duration,
    factory: FakeEmbeddingFactory,
}

impl RuntimeEmbedder for FixtureEmbedder {
    fn embed(
        &mut self,
        project_root: &Path,
        no_cache: bool,
        inputs: &[EmbeddingInput<'_>],
    ) -> Result<EmbeddingResult, ProviderError> {
        similar_code::embed_selected_with_factory(
            &self.provider_cache_dir,
            project_root,
            no_cache,
            inputs,
            self.run_timeout,
            &mut self.factory,
        )
    }
}

fn similar_code_fixture() -> (tempfile::TempDir, PathBuf, SimilarCodeProviderStatus) {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let cache_root = temp.path().join("user-cache");
    let provider_cache_dir = cache_root.join("models").join("fixture-model");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::create_dir_all(&cache_root).unwrap();
    std::fs::write(
        project.join("package.json"),
        r#"{"name":"similar-code-runtime-fixture","private":true}"#,
    )
    .unwrap();
    for (name, value) in [("a", 1), ("b", 2), ("c", 3)] {
        std::fs::write(
                project.join("src").join(format!("{name}.ts")),
                format!(
                    "export function {name}(input: number) {{\n  const adjusted = input + {value};\n  return adjusted * 2;\n}}\n"
                ),
            )
            .unwrap();
    }
    let (model_id, model_revision, dimensions, license) = similar_code::provider_identity();
    let status = SimilarCodeProviderStatus {
        protocol_version: 2,
        embedding_semantics_version: similar_code::embedding_semantics_version(),
        sidecar_version: env!("CARGO_PKG_VERSION").to_owned(),
        model_ready: true,
        model_id: model_id.to_owned(),
        model_revision: model_revision.to_owned(),
        dimensions,
        max_tokens: 512,
        license: license.to_owned(),
        cache_dir: provider_cache_dir.to_string_lossy().into_owned(),
        download_bytes: similar_code::model_download_bytes(),
        analysis_offline: true,
        integrity_verified: true,
        problem: None,
        downloaded: None,
    };
    (temp, project, status)
}

fn fixture_options(project: &Path) -> SimilarCodeOptions {
    SimilarCodeOptions {
        analysis: AnalysisOptions {
            root: Some(project.to_path_buf()),
            ..AnalysisOptions::default()
        },
        threshold: Some(0.9),
        min_lines: Some(2),
        ..SimilarCodeOptions::default()
    }
}

fn run_with_fixture(
    options: &SimilarCodeOptions,
    status: &SimilarCodeProviderStatus,
    embedder: &mut FixtureEmbedder,
) -> ProgrammaticResult<SimilarCodeOutput> {
    run_with_fixture_and_diff(options, None, status, embedder)
}

fn run_with_fixture_and_diff(
    options: &SimilarCodeOptions,
    preloaded_diff: Option<&fallow_output::DiffIndex>,
    status: &SimilarCodeProviderStatus,
    embedder: &mut FixtureEmbedder,
) -> ProgrammaticResult<SimilarCodeOutput> {
    let resolved = resolve_programmatic_analysis_context(&options.analysis)?;
    resolved.install(|| {
        run_similar_code_inner_with_embedder(
            options,
            &resolved,
            preloaded_diff,
            None,
            status,
            embedder,
        )
    })
}

fn find_cache_file(root: &Path) -> Option<PathBuf> {
    for entry in std::fs::read_dir(root).ok()? {
        let path = entry.ok()?.path();
        if path.file_name().is_some_and(|name| name == "vectors.bin") {
            return Some(path);
        }
        if path.is_dir()
            && let Some(found) = find_cache_file(&path)
        {
            return Some(found);
        }
    }
    None
}

#[test]
fn similar_code_runtime_covers_cold_warm_corrupt_cache_scope_and_output_contract() {
    let (_temp, project, status) = similar_code_fixture();
    let provider_cache_dir = PathBuf::from(&status.cache_dir);
    let state = Arc::new(Mutex::new(FakeProviderState::default()));
    let mut embedder = FixtureEmbedder {
        provider_cache_dir: provider_cache_dir.clone(),
        run_timeout: Duration::from_secs(5),
        factory: FakeEmbeddingFactory {
            state: Arc::clone(&state),
            dimensions: status.dimensions,
        },
    };
    let mut options = fixture_options(&project);
    options.files = vec![PathBuf::from("src/a.ts")];

    let cold = run_with_fixture(&options, &status, &mut embedder).unwrap();
    assert!(!cold.candidates.is_empty());
    assert!(cold.candidates.iter().all(|candidate| {
        candidate.left.path == "src/a.ts" || candidate.right.path == "src/a.ts"
    }));
    assert_eq!(
        cold.completion.status,
        SimilarCodeCompletionStatus::Complete
    );
    assert!(cold.completion.cache.misses > 0);
    assert!(cold.completion.cache.writes > 0);
    let cold_spawns = state.lock().unwrap().spawns;
    let cold_ids = cold
        .candidates
        .iter()
        .map(|candidate| candidate.candidate_id.clone())
        .collect::<Vec<_>>();
    let json = serde_json::to_value(&cold).unwrap();
    assert_eq!(json["generation"]["embedding_semantics_version"], 2);
    assert_eq!(json["generation"]["provider"]["source_left_machine"], false);
    assert_eq!(json["generation"]["scope"]["active"], true);
    assert_eq!(
        json["generation"]["scope"]["paths"],
        serde_json::json!(["src/a.ts"])
    );
    assert!(json["completion"]["cache"].is_object());

    let warm = run_with_fixture(&options, &status, &mut embedder).unwrap();
    assert_eq!(state.lock().unwrap().spawns, cold_spawns);
    assert!(warm.completion.cache.hits > 0);
    assert_eq!(warm.completion.cache.writes, 0);
    assert_eq!(
        warm.candidates
            .iter()
            .map(|candidate| candidate.candidate_id.clone())
            .collect::<Vec<_>>(),
        cold_ids
    );

    let cache_root = provider_cache_dir.parent().and_then(Path::parent).unwrap();
    let cache_file = find_cache_file(cache_root).unwrap();
    std::fs::write(&cache_file, b"corrupt cache fixture").unwrap();
    let recovered = run_with_fixture(&options, &status, &mut embedder).unwrap();
    assert_eq!(recovered.completion.cache.invalid_entries, 1);
    assert!(recovered.completion.cache.writes > 0);
    assert!(state.lock().unwrap().spawns > cold_spawns);
}

#[test]
fn a_directory_scope_applies_before_the_top_cap() {
    let (_temp, project, status) = similar_code_fixture();
    for name in ["x", "y", "z"] {
        let dir = project.join(if name == "z" { "zeta-extra" } else { "zeta" });
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{name}.ts")),
            format!("export function {name}(input: number) {{\n  const {name}1 = input;\n  return {name}1;\n}}\n"),
        )
        .unwrap();
    }
    let mut embedder = FixtureEmbedder {
        provider_cache_dir: PathBuf::from(&status.cache_dir),
        run_timeout: Duration::from_secs(5),
        factory: FakeEmbeddingFactory {
            state: Arc::new(Mutex::new(FakeProviderState::default())),
            dimensions: status.dimensions,
        },
    };
    let touches_zeta = |candidate: &SimilarCodeCandidate| {
        candidate.left.path.starts_with("zeta/") || candidate.right.path.starts_with("zeta/")
    };
    let mut run = |directory: Option<&Path>, top: Option<usize>| {
        let mut options = fixture_options(&project);
        options.top = top;
        let resolved = resolve_programmatic_analysis_context(&options.analysis).unwrap();
        resolved
            .install(|| {
                run_similar_code_inner_with_embedder(
                    &options,
                    &resolved,
                    None,
                    directory,
                    &status,
                    &mut embedder,
                )
            })
            .unwrap()
    };

    let project_top = run(None, Some(1));
    assert!(
        !project_top.candidates.iter().any(touches_zeta),
        "the best pair of the project is outside the directory"
    );

    let all = run(Some(Path::new("zeta")), None);
    assert!(all.candidates.len() > 1);
    assert!(all.candidates.iter().all(touches_zeta));
    assert_eq!(all.generation.scope.paths, ["zeta/x.ts", "zeta/y.ts"]);

    let top = run(Some(Path::new("zeta")), Some(1));
    assert_eq!(top.candidates.len(), 1);
    assert_eq!(
        top.candidates[0].candidate_id,
        all.candidates[0].candidate_id
    );
}

#[test]
fn snapshot_inspect_survives_ranking_crowd_out_and_rejects_stale_source() {
    let (_temp, project, status) = similar_code_fixture();
    let state = Arc::new(Mutex::new(FakeProviderState::default()));
    let mut embedder = FixtureEmbedder {
        provider_cache_dir: PathBuf::from(&status.cache_dir),
        run_timeout: Duration::from_secs(5),
        factory: FakeEmbeddingFactory {
            state,
            dimensions: status.dimensions,
        },
    };
    let discovery = run_with_fixture(&fixture_options(&project), &status, &mut embedder).unwrap();
    let candidate_id = discovery.candidates.last().unwrap().candidate_id.clone();
    let tagged = fallow_output::serialize_similar_code_json_output(discovery).unwrap();
    let snapshot = select_similar_code_candidate_snapshot(
        &serde_json::to_vec(&tagged).unwrap(),
        &candidate_id,
    )
    .unwrap();

    let mut legacy_options = fixture_options(&project);
    legacy_options.files = vec![
        PathBuf::from(&snapshot.candidate.left.path),
        PathBuf::from(&snapshot.candidate.right.path),
    ];
    legacy_options.top = Some(1);
    let endpoint_reranked = run_with_fixture(&legacy_options, &status, &mut embedder).unwrap();
    assert_eq!(endpoint_reranked.candidates.len(), 1);
    assert!(
        endpoint_reranked
            .candidates
            .iter()
            .all(|candidate| candidate.candidate_id != candidate_id),
        "the endpoint-only legacy rerank must reproduce the crowd-out condition"
    );

    let inspect_options = SimilarCodeInspectOptions {
        analysis: AnalysisOptions {
            root: Some(project.clone()),
            ..AnalysisOptions::default()
        },
        snapshot: snapshot.clone(),
    };
    let inspected = inspect_similar_code_input(
        inspect_options.analysis.clone(),
        &candidate_id,
        SimilarCodeInspectInput::Snapshot(&serde_json::to_vec(&snapshot).unwrap()),
    )
    .unwrap();
    assert_eq!(inspected.candidate.candidate_id, candidate_id);

    let stale_path = project.join(&snapshot.candidate.left.path);
    let stale_source = std::fs::read_to_string(&stale_path).unwrap();
    std::fs::write(
        &stale_path,
        stale_source.replace("return adjusted * 2", "return adjusted * 3"),
    )
    .unwrap();
    let error = inspect_similar_code(&inspect_options).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_SIMILAR_CODE_CANDIDATE_STALE")
    );
}

#[test]
fn snapshot_inspect_rejects_oversized_endpoint_before_source_allocation() {
    let temp = tempfile::tempdir().unwrap();
    let project = dunce::canonicalize(temp.path()).unwrap();
    let source_path = project.join("src/endpoint.ts");
    std::fs::create_dir_all(source_path.parent().unwrap()).unwrap();
    std::fs::write(
        &source_path,
        "export function candidate() {\n  return true;\n}\n",
    )
    .unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&source_path)
        .unwrap()
        .set_len(MAX_INSPECT_SOURCE_BYTES + 1)
        .unwrap();

    let error = inspect_side(&project, &location("src/endpoint.ts", 1, 3)).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_SIMILAR_CODE_CANDIDATE_STALE")
    );
    assert!(error.message.contains("5 MiB per-file limit"));
}

#[test]
fn snapshot_inspect_does_not_rebind_an_identical_same_line_function() {
    let temp = tempfile::tempdir().unwrap();
    let project = dunce::canonicalize(temp.path()).unwrap();
    let relative = Path::new("src/duplicates.js");
    let source_path = project.join(relative);
    std::fs::create_dir_all(source_path.parent().unwrap()).unwrap();
    let function = "function duplicate() { return 1; }";
    let original = format!("{function} {function}\n");
    std::fs::write(&source_path, &original).unwrap();

    let extracted = fallow_engine::source::similar_code::extract(
        relative,
        &original,
        SimilarCodeExtractionLimits::default(),
    );
    assert_eq!(extracted.functions.len(), 2);
    let snapshot = output_location(&extracted.functions[0]);
    assert_eq!(
        snapshot.source_sha256,
        output_location(&extracted.functions[1]).source_sha256
    );
    assert_ne!(
        snapshot.start_column,
        output_location(&extracted.functions[1]).start_column
    );

    let second_start = function.len() + 1;
    std::fs::write(
        &source_path,
        format!("{}{function}\n", " ".repeat(second_start)),
    )
    .unwrap();

    let error = inspect_side(&project, &snapshot).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_SIMILAR_CODE_CANDIDATE_STALE")
    );
}

#[test]
fn similar_code_runtime_reports_partial_provider_output_and_bounded_timeout() {
    let (_temp, project, status) = similar_code_fixture();
    let provider_cache_dir = PathBuf::from(&status.cache_dir);
    let partial_state = Arc::new(Mutex::new(FakeProviderState {
        complete_batches: Some(2),
        ..FakeProviderState::default()
    }));
    let mut partial_embedder = FixtureEmbedder {
        provider_cache_dir: provider_cache_dir.clone(),
        run_timeout: Duration::from_secs(5),
        factory: FakeEmbeddingFactory {
            state: partial_state,
            dimensions: status.dimensions,
        },
    };
    let mut options = fixture_options(&project);
    options.analysis.no_cache = true;

    let partial = run_with_fixture(&options, &status, &mut partial_embedder).unwrap();
    assert_eq!(
        partial.completion.status,
        SimilarCodeCompletionStatus::Partial
    );
    assert!(partial.completion.skips.iter().any(|skip| {
        skip.phase == SimilarCodePhase::Embedding
            && skip.reason == SimilarCodeSkipReason::ProviderFailure
    }));
    assert!(
        partial
            .diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.code == "FALLOW_SIMILAR_CODE_PROVIDER_PARTIAL" })
    );

    let timeout_state = Arc::new(Mutex::new(FakeProviderState::default()));
    let mut timeout_embedder = FixtureEmbedder {
        provider_cache_dir,
        run_timeout: Duration::ZERO,
        factory: FakeEmbeddingFactory {
            state: Arc::clone(&timeout_state),
            dimensions: status.dimensions,
        },
    };
    let error = run_with_fixture(&options, &status, &mut timeout_embedder).unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_SIMILAR_CODE_PROVIDER_FAILED")
    );
    assert_eq!(timeout_state.lock().unwrap().spawns, 0);
}

fn location(path: &str, start_line: u32, end_line: u32) -> SimilarCodeLocation {
    SimilarCodeLocation {
        path: path.to_owned(),
        name: "candidate".to_owned(),
        start_line,
        start_column: 1,
        end_line,
        end_column: 1,
        source_sha256: "00".repeat(32),
    }
}

fn file_trace(imports_from: &[&str], imported_by: &[&str]) -> fallow_engine::trace::FileTrace {
    fallow_engine::trace::FileTrace {
        file: PathBuf::from("src/current.ts"),
        is_reachable: true,
        is_entry_point: false,
        exports: Vec::new(),
        imports_from: imports_from.iter().map(PathBuf::from).collect(),
        imported_by: imported_by.iter().map(PathBuf::from).collect(),
        re_exports: Vec::new(),
        ..Default::default()
    }
}

fn side_evidence() -> SimilarCodeSideEvidence {
    SimilarCodeSideEvidence {
        source_window: None,
        parameter_count: None,
        is_async: None,
        is_generator: None,
        has_await: None,
        has_throw: None,
        side_effect_hint: None,
        entry_point_reachable: None,
        callers: Vec::new(),
        callees: Vec::new(),
        owners: Vec::new(),
        churn_commits: None,
        tests: Vec::new(),
        deterministic_clone_coverage: None,
        runtime_observations: None,
    }
}

#[test]
fn similar_code_phase_statuses_identify_only_the_incomplete_phase() {
    let phases = phases(
        5,
        5,
        3,
        3,
        3,
        3,
        fallow_types::flag_set!(crate::similar_code::runtime::PhaseCompleteness {
            DISCOVERY: true,
            EMBEDDING: true,
            COMPARISON: true,
        }),
        0,
        0,
        0,
    );

    assert_eq!(phases[0].status, SimilarCodePhaseStatus::Complete);
    assert_eq!(phases[1].status, SimilarCodePhaseStatus::Partial);
    assert!(phases[1].reason.is_some());
    assert_eq!(phases[3].status, SimilarCodePhaseStatus::Complete);
    assert_eq!(phases[4].status, SimilarCodePhaseStatus::Complete);
    assert_eq!(phases[5].status, SimilarCodePhaseStatus::Complete);
}

#[test]
fn similar_code_extraction_completion_counts_limits_and_read_failures_honestly() {
    let mut skips = BTreeMap::from([(SimilarCodeSkipReason::BelowMinimumLines, 2)]);
    assert!(extraction_is_complete(&skips, 0));
    assert!(!extraction_is_complete(&skips, 1));

    skips.insert(SimilarCodeSkipReason::InputLimit, 3);
    assert!(!extraction_is_complete(&skips, 0));
    assert_eq!(remaining_extraction_inputs(7, 3), 4);
}

#[test]
fn similar_code_exhausted_extraction_budget_uses_the_specific_skip_reason() {
    assert_eq!(
        exhausted_extraction_limit(0, 1),
        Some(SimilarCodeSkipReason::InputLimit)
    );
    assert_eq!(
        exhausted_extraction_limit(1, 0),
        Some(SimilarCodeSkipReason::SourceBytesLimit)
    );
    assert_eq!(exhausted_extraction_limit(1, 1), None);
}

#[test]
fn similar_code_scope_requires_one_endpoint_to_match_every_active_filter() {
    let root = tempfile::tempdir().unwrap();
    let resolved = resolve_programmatic_analysis_context(&AnalysisOptions {
        root: Some(root.path().to_path_buf()),
        ..AnalysisOptions::default()
    })
    .unwrap();
    let options = SimilarCodeOptions {
        files: vec![PathBuf::from("src/file-scoped.ts")],
        ..SimilarCodeOptions::default()
    };
    let changed = FxHashSet::from_iter([PathBuf::from("src/changed.ts")]);

    assert!(similar_code_scope_active(
        &options,
        resolved.diff_index(),
        Some(&changed),
        None,
    ));
    assert!(!similar_code_path_in_scope(
        "src/file-scoped.ts",
        &options,
        &resolved,
        resolved.diff_index(),
        Some(&changed),
        None,
    ));
    assert!(!similar_code_path_in_scope(
        "src/changed.ts",
        &options,
        &resolved,
        resolved.diff_index(),
        Some(&changed),
        None,
    ));

    let changed = FxHashSet::from_iter([PathBuf::from("src/file-scoped.ts")]);
    assert!(similar_code_path_in_scope(
        "src/file-scoped.ts",
        &options,
        &resolved,
        resolved.diff_index(),
        Some(&changed),
        None,
    ));
}

#[test]
fn similar_code_module_references_are_sorted_deduplicated_and_bounded() {
    let paths = vec![
        PathBuf::from("src/z.ts"),
        PathBuf::from("src/a.ts"),
        PathBuf::from("src/a.ts"),
    ];

    let (references, truncated) = bounded_module_references(&paths, 1);

    assert!(truncated);
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].path, "src/a.ts");
    assert_eq!(references[0].name, MODULE_REFERENCE_NAME);
    assert_eq!(references[0].line, 1);
}

#[test]
fn similar_code_related_tests_are_transitive_path_filtered_and_bounded() {
    let paths = vec![
        "src/helper.ts".to_owned(),
        "tests/z.spec.ts".to_owned(),
        "src/a.test.ts".to_owned(),
        "src/a.test.ts".to_owned(),
    ];

    let (tests, truncated) = bounded_related_tests(Path::new("/project"), &paths, 1);

    assert!(truncated);
    assert_eq!(tests, vec!["src/a.test.ts"]);
}

#[test]
fn similar_code_related_tests_leave_out_test_support_files() {
    let paths = vec![
        "src/__mocks__/api.ts".to_owned(),
        "src/__fixtures__/user.ts".to_owned(),
        "src/__snapshots__/api.ts.snap".to_owned(),
        "src/user.fixture.ts".to_owned(),
        "src/api.test.ts".to_owned(),
    ];

    let (tests, truncated) = bounded_related_tests(Path::new("/project"), &paths, 10);

    assert!(!truncated);
    assert_eq!(tests, vec!["src/api.test.ts"]);
}

#[test]
fn similar_code_module_relationship_uses_direct_edges_then_shared_importers() {
    let left_location = location("src/left.ts", 1, 3);
    let right_location = location("src/right.ts", 1, 3);
    let left = file_trace(&["src/right.ts"], &["src/shared.ts"]);
    let right = file_trace(&[], &["src/shared.ts"]);

    assert_eq!(
        module_relationship(&left, &right, &left_location, &right_location),
        "left-directly-imports-right"
    );

    let left = file_trace(&[], &["src/shared.ts"]);
    assert_eq!(
        module_relationship(&left, &right, &left_location, &right_location),
        "shared-direct-importer"
    );
}

#[test]
fn similar_code_primary_owner_uses_the_codeowners_winning_rule() {
    let codeowners = CodeOwners::parse("/src/* @team/base\n/src/special.ts @team/special")
        .expect("CODEOWNERS parses");

    assert_eq!(
        primary_owner(&codeowners, "src/special.ts"),
        vec!["@team/special"]
    );
    assert!(primary_owner(&codeowners, "test/a.ts").is_empty());
}

#[test]
fn similar_code_churn_lookup_normalizes_path_separators_and_defaults_to_zero() {
    let mut files = FxHashMap::default();
    files.insert(
        PathBuf::from("C:/repo/src/a.ts"),
        fallow_engine::churn::FileChurn {
            path: PathBuf::from("C:/repo/src/a.ts"),
            commits: 7,
            weighted_commits: 0.0,
            lines_added: 0,
            lines_deleted: 0,
            trend: fallow_engine::churn::ChurnTrend::Stable,
            authors: FxHashMap::default(),
        },
    );
    let churn = fallow_engine::churn::ChurnResult {
        files,
        shallow_clone: false,
        author_pool: Vec::new(),
        clock: fallow_engine::clock::AnalysisClock::pinned(1_788_782_400),
        git_log_bytes: 0,
        commits: Vec::new(),
    };

    assert_eq!(churn_commits_for(&churn, Path::new(r"C:\repo\src\a.ts")), 7);
    assert_eq!(churn_commits_for(&churn, Path::new("src/missing.ts")), 0);
}

#[test]
fn similar_code_clone_coverage_counts_unique_exact_lines_only() {
    let root = Path::new("/repo");
    let exact = fallow_engine::duplication::CloneGroup {
        instances: vec![
            clone_instance("/repo/src/a.ts", 2, 4),
            clone_instance("/repo/src/a.ts", 4, 6),
        ],
        token_count: 10,
        line_count: 3,
        ..Default::default()
    };
    let near = fallow_engine::duplication::CloneGroup {
        instances: vec![clone_instance("/repo/src/a.ts", 7, 9)],
        similarity: Some(0.9),
        handle: None,
        ..exact
    };
    let report = fallow_engine::duplication::DuplicationReport {
        clone_groups: vec![exact, near],
        ..fallow_engine::duplication::DuplicationReport::default()
    };

    assert_eq!(
        deterministic_clone_coverage(&report, root, &location("src/a.ts", 1, 10)),
        0.5
    );
}

#[test]
fn similar_code_project_artifacts_enrich_both_sides_deterministically() {
    let project = tempfile::tempdir().expect("temporary project");
    let root = project.path();
    std::fs::create_dir_all(root.join("src")).expect("source directory");
    std::fs::create_dir_all(root.join("tests")).expect("test directory");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"inspect-enrichment","main":"src/index.ts"}"#,
    )
    .expect("package manifest");
    let repeated = "export function candidate(values: number[]) {\n  const positive = values.filter((value) => value > 0);\n  const doubled = positive.map((value) => value * 2);\n  const total = doubled.reduce((sum, value) => sum + value, 0);\n  return { total, count: doubled.length };\n}\n";
    std::fs::write(root.join("src/left.ts"), repeated).expect("left source");
    std::fs::write(root.join("src/right.ts"), repeated).expect("right source");
    std::fs::write(
            root.join("src/index.ts"),
            "import { candidate as left } from './left';\nimport { candidate as right } from './right';\nconsole.log(left([1]), right([2]));\n",
        )
        .expect("entry source");
    std::fs::write(
            root.join("tests/left.test.ts"),
            "import { candidate } from '../src/left';\ntest('candidate', () => expect(candidate([1])).toBeTruthy());\n",
        )
        .expect("test source");

    let session = AnalysisSession::load_with_config(root, None, |config| {
        config.duplication.min_tokens = 5;
        config.duplication.min_lines = 2;
    })
    .expect("analysis session");
    let left_location = location("src/left.ts", 1, 6);
    let right_location = location("src/right.ts", 1, 6);
    let mut left = side_evidence();
    let mut right = side_evidence();
    let mut result = InspectEnrichment {
        availability: unavailable_inspect_enrichment(),
        graph_relationship: None,
        diagnostics: Vec::new(),
    };

    enrich_graph_and_clones(
        &session,
        &left_location,
        &right_location,
        &mut left,
        &mut right,
        &mut result,
    );

    assert_eq!(
        result.graph_relationship.as_deref(),
        Some("shared-direct-importer")
    );
    assert_eq!(
        result.availability.entry_point_reachability,
        SimilarCodeEnrichmentState::Available
    );
    assert_eq!(left.entry_point_reachable, Some(true));
    assert!(
        left.callers
            .iter()
            .any(|reference| reference.path == "src/index.ts")
    );
    assert_eq!(left.tests, vec!["tests/left.test.ts"]);
    assert!(
        left.deterministic_clone_coverage
            .is_some_and(|value| value > 0.0)
    );
    assert!(
        right
            .deterministic_clone_coverage
            .is_some_and(|value| value > 0.0)
    );
}

fn clone_instance(
    file: &str,
    start_line: usize,
    end_line: usize,
) -> fallow_engine::duplication::CloneInstance {
    fallow_engine::duplication::CloneInstance {
        file: PathBuf::from(file),
        start_line,
        end_line,
        ..Default::default()
    }
}

fn shared_review_key_candidates() -> (Vec<u8>, Vec<SimilarCodeCandidate>) {
    let (_temp, project, status) = similar_code_fixture();
    std::fs::copy(project.join("src/a.ts"), project.join("src/d.ts")).unwrap();
    let mut embedder = FixtureEmbedder {
        provider_cache_dir: PathBuf::from(&status.cache_dir),
        run_timeout: Duration::from_secs(5),
        factory: FakeEmbeddingFactory {
            state: Arc::new(Mutex::new(FakeProviderState::default())),
            dimensions: status.dimensions,
        },
    };
    let output = run_with_fixture(&fixture_options(&project), &status, &mut embedder).unwrap();
    let mut document = serde_json::to_value(&output).unwrap();
    document["kind"] = Value::from("similar-code");
    (serde_json::to_vec(&document).unwrap(), output.candidates)
}

fn abstaining_verdict(candidate_id: &str, review_key: &str) -> Value {
    serde_json::json!({
        "candidate_id": candidate_id,
        "review_key": review_key,
        "candidate_worthy": null,
        "behaviorally_equivalent": null,
        "refactor_safe": null,
        "outcome": "needs-human-review",
        "rationale": "Evidence is incomplete."
    })
}

fn verdict_document(verdicts: &[Value]) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "schema_version": "1",
        "verdicts": verdicts,
    }))
    .unwrap()
}

/// Returns the shared review key and the candidates that carry it.
fn shared_key_group(candidates: &[SimilarCodeCandidate]) -> (String, Vec<&SimilarCodeCandidate>) {
    let mut groups: BTreeMap<&str, Vec<&SimilarCodeCandidate>> = BTreeMap::new();
    for candidate in candidates {
        groups
            .entry(candidate.review_key.as_str())
            .or_default()
            .push(candidate);
    }
    let (key, group) = groups
        .into_iter()
        .find(|(_, group)| group.len() > 1)
        .expect("a copied function gives two candidates with one review_key");
    (key.to_owned(), group)
}

#[test]
fn review_accepts_candidate_id_verdicts_that_share_a_review_key() {
    let (candidate_json, candidates) = shared_review_key_candidates();
    shared_key_group(&candidates);
    let verdicts = verdict_document(
        &candidates
            .iter()
            .map(|candidate| abstaining_verdict(&candidate.candidate_id, &candidate.review_key))
            .collect::<Vec<_>>(),
    );

    let reviewed = review_similar_code(&candidate_json, &verdicts, true).unwrap();

    assert_eq!(reviewed.candidates.len(), candidates.len());
    assert!(reviewed.candidates.iter().all(|reviewed| {
        reviewed.verdict.is_some() && reviewed.verdict_match == SimilarCodeVerdictMatch::CandidateId
    }));
}

#[test]
fn review_does_not_apply_a_review_key_verdict_that_matches_several_candidates() {
    let (candidate_json, candidates) = shared_review_key_candidates();
    let (key, group) = shared_key_group(&candidates);
    let verdicts = verdict_document(&[abstaining_verdict("sc_stale", &key)]);

    let reviewed = review_similar_code(&candidate_json, &verdicts, false).unwrap();
    assert!(
        reviewed
            .diagnostics
            .iter()
            .any(|diagnostic| { diagnostic.code == "FALLOW_SIMILAR_CODE_REVIEW_KEY_AMBIGUOUS" })
    );
    for candidate in &group {
        let joined = reviewed
            .candidates
            .iter()
            .find(|reviewed| reviewed.candidate.candidate_id == candidate.candidate_id)
            .unwrap();
        assert!(joined.verdict.is_none());
        assert_eq!(
            joined.verdict_match,
            SimilarCodeVerdictMatch::AmbiguousReviewKey
        );
    }

    let error = review_similar_code(&candidate_json, &verdicts, true).unwrap_err();
    assert_eq!(error.message, "a verdict is required for every candidate");
}

#[test]
fn review_keeps_candidate_id_matches_next_to_an_ambiguous_review_key_verdict() {
    let (candidate_json, candidates) = shared_review_key_candidates();
    let (key, group) = shared_key_group(&candidates);
    let first = group[0];
    for verdicts in [
        vec![
            abstaining_verdict(&first.candidate_id, &key),
            abstaining_verdict("sc_stale", &key),
        ],
        vec![
            abstaining_verdict("sc_stale", &key),
            abstaining_verdict(&first.candidate_id, &key),
        ],
    ] {
        let reviewed =
            review_similar_code(&candidate_json, &verdict_document(&verdicts), false).unwrap();
        let joined = reviewed
            .candidates
            .iter()
            .find(|reviewed| reviewed.candidate.candidate_id == first.candidate_id)
            .unwrap();
        assert!(joined.verdict.is_some());
        assert_eq!(joined.verdict_match, SimilarCodeVerdictMatch::CandidateId);
    }
}

#[test]
fn review_rejects_repeated_identities_that_do_not_identify_one_candidate() {
    let (candidate_json, candidates) = shared_review_key_candidates();
    let (key, _) = shared_key_group(&candidates);
    let unique = candidates
        .iter()
        .find(|candidate| {
            candidates
                .iter()
                .filter(|other| other.review_key == candidate.review_key)
                .count()
                == 1
        })
        .expect("the fixture has a candidate with a unique review_key");
    let cases = [
        (
            vec![
                abstaining_verdict(&unique.candidate_id, &unique.review_key),
                abstaining_verdict(&unique.candidate_id, &unique.review_key),
            ],
            "verdict document contains duplicate candidate or review identities",
        ),
        (
            vec![
                abstaining_verdict("sc_stale_one", &key),
                abstaining_verdict("sc_stale_two", &key),
            ],
            "verdict document contains duplicate candidate or review identities",
        ),
        (
            vec![
                abstaining_verdict(&unique.candidate_id, &unique.review_key),
                abstaining_verdict("sc_stale", &unique.review_key),
            ],
            "multiple verdicts resolve to the same candidate",
        ),
        (
            vec![
                abstaining_verdict("sc_stale", &unique.review_key),
                abstaining_verdict(&unique.candidate_id, &unique.review_key),
            ],
            "multiple verdicts resolve to the same candidate",
        ),
        (
            vec![abstaining_verdict(&unique.candidate_id, &key)],
            "verdict review_key does not match its candidate_id",
        ),
    ];
    for (verdicts, message) in cases {
        let error =
            review_similar_code(&candidate_json, &verdict_document(&verdicts), false).unwrap_err();
        assert_eq!(error.message, message);
    }
}

#[test]
fn preloaded_diff_scopes_discovery_identically_to_diff_file() {
    let (_temp, project, status) = similar_code_fixture();
    let patch_text = "diff --git a/src/a.ts b/src/a.ts\n\
                      --- a/src/a.ts\n\
                      +++ b/src/a.ts\n\
                      @@ -1,3 +1,3 @@\n\
                      \x20export function a(input: number) {\n\
                      -  const adjusted = input + 1;\n\
                      +  const adjusted = input + 10;\n\
                      \x20  return adjusted * 2;\n";
    let patch_path = project.join("pr.diff");
    std::fs::write(&patch_path, patch_text).unwrap();

    let state = Arc::new(Mutex::new(FakeProviderState::default()));
    let mut embedder = FixtureEmbedder {
        provider_cache_dir: PathBuf::from(&status.cache_dir),
        run_timeout: Duration::from_secs(5),
        factory: FakeEmbeddingFactory {
            state: Arc::clone(&state),
            dimensions: status.dimensions,
        },
    };

    let mut file_options = fixture_options(&project);
    file_options.analysis.diff_file = Some(patch_path);
    let from_file = run_with_fixture(&file_options, &status, &mut embedder).unwrap();

    let placed = fallow_engine::diff_source::place_diff(
        fallow_output::DiffIndex::from_unified_diff(patch_text),
        &project,
        std::slice::from_ref(&project),
        "--diff-stdin",
    )
    .unwrap();
    let stdin_options = fixture_options(&project);
    let from_preloaded =
        run_with_fixture_and_diff(&stdin_options, Some(&placed), &status, &mut embedder).unwrap();

    assert!(!from_preloaded.candidates.is_empty());
    assert!(from_preloaded.generation.scope.active);
    assert_eq!(
        from_preloaded.generation.scope.paths,
        vec!["src/a.ts".to_owned()]
    );
    assert!(from_preloaded.candidates.iter().all(|candidate| {
        candidate.left.path == "src/a.ts" || candidate.right.path == "src/a.ts"
    }));
    let ids = |output: &SimilarCodeOutput| {
        output
            .candidates
            .iter()
            .map(|candidate| candidate.candidate_id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&from_preloaded), ids(&from_file));
}

#[test]
fn empty_preloaded_diff_produces_active_empty_scope_matching_empty_diff_file() {
    let (_temp, project, status) = similar_code_fixture();
    let patch_path = project.join("empty.diff");
    std::fs::write(&patch_path, "").unwrap();

    let state = Arc::new(Mutex::new(FakeProviderState::default()));
    let mut embedder = FixtureEmbedder {
        provider_cache_dir: PathBuf::from(&status.cache_dir),
        run_timeout: Duration::from_secs(5),
        factory: FakeEmbeddingFactory {
            state: Arc::clone(&state),
            dimensions: status.dimensions,
        },
    };

    let mut file_options = fixture_options(&project);
    file_options.analysis.diff_file = Some(patch_path);
    let from_file = run_with_fixture(&file_options, &status, &mut embedder).unwrap();

    let empty_index = fallow_output::DiffIndex::from_unified_diff("");
    let stdin_options = fixture_options(&project);
    let from_preloaded =
        run_with_fixture_and_diff(&stdin_options, Some(&empty_index), &status, &mut embedder)
            .unwrap();

    assert!(from_file.generation.scope.active);
    assert!(from_file.generation.scope.paths.is_empty());
    assert!(from_file.candidates.is_empty());

    assert!(from_preloaded.generation.scope.active);
    assert!(from_preloaded.generation.scope.paths.is_empty());
    assert!(from_preloaded.candidates.is_empty());
}

#[test]
fn preloaded_diff_intersects_with_changed_since() {
    let (_temp, project, status) = similar_code_fixture();
    let git = |args: &[&str]| {
        let mut command = std::process::Command::new("git");
        for var in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_COMMON_DIR",
        ] {
            command.env_remove(var);
        }
        let output = command
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .current_dir(&project)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("git command");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-q", "--no-verify", "-m", "initial"]);

    // Modify src/a.ts and src/b.ts in the working tree so --changed-since HEAD covers both.
    std::fs::write(
        project.join("src/a.ts"),
        "export function a(input: number) {\n  const adjusted = input + 11;\n  return adjusted * 2;\n}\n",
    )
    .unwrap();
    std::fs::write(
        project.join("src/b.ts"),
        "export function b(input: number) {\n  const adjusted = input + 22;\n  return adjusted * 2;\n}\n",
    )
    .unwrap();

    let state = Arc::new(Mutex::new(FakeProviderState::default()));
    let mut embedder = FixtureEmbedder {
        provider_cache_dir: PathBuf::from(&status.cache_dir),
        run_timeout: Duration::from_secs(5),
        factory: FakeEmbeddingFactory {
            state: Arc::clone(&state),
            dimensions: status.dimensions,
        },
    };

    let mut options = fixture_options(&project);
    options.analysis.changed_since = Some("HEAD".to_owned());

    // Diff touching only src/a.ts intersects with {src/a.ts, src/b.ts} -> {src/a.ts}.
    let diff_a = fallow_engine::diff_source::place_diff(
        fallow_output::DiffIndex::from_unified_diff(
            "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,3 +1,3 @@\n+export const x = 1;\n",
        ),
        &project,
        std::slice::from_ref(&project),
        "--diff-stdin",
    )
    .unwrap();
    let intersected =
        run_with_fixture_and_diff(&options, Some(&diff_a), &status, &mut embedder).unwrap();
    assert!(intersected.generation.scope.active);
    assert_eq!(
        intersected.generation.scope.paths,
        vec!["src/a.ts".to_owned()]
    );
    assert!(!intersected.candidates.is_empty());
    assert!(intersected.candidates.iter().all(|candidate| {
        candidate.left.path == "src/a.ts" || candidate.right.path == "src/a.ts"
    }));

    // Diff touching only src/c.ts (unchanged since HEAD) -> empty intersection.
    let diff_c = fallow_engine::diff_source::place_diff(
        fallow_output::DiffIndex::from_unified_diff(
            "diff --git a/src/c.ts b/src/c.ts\n--- a/src/c.ts\n+++ b/src/c.ts\n@@ -1,3 +1,3 @@\n+export const y = 1;\n",
        ),
        &project,
        std::slice::from_ref(&project),
        "--diff-stdin",
    )
    .unwrap();
    let disjoint =
        run_with_fixture_and_diff(&options, Some(&diff_c), &status, &mut embedder).unwrap();
    assert!(disjoint.generation.scope.active);
    assert!(disjoint.generation.scope.paths.is_empty());
    assert!(disjoint.candidates.is_empty());
}
