use std::path::PathBuf;
use std::process::ExitCode;

use fallow_config::{ConfigWriteError, OutputFormat};
use fallow_types::suppress::is_valid_policy_identifier;

use super::{InitArgs, RulePackContext};
use crate::error::emit_input_error;
use crate::report::sink::outln;
use crate::setup_hooks::symlink_guard::refusal_message;

pub fn run(args: &InitArgs, ctx: &RulePackContext<'_>) -> ExitCode {
    let selected = match select_template(args, ctx.output) {
        Ok(selected) => selected,
        Err(code) => return code,
    };

    let rel_path = match available_pack_path(args, ctx, &selected.pack_name) {
        Ok(path) => path,
        Err(code) => return code,
    };

    let target = config_target(ctx);
    let package = path_below_config(ctx.root, target.as_ref());
    if let Err(code) = write_rule_pack_file(ctx, &rel_path, &selected, &package) {
        return code;
    }

    let rel_string = path_to_config_string(&rel_path);
    let rules = match validate_generated_pack(ctx, &rel_string) {
        Ok(rules) => rules,
        Err(code) => return code,
    };

    let config_entry = path_to_config_string(&package.join(&rel_path));
    let config_result = if args.no_config {
        ConfigUpdateResult::Skipped
    } else {
        target.map_or(ConfigUpdateResult::Missing, |target| {
            update_config(ctx, target, &config_entry)
        })
    };

    emit_result(
        ctx,
        &InitResult {
            pack_path: rel_string,
            config_entry,
            template: args.template.clone(),
            rules,
            config: config_result,
        },
    )
}

struct SelectedTemplate {
    template: &'static super::templates::Template,
    pack_name: String,
}

fn select_template(args: &InitArgs, output: OutputFormat) -> Result<SelectedTemplate, ExitCode> {
    let Some(template) = super::templates::by_name(&args.template) else {
        return Err(emit_input_error(
            &unknown_template_message(&args.template),
            output,
        ));
    };

    let pack_name = default_pack_name(args, template).to_string();
    if !is_valid_policy_identifier(&pack_name) {
        return Err(emit_input_error(
            &format!(
                "invalid rule-pack name '{pack_name}'; use only ASCII letters, digits, '.', '_', and '-'"
            ),
            output,
        ));
    }

    Ok(SelectedTemplate {
        template,
        pack_name,
    })
}

fn default_pack_name<'a>(
    args: &'a InitArgs,
    template: &'static super::templates::Template,
) -> &'a str {
    args.name.as_deref().unwrap_or_else(|| {
        if args.template == "starter" {
            "team-policy"
        } else {
            template.name
        }
    })
}

fn available_pack_path(
    args: &InitArgs,
    ctx: &RulePackContext<'_>,
    pack_name: &str,
) -> Result<PathBuf, ExitCode> {
    let rel_path = pack_relative_path(&args.dir, pack_name)
        .map_err(|message| emit_input_error(&message, ctx.output))?;
    let abs_path = ctx.root.join(&rel_path);
    // The link check comes first: the exists check follows a link out of the
    // project, so its answer would depend on the link target.
    if let Some(link) = fallow_io::path_guard::outside_link(ctx.root, &abs_path) {
        let link = link.strip_prefix(ctx.root).unwrap_or(&link);
        return Err(emit_input_error(
            &refusal_message(&rel_path.display().to_string(), &link.display().to_string()),
            ctx.output,
        ));
    }
    if abs_path.exists() {
        return Err(emit_input_error(
            &format!("rule-pack file already exists: {}", rel_path.display()),
            ctx.output,
        ));
    }
    Ok(rel_path)
}

fn write_rule_pack_file(
    ctx: &RulePackContext<'_>,
    rel_path: &std::path::Path,
    selected: &SelectedTemplate,
    package: &std::path::Path,
) -> Result<(), ExitCode> {
    let abs_path = ctx.root.join(rel_path);
    if let Some(parent) = abs_path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        return Err(emit_input_error(
            &format!(
                "failed to create rule-pack directory '{}': {err}",
                parent.display()
            ),
            ctx.output,
        ));
    }

    let rendered = super::templates::render(selected.template, &selected.pack_name, package);
    std::fs::write(&abs_path, rendered).map_err(|err| {
        emit_input_error(
            &format!(
                "failed to write rule-pack file '{}': {err}",
                rel_path.display()
            ),
            ctx.output,
        )
    })
}

