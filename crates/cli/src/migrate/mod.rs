mod baseline;
mod config_files;
mod duplication;
mod jscpd;
mod jsonc;
mod knip;
mod knip_cycles;
mod knip_fields;
mod knip_regex;
mod knip_scoped;
#[cfg(test)]
mod knip_severity_tests;
mod knip_tables;
mod stylelint;
#[cfg(all(test, unix))]
mod symlink_tests;
#[cfg(test)]
mod tests;
mod toml_gen;
pub mod v4;
mod v4_support;

use std::path::Path;
use std::process::ExitCode;

pub use baseline::convert_dead_code_baseline;

use crate::exit_codes::exit_invalid_input;
use crate::setup_hooks::symlink_guard::{check_refusal_message, refusal_message};
use config_files::{TOOLS, skipped_file};
use jscpd::migrate_jscpd_with_patterns;
use jsonc::{generate_json, generate_jsonc};
use knip::migrate_knip;
use stylelint::migrate_stylelint;
use toml_gen::generate_toml;

/// A warning about a config field that could not be migrated.
#[derive(Debug)]
struct MigrationWarning {
    source: &'static str,
    field: String,
    message: String,
    suggestion: Option<String>,
}

impl std::fmt::Display for MigrationWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] `{}`: {}", self.source, self.field, self.message)?;
        if let Some(ref suggestion) = self.suggestion {
            write!(f, " (suggestion: {suggestion})")?;
        }
        Ok(())
    }
}

/// Result of migrating one or more source configs.
#[derive(Debug)]
struct MigrationResult {
    config: serde_json::Value,
    warnings: Vec<MigrationWarning>,
    sources: Vec<String>,
}

/// Output format selection for the generated fallow config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Json,
    Jsonc,
    Toml,
}

impl OutputFormat {
    #[expect(
        clippy::case_sensitive_file_extension_comparisons,
        reason = "config file extensions are always lowercase"
    )]
    fn pick(use_toml: bool, use_jsonc: bool, result: &MigrationResult) -> Self {
        if use_toml {
            return Self::Toml;
        }
        if use_jsonc {
            return Self::Jsonc;
        }
        if result
            .sources
            .iter()
            .any(|s| source_head(s).ends_with(".jsonc"))
        {
            Self::Jsonc
        } else {
            Self::Json
        }
    }

    fn filename(self) -> &'static str {
        match self {
            Self::Toml => "fallow.toml",
            Self::Jsonc => ".fallowrc.jsonc",
            Self::Json => ".fallowrc.json",
        }
    }
}

