//! Behavior tests for the `dup:` handle of a clone group.

use std::path::PathBuf;

use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::duplication::{CloneGroup, CloneInstance};

use super::deepdive::assign_handles;
use super::*;

/// Two groups share the content hash here, so each handle has a suffix. A
/// handle that lost the suffix when the other group left the report could
/// not be ignored, because detection still sees both groups.
#[test]
fn an_ignored_clone_keeps_the_handle_of_the_group_that_is_left() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let source = |access: &str| {
        format!(
            "register(value{access}size, 1);\nregister(value.name, 2);\nregister(value.kind, 3);\nregister(value.last, 4);\n"
        )
    };
    let mut files = Vec::new();
    for (index, access) in [".", ".", "?.", "?."].into_iter().enumerate() {
        let path = dir.path().join(format!("{index}.ts"));
        let content = source(access);
        std::fs::write(&path, &content).expect("write clone");
        files.push(DiscoveredFile {
            id: FileId(u32::try_from(index).expect("small index")),
            path,
            size_bytes: content.len() as u64,
        });
    }
    let keys = |ignored: &[&String]| {
        let config = DuplicationConfig {
            min_tokens: 15,
            min_lines: 4,
            ignored_clones: ignored.iter().map(ToString::to_string).collect(),
            ..DuplicationConfig::default()
        };
        let report = find_duplication(dir.path(), &files, &config);
        let handles = CloneFingerprintSet::from_groups(&report.clone_groups);
        let mut keys: Vec<_> = report
            .clone_groups
            .iter()
            .map(|group| handles.ignored_clone_key_for_group(group))
            .collect();
        keys.sort_unstable();
        keys
    };

    let both = keys(&[]);
    assert_eq!(both.len(), 2, "{both:?}");
    assert!(both.iter().all(|key| key.contains("-d")), "{both:?}");
    assert_eq!(keys(&[&both[0]]), [both[1].clone()]);
    assert!(keys(&[&both[0], &both[1]]).is_empty());
}

/// `minOccurrences` drops the first group, so its handle has the suffix.
#[test]
fn a_group_that_the_minimums_drop_leaves_the_handle_of_the_other_group() {
    let group = |file: &str, copies: usize| CloneGroup {
        instances: (0..copies)
            .map(|index| CloneInstance {
                file: PathBuf::from(format!("{file}{index}.ts")),
                start_line: 1,
                end_line: 3,
                start_col: 0,
                end_col: 0,
                fragment: format!("read({});", " ".repeat(file.len())),
                is_symlink: false,
                added: None,
            })
            .collect(),
        ..CloneGroup::default()
    };
    let mut groups = vec![group("a", 2), group("bb", 3)];
    let alone = clone_fingerprints(&groups[1..]);

    assign_handles(&mut groups, &[], |group| group.instances.len() >= 3);

    let handles = clone_fingerprints(&groups);
    assert_eq!(handles[1], alone[0]);
    assert_eq!(handles[0], format!("{}-r2", alone[0]));
}
