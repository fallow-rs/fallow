mod baseline;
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

    let result = from.map_or_else(|| migrate_auto_detect(root), migrate_from_file);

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
        return crate::error::emit_input_error(message, report_format);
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

/// Auto-detect and migrate from knip, jscpd, and/or stylelint configs in the given root.
fn migrate_auto_detect(root: &Path) -> Result<MigrationResult, String> {
    let mut config = serde_json::Map::new();
    let mut warnings = Vec::new();
    let mut sources = Vec::new();

    migrate_first_knip_file(root, &mut config, &mut warnings, &mut sources)?;

    let found_knip_file = !sources.is_empty();
    let mut found_jscpd_file = false;
    let jscpd_path = root.join(".jscpd.json");
    if jscpd_path.exists() && detected_file_readable(root, &jscpd_path, "jscpd", &mut warnings) {
        let jscpd_value = load_json_or_jsonc(Some(root), &jscpd_path)?;
        migrate_jscpd_with_patterns(
            &jscpd_value,
            &mut config,
            &mut warnings,
            v4::config::V3TestPatterns::matching_in(root),
        );
        sources.push(".jscpd.json".to_string());
        found_jscpd_file = true;
    }

    migrate_first_stylelint_file(root, &mut config, &mut warnings, &mut sources)?;

    let package_needs = PackageJsonMigrationNeeds {
        knip: !found_knip_file,
        jscpd: !found_jscpd_file,
        stylelint: !sources.iter().any(|source| source.contains("stylelint")),
    };
    if package_needs.any() {
        migrate_package_json_keys(
            root,
            package_needs,
            &mut config,
            &mut warnings,
            &mut sources,
        )?;
    }

    Ok(MigrationResult {
        config: serde_json::Value::Object(config),
        warnings,
        sources,
    })
}

/// Find and migrate the first standalone knip config file under `root`.
/// A `.ts` config is recorded as an unparseable warning and skipped.
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "JS/TS extensions are always lowercase"
)]
fn migrate_first_knip_file(
    root: &Path,
    config: &mut serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
    sources: &mut Vec<String>,
) -> Result<(), String> {
    let knip_files = [
        "knip.json",
        "knip.jsonc",
        ".knip.json",
        ".knip.jsonc",
        "knip.ts",
        "knip.config.ts",
    ];

    for name in &knip_files {
        let path = root.join(name);
        if path.exists() && detected_file_readable(root, &path, "knip", warnings) {
            if name.ends_with(".ts") {
                warnings.push(MigrationWarning {
                    source: "knip",
                    field: name.to_string(),
                    message: format!(
                        "TypeScript config files ({name}) cannot be parsed. \
                         Convert to knip.json first, then re-run migrate."
                    ),
                    suggestion: None,
                });
                continue;
            }
            let knip_value = load_json_or_jsonc(Some(root), &path)?;
            migrate_knip(&knip_value, config, warnings);
            sources.push(name.to_string());
            break; // Only use the first knip config found
        }
    }
    Ok(())
}

/// Find and migrate the first standalone Stylelint config under `root`.
fn migrate_first_stylelint_file(
    root: &Path,
    config: &mut serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
    sources: &mut Vec<String>,
) -> Result<(), String> {
    let stylelint_files = [
        ".stylelintrc",
        ".stylelintrc.json",
        ".stylelintrc.jsonc",
        "stylelint.config.js",
        "stylelint.config.cjs",
        "stylelint.config.mjs",
    ];

    for name in &stylelint_files {
        let path = root.join(name);
        if path.exists() && detected_file_readable(root, &path, "stylelint", warnings) {
            let stylelint_value = load_stylelint_config(Some(root), &path)?;
            migrate_stylelint(&stylelint_value, config, warnings);
            sources.push(name.to_string());
            break;
        }
    }
    Ok(())
}

/// Migrate the `knip` / `jscpd` / `stylelint` keys embedded in `package.json` when no
/// standalone config supplied them.
#[derive(Clone, Copy)]
struct PackageJsonMigrationNeeds {
    knip: bool,
    jscpd: bool,
    stylelint: bool,
}

impl PackageJsonMigrationNeeds {
    const fn any(self) -> bool {
        self.knip || self.jscpd || self.stylelint
    }
}

fn migrate_package_json_keys(
    root: &Path,
    needs: PackageJsonMigrationNeeds,
    config: &mut serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
    sources: &mut Vec<String>,
) -> Result<(), String> {
    let pkg_path = root.join("package.json");
    if !pkg_path.exists() || !detected_file_readable(root, &pkg_path, "package.json", warnings) {
        return Ok(());
    }
    let pkg_content = read_config_text(Some(root), &pkg_path)?;
    let pkg_value: serde_json::Value = serde_json::from_str(&pkg_content)
        .map_err(|e| format!("failed to parse package.json: {e}"))?;
    if needs.knip
        && let Some(knip_config) = pkg_value.get("knip")
    {
        migrate_knip(knip_config, config, warnings);
        sources.push("package.json (knip key)".to_string());
    }
    if needs.jscpd
        && let Some(jscpd_config) = pkg_value.get("jscpd")
    {
        migrate_jscpd_with_patterns(
            jscpd_config,
            config,
            warnings,
            v4::config::V3TestPatterns::matching_in(root),
        );
        sources.push("package.json (jscpd key)".to_string());
    }
    if needs.stylelint
        && let Some(stylelint_config) = pkg_value.get("stylelint")
    {
        migrate_stylelint(stylelint_config, config, warnings);
        sources.push("package.json (stylelint key)".to_string());
    }
    Ok(())
}

