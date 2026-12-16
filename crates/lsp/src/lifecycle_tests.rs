//! One project with one file. Runs and file reads advance only at explicit
//! steps, so shrinking a trace preserves the ordering of concurrent events.

use std::cell::Cell;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use fallow_types::source_fingerprint::SourceFingerprint;
use ls_types::{Diagnostic, Uri};
use proptest::prelude::*;
use proptest::test_runner::RngSeed;
use rustc_hash::{FxHashMap, FxHashSet};
use tokio::time::Instant;

use super::{FallowLspServer, LspService, RootProblem};
use crate::document_state::{
    DocumentState, Documents, RunEvidence, RunStart, buffer_hash, file_path,
};
use crate::publish::{
    DiagnosticCache, PublishContext, PullReport, plan_clears, plan_new_diagnostics,
};
use crate::schedule::{DEBOUNCE, MAX_WAIT, RunOutcome, RunScheduler};
use crate::session_store::{
    ConfigSources, EditorSessionStore, SessionKey, SessionSize, TakenSession,
};

#[tokio::test(start_paused = true)]
async fn refused_root_preserves_an_event_during_the_check() {
    let (service, _socket) = LspService::build(FallowLspServer::new).finish();
    let server = service.inner();
    let mut root = server.refused_root.write().await;
    *root = Some(RootProblem {
        message: "refused".into(),
        show: false,
    });
    let mut run = std::pin::pin!(server.run_analysis());
    assert!(futures::poll!(&mut run).is_pending());
    server.note_workspace_event();
    drop(root);
    run.await;
    assert!(server.lock_scheduler().run_deadline().is_some());
    server.run_analysis().await;
    assert!(server.lock_scheduler().run_deadline().is_none());
}

#[derive(Debug, Clone, Copy)]
enum Read {
    Parsed,
    Settled,
    WriteBetweenReads,
}

#[derive(Debug, Clone, Copy)]
enum Event {
    Save,
    Config,
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Burst(u8),
    Reject {
        config_created: bool,
    },
    Buffer(Option<bool>),
    Run {
        during_run: Option<Event>,
        read: Read,
        finding: bool,
    },
    InvalidateIds,
}

fn step() -> impl Strategy<Value = Step> {
    let read = prop_oneof![
        Just(Read::Parsed),
        Just(Read::Settled),
        Just(Read::WriteBetweenReads)
    ];
    prop_oneof![
        2 => (1..=24u8).prop_map(Step::Burst),
        2 => any::<bool>().prop_map(|config_created| Step::Reject { config_created }),
        3 => prop::option::of(any::<bool>()).prop_map(Step::Buffer),
        5 => (prop::option::of(prop_oneof![Just(Event::Save), Just(Event::Config)]), read, any::<bool>()).prop_map(
            |(during_run, read, finding)| Step::Run { during_run, read, finding }),
        1 => Just(Step::InvalidateIds),
    ]
}

// A session records which config it loaded. Opening an engine session would
// walk the workspace and read the host file system.
#[derive(Debug, PartialEq, Eq)]
struct Session(u64);

impl SessionSize for Session {
    fn retained_bytes(&self) -> u64 {
        1
    }
}

#[derive(Default)]
struct Model {
    scheduler: RunScheduler,
    epoch: u64,
    first_pending: Option<Instant>,
    protected: bool,
    store: EditorSessionStore<Session>,
    config: u64,
    kept: Option<u64>,
    live: Documents,
    version: i32,
    disk: bool,
    cache: DiagnosticCache,
    previous: FxHashSet<Uri>,
    // A stale finding still reserves a later clear, even before its first push.
    tracked: bool,
    // The last valid push, including the version and proven text.
    pushed: Option<(Option<i32>, Option<bool>)>,
}

fn text(bit: bool) -> &'static str {
    if bit { "one" } else { "two" }
}

impl Model {
    fn event(&mut self, now: Instant, event: Event) {
        self.epoch += 1;
        if matches!(event, Event::Config) {
            self.config += 1;
            self.store.mark_stale();
        }
        let first = *self.first_pending.get_or_insert(now);
        self.scheduler.record_event(now);
        assert_eq!(
            self.scheduler.run_deadline(),
            Some((first + MAX_WAIT).min(now + DEBOUNCE))
        );
    }

    fn step(&mut self, key: &Uri, now: &mut Instant, step: Step) {
        match step {
            Step::Burst(count) => {
                for _ in 0..count {
                    *now += Duration::from_millis(100);
                    self.event(*now, Event::Save);
                }
            }
            Step::Reject { config_created } => {
                let checked = self.epoch;
                if config_created {
                    self.event(*now, Event::Config);
                } else {
                    self.first_pending = None;
                }
                assert_eq!(
                    self.scheduler.clear_pending_if_current(checked, self.epoch),
                    !config_created
                );
            }
            Step::Buffer(buffer) => {
                self.version += 1;
                if let Some(bit) = buffer {
                    self.live.insert(
                        key.clone(),
                        DocumentState::new(self.version, text(bit).into()),
                    );
                } else {
                    self.live.remove(key);
                }
            }
            Step::Run {
                during_run,
                read,
                finding,
            } => {
                if let Some(deadline) = self.scheduler.run_deadline() {
                    *now = (*now).max(deadline);
                }
                self.run(key, *now, during_run, read, finding);
            }
            Step::InvalidateIds => {
                let PullReport::Full {
                    result_id: Some(id),
                    items,
                } = self.cache.pull(key, None, None)
                else {
                    panic!("closed files always have a result ID");
                };
                self.cache.invalidate_result_ids();
                let PullReport::Full {
                    result_id: Some(new_id),
                    items: refreshed,
                } = self.cache.pull(key, None, Some(&id))
                else {
                    panic!("a generation change requires a full report");
                };
                assert_ne!(id, new_id);
                assert_eq!(items, refreshed);
            }
        }
        assert_eq!(
            self.scheduler.run_deadline().is_some(),
            self.first_pending.is_some()
        );
        self.check_pull(key);
    }

