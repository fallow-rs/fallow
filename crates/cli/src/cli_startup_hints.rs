use std::borrow::Cow;
use std::ffi::OsString;

pub fn update_prune_selector(args: &mut [Cow<'_, str>]) {
    use crate::migrate::v4::invocations::analysis_list;
    let mut words = args.iter_mut().take_while(|arg| *arg != "--");
    while let Some(word) = words.next() {
        let (flag, value) = word
            .split_once('=')
            .map_or_else(|| (word.as_ref(), None), |(f, v)| (f, Some(v)));
        if matches!(flag, "--only" | "--only-analyses") {
            if let Some(list) = value {
                *word = format!("--only-analyses={}", analysis_list(list)).into();
            } else if let Some(list) = words.next() {
                *word = "--only-analyses".into();
                *list = analysis_list(list).into();
            }
        }
    }
}

/// Keep the root, scope, dry-run flag and other harnesses in the suggested command.
pub fn update_legacy_harness(args: &mut [Cow<'_, str>]) -> Option<String> {
    let mut hint = None;
    let mut values = args.iter_mut().take_while(|arg| *arg != "--");
    while let Some(arg) = values.next() {
        let (target, prefix) = match arg.as_ref() {
            "--harness" => (values.next()?, ""),
            word if word.starts_with("--harness=") => (arg, "--harness="),
            _ => continue,
        };
        let mut names: Vec<_> = target[prefix.len()..].split(',').collect();
        for name in &mut names {
            if let Some(message) = harness_hint(name) {
                hint.get_or_insert(message);
                *name = "grok";
            }
        }
        *target = format!("{prefix}{}", names.join(",")).into();
    }
    hint
}

pub fn harness_hint(value: &str) -> Option<String> {
    matches!(value, "cursor" | "grok-build")
        .then(|| format!("Unknown harness '{value}'. Cursor is now Grok Build. Use 'grok'."))
}

/// Rewrite legacy `--for dupes` and `--for check` targets when translating
/// `fallow config` into `fallow config show`.
pub fn update_config_for(args: &mut [Cow<'_, str>]) {
    let map_target = |value: &str| match value {
        "dupes" => Some("duplication"),
        "check" => Some("dead-code"),
        _ => None,
    };
    let mut words = args.iter_mut().take_while(|arg| *arg != "--");
    while let Some(word) = words.next() {
        if let Some(value) = word.strip_prefix("--for=") {
            if let Some(replacement) = map_target(value) {
                *word = format!("--for={replacement}").into();
            }
        } else if word.as_ref() == "--for"
            && let Some(value) = words.next()
            && let Some(replacement) = map_target(value.as_ref())
        {
            *value = replacement.into();
        }
    }
}

/// Check whether any analysis-selection flag on `argv` already names `architecture`.
fn has_explicit_architecture(argv: &[OsString]) -> bool {
    let mut iter = argv
        .iter()
        .skip(1)
        .take_while(|arg| arg.as_os_str() != "--");
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        let value = if let Some((flag, value)) = text.split_once('=') {
            matches!(
                flag,
                "--only" | "--only-analyses" | "--skip" | "--skip-analyses"
            )
            .then_some(value.to_owned())
        } else if matches!(
            text.as_ref(),
            "--only" | "--only-analyses" | "--skip" | "--skip-analyses"
        ) {
            iter.next()
                .map(|value| value.to_string_lossy().into_owned())
                .filter(|value| !value.starts_with('-'))
        } else {
            None
        };
        if value.is_some_and(|list| list.split(',').any(|item| item.trim() == "architecture")) {
            return true;
        }
    }
    false
}

/// Suggest the v4 analysis-selection replacement for removed `--only` and
/// `--skip` flags, mapping legacy `dupes` and `check` names and preserving v3
/// bare `dead-code`/`check` architecture scope unless `architecture` is already
/// selected.
pub fn legacy_selector_hint(flag: &str, argv: &[OsString], subcommand: Option<&str>) -> String {
    let (new_flag, rule_flag) = if flag == "--only" {
        ("--only-analyses", "--only-rules")
    } else {
        ("--skip-analyses", "--skip-rules")
    };
    let mut iter = argv
        .iter()
        .skip(1)
        .take_while(|arg| arg.as_os_str() != "--");
    let mut raw_value = None;
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        if let Some(value) = text.strip_prefix(&format!("{flag}=")) {
            raw_value = Some(value.to_owned());
            break;
        }
        if text.as_ref() == flag {
            raw_value = iter
                .next()
                .map(|value| value.to_string_lossy().into_owned())
                .filter(|value| !value.starts_with('-'));
            break;
        }
    }
    let Some(value) = raw_value.filter(|value| !value.is_empty()) else {
        return format!("Use `{new_flag}` (or `{rule_flag}` for rules).");
    };
    let mut mapped = Vec::new();
    let mut selected_dead_code = false;
    for item in value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        match item {
            "dupes" => mapped.push("duplication"),
            "check" | "dead-code" => {
                selected_dead_code = true;
                mapped.push("dead-code");
            }
            other => mapped.push(other),
        }
    }
    let is_bare_run = !matches!(subcommand, Some("audit" | "config"));
    if is_bare_run && selected_dead_code && !has_explicit_architecture(argv) {
        mapped.push("architecture");
    }
    let mut deduped = Vec::with_capacity(mapped.len());
    for item in mapped {
        if !deduped.contains(&item) {
            deduped.push(item);
        }
    }
    let rewritten = deduped.join(",");
    if rewritten == value {
        format!("Use `{new_flag}`.")
    } else {
        format!("Use `{new_flag} {rewritten}`.")
    }
}

