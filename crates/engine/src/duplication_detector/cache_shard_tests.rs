//! Tests of the split of the token cache into shard files.

use fallow_config::ResolvedNormalization;

use super::tests::{clone_pair, open};
use super::*;
use crate::discover::{DiscoveredFile, FileId};
use crate::duplication::DuplicationConfig;

/// A path below `dir` whose entry is in `shard`.
fn path_in_shard(dir: &Path, stem: &str, shard: usize) -> PathBuf {
    (0..100_000)
        .map(|suffix| dir.join(format!("{stem}{suffix}.ts")))
        .find(|path| TokenCache::shard_of(path) == shard)
        .expect("a path for each shard")
}

/// Tokenize `files` with the cache below `cache_root`.
///
/// With the latest read time, each stored fingerprint is settled. So an
/// unchanged file does not change its entry on the next run.
fn tokenize(root: &Path, cache_root: &Path, files: &[DiscoveredFile], config: &DuplicationConfig) {
    let symlinks = super::super::SymlinkMemo::new(root);
    let normalization = NormalizationPlan::from(ResolvedNormalization::resolve(
        config.mode,
        &config.normalization,
    ));
    let type_stripping = TypeStripping::for_config(config);
    let ctx = super::super::DuplicationTokenizeContext {
        root,
        config,
        extra_ignores: None,
        default_skip_counts: &[],
        token_cache_mode: TokenCacheMode::new(normalization, type_stripping, config.ignore_imports),
        normalization,
        type_stripping,
        skip_imports: config.ignore_imports,
        shared_parse: None,
        symlinks: &symlinks,
    };
    let input = super::super::TokenizeCorpusInput {
        root,
        files,
        config,
        extra_ignores: None,
        default_skip_counts: &[],
        cache_root: Some(cache_root),
        shared_parse: None,
        focus_files: None,
        retain_full_corpus: false,
        symlinks: &symlinks,
    };
    let (tokenized, _) = super::super::focused_stream::tokenize_duplication_files(
        &input,
        &files.iter().collect::<Vec<_>>(),
        &ctx,
        Some((TokenCache::new(cache_root, cache_root), u64::MAX)),
    );
    let order: Vec<&Path> = tokenized.iter().map(|file| file.path.as_path()).collect();
    let expected: Vec<&Path> = files.iter().map(|file| file.path.as_path()).collect();
    assert_eq!(order, expected, "the result has the order of the files");
}

/// A run that writes the whole cache for one changed file needs a second
/// copy of all tokens in memory (issue #7069).
#[test]
fn a_run_writes_only_the_shards_that_changed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = tempfile::tempdir().expect("cache root");
    let (mut files, config) = clone_pair(dir.path(), ["a.ts".as_ref(), "b.ts".as_ref()]);
    let changed = files[0].path.clone();
    let changed_shard = TokenCache::shard_of(&changed);
    let mut add = |path: PathBuf| {
        std::fs::copy(&changed, &path).expect("copy source");
        files.push(DiscoveredFile {
            id: FileId(u32::try_from(files.len()).expect("small index")),
            path,
            size_bytes: files[0].size_bytes,
        });
    };
    let neighbor = path_in_shard(dir.path(), "neighbor", changed_shard);
    add(neighbor.clone());
    let other_shard = (changed_shard + 1) % SHARD_COUNT;
    let other = path_in_shard(dir.path(), "other", other_shard);
    add(other.clone());
    let removed = path_in_shard(dir.path(), "removed", (changed_shard + 2) % SHARD_COUNT);
    add(removed.clone());

    let run = |files: &[DiscoveredFile]| tokenize(dir.path(), root.path(), files, &config);
    let entry_of = |path: &Path| {
        open(root.path(), root.path(), path)
            .shard
            .store
            .entries
            .remove(cache_key(path))
    };
    let shard_file = |path: &Path| open(root.path(), root.path(), path).file.clone();
    // An old modification time shows that a run did not write the shard.
    let mark = |path: &Path| {
        std::fs::File::options()
            .write(true)
            .open(shard_file(path))
            .and_then(|file| file.set_modified(std::time::SystemTime::UNIX_EPOCH))
            .expect("mark the shard");
    };
    let is_marked = |path: &Path| {
        std::fs::metadata(shard_file(path))
            .and_then(|metadata| metadata.modified())
            .expect("shard time")
            == std::time::SystemTime::UNIX_EPOCH
    };

    run(&files);
    let neighbor_before = entry_of(&neighbor).expect("neighbor entry").token_hashes;
    for path in [&changed, &other, &removed] {
        mark(path);
    }
    run(&files);
    assert!(is_marked(&changed) && is_marked(&other) && is_marked(&removed));

    let source = std::fs::read_to_string(&changed)
        .expect("read source")
        .replace("sum += item * 2", "sum = item + item + 7");
    std::fs::write(&changed, &source).expect("rewrite source");
    let kept: Vec<_> = files
        .iter()
        .filter(|file| file.path != removed)
        .cloned()
        .collect();
    run(&kept);
    assert_eq!(
        entry_of(&changed).expect("changed entry").source_digest(),
        SourceDigest::of(&source)
    );
    assert_eq!(
        entry_of(&neighbor).expect("neighbor entry").token_hashes,
        neighbor_before,
        "a rewritten shard keeps its other entries"
    );
    assert!(is_marked(&other), "the run wrote an unchanged shard");
    assert!(entry_of(&removed).is_none());
}

/// Each shard is a file of its own. A run that stops during its save
/// leaves new shards next to old ones.
#[test]
fn new_and_old_shards_give_the_report_of_a_run_without_a_cache() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = tempfile::tempdir().expect("cache root");
    let paths = [0, 1].map(|shard| path_in_shard(dir.path(), "file", shard));
    let names = [&paths[0], &paths[1]].map(|path| path.file_name().expect("file name"));
    let (files, config) = clone_pair(dir.path(), names);
    let run = |cache_root: Option<&Path>| {
        let report =
            super::super::detect_duplication(dir.path(), &files, &config, None, cache_root).report;
        serde_json::to_string(&report).expect("serialize report")
    };
    let shards = files
        .iter()
        .map(|file| open(root.path(), root.path(), &file.path).file.clone())
        .collect::<Vec<_>>();

    let before = run(Some(root.path()));
    let old: Vec<_> = shards
        .iter()
        .map(|shard| std::fs::read(shard).expect("read shard"))
        .collect();
    for file in &files {
        let source = std::fs::read_to_string(&file.path).expect("read source");
        std::fs::write(&file.path, format!("export const added = 1;\n\n{source}"))
            .expect("rewrite source");
    }
    let expected = run(None);
    assert_ne!(before, expected, "the lines of the clone moved");
    for (shard, old) in shards.iter().zip(&old) {
        run(Some(root.path()));
        std::fs::write(shard, old).expect("restore the old shard");
        assert_eq!(run(Some(root.path())), expected, "an old shard");
        std::fs::write(shard, &old[..old.len() / 2]).expect("cut the shard");
        assert_eq!(run(Some(root.path())), expected, "a cut shard");
    }
}