    fn run(
        &mut self,
        key: &Uri,
        now: Instant,
        during_run: Option<Event>,
        read: Read,
        finding: bool,
    ) {
        let token = self.scheduler.start_run();
        self.first_pending = None;
        let root = Path::new("workspace");
        let settings = SessionKey::default();
        self.store.retire(&[root.to_owned()]);
        let reusable = self.kept.take().filter(|&id| id == self.config);
        let taken = self.store.take(root, &settings);
        let session = match taken {
            Some(TakenSession::SameSettings(session, _)) => {
                assert_eq!(Some(session.0), reusable);
                session
            }
            None => {
                assert_eq!(reusable, None);
                Session(self.config)
            }
            Some(TakenSession::OtherSettings(_)) => panic!("settings never change"),
        };

        if let Some(event) = during_run {
            self.event(now, event);
        }
        let cancelled = during_run.is_some() && !self.protected;
        assert_eq!(token.load(Ordering::SeqCst), cancelled);
        self.protected = cancelled;
        self.kept = (session.0 == self.config).then_some(session.0);
        let rejected = self
            .store
            .put(root, settings, ConfigSources::default(), session);
        assert_eq!(rejected.is_some(), self.kept.is_none());
        if cancelled {
            self.scheduler.finish_run(RunOutcome::Cancelled);
        } else {
            self.publish(key, read, finding);
            self.scheduler.finish_run(RunOutcome::Published);
        }
    }

    fn publish(&mut self, key: &Uri, read: Read, finding: bool) {
        let version = self.live.get(key).map(|doc| doc.version);
        let before = self.disk;
        let hash = buffer_hash(text(before));
        let mut start = RunStart {
            started_ns: 10_000_000_000,
            ..RunStart::default()
        };
        if version.is_some() {
            start.open.insert(key.clone(), Some(hash));
        }
        let mut parsed = FxHashMap::default();
        if matches!(read, Read::Parsed) {
            parsed.insert(file_path(key).unwrap(), hash);
        }
        let mut evidence = RunEvidence::new(start, parsed);
        let write = matches!(read, Read::WriteBetweenReads);
        let disk = Cell::new(before);
        // The first observation returns the old value and triggers the write.
        let observe = || disk.replace(before ^ write);
        evidence.read_unparsed_with(
            std::iter::once(key),
            |_| Some(buffer_hash(text(observe()))),
            |_| {
                let time = if observe() == before {
                    1
                } else {
                    11_000_000_000
                };
                Some(SourceFingerprint::with_ctime(time, time, 3))
            },
        );
        self.disk = disk.get();
        let proven = (!write || version.is_some()).then_some(before);
        assert_eq!(
            evidence.content(key),
            proven.map(|bit| buffer_hash(text(bit)))
        );

        let context = PublishContext {
            disabled: &FxHashSet::default(),
            evidence: &evidence,
            live_documents: &self.live,
        };
        let mut findings = FxHashMap::default();
        if finding {
            findings.insert(key.clone(), vec![Diagnostic::default()]);
        }
        let mut plan = plan_new_diagnostics(&mut self.cache, findings, &context);
        let clears = plan_clears(
            &mut self.cache,
            &self.previous,
            &mut plan.new_uris,
            &context,
        );
        self.previous = plan.new_uris;
        let fresh = self
            .live
            .get(key)
            .is_none_or(|doc| doc.text == text(before));
        let next = finding.then_some((version, proven));
        assert_eq!(
            plan.publishes.len(),
            usize::from(fresh && finding && self.pushed != next)
        );
        assert_eq!(clears.len(), usize::from(fresh && !finding && self.tracked));
        self.tracked = finding || (!fresh && self.tracked);
        assert_eq!(self.previous.contains(key), self.tracked);
        if fresh {
            self.pushed = next;
        }
    }

    fn check_pull(&self, key: &Uri) {
        let buffer = self.live.get(key).map(|doc| doc.content_hash);
        let PullReport::Full { result_id, items } = self.cache.pull(key, buffer, None) else {
            panic!("a new client needs a full report");
        };
        let current = self.pushed.is_none_or(|(_, content)| {
            self.live
                .get(key)
                .is_none_or(|doc| content.is_some_and(|bit| doc.text == text(bit)))
        });
        assert_eq!(items.len(), usize::from(current && self.pushed.is_some()));
        assert_eq!(result_id.is_some(), current);
        if let Some(id) = result_id {
            assert_eq!(
                self.cache.pull(key, buffer, Some(&id)),
                PullReport::Unchanged { result_id: id }
            );
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: if cfg!(miri) { 4 } else { 128 },
        failure_persistence: None,
        rng_seed: RngSeed::Fixed(6822),
        ..ProptestConfig::default()
    })]
    #[test]
    fn workspace_lifecycle(steps in prop::collection::vec(step(), 1..48)) {
        let key = "file:///work/package.json".parse().unwrap();
        let mut model = Model { store: EditorSessionStore::new(true), ..Model::default() };
        let mut now = Instant::now();
        for action in steps {
            model.step(&key, &mut now, action);
        }
    }
}
