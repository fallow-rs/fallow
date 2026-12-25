use super::*;
use crate::mutation::result_cache::KeyFiles;
use std::fs::OpenOptions;

fn header() -> JournalHeader {
    JournalHeader {
        journal_format: JOURNAL_FORMAT,
        id_epoch: fallow_engine::mutation::IdEpoch::CURRENT.0,
        fallow_version: "2.0.0".to_owned(),
        runner: "vitest".to_owned(),
        runtime: "node 24.1.0".to_owned(),
        run_dir: "0123456789abcdef0123".to_owned(),
        runner_config: None,
        runner_projects: Vec::new(),
        scope: "all".to_owned(),
        operators: None,
        allow_side_effects: false,
        kill_matrix: false,
        kill_matrix_targets: Vec::new(),
        kill_matrix_full: false,
        retry_scope: RetryScope::File,
        run_id: String::new(),
    }
}

/// The header line that the run `run_id` writes for [`header`].
fn header_line(run_id: &str) -> String {
    serde_json::to_string(&JournalHeader {
        run_id: run_id.to_owned(),
        ..header()
    })
    .unwrap()
}

fn keys(dir: &Path) -> Arc<ResultCache> {
    Arc::new(ResultCache::keys_only(
        dir,
        dir,
        "vitest",
        KeyFiles::default(),
    ))
}

fn open(dir: &Path, header: &JournalHeader, resume: bool) -> Result<Opened, JournalMismatch> {
    Journal::open(dir, header, keys(dir), resume)
}

fn killed(test: &str) -> CachedResult {
    CachedResult {
        verdict: SettledVerdict::from_store(
            MutantStatus::Killed,
            Killers {
                killed_by: Some(test.to_owned()),
                ..Killers::default()
            },
        ),
        duration_ms: Some(5),
        retried: false,
        timeout_cause: None,
    }
}

