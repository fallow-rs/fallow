use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::extract::{FlagPatterns, ParseResult};
use fallow_types::shared_state::ExtractionMode;
use fallow_types::source_fingerprint::SourceFingerprint;

use crate::cache::CacheStore;
use crate::{ParseNeeds, parse_all_files, parse_all_files_with_mode};

const NO_FACTS: ParseNeeds = crate::ParseNeeds::empty();

fn source_file(root: &std::path::Path, name: &str, source: &str) -> DiscoveredFile {
    let path = root.join(name);
    std::fs::write(&path, source).expect("write source");
    DiscoveredFile {
        id: FileId(0),
        path,
        size_bytes: u64::try_from(source.len()).expect("source length fits u64"),
        metadata: None,
    }
}

/// Store the module of a first parse without complexity and call facts, with
/// the fingerprint that `fingerprint_of` builds from the file metadata. Then
/// parse again with that store and `needs`.
fn second_parse(
    fingerprint_of: fn(&std::fs::Metadata) -> SourceFingerprint,
    needs: ParseNeeds,
) -> ParseResult {
    let project = tempfile::tempdir().expect("create project");
    let file = source_file(project.path(), "api.ts", "export const alpha = 1;\n");
    let files = [file];
    let first = parse_all_files(&files, None, false);
    let module = first.modules.first().expect("first parse produces module");
    let metadata = std::fs::metadata(&files[0].path).expect("read metadata");
    let mut store = CacheStore::new(project.path());
    store.record_module(
        &files[0].path,
        module,
        fingerprint_of(&metadata),
        NO_FACTS
            .with(crate::ParseNeeds::FLAGS)
            .with(crate::ParseNeeds::COMPONENT_CONTRACTS)
            .with(crate::ParseNeeds::SECURITY),
    );

    parse_all_files_with_mode(
        &files,
        Some(&store),
        needs,
        None,
        &FlagPatterns::default(),
        ExtractionMode::Standard,
    )
}

// Only Unix reports a ctime. Without it no fingerprint is trusted without
// the content, so a hit on other platforms always compares the content hash.
// The next test covers a fingerprint without a ctime on every platform.
#[cfg(unix)]
#[test]
fn a_hit_on_a_trusted_fingerprint_is_a_metadata_hit() {
    let second = second_parse(SourceFingerprint::from_metadata, NO_FACTS);
    assert_eq!(second.cache_hits, 1);
    assert_eq!(second.metadata_hits, vec![FileId(0)]);
}

#[test]
fn a_hit_that_compared_the_content_hash_is_not_a_metadata_hit() {
    let second = second_parse(
        |metadata| {
            let full = SourceFingerprint::from_metadata(metadata);
            SourceFingerprint::new(full.mtime_ns, full.file_size)
        },
        NO_FACTS,
    );
    assert_eq!(second.cache_hits, 1);
    assert!(second.metadata_hits.is_empty());
}

#[test]
fn an_entry_without_the_complexity_of_the_run_is_not_a_metadata_hit() {
    let needs = NO_FACTS.with(crate::ParseNeeds::COMPLEXITY);
    let second = second_parse(SourceFingerprint::from_metadata, needs);
    assert!(second.metadata_hits.is_empty());
}

#[test]
fn an_entry_without_the_call_facts_of_the_run_is_not_a_metadata_hit() {
    let needs = NO_FACTS.with(crate::ParseNeeds::CALL_FACTS);
    let second = second_parse(SourceFingerprint::from_metadata, needs);
    assert!(second.metadata_hits.is_empty());
}