/// Run the migrate command.
///
/// Output format and filename are picked in priority order: `--toml` writes
/// `fallow.toml`, `--jsonc` writes `.fallowrc.jsonc`, otherwise the source
/// extension is mirrored (`knip.jsonc` produces `.fallowrc.jsonc`,
/// `knip.json` / `package.json` keys produce `.fallowrc.json`). The
/// generated JSONC content includes `//` comments either way; the `.jsonc`
/// extension exists so editors auto-detect JSON-with-comments syntax
/// highlighting.
pub fn run_migrate(
    root: &Path,
    use_toml: bool,
    use_jsonc: bool,
    dry_run: bool,
    from: Option<&Path>,
    report_format: fallow_config::OutputFormat,
) -> ExitCode {
    if let Some(result) = from.and_then(|path| baseline::from_file(root, path)) {
        return match result {
            Ok(json) => {
                errln!(
                    "Review the analysis settings before use. Missing settings use the defaults."
                );
                crate::report::sink::stdoutln!("{json}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                errln!("Error: {error}");
                exit_invalid_input()
            }
        };
    }
    if !dry_run && let Some(code) = reject_existing_fallow_config(root) {
        return code;
    }

    let result = from.map_or_else(
        || Ok(migrate_auto_detect(root)),
        |path| migrate_from_file(root, path),
    );

    let mut result = match result {
        Ok(r) => r,
        Err(e) => return emit_migrate_error(&format!("Error: {e}"), &e, report_format),
    };

    if result.sources.is_empty() {
        return emit_empty_migration_error(&result.warnings, report_format);
    }

    duplication::pin_duplication_mode(&mut result.config);
    let format = OutputFormat::pick(use_toml, use_jsonc, &result);
    let strict_json = dry_run
        && matches!(report_format, fallow_config::OutputFormat::Json)
        && !use_toml
        && !use_jsonc;
    let output_content = match render_migration_output(root, &result, format, strict_json) {
        Ok(content) => content,
        Err(code) => return code,
    };

    if dry_run {
        crate::report::sink::stdoutln!("{output_content}");
    } else if let Err(code) = write_migration_file(root, format.filename(), &output_content) {
        return code;
    }

    report_migration_outcome(&result);
    ExitCode::SUCCESS
}

fn emit_migrate_error(
    human_line: &str,
    json_message: &str,
    report_format: fallow_config::OutputFormat,
) -> ExitCode {
    if matches!(report_format, fallow_config::OutputFormat::Json) {
        return crate::error::emit_input_error(json_message, report_format);
    }
    errln!("{human_line}");
    exit_invalid_input()
}

fn emit_empty_migration_error(
    warnings: &[MigrationWarning],
    report_format: fallow_config::OutputFormat,
) -> ExitCode {
    // A skipped config (for example `knip.ts`) leaves a warning that
    // tells the user what to convert. Without it the run looks empty.
    let message = if warnings.is_empty() {
        "No knip, jscpd, or stylelint configuration found to migrate."
    } else {
        "No knip, jscpd, or stylelint configuration could be migrated."
    };
    if matches!(report_format, fallow_config::OutputFormat::Json) {
        use std::fmt::Write as _;
        let mut detail = message.to_owned();
        for warning in warnings {
            let _ = write!(detail, " {warning}");
        }
        return crate::error::emit_input_error(&detail, report_format);
    }
    errln!("{message}");
    if !warnings.is_empty() {
        report_warnings(warnings);
    }
    exit_invalid_input()
}

fn render_migration_output(
    root: &Path,
    result: &MigrationResult,
    format: OutputFormat,
    strict_json: bool,
) -> Result<String, ExitCode> {
    if strict_json {
        return Ok(generate_json(
            result,
            crate::init::has_local_schema_file(root),
        ));
    }
    match format {
        OutputFormat::Toml => generate_toml(result).map_err(|error| {
            errln!("Cannot write TOML. {error}. Use JSONC to keep the original values.");
            exit_invalid_input()
        }),
        OutputFormat::Jsonc | OutputFormat::Json => Ok(generate_jsonc(
            result,
            crate::init::has_local_schema_file(root),
        )),
    }
}

fn write_migration_file(root: &Path, filename: &str, content: &str) -> Result<(), ExitCode> {
    let output_path = root.join(filename);
    if let Some(link) = fallow_io::path_guard::outside_link(root, &output_path) {
        let link = link.strip_prefix(root).unwrap_or(&link);
        errln!(
            "Error: {}",
            refusal_message(filename, &link.display().to_string())
        );
        return Err(exit_invalid_input());
    }
    if let Err(e) = std::fs::write(&output_path, content) {
        errln!("Error: failed to write {filename}: {e}");
        return Err(exit_invalid_input());
    }
    errln!("Created {filename}");
    Ok(())
}

/// Reject the migration when a Fallow config already exists at `root`.
/// Return the exit code to stop the migration.
fn reject_existing_fallow_config(root: &Path) -> Option<ExitCode> {
    let existing_names = [
        ".fallowrc.json",
        ".fallowrc.jsonc",
        "fallow.toml",
        ".fallow.toml",
    ];
    // The link check comes before the exists check, so a link out of the
    // project gets the same answer whether its target exists or not.
    for name in &existing_names {
        if let Some(link) = fallow_io::path_guard::outside_link(root, &root.join(name)) {
            let link = link.strip_prefix(root).unwrap_or(&link);
            errln!(
                "Error: {}",
                check_refusal_message(name, &link.display().to_string())
            );
            return Some(exit_invalid_input());
        }
        if root.join(name).exists() {
            errln!("Error: {name} already exists. Remove it first or use --dry-run to preview.");
            return Some(exit_invalid_input());
        }
    }
    None
}

/// Scope difference between knip's `ignore` and fallow's `ignoreFindings`.
/// knip suppresses every finding whose file path matches, including
/// dependency and manifest findings; `ignoreFindings` only hides findings that
/// a matching source file owns. Printed for every knip migration, not only
/// when `ignore` was present, so the narrower semantics are stated before a
/// user reaches for the key.
const KNIP_IGNORE_SCOPE_NOTE: &str = "\
Note: knip's ignore also suppresses dependency and manifest issues by file
path; fallow's ignoreFindings never hides manifest-owned findings such as
unused dependencies.
https://fallow.tools/docs/migration/from-knip/";

/// Caveat that knip and fallow match globs with different engines.
const KNIP_GLOB_ENGINE_NOTE: &str = "\
Note: knip and fallow use different glob engines; verify migrated entry /
ignoreFindings with `fallow dead-code` before relying on CI.
https://fallow.tools/docs/migration/from-knip/";

/// The migration page of the user docs.
const KNIP_MIGRATION_DOCS_URL: &str = "https://fallow.tools/docs/migration/from-knip/";

/// The head of the note that names the rules that the migration sets to
/// `error`. The rule names and the docs link follow.
const KNIP_SEVERITY_NOTE: &str = "\
Note: the migrated config sets these rules to `error`, because knip reports
their rules as errors. The fallow default for them is `warn`, and a
warning does not fail a run.";

/// Print the migrated-sources list, migration warnings, the knip
/// glob-engine caveat, the knip ignore-scope note, and the severity note
/// after a successful migration.
fn report_migration_outcome(result: &MigrationResult) {
    for source in &result.sources {
        errln!("Migrated from: {}", source_head(source));
    }

    report_warnings(&result.warnings);

    if should_emit_glob_caveat(result) {
        errln!();
        errln!("{KNIP_GLOB_ENGINE_NOTE}");
    }

    if knip_contributed(result) {
        errln!();
        errln!("{KNIP_IGNORE_SCOPE_NOTE}");
    }

    if let Some(note) = severity_note(result) {
        errln!();
        errln!("{note}");
    }
}

/// The note that names the rules that the migrated config sets to `error`
/// although their fallow default is `warn`. `None` when knip did not
/// contribute or when the config has no such rule.
fn severity_note(result: &MigrationResult) -> Option<String> {
    if !knip_contributed(result) {
        return None;
    }
    let rules = knip_fields::error_rules_with_warn_default(&result.config);
    if rules.is_empty() {
        return None;
    }
    Some(format!(
        "{KNIP_SEVERITY_NOTE}\n  {}\n{KNIP_MIGRATION_DOCS_URL}",
        rules.join(", ")
    ))
}

/// Print the migration warnings to stderr under a counted header.
fn report_warnings(warnings: &[MigrationWarning]) {
    if warnings.is_empty() {
        return;
    }
    let count = warnings.len();
    let header = if count == 1 { "Warning" } else { "Warnings" };
    errln!();
    errln!("{header} ({count}):");
    for warning in warnings {
        errln!("  {warning}");
    }
}

/// Keep the first readable file for each tool and any applicable manifest keys.
fn migrate_auto_detect(root: &Path) -> MigrationResult {
    let mut warnings = Vec::new();
    let path = root.join("package.json");
    let mut package = serde_json::Map::new();
    if detected_file_readable(root, &path, "package.json", &mut warnings) {
        match read_package_json(Some(root), &path) {
            Ok(keys) => package = keys,
            Err(message) => warnings.push(skipped_file("package.json", "package.json", message)),
        }
    }
    migrate_tools(root, None, package, warnings)
}

/// An explicit manifest limits the migration to the keys in that file.
fn migrate_tools(
    root: &Path,
    manifest: Option<&Path>,
    mut package: serde_json::Map<String, serde_json::Value>,
    mut warnings: Vec<MigrationWarning>,
) -> MigrationResult {
    let mut config = serde_json::Map::new();
    let mut sources = Vec::new();
    let mut embedded = Vec::new();
    let path = manifest.unwrap_or_else(|| Path::new("package.json"));
    for tool in TOOLS {
        let file = match manifest {
            Some(_) => None,
            None => tool.read_first_file(root, &mut warnings),
        };
        let mut key = if file.is_none() || tool.source == "knip" {
            package.remove(tool.source)
        } else {
            None
        };
        if key.as_ref().is_some_and(|value| !value.is_object()) {
            warnings.push(skipped_file(
                tool.source,
                &path.display().to_string(),
                format!("Expected a config object in the `{}` key.", tool.source),
            ));
            key = None;
        }
        let value = if let Some((name, mut value)) = file {
            sources.push(name.to_owned());
            if let Some(serde_json::Value::Object(defaults)) = key
                && merge_knip_defaults(&mut value, defaults)
            {
                embedded.push(format!("{} (knip key)", path.display()));
            }
            value
        } else if let Some(value) = key {
            embedded.push(format!("{} ({} key)", path.display(), tool.source));
            value
        } else {
            continue;
        };
        (tool.migrate)(root, &value, &mut config, &mut warnings);
    }
    sources.extend(embedded);
    MigrationResult {
        config: serde_json::Value::Object(config),
        warnings,
        sources,
    }
}

/// Knip replaces each top-level key from the manifest with the value from the file.
fn merge_knip_defaults(
    file: &mut serde_json::Value,
    defaults: serde_json::Map<String, serde_json::Value>,
) -> bool {
    let Some(settings) = file.as_object_mut() else {
        return false;
    };
    let original_len = settings.len();
    for (name, value) in defaults {
        settings.entry(name).or_insert(value);
    }
    settings.len() != original_len
}

/// Read the file that the user specified.
fn migrate_from_file(root: &Path, path: &Path) -> Result<MigrationResult, String> {
    if !path.exists() {
        return Err(format!("config file not found: {}", path.display()));
    }

    let mut config = serde_json::Map::new();
    let mut warnings = Vec::new();
    let mut sources = Vec::new();

    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();

    if matches!(
        filename,
        ".fallowrc.json" | ".fallowrc.jsonc" | "fallow.toml" | ".fallow.toml"
    ) {
        return Err(fallow_types::MIGRATE_V4_HINT.into());
    }
    if let Some(tool) = TOOLS.iter().find(|tool| filename.contains(tool.source)) {
        let value = tool.read(None, path)?;
        (tool.migrate)(root, &value, &mut config, &mut warnings);
        sources.push(path.display().to_string());
    } else if filename == "package.json" {
        let package = read_package_json(None, path)?;
        let result = migrate_tools(root, Some(path), package, warnings);
        if result.sources.is_empty() && result.warnings.is_empty() {
            return Err(format!(
                "no knip, jscpd, or stylelint configuration found in {}",
                path.display()
            ));
        }
        return Ok(result);
    } else {
        migrate_unnamed_config_file(root, path, &mut config, &mut warnings, &mut sources)?;
    }

    Ok(MigrationResult {
        config: serde_json::Value::Object(config),
        warnings,
        sources,
    })
}

fn read_package_json(
    root: Option<&Path>,
    path: &Path,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let content = read_config_text(root, path)?;
    serde_json::from_str(&content)
        .map_err(|e| format!("failed to parse {}: {e}", source_path(root, path).display()))
}

/// Migrate a config file whose name does not reveal its tool by sniffing
/// distinctive knip / jscpd / stylelint keys in its contents.
fn migrate_unnamed_config_file(
    root: &Path,
    path: &Path,
    config: &mut serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
    sources: &mut Vec<String>,
) -> Result<(), String> {
    let value = load_json_or_jsonc(None, path)?;
    if value.get("minTokens").is_some()
        || value.get("minLines").is_some()
        || value.get("threshold").is_some()
        || value.get("mode").is_some()
    {
        let live = v4::config::V3TestPatterns::matching_in(root);
        migrate_jscpd_with_patterns(&value, config, warnings, live);
        sources.push(format!("{} (jscpd config)", path.display()));
    } else if stylelint::recognizes_config(&value) {
        migrate_stylelint(&value, config, warnings);
        sources.push(format!("{} (stylelint config)", path.display()));
    } else if value.get("entry").is_some()
        || value.get("ignore").is_some()
        || value.get("rules").is_some()
        || value.get("project").is_some()
        || value.get("ignoreDependencies").is_some()
        || value.get("ignoreUnresolved").is_some()
        || value.get("ignoreExportsUsedInFile").is_some()
    {
        migrate_knip(&value, config, warnings);
        sources.push(format!("{} (knip config)", path.display()));
    } else {
        return Err(format!(
            "could not determine config format for {}",
            path.display()
        ));
    }
    Ok(())
}

/// The read scope base of the project at `root`.
fn read_scope_base(root: &Path) -> std::path::PathBuf {
    fallow_config::project_scope_base(root)
}

/// Whether migrate can read the detected config file `path` under `root`. A
/// file that resolves outside the read scope of the project (see
/// [`fallow_io::read_scope`]), or that is not a regular file, is skipped
/// with a warning, and the run goes on with the other files.
fn detected_file_readable(
    root: &Path,
    path: &Path,
    source: &'static str,
    warnings: &mut Vec<MigrationWarning>,
) -> bool {
    if path
        .symlink_metadata()
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        return false;
    }
    let base = read_scope_base(root);
    if path.is_file() && fallow_io::read_guard::is_inside_root(&base, path) {
        return true;
    }
    let name = path.strip_prefix(root).unwrap_or(path);
    warnings.push(MigrationWarning {
        source,
        field: name.display().to_string(),
        message: format!(
            "skipped {}: it is not a regular file inside the project",
            name.display()
        ),
        suggestion: None,
    });
    false
}

