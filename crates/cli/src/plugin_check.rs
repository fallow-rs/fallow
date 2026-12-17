//! `fallow plugin-check`: a read-only dry-run that surfaces, as structured JSON,
//! what each external plugin actually does, so an agent authoring a
//! `fallow-plugin-*.jsonc` can verify it (write -> run -> observe -> fix)
//! without parsing stderr `tracing::warn!` noise.
//!
//! For every external plugin in the resolved config it reports whether the
//! plugin ACTIVATED (the agent's #1 failure is a plugin whose detection does
//! not match, which was previously silent), and for active plugins with
//! `manifestEntries` the per-rule report from `check_manifest_entries`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::report::colorize::Colorize;
use fallow_config::{ExternalPluginDef, OutputFormat, PackageJson, PluginDetection};
use serde_json::{Value, json};

use fallow_engine::plugins::{
    CheckWarning, RuleReport, WarningKind, check_manifest_entries, is_external_plugin_active,
    workspace_activation_dependencies,
};

use crate::error::emit_input_error;

/// Caveat surfaced at the JSON root: `path_exists` is a filesystem check, not a
/// reachability proof (the command deliberately skips the discovery walk to stay
/// fast on large repos).
const NOTE: &str = "path_exists reports whether a file matches the seeded glob on disk. \
    false means the entry is definitely broken; true is necessary but NOT sufficient \
    (it does not prove the entry became reachable, since discovery still filters \
    gitignored and wrong-extension files).";

/// Run the `plugin-check` command.
pub fn run_plugin_check(dispatch: &crate::DispatchContext<'_>) -> ExitCode {
    let (output, json_style) = (dispatch.output, dispatch.json_style);
    // The command printed no `loaded config` line before it resolved a run.
    let run = match (crate::DispatchContext {
        quiet: true,
        ..*dispatch
    })
    .resolve_run()
    {
        Ok(run) => run,
        Err(code) => return code,
    };
    crate::cli_startup::warn_production_env(
        dispatch.run_inputs,
        &run,
        dispatch.quiet,
        "plugin-check",
    );
    let doc = match build_plugin_check_doc(dispatch.root, &run) {
        Ok(doc) => doc,
        Err(e) => return emit_input_error(&e, output),
    };
    if matches!(output, OutputFormat::Human) {
        print_human(&doc);
        return ExitCode::SUCCESS;
    }
    match render_plugin_check_json(&doc, json_style) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => crate::error::emit_input_error_with_style(
            &format!("failed to serialize plugin-check: {e}"),
            output,
            json_style,
        ),
    }
}

fn render_plugin_check_json(
    doc: &Value,
    json_style: crate::json_style::JsonStyle,
) -> Result<String, serde_json::Error> {
    json_style.serialize(doc)
}

/// Build the `plugin-check` JSON document (pure, no output side effects).
fn build_plugin_check_doc(
    root: &Path,
    run: &fallow_engine::resolved_run::ResolvedRun,
) -> Result<Value, String> {
    // Canonicalize so a `..`-relative root does not make every seeded entry fail
    // the under-root check (main.rs already canonicalizes `--root`, but a
    // programmatic caller might not).
    let canonical = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let root = canonical.as_path();
    let dead_code = crate::cli_production::runnable(run, fallow_config::PlannedAnalysis::DeadCode)
        .ok_or_else(|| "the run skips the dead-code analysis".to_owned())?;
    // The resolved config leaves out a plugin with a glob that leaves the
    // root, but this command exists to report such a plugin.
    let external = run.declared_external_plugins();

    let packages = plugin_packages(root, dead_code.config())?;
    let ignore_workspaces = dead_code.config().ignore_workspaces.snapshot_for(root);
    let mut plugins: Vec<Value> = external
        .iter()
        .map(|ext| plugin_value(ext, &packages, root, &ignore_workspaces))
        .collect();
    plugins.sort_by(|a, b| plugin_name(a).cmp(plugin_name(b)));

    Ok(json!({
        "kind": "plugin-check",
        "schema_version": "1",
        "note": NOTE,
        "plugins": plugins,
    }))
}

fn plugin_name(plugin: &Value) -> &str {
    plugin.get("name").and_then(Value::as_str).unwrap_or("")
}

