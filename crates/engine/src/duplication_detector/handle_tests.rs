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

fn clone_group(file: &str, copies: usize, fragment: &str) -> CloneGroup {
    CloneGroup {
        instances: (0..copies)
            .map(|index| CloneInstance {
                file: PathBuf::from(format!("{file}{index}.tsx")),
                start_line: 1,
                end_line: 3,
                start_col: 0,
                end_col: 0,
                fragment: fragment.to_owned(),
                is_symlink: false,
                added: None,
                token_end: None,
            })
            .collect(),
        ..CloneGroup::default()
    }
}

/// `minOccurrences` drops the first group, so its handle has the suffix.
#[test]
fn a_group_that_the_minimums_drop_leaves_the_handle_of_the_other_group() {
    let mut groups = vec![
        clone_group("a", 2, "read( value);"),
        clone_group("b", 3, "read(value );"),
    ];
    let alone = clone_fingerprints(&groups[1..]);

    assign_handles([&mut groups], |group| group.instances.len() >= 3);

    let handles = clone_fingerprints(&groups);
    assert_eq!(handles[1], alone[0]);
    assert_eq!(handles[0], format!("{}-r2", alone[0]));
}

/// The hidden group comes from an earlier part, as a structural group does.
#[test]
fn a_dropped_group_of_an_earlier_part_leaves_the_handle_of_a_kept_group() {
    let mut dropped = [clone_group("a", 2, "read(value.size);")];
    let mut kept = [clone_group("b", 3, "read(value?.size);")];
    let alone = clone_fingerprints(&kept);

    assign_handles([&mut dropped, &mut kept], |group| {
        group.instances.len() >= 3
    });

    assert_eq!(clone_fingerprints(&kept), alone);
    let hidden = &clone_fingerprints(&dropped)[0];
    assert!(hidden.starts_with(&format!("{}-d", alone[0])), "{hidden}");
}

/// The groups of a later part get their handles in the order of their code,
/// not in the order of the files.
#[test]
fn the_handles_of_a_later_part_do_not_depend_on_the_file_order() {
    let handles = |first: &str, second: &str| {
        let mut before = [clone_group("s", 2, "read( value );")];
        let mut later = [
            clone_group(first, 2, "read(value );"),
            clone_group(second, 2, "read( value);"),
        ];
        assign_handles([&mut before, &mut later], |_| true);
        clone_fingerprints(&later)
    };
    assert_eq!(handles("a", "z"), handles("z", "a"));
}

/// The clone of a function ends before its last brace, so the fragment does not
/// parse on its own. The handles must still separate the two texts.
#[test]
fn a_function_without_its_last_brace_has_details() {
    let row = |file: &str, text: &str| {
        clone_group(
            file,
            2,
            &format!("export function Row() {{\n  return <p>{text}</p>;"),
        )
    };
    let handles = clone_fingerprints(&[row("a", "Hello"), row("b", "hello")]);
    assert!(
        handles.iter().all(|handle| handle.contains("-d")),
        "{handles:?}"
    );
}