fn source_path<'a>(root: Option<&Path>, path: &'a Path) -> &'a Path {
    root.and_then(|base| path.strip_prefix(base).ok())
        .unwrap_or(path)
}

/// Read a config file. A file that migrate detects under `root` must resolve
/// inside the read scope of the project. A file that the user names has no root. Each file must be a
/// regular file of a bounded size.
fn read_config_text(root: Option<&Path>, path: &Path) -> Result<String, String> {
    let max = fallow_io::read_guard::DEFAULT_MAX_READ_BYTES;
    match root {
        Some(root) => {
            let base = read_scope_base(root);
            fallow_io::read_guard::read_to_string_inside(&base, path, max)
        }
        None => fallow_io::read_guard::read_to_string_bounded(path, max),
    }
    .map_err(|e| format!("failed to read {}: {e}", source_path(root, path).display()))
}

/// Load a JSON or JSONC file, accepting comments and trailing commas.
fn load_json_or_jsonc(root: Option<&Path>, path: &Path) -> Result<serde_json::Value, String> {
    let content = read_config_text(root, path)?;

    // knip, jscpd and stylelint configs are foreign files, but fallow reads
    // them with the same JSONC dialect it accepts for its own config, so the
    // catalogue lives once in `fallow_config::jsonc`.
    fallow_config::jsonc::parse_to_value::<serde_json::Value>(&content)
        .map_err(|e| format!("failed to parse {}: {e}", source_path(root, path).display()))
}