/// One package that runs plugins: the project root or a workspace.
struct PluginPackage {
    /// The package folder relative to the project root, `.` for the root.
    label: String,
    dir: PathBuf,
    dependencies: Vec<String>,
}

/// The packages that run external plugins, each with the dependencies that
/// activate them, in the order of the analysis: the root, then each
/// workspace by path. The analysis skips a package whose `package.json` does
/// not load, so the check skips it too. A workspace counts its own
/// dependencies and each root dependency that one of its scripts calls.
/// Detection's file-existence fallback gets no discovered files, so the
/// check needs no full discovery walk.
fn plugin_packages(
    root: &Path,
    config: &fallow_config::ResolvedConfig,
) -> Result<Vec<PluginPackage>, String> {
    let root_pkg = fallow_config::load_dir_package_json(root);
    let root_dependencies = root_pkg
        .as_ref()
        .map(PackageJson::all_dependency_names)
        .unwrap_or_default();
    let mut packages: Vec<PluginPackage> = root_pkg
        .map(|_| PluginPackage {
            label: ".".to_owned(),
            dir: root.to_path_buf(),
            dependencies: root_dependencies.clone(),
        })
        .into_iter()
        .collect();
    let (mut workspaces, _) =
        fallow_engine::discover::discover_workspace_packages_for_config(root, config)
            .map_err(|error| error.to_string())?;
    workspaces.sort_by(|a, b| a.root.cmp(&b.root));
    for ws in workspaces.into_iter().filter(|ws| ws.root != root) {
        let Some(pkg) = fallow_config::load_dir_package_json(&ws.root) else {
            continue;
        };
        let dependencies = workspace_activation_dependencies(
            &pkg,
            &ws.root,
            root,
            &root_dependencies,
            config.production,
        );
        packages.push(PluginPackage {
            label: ws
                .root
                .strip_prefix(root)
                .unwrap_or(&ws.root)
                .to_string_lossy()
                .replace('\\', "/"),
            dir: ws.root,
            dependencies,
        });
    }
    Ok(packages)
}

/// Put `package` before each path of a rule report, so every path in the
/// output is relative to the project root.
fn root_relative_rule(mut rule: Value, package: &str) -> Value {
    if package == "." {
        return rule;
    }
    let join = |value: &mut Value| {
        if let Some(path) = value.as_str() {
            *value = json!(format!("{package}/{path}"));
        }
    };
    if let Some(paths) = rule["manifests_matched"].as_array_mut() {
        paths.iter_mut().for_each(join);
    }
    if let Some(matched) = rule["matched"].as_array_mut() {
        for manifest in matched {
            join(&mut manifest["path"]);
            if let Some(seeded) = manifest["seeded"].as_array_mut() {
                for entry in seeded {
                    join(&mut entry["path"]);
                }
            }
        }
    }
    if let Some(warnings) = rule["warnings"].as_array_mut() {
        for warning in warnings {
            for slot in ["manifest", "entry"] {
                if let Some(value) = warning.get_mut(slot) {
                    join(value);
                }
            }
        }
    }
    rule["package"] = json!(package);
    rule
}

/// Build the JSON for one external plugin.
fn plugin_value(
    ext: &ExternalPluginDef,
    packages: &[PluginPackage],
    project_root: &Path,
    ignore_workspaces: &fallow_config::BoundIgnoreWorkspacesSnapshot,
) -> Value {
    // The globs of a plugin that fails validation can reach outside the
    // project, so its detection is not evaluated.
    if let Err(errors) = ext.validate_user_globs() {
        let messages: Vec<String> = errors.iter().map(ToString::to_string).collect();
        return json!({
            "name": ext.name,
            "active": false,
            "activation_requirement": format!("fix the invalid globs: {}", messages.join("; ")),
        });
    }
    let active: Vec<&PluginPackage> = packages
        .iter()
        .filter(|package| is_external_plugin_active(ext, &package.dependencies, &package.dir, &[]))
        .collect();
    if active.is_empty() {
        return json!({
            "name": ext.name,
            "active": false,
            "activation_requirement": activation_requirement(ext),
        });
    }
    let rules: Vec<Value> = active
        .iter()
        .flat_map(|package| {
            check_manifest_entries(ext, &package.dir, Some((project_root, ignore_workspaces)))
                .iter()
                .map(|report| root_relative_rule(rule_value(report, &package.dir), &package.label))
                .collect::<Vec<_>>()
        })
        .collect();
    json!({
        "name": ext.name,
        "active": true,
        "active_in": active.iter().map(|package| package.label.as_str()).collect::<Vec<_>>(),
        "manifest_rules": rules,
    })
}

