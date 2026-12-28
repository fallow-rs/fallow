//! Compare successive disk cache runs with fresh parses of the same files.

use std::collections::BTreeMap;
use std::fs;

use fallow_types::cache_rejection::CacheRejection;
use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::extract::{FlagPatterns, ModuleInfo};
use fallow_types::shared_state::ExtractionMode;
use fallow_types::source_fingerprint::SourceFingerprint;
use proptest::prelude::*;

use super::{CacheStore, DEFAULT_CACHE_MAX_SIZE, at};
use crate::{ParseNeeds, parse_all_files_with_mode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Parse,
    Rename,
    Corrupt,
    Evict,
    #[cfg(unix)]
    Retarget,
}

fn step() -> impl Strategy<Value = (Step, ParseNeeds)> {
    let actions = vec![
        Step::Parse,
        Step::Rename,
        Step::Corrupt,
        Step::Evict,
        #[cfg(unix)]
        Step::Retarget,
    ];
    let needs = any::<[bool; 7]>().prop_map(|bits| {
        fallow_types::flag_set!(ParseNeeds {
            COMPLEXITY: bits[0],
            CALL_FACTS: bits[1],
            FLAGS: bits[2],
            COMPONENT_CONTRACTS: bits[3],
            SECURITY: bits[4],
            TEST_SIGNALS: bits[5],
            CHECKED_CREATES: bits[6],
        })
    });
    (prop::sample::select(actions), needs)
}

// The fact types have no PartialEq. Compare their values without going
// through the cache's conversion or selection of optional blocks.
fn facts(module: &ModuleInfo) -> [Vec<u8>; 7] {
    [
        bitcode::encode(&module.complexity),
        bitcode::encode(&module.function_contracts),
        bitcode::encode(&module.flag_uses),
        bitcode::encode(&module.component_contracts),
        bitcode::encode(&module.security_facts),
        bitcode::encode(&module.test_signals),
        bitcode::encode(&module.checked_creates),
    ]
}

fn check_file(
    store: &mut CacheStore,
    file: &DiscoveredFile,
    needs: ParseNeeds,
    previous: Option<(u64, ParseNeeds)>,
) -> (u64, ParseNeeds) {
    let path = &file.path;
    let files = std::slice::from_ref(file);
    let parse = |cache| {
        parse_all_files_with_mode(
            files,
            cache,
            needs,
            None,
            &FlagPatterns::default(),
            ExtractionMode::Standard,
        )
    };
    let cold = parse(None);
    let warm = parse(Some(store));
    let [expected] = cold.modules.as_slice() else {
        panic!("cold parse failed for {}", path.display())
    };
    let [actual] = warm.modules.as_slice() else {
        panic!("warm parse failed for {}", path.display())
    };
    let saved = previous.filter(|(hash, _)| *hash == expected.content_hash);
    let hit = saved.is_some_and(|(_, available)| available.contains(needs));
    assert_eq!(
        (warm.cache_hits, warm.cache_misses),
        (usize::from(hit), usize::from(!hit)),
        "{} {needs:?}",
        path.display()
    );
    assert_eq!(actual.content_hash, expected.content_hash);
    assert!(
        actual
            .exports
            .iter()
            .map(|e| &e.name)
            .eq(expected.exports.iter().map(|e| &e.name))
    );
    assert_eq!(
        facts(actual),
        facts(expected),
        "{} {needs:?}",
        path.display()
    );
    let fingerprint =
        SourceFingerprint::from_metadata(&fs::metadata(path).unwrap()).for_content_read_at(0);
    store.record_module(path, actual, fingerprint, needs);
    (
        expected.content_hash,
        saved.map_or(needs, |(_, old)| old.with(needs)),
    )
}