/// Strip any trailing ` (...)` suffix from a `MigrationResult.sources` entry,
/// returning the original filename / path portion. The migrator appends
/// `" (knip key)"`, `" (jscpd key)"`, `" (knip config)"`, or `" (jscpd config)"`
/// to a source so downstream predicates can detect tool provenance, but
/// extension-matching predicates (`OutputFormat::pick`'s `.jsonc` auto-mirror)
/// and user-facing output must see the original filename. Uses `rsplit_once`
/// so a project path containing its own ` (...)` segment (e.g.
/// `/path/to/react (v18)/knip.jsonc`) is preserved correctly; the closing-paren
/// guard rejects accidental matches on unbalanced text. See issue #457.
fn source_head(s: &str) -> &str {
    if let Some((head, tail)) = s.rsplit_once(" (")
        && tail.ends_with(')')
    {
        return head;
    }
    s
}

/// The source of a `MigrationResult.sources` entry for a one-line comment.
/// A path can hold a line break, which ends the comment, or a control
/// character, which a TOML comment does not allow. Each of them except a tab
/// is written as an escape.
fn source_label(s: &str) -> String {
    use std::fmt::Write as _;

    let mut label = String::new();
    for ch in source_head(s).chars() {
        match ch {
            '\r' => label.push_str("\\r"),
            '\n' => label.push_str("\\n"),
            '\t' => label.push(ch),
            _ if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') => {
                let _ = write!(label, "\\u{{{:04X}}}", u32::from(ch));
            }
            _ => label.push(ch),
        }
    }
    label
}

/// Whether a knip config contributed to the migration result.
fn knip_contributed(result: &MigrationResult) -> bool {
    result.sources.iter().any(|s| s.contains("knip"))
}

/// Decide whether the migrate command should print a glob-semantics caveat
/// after the warnings block. Emitted only when knip contributed to the
/// migration AND the resulting config carries `entry` or `ignoreFindings`,
/// since those are the only fields where knip's glob engine and fallow's
/// `globset` can diverge. See issue #457.
fn should_emit_glob_caveat(result: &MigrationResult) -> bool {
    if !knip_contributed(result) {
        return false;
    }
    let Some(obj) = result.config.as_object() else {
        return false;
    };
    obj.contains_key("entry") || obj.contains_key("ignoreFindings")
}

/// Extract a string-or-array field as a `Vec<String>`.
fn string_or_array(value: &serde_json::Value) -> Vec<String> {
    match value {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Array(arr) => arr
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
        _ => vec![],
    }
}