#[test]
fn a_parse_without_a_cache_has_no_metadata_hits() {
    let project = tempfile::tempdir().expect("create project");
    let files = [source_file(
        project.path(),
        "api.ts",
        "export const alpha = 1;\n",
    )];
    assert!(
        parse_all_files(&files, None, false)
            .metadata_hits
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn a_hit_from_discovery_metadata_skips_opening_the_file() {
    use fallow_types::discover::DiscoveredFileMetadata;

    let project = tempfile::tempdir().expect("create project");
    let source = "export const alpha = 1;\n";
    let real_file = source_file(project.path(), "api.ts", source);
    let first = parse_all_files(std::slice::from_ref(&real_file), None, false);
    let module = first.modules.first().expect("first parse produces module");

    // Store the parsed module under a path that does not exist on disk.
    // A metadata hit from discovery metadata proves parse_single_file_cached
    // did not call File::open on the path.
    let virtual_path = project.path().join("never-opened.ts");
    let stored_fp = SourceFingerprint::with_ctime(1_000, 2_000, real_file.size_bytes);
    let mut store = CacheStore::new(project.path());
    store.record_module(&virtual_path, module, stored_fp, NO_FACTS);

    let discovered = [DiscoveredFile {
        id: FileId(0),
        path: virtual_path,
        size_bytes: real_file.size_bytes,
        metadata: Some(DiscoveredFileMetadata {
            mtime_ns: stored_fp.mtime_ns,
            ctime_ns: stored_fp.ctime_ns,
            mode: 0o100_644,
            is_regular_file: true,
        }),
    }];
    let second = parse_all_files_with_mode(
        &discovered,
        Some(&store),
        NO_FACTS,
        None,
        &FlagPatterns::default(),
        ExtractionMode::Standard,
    );

    assert_eq!(second.cache_hits, 1);
    assert_eq!(second.cache_misses, 0);
    assert_eq!(second.files_read, 0);
    assert_eq!(second.metadata_hits, vec![FileId(0)]);
    assert!(second.read_failures.is_empty());
}

#[cfg(unix)]
#[test]
fn discovery_metadata_with_restricted_mode_falls_back_to_open() {
    use fallow_types::discover::DiscoveredFileMetadata;

    let project = tempfile::tempdir().expect("create project");
    let source = "export const alpha = 1;\n";
    let real_file = source_file(project.path(), "api.ts", source);
    let first = parse_all_files(std::slice::from_ref(&real_file), None, false);
    let module = first.modules.first().expect("first parse produces module");

    let missing_path = project.path().join("restricted-missing.ts");
    let stored_fp = SourceFingerprint::with_ctime(1_000, 2_000, real_file.size_bytes);
    let mut store = CacheStore::new(project.path());
    store.record_module(&missing_path, module, stored_fp, NO_FACTS);

    let discovered = [DiscoveredFile {
        id: FileId(0),
        path: missing_path,
        size_bytes: real_file.size_bytes,
        metadata: Some(DiscoveredFileMetadata {
            mtime_ns: stored_fp.mtime_ns,
            ctime_ns: stored_fp.ctime_ns,
            mode: 0o100_000,
            is_regular_file: true,
        }),
    }];
    let second = parse_all_files_with_mode(
        &discovered,
        Some(&store),
        NO_FACTS,
        None,
        &FlagPatterns::default(),
        ExtractionMode::Standard,
    );

    assert_eq!(second.cache_hits, 0);
    assert!(second.modules.is_empty());
    assert_eq!(second.read_failures.len(), 1);
}

#[cfg(unix)]
#[test]
fn unsettled_cached_entry_with_discovery_metadata_verifies_content_hash() {
    use fallow_types::discover::DiscoveredFileMetadata;

    let project = tempfile::tempdir().expect("create project");
    let before = "export const alpha = 1;\n";
    let after = "export const bravo = 1;\n";
    assert_eq!(before.len(), after.len());

    let file = source_file(project.path(), "api.ts", before);
    let first = parse_all_files(std::slice::from_ref(&file), None, false);
    let module = first.modules.first().expect("first parse produces module");
    let meta = std::fs::metadata(&file.path).expect("metadata");
    let full_fp = SourceFingerprint::from_metadata(&meta);

    // An unsettled entry clears ctime_ns to 0 when stored.
    let unsettled_fp = SourceFingerprint::new(full_fp.mtime_ns, full_fp.file_size);
    let mut store = CacheStore::new(project.path());
    store.record_module(&file.path, module, unsettled_fp, NO_FACTS);

    // Same-size overwrite with discovery metadata still carrying the original timestamps.
    std::fs::write(&file.path, after).expect("overwrite with same size");
    let discovered = [DiscoveredFile {
        id: FileId(0),
        path: file.path.clone(),
        size_bytes: file.size_bytes,
        metadata: Some(DiscoveredFileMetadata {
            mtime_ns: full_fp.mtime_ns,
            ctime_ns: full_fp.ctime_ns,
            mode: 0o100_644,
            is_regular_file: true,
        }),
    }];

    let second = parse_all_files_with_mode(
        &discovered,
        Some(&store),
        NO_FACTS,
        None,
        &FlagPatterns::default(),
        ExtractionMode::Standard,
    );

    assert_eq!(second.cache_hits, 0);
    assert_eq!(second.cache_misses, 1);
    assert!(second.metadata_hits.is_empty());
    let exports: Vec<String> = second.modules[0]
        .exports
        .iter()
        .map(|e| e.name.to_string())
        .collect();
    assert_eq!(exports, vec!["bravo".to_string()]);
}