/// Build the JSON for one `manifestEntries` rule report, enriching each seeded
/// entry with `path_exists` and appending the check-only `seeded-paths-missing`
/// warning when a rule seeded entries but none exist on disk.
fn rule_value(report: &RuleReport, root: &Path) -> Value {
    let mut any_seeded = false;
    let mut any_exists = false;
    let matched: Vec<Value> = report
        .matched
        .iter()
        .map(|manifest| {
            let seeded: Vec<Value> = manifest
                .seeded
                .iter()
                .map(|entry| {
                    let exists = entry_path_exists(root, entry);
                    any_seeded = true;
                    any_exists |= exists;
                    json!({ "path": entry, "path_exists": exists })
                })
                .collect();
            json!({
                "path": manifest.path,
                "when_passed": manifest.when_passed,
                "seeded": seeded,
            })
        })
        .collect();

    let mut warnings: Vec<Value> = report.warnings.iter().map(warning_value).collect();
    if any_seeded && !any_exists {
        warnings.push(warning_value(&CheckWarning {
            kind: WarningKind::SeededPathsMissing,
            glob: Some(report.manifests.clone()),
            field_path: None,
            manifest: None,
            entry: None,
        }));
    }
    warnings.sort_by(|a, b| warning_kind(a).cmp(warning_kind(b)));

    json!({
        "manifests": report.manifests,
        "manifests_matched": report.manifests_matched,
        "matched": matched,
        "warnings": warnings,
    })
}

fn warning_kind(warning: &Value) -> &str {
    warning.get("kind").and_then(Value::as_str).unwrap_or("")
}

/// Serialize a warning as `{ kind, <typed slot> }` (agents read the slot their
/// `kind` implies rather than parsing prose).
fn warning_value(warning: &CheckWarning) -> Value {
    let mut value = json!({ "kind": warning.kind.as_kebab() });
    if let Some(glob) = &warning.glob {
        value["glob"] = json!(glob);
    }
    if let Some(field_path) = &warning.field_path {
        value["field_path"] = json!(field_path);
    }
    if let Some(manifest) = &warning.manifest {
        value["manifest"] = json!(manifest);
    }
    if let Some(entry) = &warning.entry {
        value["entry"] = json!(entry);
    }
    if let Some(limit) = warning.kind.expansion_limit() {
        value["limit"] = json!(limit);
    }
    value
}

/// Whether a seeded entry glob (`public/index.{ts,tsx}`) matches any file on
/// disk. Brace groups are expanded first (the `glob` crate does not support
/// them); wildcard expansions are checked via `glob::glob`, literal ones via a
/// direct stat.
/// An expansion that is absolute or has a `..` segment never matches, so the
/// probe stays below `root`.
fn entry_path_exists(root: &Path, entry: &str) -> bool {
    let base = fallow_config::project_scope_base(root);
    expand_braces(entry).iter().any(|pattern| {
        if fallow_config::glob_validation::validate_user_path(pattern, "entry").is_err() {
            return false;
        }
        if pattern.contains(['*', '?', '[']) {
            // A match through a link that leaves the read scope does not
            // count.
            fallow_config::glob_validation::expand_disk_glob(root, pattern).is_some_and(|paths| {
                paths
                    .filter_map(Result::ok)
                    .any(|path| fallow_io::read_guard::is_inside_root(&base, &path))
            })
        } else {
            fallow_io::read_guard::is_inside_root(&base, &root.join(pattern))
        }
    })
}

/// Expand `{a,b}` brace groups into their cartesian product. `index.{ts,tsx}`
/// yields `index.ts`, `index.tsx`; a pattern with no braces yields itself.
pub fn expand_braces(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else {
        return vec![pattern.to_string()];
    };
    let Some(close_offset) = pattern[open..].find('}') else {
        return vec![pattern.to_string()];
    };
    let close = open + close_offset;
    let prefix = &pattern[..open];
    let options = &pattern[open + 1..close];
    let suffix = &pattern[close + 1..];
    let tails = expand_braces(suffix);
    let mut out = Vec::new();
    for option in options.split(',') {
        for tail in &tails {
            out.push(format!("{prefix}{option}{tail}"));
        }
    }
    out
}

