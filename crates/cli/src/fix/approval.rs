//! CLI config and semantic companion adapters for the fix runner.
use std::borrow::Cow;
use std::io::{self, Read};
use std::path::Path;
use std::process::ExitCode;

use fallow_engine::programmatic::FixApproval;

use super::{FixFlags, FixOptions, FixScope};

pub(super) fn read(path: &Path) -> io::Result<FixApproval> {
    const MAX_PLAN_BYTES: u64 = 64 * 1024 * 1024;
    let bytes = if path == Path::new("-") {
        let mut bytes = Vec::new();
        std::io::stdin()
            .lock()
            .take(MAX_PLAN_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_PLAN_BYTES {
            return Err(io::Error::other("The fix plan exceeds 64 MiB"));
        }
        bytes
    } else {
        fallow_io::read_guard::read_bytes_bounded(path, MAX_PLAN_BYTES).map_err(io::Error::other)?
    };
    Ok(serde_json::from_slice(&decode(&bytes)?)?)
}

/// The plan as UTF-8 without a byte order mark. In Windows PowerShell 5.1, the
/// `>` operator writes UTF-16 with a byte order mark (issue #7399).
fn decode(bytes: &[u8]) -> io::Result<Cow<'_, [u8]>> {
    let (units, little_endian) = match bytes {
        [0xEF, 0xBB, 0xBF, text @ ..] => return Ok(Cow::Borrowed(text)),
        [0xFF, 0xFE, units @ ..] => (units, true),
        [0xFE, 0xFF, units @ ..] => (units, false),
        _ => return Ok(Cow::Borrowed(bytes)),
    };
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "The file is not valid UTF-16");
    let (pairs, rest) = units.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(invalid());
    }
    let units = pairs.iter().map(|pair| {
        if little_endian {
            u16::from_le_bytes(*pair)
        } else {
            u16::from_be_bytes(*pair)
        }
    });
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map(|text| Cow::Owned(text.into_bytes()))
        .map_err(|_| invalid())
}

pub(super) fn error(opts: &FixOptions<'_>, reason: &dyn std::fmt::Display) -> ExitCode {
    crate::error::emit_input_error(
        &format!(
            "Cannot use this fix plan. {reason}. No fixes were written. Run `fallow fix --dry-run --format json` again with the same scope and review the new plan."
        ),
        opts.output,
    )
}

impl<'a> From<&'a crate::cli_args::Cli> for FixScope<'a> {
    fn from(cli: &'a crate::cli_args::Cli) -> Self {
        Self {
            path: None,
            workspace: cli.workspace.as_deref(),
            changed_workspaces: cli.changed_workspaces.as_deref(),
            changed_since: cli.changed_since.as_deref(),
            no_package_baselines: cli.no_package_baselines,
        }
    }
}

pub(super) use fallow_type_aware::fix::refine;
#[cfg(test)]
use fallow_type_aware::fix::type_aware_failure_message;

pub(super) fn configured_run<'a>(
    opts: &FixOptions<'_>,
    source: crate::cli_production::DeadCodeRun<'a>,
) -> Result<
    (
        fallow_engine::resolved_run::Runnable<'a>,
        fallow_config::ResolvedConfig,
    ),
    ExitCode,
> {
    let (run, mut config) = crate::cli_production::dead_code_config(source)?;
    crate::check::apply_type_aware_overrides_from(
        Some(run.run()),
        opts.output,
        &crate::check::TypeAwareRequest {
            enabled: opts.type_aware,
            config_override: None,
            projects: opts.type_aware_projects,
            require: opts.type_aware_require,
            // `fix` removes no private type leak, so the companion does no
            // API-surface work for the rule.
            finding_filters_active: true,
        },
        &mut config,
    )?;

    if opts.flags.contains(FixFlags::SHOW_CASCADE) {
        config.runtime = config
            .runtime
            .with(fallow_config::ResolvedConfigFlags::SHOW_CASCADE);
    }

    Ok((run, config))
}

pub(super) fn config_seed(root: &Path) -> String {
    crate::init::build_json_config(&crate::init::detect_project(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_aware_failure_names_both_ways_forward() {
        let message = type_aware_failure_message("sidecar timed out after 120s");

        assert!(
            message.starts_with("Type-aware analysis failed: sidecar timed out after 120s"),
            "the original failure must stay first: {message}"
        );
        assert!(
            message.contains("FALLOW_TYPE_AWARE_TIMEOUT_SECS"),
            "the ceiling is the usual cause, so name the knob: {message}"
        );
        assert!(
            message.contains("--no-type-aware"),
            "the user must know fix can run without semantic evidence: {message}"
        );
    }

    #[test]
    fn missing_config_seed_has_the_init_shape() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("tsconfig.json"), "{}").unwrap();
        std::fs::create_dir_all(root.join(".storybook")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"app","devDependencies":{"vitest":"^1","react":"^18"}}"#,
        )
        .unwrap();

        let content = config_seed(root);
        let parsed: serde_json::Value =
            jsonc_parser::parse_to_serde_value(&content, &jsonc_parser::ParseOptions::default())
                .expect("seed parses as JSONC");
        assert!(parsed["$schema"].is_string(), "seed includes $schema");
        assert!(parsed["entry"].is_array(), "seed includes entry");
        assert!(
            parsed["ignorePatterns"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v == ".storybook/**")),
            "seed includes Storybook ignore pattern"
        );
        assert_eq!(
            parsed["rules"]["unused-dependency"], "warn",
            "seed includes test-framework rule"
        );
    }
}
