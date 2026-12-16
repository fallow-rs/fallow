use std::time::Duration;

use super::*;
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Action {
    Edit(Vec<u8>),
    Poll {
        present: bool,
        sources_changed: bool,
        refresh: Refresh,
    },
}

fn action() -> impl Strategy<Value = (u64, Action)> {
    let edit = proptest::collection::vec(0..4u8, 0..5).prop_map(Action::Edit);
    let refresh = prop_oneof![
        Just(Refresh::Installed),
        Just(Refresh::PreviousConfig),
        Just(Refresh::Failed)
    ];
    let poll =
        (any::<bool>(), any::<bool>(), refresh).prop_map(|(present, sources_changed, refresh)| {
            Action::Poll {
                present,
                sources_changed,
                refresh,
            }
        });
    (
        prop_oneof![Just(0), Just(499), Just(500), 0..1000u64],
        prop_oneof![2 => edit, 3 => poll],
    )
}

fn path(id: u8) -> PathBuf {
    PathBuf::from(["a.ts", "b.ts", "package.json", ".gitignore"][usize::from(id)])
}

// Keep the entire sequence of edits since the last scan, including duplicates.
// Only the last nonempty edit sets the deadline.
#[derive(Default)]
struct Model {
    edits: Vec<(u64, u8)>,
    missing: bool,
    retry: bool,
}

impl Model {
    fn batch(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for &(_, id) in &self.edits {
            let path = path(id);
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        paths
    }

    fn poll(
        &mut self,
        time: u64,
        present: bool,
        sources_changed: bool,
        refresh: Refresh,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        if !present {
            if !self.missing {
                effects.push(Effect::Detach);
            }
            self.missing = true;
            return effects;
        }
        if !self.missing {
            if self.edits.last().is_none_or(|(at, _)| time - at < 500) {
                return effects;
            }
            effects.push(Effect::Changed(self.batch()));
        }
        let config_edit = self.edits.iter().any(|&(_, id)| id >= 2);
        let mut session = Session::Reuse;
        if self.missing || self.retry || config_edit || sources_changed {
            effects.push(Effect::Refresh);
            self.retry = refresh != Refresh::Installed;
            if self.missing && refresh == Refresh::Failed {
                return effects;
            }
            if self.missing || refresh == Refresh::Installed {
                session = Session::Fresh;
            }
        }
        self.missing = false;
        self.edits.clear();
        effects.push(Effect::Analyze(session));
        effects
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]
    #[test]
    fn watch_matches_event_history(actions in proptest::collection::vec(action(), 1..64)) {
        let start = Instant::now();
        let mut core = WatchCore::default();
        let mut model = Model::default();
        let mut time = 0;
        for (elapsed, action) in actions {
            time += elapsed;
            let now = start + Duration::from_millis(time);
            match action {
                Action::Edit(ids) => {
                    let paths = ids.iter().copied().map(path).collect();
                    prop_assert!(core.step(now, Input::Paths(paths)).is_empty());
                    if !model.missing {
                        model.edits.extend(ids.into_iter().map(|id| (time, id)));
                    }
                }
                Action::Poll { present, sources_changed, refresh } => {
                    let input = if present { Input::Present { sources_changed } } else { Input::Absent };
                    let mut actual = core.step(now, input);
                    if actual.contains(&Effect::Refresh) {
                        actual.extend(core.step(now, Input::Refreshed(refresh)));
                    }
                    prop_assert_eq!(actual, model.poll(time, present, sources_changed, refresh));
                }
            }
            prop_assert_eq!(&core.paths, &model.batch());
        }
    }
}