#[cfg(test)]
mod tests {
    use crate::cli_startup::parse_host_args;

    fn parse(line: &str) -> Result<crate::cli_startup::ParsedCommandLine, clap::Error> {
        parse_host_args(
            format!("fallow {line}")
                .split_whitespace()
                .map(Into::into)
                .collect(),
            &[],
        )
    }

    const SELECTOR_CASES: &[(&str, &str, &str)] = &[
        (
            "--only dupes",
            "--only-analyses duplication",
            "--only-analyses duplication",
        ),
        (
            "--only check",
            "--only-analyses dead-code,architecture",
            "--only-analyses dead-code,architecture",
        ),
        (
            "--only dead-code",
            "--only-analyses dead-code,architecture",
            "--only-analyses dead-code,architecture",
        ),
        (
            "--skip check",
            "--skip-analyses dead-code,architecture",
            "--skip-analyses dead-code,architecture",
        ),
        (
            "--skip dead-code",
            "--skip-analyses dead-code,architecture",
            "--skip-analyses dead-code,architecture",
        ),
        (
            "src --only check",
            "--only-analyses dead-code,architecture",
            "src --only-analyses dead-code,architecture",
        ),
        (
            "src --skip dead-code",
            "--skip-analyses dead-code,architecture",
            "src --skip-analyses dead-code,architecture",
        ),
        (
            "--only check,health",
            "--only-analyses dead-code,health,architecture",
            "--only-analyses dead-code,health,architecture",
        ),
        (
            "--only dead-code --skip-analyses architecture",
            "--only-analyses",
            "--only-analyses dead-code --skip-analyses architecture",
        ),
        (
            "--only dead-code,architecture",
            "--only-analyses",
            "--only-analyses dead-code,architecture",
        ),
        ("--only health", "--only-analyses", "--only-analyses health"),
        (
            "audit --only dead-code",
            "--only-analyses",
            "audit --only-analyses dead-code",
        ),
        (
            "audit --skip dead-code",
            "--skip-analyses",
            "audit --skip-analyses dead-code",
        ),
        (
            "audit --only check",
            "--only-analyses dead-code",
            "audit --only-analyses dead-code",
        ),
        (
            "audit --skip check",
            "--skip-analyses dead-code",
            "audit --skip-analyses dead-code",
        ),
        (
            "config baselines prune --only health",
            "--only-analyses",
            "config baselines prune --only-analyses health",
        ),
    ];

    #[test]
    fn legacy_selector_hints_suggest_valid_v4_commands() {
        for &(legacy, expected, full_replacement) in SELECTOR_CASES {
            let err = parse(legacy).err().unwrap().to_string();
            assert!(
                err.contains(&format!("Use `{expected}`.")),
                "{legacy} -> {err}"
            );
            assert!(parse(full_replacement).is_ok(), "{full_replacement}");
        }
    }

    #[test]
    fn legacy_config_and_warning_flag_hints_suggest_valid_v4_commands() {
        let config_dupes = parse("config --resolved --for dupes")
            .err()
            .unwrap()
            .to_string();
        assert!(
            config_dupes.contains("`fallow config show --resolved --for duplication`"),
            "{config_dupes}"
        );
        assert!(parse("config show --resolved --for duplication").is_ok());

        let audit_warn = parse("audit --no-fail-on-warnings")
            .err()
            .unwrap()
            .to_string();
        assert!(
            audit_warn.contains("Use `--no-fail-on-findings`."),
            "{audit_warn}"
        );
        assert!(parse("audit --no-fail-on-findings").is_ok());

        let dc_warn = parse("dead-code --no-fail-on-warnings")
            .err()
            .unwrap()
            .to_string();
        assert!(
            dc_warn.contains("Only `fallow audit` accepts `--no-fail-on-findings`"),
            "{dc_warn}"
        );
        assert!(dc_warn.contains("--report-only"), "{dc_warn}");
        assert!(parse("dead-code --report-only").is_ok());
    }
}