fn validate_generated_pack(ctx: &RulePackContext<'_>, rel_path: &str) -> Result<usize, ExitCode> {
    let pack_ref = fallow_config::RulePackRef::from(rel_path);
    fallow_config::load_rule_packs(ctx.root, std::slice::from_ref(&pack_ref))
        .map(|packs| packs.first().map_or(0, |pack| pack.rules.len()))
        .map_err(|errors| {
            let message = errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n  - ");
            emit_input_error(
                &format!("generated rule pack failed validation:\n  - {message}"),
                ctx.output,
            )
        })
}

struct InitResult {
    /// The path of the created file, relative to the analysis root.
    pack_path: String,
    /// The `rulePacks` entry of that file, relative to the config directory.
    config_entry: String,
    template: String,
    rules: usize,
    config: ConfigUpdateResult,
}

enum ManualReason {
    SingleLine(String),
    Diagnostic(String),
}

enum ConfigUpdateResult {
    Updated(String),
    AlreadyPresent(String),
    Skipped,
    Missing,
    ManualSnippet {
        config_path: String,
        reason: ManualReason,
    },
    Error(ExitCode),
}

/// The config file that lists the rule pack.
struct ConfigTarget {
    path: PathBuf,
    /// The directory that the config must not link out of. An absolute
    /// `--config` inside the root or its Git work tree is checked from that
    /// directory. An absolute `--config` elsewhere is the caller's choice and
    /// has none. Discovery can stop at a config above the root, up to the
    /// repository root, so a discovered config is checked against its own
    /// directory.
    guard_root: Option<PathBuf>,
}

fn config_target(ctx: &RulePackContext<'_>) -> Option<ConfigTarget> {
    let Some(config_path) = ctx.config_path else {
        let path = fallow_engine::project_config::find_config_file(ctx.root)?;
        let guard_root = path.parent().map(std::path::Path::to_path_buf);
        return Some(ConfigTarget { path, guard_root });
    };
    Some(if config_path.is_absolute() {
        ConfigTarget {
            path: config_path.clone(),
            guard_root: absolute_config_guard_root(ctx.root, config_path),
        }
    } else {
        ConfigTarget {
            path: ctx.root.join(config_path),
            guard_root: Some(ctx.root.to_path_buf()),
        }
    })
}

/// The path from the config directory to `root`. The config loader reads the
/// `rulePacks` entries and the globs of a pack relative to that directory,
/// which can be above `root`.
fn path_below_config(root: &std::path::Path, target: Option<&ConfigTarget>) -> PathBuf {
    let Some(target) = target else {
        return PathBuf::new();
    };
    let base = fallow_config::config_path_base(root, &target.path);
    dunce::canonicalize(root)
        .ok()
        .and_then(|root| Some(root.strip_prefix(&base).ok()?.to_path_buf()))
        .unwrap_or_default()
}

fn update_config(
    ctx: &RulePackContext<'_>,
    target: ConfigTarget,
    config_entry: &str,
) -> ConfigUpdateResult {
    let ConfigTarget {
        path: config_path,
        guard_root,
    } = target;
    let config_display = root_relative(ctx.root, &config_path);
    if fallow_config::is_code_config_path(&config_path) {
        return ConfigUpdateResult::ManualSnippet {
            config_path: config_display,
            reason: ManualReason::SingleLine(
                "fallow never rewrites JavaScript or TypeScript code configs automatically"
                    .to_owned(),
            ),
        };
    }
    if let Some(guard_root) = guard_root
        && let Some(link) = fallow_io::path_guard::outside_link(&guard_root, &config_path)
    {
        let link = link.strip_prefix(&guard_root).unwrap_or(&link);
        let reason = refusal_message(&config_display, &link.display().to_string());
        return ConfigUpdateResult::ManualSnippet {
            config_path: config_display,
            reason: ManualReason::SingleLine(reason),
        };
    }
    match fallow_config::add_rule_pack_path(&config_path, config_entry) {
        Ok(true) => ConfigUpdateResult::Updated(config_display),
        Ok(false) => ConfigUpdateResult::AlreadyPresent(config_display),
        Err(ConfigWriteError::Io(err)) => ConfigUpdateResult::Error(emit_input_error(
            &format!(
                "failed to update config file '{}': {err}",
                config_path.display()
            ),
            ctx.output,
        )),
        Err(err @ ConfigWriteError::TomlParse(_)) => ConfigUpdateResult::ManualSnippet {
            config_path: config_display,
            reason: ManualReason::Diagnostic(err.to_string()),
        },
        Err(err) => ConfigUpdateResult::ManualSnippet {
            config_path: config_display,
            reason: ManualReason::SingleLine(err.to_string()),
        },
    }
}

