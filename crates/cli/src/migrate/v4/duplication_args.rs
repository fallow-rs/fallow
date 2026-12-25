//! Rewrite removed v3 duplication CLI arguments (`--mode` values and
//! `--dupes-baseline`) during `fallow migrate v4`.

use super::{Change, Token, first_subcommand, first_word};

const WEAK_MODE_NOTICE: &str = "`--mode weak` was removed in v4. Replace it with `--mode exact` and set `duplication.normalization.ignoreStringValues: true` in the Fallow config.";
const SEMANTIC_MODE_NOTICE: &str = "`--mode semantic` rewrote to `--mode loose`, which defaults `consistentIdentifiers` to `true` in v4. Set `duplication.normalization.consistentIdentifiers: false` in the Fallow config to keep v3 matches.";

fn is_duplication(tokens: &[Token<'_>]) -> bool {
    matches!(
        first_subcommand(tokens).map(|index| tokens[index].text),
        Some("dupes" | "duplication")
    )
}

pub(super) fn changes_for_command(tokens: &[Token<'_>]) -> Vec<Change> {
    if is_duplication(tokens) {
        mode_changes(tokens).0
    } else {
        Vec::new()
    }
}

pub(super) fn notices_for_command(tokens: &[Token<'_>]) -> Vec<String> {
    if is_duplication(tokens) {
        mode_changes(tokens).1
    } else {
        Vec::new()
    }
}

pub(super) fn mode_changes(tokens: &[Token<'_>]) -> (Vec<Change>, Vec<String>) {
    let mut changes = Vec::new();
    let mut saw_weak = false;
    let mut saw_semantic = false;
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        if let Some(value) = token.text.strip_prefix("--mode=") {
            match value.to_ascii_lowercase().as_str() {
                "strict" | "mild" => changes.push(token.replace("--mode=exact".to_owned())),
                "semantic" => {
                    changes.push(token.replace("--mode=loose".to_owned()));
                    saw_semantic = true;
                }
                "weak" => saw_weak = true,
                _ => {}
            }
        } else if token.text == "--mode"
            && let Some(next) = tokens.get(index + 1)
        {
            match next.text.to_ascii_lowercase().as_str() {
                "strict" | "mild" => changes.push(next.replace("exact".to_owned())),
                "semantic" => {
                    changes.push(next.replace("loose".to_owned()));
                    saw_semantic = true;
                }
                "weak" => saw_weak = true,
                _ => {}
            }
            index += 1;
        }
        index += 1;
    }
    let mut notices = Vec::new();
    if saw_weak {
        notices.push(WEAK_MODE_NOTICE.to_owned());
    }
    if saw_semantic {
        notices.push(SEMANTIC_MODE_NOTICE.to_owned());
    }
    (changes, notices)
}

pub(super) fn dupes_baseline_changes(tokens: &[Token<'_>]) -> Vec<Change> {
    tokens
        .iter()
        .filter_map(|token| {
            let (flag, rest) = token
                .text
                .split_at(token.text.find('=').unwrap_or(token.text.len()));
            (flag == "--dupes-baseline")
                .then(|| token.replace(format!("--duplication-baseline{rest}")))
        })
        .collect()
}

/// The words in which `--dupes-baseline` belongs to `audit`, `review`,
/// `baselines prune` or `config baselines prune`.
pub(super) fn dupes_baseline_args<'a, 'b>(tokens: &'a [Token<'b>]) -> &'a [Token<'b>] {
    dupes_baseline_subcommand_end(tokens).map_or(&[], |index| &tokens[index + 1..])
}

fn dupes_baseline_subcommand_end(tokens: &[Token<'_>]) -> Option<usize> {
    let index = first_subcommand(tokens)?;
    let tail = &tokens[index + 1..];
    match tokens[index].text {
        "audit" | "review" => Some(index),
        "baselines" => first_word(tail)
            .filter(|&pos| tail[pos].text == "prune")
            .map(|pos| index + 1 + pos),
        "config" => {
            let baselines = first_word(tail).filter(|&pos| tail[pos].text == "baselines")?;
            let after_baselines = &tail[baselines + 1..];
            first_word(after_baselines)
                .filter(|&pos| after_baselines[pos].text == "prune")
                .map(|pos| index + 1 + baselines + 1 + pos)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{rewrite_command, wrapper_args};

    fn rewrite(command: &str) -> String {
        rewrite_command(command)
            .text
            .unwrap_or_else(|| panic!("expected rewrite for `{command}`"))
    }

    #[test]
    fn rewrites_v3_duplication_modes_and_emits_guidance_notices() {
        assert_eq!(
            rewrite("npx fallow dupes --mode mild"),
            "npx fallow duplication --mode exact"
        );
        assert_eq!(
            rewrite("fallow dupes --mode strict"),
            "fallow duplication --mode exact"
        );
        assert_eq!(
            rewrite("fallow duplication --mode=mild"),
            "fallow duplication --mode=exact"
        );
        for (cmd, expected_rewrite) in [
            (
                "fallow dupes --mode semantic",
                "fallow duplication --mode loose",
            ),
            (
                "fallow duplication --mode=semantic",
                "fallow duplication --mode=loose",
            ),
        ] {
            let result = rewrite_command(cmd);
            assert_eq!(result.text.as_deref(), Some(expected_rewrite), "{cmd}");
            assert!(
                result
                    .notices
                    .iter()
                    .any(|n| n.contains("duplication.normalization.consistentIdentifiers: false")),
                "{cmd}: {:?}",
                result.notices
            );
        }
        for cmd in ["fallow dupes --mode weak", "fallow duplication --mode=weak"] {
            let result = rewrite_command(cmd);
            assert!(
                result
                    .notices
                    .iter()
                    .any(|n| n.contains("duplication.normalization.ignoreStringValues: true")),
                "{cmd}: {:?}",
                result.notices
            );
        }
        let wrapped = wrapper_args("duplication", "", "--mode=mild").unwrap();
        assert_eq!(wrapped.value, "--mode=exact");
        let wrapped_weak = wrapper_args("duplication", "", "--mode weak").unwrap();
        assert!(
            wrapped_weak
                .notices
                .iter()
                .any(|n| n.contains("duplication.normalization.ignoreStringValues: true")),
            "{:?}",
            wrapped_weak.notices
        );
    }
}
