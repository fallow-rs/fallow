//! Warm equals cold after damage to a persisted cache file.
//!
//! One changed bit can still give a payload that decodes, with another string
//! or another flag in it. The loader must refuse such a file.

use super::project::Project;

const FILES: &[(&str, &str)] = &[
    (
        "package.json",
        r#"{"name":"app","main":"src/index.ts","dependencies":{"left-pad":"1.0.0"}}"#,
    ),
    (
        "src/index.ts",
        "import { used } from './util';\nimport { Kind } from './kind';\nconsole.log(used, Kind.First);\n",
    ),
    (
        "src/util.ts",
        "export const used = 1;\nexport const unusedExport = 2;\n",
    ),
    ("src/kind.ts", "export enum Kind { First, Second }\n"),
    ("src/orphan.ts", "export const orphan = 1;\n"),
];

/// More bytes than the header of a cache file has.
const HEAD: usize = 24;

/// The number of payload positions that the test damages in each file.
const PAYLOAD_SAMPLES: usize = 96;

/// Each byte of the head, then positions that cover the payload evenly.
fn positions(len: usize) -> impl Iterator<Item = usize> {
    let step = (len - HEAD).div_ceil(PAYLOAD_SAMPLES).max(1);
    (0..HEAD).chain((HEAD..len).step_by(step)).chain([len - 1])
}

/// Damages the cache file `name` in each way, and returns the ways that gave
/// another result than a run without a cache, or that used the damaged file.
fn accepted_damage(name: &str, uses_file: impl Fn(&Project) -> bool) -> Vec<String> {
    let project = Project::new(FILES);
    let cold = project.observe_cold();
    assert_eq!(project.observe_warm(), cold);
    let snapshot = project.cache_snapshot();
    assert!(uses_file(&project), "{name}: an unchanged file is in use");

    let path = project.cache_dir.join(name);
    let intact = std::fs::read(&path).expect("cache file");
    let flips = positions(intact.len()).map(|position| {
        let mut bytes = intact.clone();
        bytes[position] ^= 1 << (position % 8);
        (format!("bit flip at byte {position}"), bytes)
    });
    let cuts = [0, 3, HEAD, intact.len() / 2, intact.len() - 1]
        .map(|len| (format!("cut to {len} bytes"), intact[..len].to_vec()));
    let longer = [intact.as_slice(), b"\0"].concat();

    let mut accepted = Vec::new();
    for (damage, bytes) in flips
        .chain(cuts)
        .chain([("one more byte".to_owned(), longer)])
    {
        project.restore_cache(&snapshot);
        std::fs::write(&path, &bytes).expect("write damaged cache file");
        if uses_file(&project) {
            accepted.push(format!("{damage}: the run used the file"));
        }
        project.restore_cache(&snapshot);
        std::fs::write(&path, &bytes).expect("write damaged cache file");
        if project.observe_warm() != cold {
            accepted.push(format!("{damage}: the run gave another result"));
        }
    }
    accepted
}

#[test]
fn a_damaged_parse_cache_gives_a_cold_parse() {
    let accepted = accepted_damage("cache.bin", |project| {
        project.observe(false).1.disk_cache_hits > 0
    });
    assert!(accepted.is_empty(), "{accepted:#?}");
}

#[test]
fn a_damaged_graph_cache_gives_a_cold_resolution() {
    let accepted = accepted_damage("graph-cache.bin", |project| {
        project.resolved_specifiers() == 0
    });
    assert!(accepted.is_empty(), "{accepted:#?}");
}