/// The directory that an absolute `config_path` is checked from: the
/// ancestor of `config_path`, as written, that resolves to the project root,
/// or else to the top of the Git work tree that contains the root. `None`
/// when the config is in neither, or when the root cannot be resolved and no
/// ancestor matches it by text.
fn absolute_config_guard_root(
    root: &std::path::Path,
    config_path: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let canonical_root = dunce::canonicalize(root).ok();
    let checkout = canonical_root.as_deref().and_then(|canonical| {
        canonical
            .ancestors()
            .find(|dir| dir.join(".git").symlink_metadata().is_ok())
            .map(std::path::Path::to_path_buf)
    });
    let ancestors: Vec<&std::path::Path> = config_path.ancestors().skip(1).collect();
    let matching = |wanted: &std::path::Path| {
        ancestors
            .iter()
            .find(|dir| dunce::canonicalize(dir).is_ok_and(|real| real == wanted))
            .map(|dir| dir.to_path_buf())
    };
    canonical_root
        .as_deref()
        .and_then(matching)
        .or_else(|| checkout.as_deref().and_then(matching))
        .or_else(|| config_path.starts_with(root).then(|| root.to_path_buf()))
}

fn emit_result(ctx: &RulePackContext<'_>, result: &InitResult) -> ExitCode {
    if let ConfigUpdateResult::Error(code) = result.config {
        return code;
    }

    if matches!(ctx.output, OutputFormat::Json) {
        return emit_json_result(result, ctx.json_style);
    }

    emit_human_result(result);
    ExitCode::SUCCESS
}

fn emit_json_result(result: &InitResult, json_style: crate::json_style::JsonStyle) -> ExitCode {
    let (config_updated, config_path) = match &result.config {
        ConfigUpdateResult::Updated(path) => (true, Some(path.clone())),
        ConfigUpdateResult::AlreadyPresent(path)
        | ConfigUpdateResult::ManualSnippet {
            config_path: path, ..
        } => (false, Some(path.clone())),
        ConfigUpdateResult::Skipped
        | ConfigUpdateResult::Missing
        | ConfigUpdateResult::Error(_) => (false, None),
    };
    let output = fallow_output::RulePackInitOutput {
        pack_path: result.pack_path.clone(),
        template: result.template.clone(),
        rules: result.rules,
        config_updated,
        config_path,
    };
    crate::report::emit_kind_json(
        &output,
        "rule-pack-init",
        json_style,
        crate::exit_codes::EXIT_OK,
    )
}

fn emit_human_result(result: &InitResult) {
    crate::report::sink::textln!(
        "Created {} (template: {}, {} rule{})",
        result.pack_path,
        result.template,
        result.rules,
        crate::report::plural(result.rules)
    );
    match &result.config {
        ConfigUpdateResult::Updated(path) => {
            crate::report::sink::textln!(
                "Added \"{}\" to rulePacks in {path}",
                result.config_entry
            );
        }
        ConfigUpdateResult::AlreadyPresent(path) => {
            crate::report::sink::textln!(
                "rulePacks in {path} already includes \"{}\"",
                result.config_entry
            );
        }
        ConfigUpdateResult::Skipped => {
            outln!("Config update skipped (--no-config)");
            print_snippet(&result.config_entry);
        }
        ConfigUpdateResult::Missing => {
            outln!("No fallow config file found.");
            print_snippet(&result.config_entry);
        }
        ConfigUpdateResult::ManualSnippet {
            config_path,
            reason,
        } => {
            match reason {
                ManualReason::SingleLine(reason) => {
                    crate::report::sink::textln!("Could not update {config_path}: {reason}");
                }
                ManualReason::Diagnostic(diagnostic) => {
                    let mut lines = diagnostic.trim_end().lines();
                    if let Some(first) = lines.next() {
                        crate::report::sink::textln!("Could not update {config_path}: {first}");
                        for line in lines {
                            crate::report::sink::textln!("  {line}");
                        }
                    } else {
                        crate::report::sink::textln!("Could not update {config_path}");
                    }
                }
            }
            print_snippet(&result.config_entry);
        }
        ConfigUpdateResult::Error(_) => unreachable!("handled above"),
    }
    crate::report::sink::textln!("Next: fallow config rule-pack test {}", result.pack_path);
}