/// A human-readable description of why an inactive plugin did not activate.
fn activation_requirement(ext: &ExternalPluginDef) -> String {
    if !ext.has_activation_condition() {
        return ExternalPluginDef::NEVER_ACTIVATES_REASON.to_string();
    }
    if let Some(detection) = &ext.detection {
        return format!(
            "detection not met: requires {}",
            describe_detection(detection)
        );
    }
    format!(
        "no enabler present; requires one of these dependencies: {}",
        ext.enablers.join(", ")
    )
}

fn describe_detection(detection: &PluginDetection) -> String {
    match detection {
        PluginDetection::Dependency { package } => format!("dependency '{package}'"),
        PluginDetection::FileExists { pattern } => format!("a file matching '{pattern}'"),
        PluginDetection::All { conditions } => format!(
            "all of [{}]",
            conditions
                .iter()
                .map(describe_detection)
                .collect::<Vec<_>>()
                .join("; ")
        ),
        PluginDetection::Any { conditions } => format!(
            "any of [{}]",
            conditions
                .iter()
                .map(describe_detection)
                .collect::<Vec<_>>()
                .join("; ")
        ),
    }
}

/// Human output: a per-plugin summary with a loud warning-count line so a
/// warning is impossible to miss on the exit-0 advisory path.
fn print_human(doc: &Value) {
    let plugins = doc.get("plugins").and_then(Value::as_array);
    let Some(plugins) = plugins else {
        return;
    };
    if plugins.is_empty() {
        println!("No external plugins found in the resolved config.");
        return;
    }
    let mut total_warnings = 0usize;
    for plugin in plugins {
        let name = plugin_name(plugin);
        let active = plugin
            .get("active")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !active {
            let reason = plugin
                .get("activation_requirement")
                .and_then(Value::as_str)
                .unwrap_or("");
            println!("plugin '{name}': INACTIVE ({reason})");
            continue;
        }
        let rules = plugin.get("manifest_rules").and_then(Value::as_array);
        let rules = rules.map_or(&[][..], |r| r.as_slice());
        if rules.is_empty() {
            println!("plugin '{name}': active, 0 manifestEntries rules");
            continue;
        }
        for rule in rules {
            let glob = rule.get("manifests").and_then(Value::as_str).unwrap_or("");
            let matched = rule
                .get("manifests_matched")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let seeded: usize = rule
                .get("matched")
                .and_then(Value::as_array)
                .map_or(0, |ms| {
                    ms.iter()
                        .filter_map(|m| m.get("seeded").and_then(Value::as_array))
                        .map(Vec::len)
                        .sum()
                });
            let warnings = rule.get("warnings").and_then(Value::as_array);
            let warn_count = warnings.map_or(0, Vec::len);
            total_warnings += warn_count;
            let package = match rule.get("package").and_then(Value::as_str) {
                None | Some(".") => "the root".to_owned(),
                Some(package) => package.to_owned(),
            };
            println!(
                "plugin '{name}' in {package}: rule '{glob}' matched {matched} manifest(s), \
                 seeded {seeded} entry pattern(s), {warn_count} warning(s)"
            );
            if let Some(warnings) = warnings {
                for warning in warnings {
                    println!("    ! {}", human_warning(warning));
                }
            }
        }
    }
    if total_warnings == 0 {
        // Colored for the TTY human (impossible-to-miss pass/fail); `colored`
        // auto-disables on non-TTY / NO_COLOR, so the agent-pipe stays plain.
        println!("\n{}", "0 warnings.".green());
    } else {
        let plural = if total_warnings == 1 { "" } else { "s" };
        println!(
            "\n{}",
            format!(
                "{total_warnings} warning{plural} above. Fix them so your plugin seeds what you \
                 expect."
            )
            .yellow()
        );
    }
}