/// Migrate from a specific config file.
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "JS/TS extensions are always lowercase"
)]
fn migrate_from_file(path: &Path) -> Result<MigrationResult, String> {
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
    if filename.contains("knip") {
        if filename.ends_with(".ts") {
            return Err(format!(
                "TypeScript config files ({filename}) cannot be parsed. \
                 Convert to knip.json first, then re-run migrate."
            ));
        }
        let knip_value = load_json_or_jsonc(None, path)?;
        migrate_knip(&knip_value, &mut config, &mut warnings);
        sources.push(path.display().to_string());
    } else if filename.contains("jscpd") {
        let jscpd_value = load_json_or_jsonc(None, path)?;
        let live = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map_or_else(
                v4::config::V3TestPatterns::all,
                v4::config::V3TestPatterns::matching_in,
            );
        migrate_jscpd_with_patterns(&jscpd_value, &mut config, &mut warnings, live);
        sources.push(path.display().to_string());
    } else if filename.contains("stylelint") || filename.starts_with(".stylelintrc") {
        let stylelint_value = load_stylelint_config(None, path)?;
        migrate_stylelint(&stylelint_value, &mut config, &mut warnings);
        sources.push(path.display().to_string());
    } else if filename == "package.json" {
        migrate_package_json_file(path, &mut config, &mut warnings, &mut sources)?;
    } else {
        migrate_unnamed_config_file(path, &mut config, &mut warnings, &mut sources)?;
    }

    Ok(MigrationResult {
        config: serde_json::Value::Object(config),
        warnings,
        sources,
    })
}

/// Migrate the `knip` / `jscpd` / `stylelint` keys from an explicitly named `package.json`.
fn migrate_package_json_file(
    path: &Path,
    config: &mut serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
    sources: &mut Vec<String>,
) -> Result<(), String> {
    let content = read_config_text(None, path)?;
    let pkg_value: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| format!("failed to parse {}: {e}", path.display()))?;
    if let Some(knip_config) = pkg_value.get("knip") {
        migrate_knip(knip_config, config, warnings);
        sources.push(format!("{} (knip key)", path.display()));
    }
    if let Some(jscpd_config) = pkg_value.get("jscpd") {
        let live = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map_or_else(
                v4::config::V3TestPatterns::all,
                v4::config::V3TestPatterns::matching_in,
            );
        migrate_jscpd_with_patterns(jscpd_config, config, warnings, live);
        sources.push(format!("{} (jscpd key)", path.display()));
    }
    if let Some(stylelint_config) = pkg_value.get("stylelint") {
        migrate_stylelint(stylelint_config, config, warnings);
        sources.push(format!("{} (stylelint key)", path.display()));
    }
    if sources.is_empty() {
        return Err(format!(
            "no knip, jscpd, or stylelint configuration found in {}",
            path.display()
        ));
    }
    Ok(())
}

/// Migrate a config file whose name does not reveal its tool by sniffing
/// distinctive knip / jscpd / stylelint keys in its contents.
fn migrate_unnamed_config_file(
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
        let live = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map_or_else(
                v4::config::V3TestPatterns::all,
                v4::config::V3TestPatterns::matching_in,
            );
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
    .map_err(|e| format!("failed to read {}: {e}", path.display()))
}

/// Load a JSON or JSONC file, accepting comments and trailing commas.
fn load_json_or_jsonc(root: Option<&Path>, path: &Path) -> Result<serde_json::Value, String> {
    let content = read_config_text(root, path)?;

    // knip, jscpd and stylelint configs are foreign files, but fallow reads
    // them with the same JSONC dialect it accepts for its own config, so the
    // catalogue lives once in `fallow_config::jsonc`.
    fallow_config::jsonc::parse_to_value::<serde_json::Value>(&content)
        .map_err(|e| format!("failed to parse {}: {e}", path.display()))
}

#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "config file extensions are always lowercase"
)]
fn load_stylelint_config(root: Option<&Path>, path: &Path) -> Result<serde_json::Value, String> {
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if filename.ends_with(".js") || filename.ends_with(".cjs") || filename.ends_with(".mjs") {
        return load_stylelint_js_config(root, path);
    }
    load_json_or_jsonc(root, path)
}

fn load_stylelint_js_config(root: Option<&Path>, path: &Path) -> Result<serde_json::Value, String> {
    let content = read_config_text(root, path)?;
    let Some(start) = content.find('{') else {
        return Err(format!(
            "failed to parse {}: no object literal found",
            path.display()
        ));
    };
    let Some(end) = content.rfind('}') else {
        return Err(format!(
            "failed to parse {}: no object literal end found",
            path.display()
        ));
    };
    if start >= end {
        return Err(format!(
            "failed to parse {}: invalid object literal",
            path.display()
        ));
    }
    let object = &content[start..=end];
    jsonc_parser::parse_to_serde_value(
        object,
        &jsonc_parser::ParseOptions {
            allow_comments: true,
            allow_loose_object_property_names: true,
            allow_trailing_commas: true,
            allow_missing_commas: false,
            allow_single_quoted_strings: true,
            allow_hexadecimal_numbers: false,
            allow_unary_plus_numbers: false,
            allow_bare_decimal_point_numbers: false,
            allow_extended_string_escapes: false,
            allow_non_finite_numbers: false,
        },
    )
    .map_err(|e| format!("failed to parse {}: {e}", path.display()))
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
