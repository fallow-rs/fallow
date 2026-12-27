//! The proof producer rules that a config change takes away from the run.
//!
//! A proof producer rule names the files that a reviewer trusts, so a change
//! that ends such a rule is a `trusted-file-edited` signal. The rule can end
//! without an edit of its rule pack: a config nearer to the root takes the
//! place of the config, an `extends` source drops the pack from `rulePacks`,
//! or a config lowers the severity of `policy-violation`. The check compares the
//! resolved config of both sides, so it reads the same config as the run.

use std::path::{Path, PathBuf};

use fallow_config::{RulePackDef, Severity};
use fallow_output::{WeakeningKind, WeakeningSignal};
use serde::Deserialize;
use serde_json::Value;

use super::config_chain::ConfigChain;
use super::config_change::rel_path;
use super::policy_witness::{KeySide, pack_base};

/// The rule kind text that both proof producer kinds contain.
pub const PROOF_PRODUCER_KIND: &str = "proof-producer";

/// The rule that reports the findings of a rule pack.
const PACK_RULE: &str = "policy-violation";

/// The signal of a change that ends a proof producer rule of the base config.
/// `read_base` reads the base text of a file. A side with a source that Fallow
/// cannot read has an `unknown` policy record instead.
pub(super) fn lost_proof_rule(
    base: &ConfigChain,
    head: &ConfigChain,
    root: &Path,
    git_root: &Path,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
) -> Option<WeakeningSignal> {
    let base_packs = KeySide::of(base, "rulePacks");
    let base_dir = pack_base(base, root);
    let mut inherits = false;
    let proof_packs: Vec<_> = pack_paths(&base_packs, base_dir)
        .into_iter()
        .filter(|abs| {
            // Git stores a symlink as its link text, so read the real path.
            let real = dunce::canonicalize(abs)
                .ok()
                .filter(|real| real.starts_with(git_root));
            let text = read_base(real.as_deref().unwrap_or(abs))
                .filter(|text| text.contains(PROOF_PRODUCER_KIND));
            inherits |= text.as_deref().is_some_and(inherits_severity);
            text.is_some()
        })
        .collect();
    let base_inline_proof_packs = inline_proof_packs(&base_packs, &mut inherits);
    if proof_packs.is_empty() && base_inline_proof_packs.is_empty() {
        return None;
    }
    let head_packs = KeySide::of(head, "rulePacks");
    let moved = !proof_packs.is_empty() && pack_base(head, root) != base_dir;
    let listed = pack_paths(&head_packs, base_dir);
    let mut head_inherits = false;
    let head_inline_proof_packs = inline_proof_packs(&head_packs, &mut head_inherits);
    let unlisted = proof_packs.iter().any(|pack| !listed.contains(pack))
        || base_inline_proof_packs
            .iter()
            .any(|name| !head_inline_proof_packs.contains(name));
    let replaced = head.root().is_some() && head.root() != base.root();
    let (file, evidence) = if moved || (unlisted && replaced) {
        (
            head.root().or_else(|| base.root()).map(Path::to_path_buf),
            "Fallow config that replaces a config with a proof producer rule",
        )
    } else if unlisted {
        (
            head_packs.file.or(base_packs.file),
            "Fallow config that no longer loads a proof producer rule",
        )
    } else {
        (
            Some(lowered_in(base, head, inherits)?),
            "Fallow config that lowers the severity of a proof producer rule",
        )
    };
    Some(WeakeningSignal {
        kind: WeakeningKind::TrustedFileEdited,
        file: rel_path(&file?, root),
        evidence: evidence.to_owned(),
    })
}

fn inline_proof_packs(side: &KeySide, inherits: &mut bool) -> Vec<String> {
    side.value
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            if !entry.is_object() {
                return None;
            }
            let text = serde_json::to_string(entry).ok()?;
            if !text.contains(PROOF_PRODUCER_KIND) {
                return None;
            }
            *inherits |= inherits_severity(&text);
            entry.get("name").and_then(Value::as_str).map(str::to_owned)
        })
        .collect()
}

fn pack_paths(side: &KeySide, dir: &Path) -> Vec<PathBuf> {
    side.value
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|pack| {
            Some(fallow_io::path_guard::lexically_normalized(
                &dir.join(pack.as_str()?),
            ))
        })
        .collect()
}

/// The file that lowers the severity of `policy-violation` in `rules` or in
/// `overrides`. The file is the last head source that sets the key, or the
/// last base source when no head source sets it.
///
/// `inherits` tells whether a proof producer rule has no severity of its own.
/// A rule with its own severity changes only when the config switches
/// `policy-violation` on or off.
fn lowered_in(base: &ConfigChain, head: &ConfigChain, inherits: bool) -> Option<PathBuf> {
    let before = Severities::of(base, inherits);
    let after = Severities::of(head, inherits);
    let key = if after.rules < before.rules {
        "rules"
    } else if after.lower_for_some_file(&before) {
        "overrides"
    } else {
        return None;
    };
    KeySide::of(head, key)
        .file
        .or_else(|| KeySide::of(base, key).file)
}

/// The severity of `policy-violation` on one side. A higher number is a
/// stricter severity.
struct Severities {
    rules: u8,
    /// The files and the severity of each `overrides` entry that sets one.
    overrides: Vec<(Value, u8)>,
}

impl Severities {
    fn of(chain: &ConfigChain, inherits: bool) -> Self {
        let level = |rules: &Value| {
            let severity = Severity::deserialize(rules.get(PACK_RULE)?).ok()?;
            Some(match severity {
                Severity::Off => 0,
                Severity::Warn if inherits => 1,
                Severity::Warn | Severity::Error => 2,
            })
        };
        let default = if inherits { 1 } else { 2 };
        let rules = KeySide::of(chain, "rules").value;
        let overrides = KeySide::of(chain, "overrides").value;
        Self {
            rules: rules.as_ref().and_then(level).unwrap_or(default),
            overrides: overrides
                .as_ref()
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    Some((entry.get("files")?.clone(), level(entry.get("rules")?)?))
                })
                .collect(),
        }
    }

    /// The severity of a file that matches the globs in `matched` only. The
    /// last matching entry wins.
    fn of_file(&self, matched: [&Value; 2]) -> u8 {
        let mut entries = self.overrides.iter().rev();
        entries
            .find(|(files, _)| matched.contains(&files))
            .map_or(self.rules, |(_, level)| *level)
    }

    /// Whether a file can have a lower severity than in `before`. The check
    /// does not match globs, so each combination of globs can have a file.
    /// One entry decides the severity on each side, so a file that matches
    /// the globs of two entries covers each result.
    fn lower_for_some_file(&self, before: &Self) -> bool {
        let globs: Vec<&Value> = [before, self]
            .into_iter()
            .flat_map(|side| side.overrides.iter().map(|(files, _)| files))
            .collect();
        globs.iter().enumerate().any(|(at, first)| {
            globs[at..].iter().any(|second| {
                let matched = [*first, *second];
                self.of_file(matched) < before.of_file(matched)
            })
        })
    }
}

/// Whether the text of a rule pack has a proof producer rule without its own
/// severity. A pack that does not parse counts as such a pack.
fn inherits_severity(pack: &str) -> bool {
    let text = pack.trim_start_matches('\u{feff}');
    fallow_config::jsonc::parse_to_value::<RulePackDef>(text).map_or(true, |pack| {
        pack.rules
            .iter()
            .any(|rule| rule.kind.is_proof_producer() && rule.severity.is_none())
    })
}