fn lines(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(Journal::path(dir))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_run_without_resume_starts_a_new_journal_and_appends_each_result() {
    let dir = tempfile::tempdir().unwrap();
    let opened = open(dir.path(), &header(), false).unwrap();
    opened.journal.append("m1", "k1", &killed("t1"));
    assert!(opened.note.is_none());
    assert_eq!(lines(dir.path()).len(), 2);

    let next = open(dir.path(), &header(), false).unwrap();
    assert_eq!(
        lines(dir.path()),
        vec![header_line(next.journal.run_id())],
        "a run without --resume replaces the journal"
    );
    assert_eq!(next.journal.resumed("m1", "k1"), None);
}

#[test]
fn a_resume_reads_the_final_results_and_ignores_a_cut_last_line() {
    let dir = tempfile::tempdir().unwrap();
    let first = open(dir.path(), &header(), false).unwrap();
    first.journal.append("m1", "k1", &killed("t1"));
    first.journal.append(
        "m2",
        "k2",
        &CachedResult {
            verdict: SettledVerdict::from_store(
                MutantStatus::Survived,
                Killers {
                    killed_by: None,
                    ..Killers::default()
                },
            ),
            duration_ms: Some(9),
            retried: true,
            timeout_cause: None,
        },
    );
    first.journal.append(
        "m3",
        "k3",
        &CachedResult {
            verdict: SettledVerdict::from_store(
                MutantStatus::Timeout,
                Killers {
                    killed_by: None,
                    ..Killers::default()
                },
            ),
            duration_ms: None,
            retried: false,
            timeout_cause: None,
        },
    );
    drop(first);
    let mut file = OpenOptions::new()
        .append(true)
        .open(Journal::path(dir.path()))
        .unwrap();
    file.write_all(br#"{"id":"m4","key":"k4","sta"#).unwrap();
    drop(file);

    let resumed = open(dir.path(), &header(), true).unwrap();
    assert!(resumed.note.is_none());
    let journal = resumed.journal;
    assert_eq!(journal.resumed("m1", "k1"), Some(killed("t1")));
    assert_eq!(
        journal.resumed("m2", "k2").map(|result| result.status()),
        Some(MutantStatus::Survived)
    );
    assert_eq!(journal.resumed("m3", "k3"), None, "a timeout is not final");
    assert_eq!(journal.resumed("m4", "k4"), None, "a cut line is ignored");

    journal.append("m5", "k5", &killed("t5"));
    let after = lines(dir.path());
    assert_eq!(after.len(), 4, "{after:#?}");
    for line in &after[1..] {
        assert!(serde_json::from_str::<Line>(line).is_ok(), "{line}");
    }
}

#[test]
fn a_changed_key_is_rejected_and_counted_once() {
    let dir = tempfile::tempdir().unwrap();
    let first = open(dir.path(), &header(), false).unwrap();
    first.journal.append("m1", "k1", &killed("t1"));
    drop(first);

    let journal = open(dir.path(), &header(), true).unwrap().journal;
    assert_eq!(journal.resumed("m1", "another-key"), None);
    assert_eq!(journal.resumed("m1", "another-key"), None);
    assert_eq!(journal.rejected(), 1);
    assert_eq!(journal.resumed("m1", "k1"), Some(killed("t1")));
}

#[test]
fn a_resume_in_the_other_target_mode_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut target_first = header();
    target_first.kill_matrix_targets = vec!["test/a.test.ts".to_owned()];
    drop(open(dir.path(), &target_first, false).unwrap());

    let full = JournalHeader {
        kill_matrix_full: true,
        ..target_first
    };
    let Err(mismatch) = open(dir.path(), &full, true) else {
        panic!("a target-first journal never resumes a full run");
    };
    assert_eq!(
        mismatch.differences,
        vec!["kill matrix full (journal: false, this run: true)".to_owned()]
    );
}

#[test]
fn a_resume_with_another_fingerprint_names_each_input_that_differs() {
    let dir = tempfile::tempdir().unwrap();
    let first = open(dir.path(), &header(), false)
        .unwrap()
        .journal
        .run_id()
        .to_owned();

    let mut changed = header();
    changed.id_epoch = 99;
    changed.runtime = "node 22.18.0".to_owned();
    changed.run_dir = "fedcba9876543210fedc".to_owned();
    changed.runner_projects = vec!["unit".to_owned()];
    changed.operators = Some(vec!["arithmetic-operator".to_owned()]);
    let Err(mismatch) = open(dir.path(), &changed, true) else {
        panic!("a different fingerprint is refused");
    };
    assert_eq!(
        mismatch.differences,
        vec![
            "mutant ID epoch (journal: 2, this run: 99)".to_owned(),
            "runtime (journal: node 24.1.0, this run: node 22.18.0)".to_owned(),
            "planned source and instrumentation (journal: 0123456789ab, this run: fedcba987654)"
                .to_owned(),
            "runner projects (journal: none, this run: unit)".to_owned(),
            "operators (journal: default set, this run: arithmetic-operator)".to_owned(),
        ]
    );
    assert_eq!(
        lines(dir.path()),
        vec![header_line(&first)],
        "a refused resume keeps the journal"
    );
}

#[test]
fn a_resume_without_a_usable_journal_starts_from_the_beginning_with_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let opened = open(dir.path(), &header(), true).unwrap();
    assert_eq!(
        opened.note.as_deref(),
        Some("the run started from the beginning, because no journal exists")
    );
    assert_eq!(lines(dir.path()).len(), 1, "the run starts its own journal");

    std::fs::write(Journal::path(dir.path()), "{\"journal_for").unwrap();
    let opened = open(dir.path(), &header(), true).unwrap();
    assert_eq!(
        opened.note.as_deref(),
        Some("the run started from the beginning, because the journal has no valid header")
    );
}

#[test]
fn a_failed_write_is_reported_and_never_stops_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("file");
    std::fs::write(&blocked, "").unwrap();
    let opened = open(&blocked, &header(), false).unwrap();
    opened.journal.append("m1", "k1", &killed("t1"));
    assert!(
        opened
            .journal
            .write_error()
            .is_some_and(|error| error.contains("cannot write")),
        "{:?}",
        opened.journal.write_error()
    );
}

#[test]
fn a_last_line_cut_inside_a_multibyte_character_keeps_the_earlier_results() {
    let dir = tempfile::tempdir().unwrap();
    let first = open(dir.path(), &header(), false).unwrap();
    first.journal.append("m1", "k1", &killed("t1"));
    drop(first);
    let line = serde_json::to_string(&Line {
        id: "m2".to_owned(),
        key: "k2".to_owned(),
        status: MutantStatus::Killed,
        killing_tests: Vec::new(),
        kill_matrix_complete: false,
        killed_by: Some("test/\u{eb}.test.ts::adds".to_owned()),
        duration_ms: None,
    })
    .unwrap();
    let cut = line.find('\u{eb}').unwrap() + 1;
    let mut file = OpenOptions::new()
        .append(true)
        .open(Journal::path(dir.path()))
        .unwrap();
    file.write_all(&line.as_bytes()[..cut]).unwrap();
    drop(file);

    let resumed = open(dir.path(), &header(), true).unwrap();
    assert!(resumed.note.is_none(), "{:?}", resumed.note);
    assert_eq!(resumed.journal.resumed("m1", "k1"), Some(killed("t1")));
    assert_eq!(lines(dir.path()).len(), 2, "the cut line is dropped");
}