fn print_snippet(config_entry: &str) {
    outln!("Add this to your fallow config:");
    crate::report::sink::textln!("  \"rulePacks\": [\"{config_entry}\"]");
}

/// Refusal for a rule-pack template name that is not registered.
///
/// The template list is in hand at the refusal point, so a near miss names the
/// template the caller meant rather than making them re-read the list.
fn unknown_template_message(requested: &str) -> String {
    let names = super::templates::TEMPLATES.iter().map(|t| t.name);
    let suggestion = fallow_config::levenshtein::closest_match(requested, names)
        .map_or_else(String::new, |nearest| {
            format!(" (did you mean '{nearest}'?)")
        });
    format!(
        "unknown rule-pack template '{requested}'{suggestion}; available templates: {}",
        available_template_names()
    )
}

fn available_template_names() -> String {
    super::templates::TEMPLATES
        .iter()
        .map(|template| template.name)
        .collect::<Vec<_>>()
        .join(", ")
}

fn pack_relative_path(dir: &str, pack_name: &str) -> Result<std::path::PathBuf, String> {
    let dir = std::path::Path::new(dir);
    if dir.is_absolute() {
        return Err("rule-pack directory must be project-relative".to_string());
    }
    if dir
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("rule-pack directory must not contain '..'".to_string());
    }
    // The config entry holds no `.` segment, so it equals an entry that
    // names the same file.
    let dir: PathBuf = dir
        .components()
        .filter(|component| !matches!(component, std::path::Component::CurDir))
        .collect();
    Ok(dir.join(format!("{pack_name}.jsonc")))
}

fn path_to_config_string(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn root_relative(root: &std::path::Path, path: &std::path::Path) -> String {
    path.strip_prefix(root)
        .map_or_else(|_| path_to_config_string(path), path_to_config_string)
}

#[cfg(test)]
mod tests {
    use super::unknown_template_message;

    #[test]
    fn near_miss_template_names_the_template_the_caller_meant() {
        let message = unknown_template_message("starterr");
        assert!(
            message.contains("did you mean 'starter'?"),
            "near-miss template should be named: {message}"
        );
    }

    #[test]
    fn novel_template_stays_silent_rather_than_guessing() {
        let message = unknown_template_message("kubernetes");
        assert!(
            !message.contains("did you mean"),
            "a completely novel template must not get a misleading suggestion: {message}"
        );
        assert!(message.contains("available templates: "), "{message}");
    }

    #[test]
    fn malformed_toml_manual_snippet_keeps_caret_diagnostic_multiline() {
        let dir = tempfile::tempdir().expect("tempdir");
        let toml_path = dir.path().join("fallow.toml");
        std::fs::write(&toml_path, "rulePacks = [\"a\", \n").expect("write malformed toml");
        let err = fallow_config::add_rule_pack_path(&toml_path, "rules/starter.jsonc")
            .expect_err("malformed toml must fail");
        assert!(matches!(err, super::ConfigWriteError::TomlParse(_)));

        let result = super::InitResult {
            pack_path: "rules/starter.jsonc".to_owned(),
            template: "starter".to_owned(),
            rules: 1,
            config_entry: "rules/starter.jsonc".to_owned(),
            config: super::ConfigUpdateResult::ManualSnippet {
                config_path: "fallow.toml".to_owned(),
                reason: super::ManualReason::Diagnostic(err.to_string()),
            },
        };
        let (stdout, ()) = crate::report::sink::capture(|| super::emit_human_result(&result));
        assert!(
            !stdout.contains(r"\n"),
            "TOML diagnostic must stay multiline without literal \\n escapes:\n{stdout}"
        );
        assert!(
            stdout
                .lines()
                .any(|line| line.trim_start().starts_with('|') && line.contains('^')),
            "TOML diagnostic caret line must stay on its own line:\n{stdout}"
        );
    }
}