fn run(steps: &[(Step, ParseNeeds)]) {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let dir = root.join("cache");
    let mut card = "Card.tsx";
    fs::create_dir(root.join("a")).unwrap();
    fs::write(root.join("a/b.ts"), "export const nested = 1;").unwrap();
    fs::write(
        root.join(card),
        "export function Card({flag}: {flag: string}) {
        if (process.env.FEATURE_CARD) return <p>{flag}</p>;
        return eval(flag);
    }",
    )
    .unwrap();
    #[cfg(unix)]
    let mut target = "a/b.ts";
    #[cfg(unix)]
    {
        fs::write(root.join(r"a\b.ts"), "export const literal = 2;").unwrap();
        std::os::unix::fs::symlink(target, root.join("link.ts")).unwrap();
    }
    let mut model = BTreeMap::new();
    let mut store = CacheStore::new(root);
    let seed = (Step::Parse, ParseNeeds::ALL);
    let probe = (Step::Parse, ParseNeeds::empty());
    for &(action, needs) in std::iter::once(&seed).chain(steps).chain([&probe]) {
        match action {
            Step::Rename => {
                let next = if card == "Card.tsx" {
                    "card.tsx"
                } else {
                    "Card.tsx"
                };
                fs::rename(root.join(card), root.join(next)).unwrap();
                model.remove(card);
                card = next;
            }
            Step::Corrupt => {
                fs::write(dir.join("cache.bin"), b"truncated").unwrap();
                assert_eq!(
                    CacheStore::load(at(&dir), root, 0, DEFAULT_CACHE_MAX_SIZE).unwrap_err(),
                    CacheRejection::Undecodable
                );
                store = CacheStore::new(root);
                model.clear();
            }
            #[cfg(unix)]
            Step::Retarget => {
                target = if target == "a/b.ts" {
                    r"a\b.ts"
                } else {
                    "a/b.ts"
                };
                fs::remove_file(root.join("link.ts")).unwrap();
                std::os::unix::fs::symlink(target, root.join("link.ts")).unwrap();
            }
            Step::Parse | Step::Evict => {}
        }
        let paths = [
            card,
            "a/b.ts",
            #[cfg(unix)]
            r"a\b.ts",
            #[cfg(unix)]
            "link.ts",
        ];
        let files = paths.map(|name| {
            let path = root.join(name);
            DiscoveredFile {
                size_bytes: fs::metadata(&path).unwrap().len(),
                path,
                id: FileId(0),
            }
        });
        for (name, file) in paths.into_iter().zip(&files) {
            let state = check_file(&mut store, file, needs, model.get(name).copied());
            model.insert(name, state);
        }
        store.retain_paths(&files);
        assert_eq!(store.len(), model.len(), "{action:?}");
        // All files share one seen stamp. A cap below one record keeps
        // just the last key in lexical order, even if it exceeds the cap.
        let cap = if action == Step::Evict {
            128
        } else {
            DEFAULT_CACHE_MAX_SIZE
        };
        store.save(at(&dir), 0, cap).unwrap();
        store = CacheStore::load(at(&dir), root, 0, DEFAULT_CACHE_MAX_SIZE).unwrap();
        if action == Step::Evict {
            while model.len() > 1 {
                model.pop_first();
            }
        }
        assert_eq!(store.len(), model.len());
        for (name, &(hash, available)) in &model {
            let entry = store.get(&root.join(name), hash).expect("persisted entry");
            assert_eq!(entry.extracted(), available, "{name}");
        }
    }
}

#[test]
fn distinct_paths_survive_a_case_only_rename_without_keeping_the_old_key() {
    run(&[(Step::Rename, ParseNeeds::empty())]);
}

#[test]
fn retain_paths_keeps_a_distinct_file_that_differs_only_in_case() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let old = root.join("Card.tsx");
    let current = root.join("card.tsx");
    fs::write(&old, "").unwrap();
    if current.exists() {
        return; // A case-insensitive volume cannot hold both files.
    }
    fs::write(&current, "").unwrap();
    let mut store = CacheStore::new(root);
    for path in [&old, &current] {
        store.insert(
            path,
            super::module_to_cached_from_parts(&ModuleInfo::empty(FileId(0)), 0, 0),
        );
    }
    store.retain_paths(&[DiscoveredFile {
        path: current,
        id: FileId(0),
        size_bytes: 0,
    }]);
    assert!(store.get_by_path_only(&old).is_some());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]
    #[test]
    fn persisted_cache_matches_fresh_parses(steps in prop::collection::vec(step(), 2..7)) {
        run(&steps);
    }
}