#[test]
fn a_journal_over_the_size_cap_is_not_read_and_not_erased() {
    let dir = tempfile::tempdir().unwrap();
    let first = open(dir.path(), &header(), false).unwrap();
    first.journal.append("m1", "k1", &killed("t1"));
    drop(first);
    let before = std::fs::read(Journal::path(dir.path())).unwrap();

    let opened = Journal::open_capped(dir.path(), &header(), keys(dir.path()), true, 16).unwrap();
    assert_eq!(
        opened.note.as_deref(),
        Some(
            "the run started from the beginning, because the journal is larger than 16 bytes; the run moved it to journal.jsonl.unread"
        )
    );
    assert_eq!(opened.journal.resumed("m1", "k1"), None);
    assert_eq!(
        std::fs::read(dir.path().join("journal.jsonl.unread")).unwrap(),
        before,
        "the unread journal is kept"
    );
    assert_eq!(lines(dir.path()).len(), 1, "the run starts its own journal");
}

#[test]
fn a_stale_temporary_file_is_removed_and_a_failed_start_leaves_none() {
    let dir = tempfile::tempdir().unwrap();
    let stale = dir.path().join("journal.jsonl.999999.tmp");
    std::fs::write(&stale, "{").unwrap();
    File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200))
        .unwrap();
    let fresh = dir.path().join("journal.jsonl.999998.tmp");
    std::fs::write(&fresh, "{").unwrap();
    drop(open(dir.path(), &header(), false).unwrap());
    assert!(!stale.exists(), "a temporary file of a dead run is removed");
    assert!(
        fresh.exists(),
        "a recent temporary file can belong to a live run"
    );

    let blocked = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(Journal::path(blocked.path()).join("child")).unwrap();
    let opened = open(blocked.path(), &header(), false).unwrap();
    assert!(opened.journal.write_error().is_some());
    let leftovers: Vec<String> = std::fs::read_dir(blocked.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension == "tmp")
        })
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn matrix_resume_preserves_all_killers_and_refuses_another_mode() {
    let dir = tempfile::tempdir().unwrap();
    let mut matrix_header = header();
    matrix_header.kill_matrix = true;
    let first = open(dir.path(), &matrix_header, false).unwrap();
    let mut result = killed("t1");
    result.verdict = SettledVerdict::from_store(
        MutantStatus::Killed,
        Killers {
            killed_by: Some("t1".to_owned()),
            killing_tests: vec!["t1".to_owned(), "t2".to_owned()],
            is_matrix_complete: true,
        },
    );
    first.journal.append("m1", "matrix:k1", &result);
    let resumed = open(dir.path(), &matrix_header, true).unwrap();
    assert_eq!(resumed.journal.resumed("m1", "matrix:k1"), Some(result));
    assert!(resumed.journal.resumed("m1", "k1").is_none());
    let mismatch = open(dir.path(), &header(), true).err().expect("mismatch");
    assert_eq!(
        mismatch.differences,
        ["kill matrix (journal: true, this run: false)"]
    );
}

/// A run removes only the journal that it wrote. A newer run that started
/// meanwhile owns the journal file, and its journal stays.
#[test]
fn a_run_removes_only_its_own_journal() {
    let dir = tempfile::tempdir().unwrap();
    let older = open(dir.path(), &header(), false).unwrap().journal;
    let older_id = older.run_id().to_owned();
    drop(older);
    let newer = open(dir.path(), &header(), false).unwrap().journal;
    let newer_id = newer.run_id().to_owned();
    drop(newer);
    assert_ne!(older_id, newer_id, "each run gets its own id");

    assert!(!Journal::remove_owned(dir.path(), &older_id).unwrap());
    assert!(
        Journal::path(dir.path()).is_file(),
        "the newer journal stays"
    );
    assert!(!Journal::remove_owned(dir.path(), "").unwrap());
    assert!(Journal::remove_owned(dir.path(), &newer_id).unwrap());
    assert!(!Journal::path(dir.path()).exists());
    assert!(!Journal::remove_owned(dir.path(), &newer_id).unwrap());
}

#[test]
fn a_resume_in_the_other_retry_scope_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    drop(open(dir.path(), &header(), false).unwrap());
    let narrow = JournalHeader {
        retry_scope: RetryScope::Covering,
        ..header()
    };
    let Err(mismatch) = open(dir.path(), &narrow, true) else {
        panic!("a journal of the wide retry never resumes a narrow run");
    };
    assert_eq!(
        mismatch.differences,
        vec!["retry scope (journal: file, this run: covering)".to_owned()]
    );
}