/// A one-line human remediation for a warning.
fn human_warning(warning: &Value) -> String {
    let kind = warning_kind(warning);
    let slot = |key: &str| warning.get(key).and_then(Value::as_str).unwrap_or("");
    match kind {
        "manifests-matched-none" => format!(
            "manifests-matched-none: glob '{}' matched no files. Check the glob and whether the \
             manifests are under an ignored directory.",
            slot("glob")
        ),
        "when-excluded-all" => format!(
            "when-excluded-all: the 'when' gate excluded every manifest matched by '{}'. \
             Loosen the gate or check the field values.",
            slot("glob")
        ),
        "field-path-unresolved" => format!(
            "field-path-unresolved: field path '{}' resolved in no matched manifest. Likely a \
             typo in a 'when' key or a ${{...}} interpolation.",
            slot("field_path")
        ),
        "entries-empty" => format!(
            "entries-empty: rule for '{}' has an empty 'entries' list; it seeds nothing.",
            slot("glob")
        ),
        "manifest-parse-failed" => format!(
            "manifest-parse-failed: manifest '{}' could not be read or parsed using the rule's \
             declared format.",
            slot("manifest")
        ),
        "field-values-limit-exceeded" => format!(
            "field-values-limit-exceeded: field path '{}' in manifest '{}' exceeded the value \
             limit of {}; reduce the manifest array or split the rule.",
            slot("field_path"),
            slot("manifest"),
            warning.get("limit").and_then(Value::as_u64).unwrap_or(0)
        ),
        "entry-expansion-limit-exceeded" => format!(
            "entry-expansion-limit-exceeded: template '{}' in manifest '{}' exceeded the concrete \
             entry limit of {}; reduce its interpolation fan-out.",
            slot("entry"),
            slot("manifest"),
            warning.get("limit").and_then(Value::as_u64).unwrap_or(0)
        ),
        "entry-outside-root" => format!(
            "entry-outside-root: entry '{}' (from '{}') resolved outside the project root and was \
             skipped.",
            slot("entry"),
            slot("manifest")
        ),
        "seeded-paths-missing" => format!(
            "seeded-paths-missing: rule for '{}' seeded entries but none exist on disk. The \
             ${{...}} interpolation likely resolved to the wrong directory.",
            slot("glob")
        ),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn entry_brace_expansions_never_probe_outside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(dir.path().join("outside.txt"), "").unwrap();
        let absolute = dir.path().join("outside.txt");
        assert!(!entry_path_exists(&root, "{..,x}/outside.txt"));
        assert!(!entry_path_exists(
            &root,
            &format!("{{{},x}}", absolute.display())
        ));
        assert!(!entry_path_exists(&root, "{..,x}/outside.*"));
        std::fs::write(root.join("inside.ts"), "").unwrap();
        assert!(entry_path_exists(&root, "inside.{js,ts}"));
    }

    fn test_run(root: &Path) -> fallow_engine::resolved_run::ResolvedRun {
        crate::cli_production::benchmark_run(root, fallow_config::CommandKind::PluginCheck, 1)
            .expect("fixture run")
    }

    /// A seeded entry through a directory link out of the root does not
    /// exist for the check.
    #[test]
    #[cfg(unix)]
    fn entry_path_exists_skips_a_link_out_of_the_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(outside.join("index.ts"), "").expect("write");
        std::os::unix::fs::symlink(&outside, root.join("linked")).expect("link");

        assert!(!entry_path_exists(&root, "linked/*.ts"));
        assert!(!entry_path_exists(&root, "linked/index.ts"));
    }

    /// A seeded entry that links to a shared file of the Git work tree above
    /// the root exists for the check.
    #[test]
    #[cfg(unix)]
    fn entry_path_exists_follows_a_link_into_the_work_tree() {
        let dir = tempfile::tempdir().expect("temp dir");
        let top = dir.path().join("repo");
        let root = top.join("packages/app");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir(top.join(".git")).expect("mkdir");
        std::fs::write(top.join("jest.base.js"), "").expect("write");
        std::os::unix::fs::symlink("../../jest.base.js", root.join("jest.config.js"))
            .expect("link");

        assert!(entry_path_exists(&root, "jest.config.js"));
        assert!(entry_path_exists(&root, "jest.config.*"));
    }

    #[test]
    fn expand_braces_single_group() {
        assert_eq!(
            expand_braces("public/index.{ts,tsx}"),
            vec!["public/index.ts", "public/index.tsx"]
        );
    }

    #[test]
    fn expand_braces_no_group_passthrough() {
        assert_eq!(expand_braces("public/index.ts"), vec!["public/index.ts"]);
    }

    #[test]
    fn expand_braces_multiple_groups_cartesian() {
        assert_eq!(
            expand_braces("{a,b}/index.{ts,tsx}"),
            vec![
                "a/index.ts".to_string(),
                "a/index.tsx".to_string(),
                "b/index.ts".to_string(),
                "b/index.tsx".to_string(),
            ]
        );
    }

    #[test]
    fn entry_path_exists_literal_and_brace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("public/index.tsx"), "export {}").unwrap();
        // brace glob resolves to index.tsx which exists
        assert!(entry_path_exists(root, "public/index.{ts,tsx}"));
        // a literal that does not exist
        assert!(!entry_path_exists(root, "server/index.ts"));
    }

    #[test]
    fn every_warning_kind_has_a_human_remediation() {
        // Exhaustive match: adding a WarningKind is a compile error here, forcing
        // the new kind into the list below (and thus a human_warning arm), so a
        // future kind cannot silently degrade to the bare kebab fallback.
        fn all_kinds() -> Vec<WarningKind> {
            fn _exhaustive(k: WarningKind) {
                match k {
                    WarningKind::ManifestsMatchedNone
                    | WarningKind::WhenExcludedAll
                    | WarningKind::FieldPathUnresolved
                    | WarningKind::EntriesEmpty
                    | WarningKind::ManifestParseFailed
                    | WarningKind::FieldValuesLimitExceeded
                    | WarningKind::EntryExpansionLimitExceeded
                    | WarningKind::EntryOutsideRoot
                    | WarningKind::SeededPathsMissing => {}
                }
            }
            vec![
                WarningKind::ManifestsMatchedNone,
                WarningKind::WhenExcludedAll,
                WarningKind::FieldPathUnresolved,
                WarningKind::EntriesEmpty,
                WarningKind::ManifestParseFailed,
                WarningKind::FieldValuesLimitExceeded,
                WarningKind::EntryExpansionLimitExceeded,
                WarningKind::EntryOutsideRoot,
                WarningKind::SeededPathsMissing,
            ]
        }

        for kind in all_kinds() {
            let warning = warning_value(&CheckWarning {
                kind,
                glob: Some("g".into()),
                field_path: Some("f".into()),
                manifest: Some("m".into()),
                entry: Some("e".into()),
            });
            let message = human_warning(&warning);
            assert!(
                message.len() > kind.as_kebab().len() + 8,
                "WarningKind '{}' has no human remediation (falls back to the bare kind)",
                kind.as_kebab()
            );
        }
    }

    #[test]
    fn warning_value_carries_only_the_relevant_slot() {
        let w = warning_value(&CheckWarning {
            kind: WarningKind::FieldPathUnresolved,
            glob: None,
            field_path: Some("plugin.typo".to_string()),
            manifest: None,
            entry: None,
        });
        assert_eq!(w["kind"], "field-path-unresolved");
        assert_eq!(w["field_path"], "plugin.typo");
        assert!(w.get("glob").is_none());
    }

    #[test]
    fn parse_warning_points_to_the_declared_format() {
        let warning = warning_value(&CheckWarning {
            kind: WarningKind::ManifestParseFailed,
            glob: None,
            field_path: None,
            manifest: Some("extension/manifest.json".to_string()),
            entry: None,
        });

        assert_eq!(
            human_warning(&warning),
            "manifest-parse-failed: manifest 'extension/manifest.json' could not be read or parsed using the rule's declared format."
        );
    }

    #[test]
    fn plugin_check_json_respects_explicit_style() {
        let doc = json!({"kind": "plugin-check", "plugins": []});
        let compact = render_plugin_check_json(&doc, crate::json_style::JsonStyle::Compact)
            .expect("compact plugin-check should serialize");
        let pretty = render_plugin_check_json(&doc, crate::json_style::JsonStyle::Pretty)
            .expect("pretty plugin-check should serialize");

        assert!(
            !compact.contains('\n'),
            "compact JSON must stay on one line"
        );
        assert!(pretty.contains("\n  \""), "pretty JSON must be indented");
        assert_eq!(
            serde_json::from_str::<Value>(&compact).unwrap(),
            serde_json::from_str::<Value>(&pretty).unwrap(),
        );
    }

    fn manifest_fixture() -> std::path::PathBuf {
        // Canonicalize to mirror how `main.rs` resolves `--root` before dispatch
        // (a `..`-relative root would make every seeded entry fail the
        // under-root check and spuriously warn `entry-outside-root`).
        std::fs::canonicalize(
            std::path::PathBuf::from(
                std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
            )
            .join("../../tests/fixtures/manifest-entries-external"),
        )
        .unwrap()
    }

    #[test]
    fn doc_reports_active_manifest_plugin_seeded_entries() {
        let root = manifest_fixture();
        let doc = build_plugin_check_doc(&root, &test_run(&root)).expect("build doc");
        assert_eq!(doc["kind"], "plugin-check");
        let plugins = doc["plugins"].as_array().unwrap();
        let acme = plugins.iter().find(|p| p["name"] == "acme").unwrap();
        assert_eq!(acme["active"], true);
        let rule = &acme["manifest_rules"][0];
        assert_eq!(rule["warnings"].as_array().unwrap().len(), 0);

        let beta = rule["matched"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["path"] == "plugins/beta/acme.jsonc")
            .unwrap();
        // beta has server:false, so only public is seeded.
        let seeded: Vec<&str> = beta["seeded"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["path"].as_str().unwrap())
            .collect();
        assert!(seeded.iter().any(|s| s.contains("beta/public/index")));
        assert!(
            !seeded.iter().any(|s| s.contains("server/index")),
            "beta server:false must not seed the server entry, got {seeded:?}"
        );
    }

    #[test]
    fn doc_reports_inactive_plugin_with_reason() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("package.json"), r#"{"name":"x"}"#).unwrap();
        std::fs::write(
            root.join("fallow-plugin-x.jsonc"),
            r#"{
                "name": "x",
                "detection": { "type": "fileExists", "pattern": "**/never-exists.config.js" },
                "entryPoints": ["src/index.ts"]
            }"#,
        )
        .unwrap();

        let doc = build_plugin_check_doc(root, &test_run(root)).expect("build doc");
        let plugins = doc["plugins"].as_array().unwrap();
        let plugin = plugins.iter().find(|p| p["name"] == "x").unwrap();
        assert_eq!(
            plugin["active"], false,
            "plugin with an unmet detection must report active:false, not be omitted"
        );
        assert!(
            plugin["activation_requirement"]
                .as_str()
                .unwrap()
                .contains("never-exists"),
            "activation_requirement should name the unmet detection, got {:?}",
            plugin["activation_requirement"]
        );
    }

    #[test]
    fn doc_reports_wildcard_entries_and_exists_gates_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"extension","dependencies":{"web-ext":"1.0.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("fallow-plugin-web-ext.jsonc"),
            r#"{
                "name": "web-ext-manifest",
                "enablers": ["web-ext"],
                "entryPointRole": "runtime",
                "manifestEntries": [{
                    "manifests": "**/manifest.json",
                    "format": "json",
                    "when": {
                        "manifest_version": 3,
                        "background.service_worker": { "exists": true }
                    },
                    "entries": [
                        { "path": "${background.service_worker}" },
                        { "path": "${content_scripts[*].js}" }
                    ]
                }]
            }"#,
        )
        .unwrap();
        let extension = root.join("extension");
        std::fs::create_dir_all(extension.join("content")).unwrap();
        std::fs::write(
            extension.join("manifest.json"),
            r#"{
                "manifest_version": 3,
                "background": { "service_worker": "background.js" },
                "content_scripts": [
                    { "js": ["content/a.js", "content/b.js"] },
                    { "js": ["content/c.js"] }
                ]
            }"#,
        )
        .unwrap();
        for path in [
            "background.js",
            "content/a.js",
            "content/b.js",
            "content/c.js",
        ] {
            std::fs::write(extension.join(path), "export {};").unwrap();
        }

        let doc =
            build_plugin_check_doc(root, &test_run(root)).expect("build plugin-check document");
        let plugin = doc["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|plugin| plugin["name"] == "web-ext-manifest")
            .expect("external plugin report");
        assert_eq!(plugin["active"], true);
        let rule = &plugin["manifest_rules"][0];
        assert!(rule["warnings"].as_array().unwrap().is_empty());
        let seeded = rule["matched"][0]["seeded"].as_array().unwrap();
        assert_eq!(
            seeded
                .iter()
                .map(|entry| entry["path"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec![
                "extension/background.js",
                "extension/content/a.js",
                "extension/content/b.js",
                "extension/content/c.js",
            ]
        );
        assert!(seeded.iter().all(|entry| entry["path_exists"] == true));
    }
}