#[test]
fn the_default_retry_scope_keeps_the_header_line() {
    let line = header_line("r1");
    assert!(!line.contains("retry_scope"), "{line}");
    let narrow = serde_json::to_string(&JournalHeader {
        retry_scope: RetryScope::Covering,
        ..header()
    })
    .unwrap();
    assert!(narrow.contains(r#""retry_scope":"covering""#), "{narrow}");
}

/// In the target-first mode, a mutant that no target kills is final: the
/// scheduler journals it and the result cache stores it. A resume must not
/// run it again.
#[test]
fn a_resume_keeps_a_mutant_that_no_target_kills() {
    let dir = tempfile::tempdir().unwrap();
    let first = open(dir.path(), &header(), false).unwrap();
    let not_killed = CachedResult {
        verdict: SettledVerdict::from_store(
            MutantStatus::NotKilledByTarget,
            Killers {
                killed_by: None,
                ..Killers::default()
            },
        ),
        duration_ms: Some(7),
        retried: false,
        timeout_cause: None,
    };
    first.journal.append("m1", "targets-first:k1", &not_killed);
    drop(first);

    let resumed = open(dir.path(), &header(), true).unwrap();
    assert_eq!(
        resumed.journal.resumed("m1", "targets-first:k1"),
        Some(not_killed)
    );
}

thread_local! {
    static AFTER_RENAME: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
}

/// Runs the hook that a test set, at the point where `write_start` has
/// renamed its temporary file to the journal path.
pub(super) fn after_rename(path: &Path) {
    if let Some(hook) = AFTER_RENAME.with(std::cell::Cell::take) {
        hook(path);
    }
}

/// Renames the journal of another run over `path`, as a second run does.
fn rename_other_run_over(path: &Path) {
    let other = path.with_extension("other");
    std::fs::write(&other, format!("{}\n", header_line("other-run"))).unwrap();
    std::fs::rename(&other, path).unwrap();
}

#[test]
fn a_run_appends_to_its_own_journal_when_another_run_replaces_the_path() {
    let dir = tempfile::tempdir().unwrap();
    AFTER_RENAME.with(|hook| hook.set(Some(rename_other_run_over)));
    let opened = open(dir.path(), &header(), false).unwrap();
    opened.journal.append("m1", "k1", &killed("t1"));
    assert_eq!(
        lines(dir.path()),
        vec![header_line("other-run")],
        "a run must not append to the journal of another run"
    );
    assert!(opened.journal.write_error().is_none());
}

#[test]
fn a_v3_journal_cannot_resume_or_lose_its_results() {
    let dir = tempfile::tempdir().unwrap();
    let old = JournalHeader {
        journal_format: 2,
        ..header()
    };
    let journal = open(dir.path(), &old, false).unwrap().journal;
    journal.append("m1", "k1", &killed("add"));
    drop(journal);
    let original = lines(dir.path());
    let Err(mismatch) = open(dir.path(), &header(), true) else {
        panic!("resumed a 3.x journal")
    };
    assert!(
        mismatch
            .differences
            .iter()
            .any(|message| message.starts_with("journal format"))
    );
    assert_eq!(lines(dir.path()), original);
}

#[test]
fn an_epoch_one_journal_cannot_resume_or_lose_its_results() {
    let dir = tempfile::tempdir().unwrap();
    let old = JournalHeader {
        journal_format: 3,
        id_epoch: 1,
        ..header()
    };
    let journal = open(dir.path(), &old, false).unwrap().journal;
    journal.append("97e6b4584975b297", "k1", &killed("add"));
    drop(journal);
    let original = lines(dir.path());
    let Err(mismatch) = open(dir.path(), &header(), true) else {
        panic!("resumed an epoch 1 journal")
    };
    assert!(
        mismatch
            .differences
            .iter()
            .any(|message| message == "mutant ID epoch (journal: 1, this run: 2)")
    );
    assert_eq!(lines(dir.path()), original);
}

#[test]
fn a_resumed_run_does_not_get_a_result_that_the_journal_took_back() {
    let dir = tempfile::tempdir().unwrap();
    let first = open(dir.path(), &header(), false).unwrap().journal;
    first.append("m1", "k1", &killed("t1"));
    first.append("m2", "k2", &killed("t1"));
    first.retract("m1", "k1");
    drop(first);
    let resumed = open(dir.path(), &header(), true).unwrap().journal;
    assert!(resumed.resumed("m1", "k1").is_none());
    assert!(resumed.resumed("m2", "k2").is_some());
}
