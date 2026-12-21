//! The initial project configuration used by init and missing-config fixes.
use fallow_config::PackageJson;
use std::path::Path;

fallow_types::flag_set! {
    /// Flags for [`ProjectInfo`].
    pub struct ProjectInfoFlags {
        /// Multiple workspace packages.
    IS_MONOREPO,
        /// The project has a TypeScript configuration.
    HAS_TYPESCRIPT,
        /// The project uses Storybook.
    HAS_STORYBOOK,
        /// True when more than one of vitest / jest / @playwright/test is present
        /// in the dependency name set. When true, `test_framework` holds the
        /// first-match value but the AGENTS.md scaffold leaves `- Test:` blank
        /// to avoid a confident mislabel.
        TEST_FRAMEWORK_AMBIGUOUS,
        /// True when `node_modules/fallow/schema.json` exists at the project
        /// root, meaning a version-aligned local schema is available. Drives the
        /// `$schema` value emitted by `proposed_config_value` and
        /// `generate_jsonc` (issue #1794): local path first (offline, no VS Code
        /// untrusted-remote-schema prompt), falling back to the remote URL when
        /// absent.
        HAS_LOCAL_SCHEMA,
    }
}

/// Detected project characteristics used to tailor config scaffolding.
pub struct ProjectInfo {
    /// Detected project features.
    pub flags: ProjectInfoFlags,
    /// Package globs from the workspace declaration.
    pub workspace_patterns: Vec<String>,
    /// Tool that defines the workspace.
    pub workspace_tool: Option<String>,
    /// First detected test framework.
    pub test_framework: Option<String>,
    /// First detected UI framework.
    pub ui_framework: Option<String>,
    /// Canonical package manager parsed from the `packageManager` field in
    /// `package.json` (the part before `@`, e.g. `"pnpm@9.1.0"` gives `pnpm`).
    pub package_manager: Option<String>,
}

/// One project-inspection snapshot shared by consumers that need both the
/// detected shape and the dependency names that produced its framework facts.
pub struct ProjectDetection {
    /// Project characteristics.
    pub info: ProjectInfo,
    /// Dependency names across the workspace.
    pub dependency_names: Vec<String>,
}

/// One setting that `fallow init` writes with a value different from the
/// resolved zero-config default.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SeedAdjustment {
    /// Dot-separated config path, e.g. `duplication.minOccurrences`.
    pub setting: &'static str,
    /// Value written by `fallow init`.
    pub seed_value: &'static str,
    /// Resolved value when the setting is omitted.
    pub default_value: &'static str,
    /// Reason `fallow init` sets this value.
    pub reason: String,
}

impl ProjectInfo {
    /// Consistent workspace tool label for monorepo summaries and recommendations.
    #[must_use]
    pub fn workspace_label(&self) -> Option<&str> {
        if !self.flags.contains(ProjectInfoFlags::IS_MONOREPO) {
            return None;
        }
        if self.workspace_tool.as_deref() == Some("pnpm") {
            return Some("pnpm");
        }
        self.package_manager
            .as_deref()
            .or(self.workspace_tool.as_deref())
    }
}

/// Return every non-default setting that `fallow init` writes for `info`.
///
/// Shared by `fallow init` (summary output and JSONC/TOML comments) and
/// `fallow setup recommend` so every surface discloses the same overrides
/// against resolved defaults.
#[must_use]
pub fn init_seed_adjustments(info: &ProjectInfo) -> Vec<SeedAdjustment> {
    let mut adjustments = vec![SeedAdjustment {
        setting: "duplication.minOccurrences",
        seed_value: "3",
        default_value: "2",
        reason: "hide pair-only clones on a first run; set to 2 to report every duplicate pair"
            .to_owned(),
    }];
    if let Some(framework) = &info.test_framework {
        adjustments.push(SeedAdjustment {
            setting: "rules.unused-dependency",
            seed_value: "warn",
            default_value: "error",
            reason: format!(
                "lowered from default error because {framework} was detected; remove to enforce error"
            ),
        });
    }
    adjustments
}

/// Detected workspace shape: monorepo flag, package patterns, and tool name.
struct WorkspaceShape {
    is_monorepo: bool,
    patterns: Vec<String>,
    tool: Option<String>,
}

/// Inspect the project root and detect frameworks, workspace setup, etc.
pub fn detect_project(root: &Path) -> ProjectInfo {
    detect_project_with_dependencies(root).info
}

/// Inspect the project once and retain the dependency union for consumers
/// whose output also depends on workspace-wide framework presence.
pub fn detect_project_with_dependencies(root: &Path) -> ProjectDetection {
    let has_typescript = root.join("tsconfig.json").exists();
    let has_storybook = root.join(".storybook").is_dir();
    let has_local_schema = has_local_schema_file(root);

    let pkg = PackageJson::load(&root.join("package.json")).ok();

    // Extract just the manager name from `packageManager` (e.g. "pnpm@9.1.0" -> "pnpm").
    let package_manager = pkg
        .as_ref()
        .and_then(|p| p.package_manager.as_deref())
        .and_then(|pm| pm.split('@').next())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let workspace = detect_workspace_shape(root, pkg.as_ref(), package_manager.as_deref());

    let dependency_names = collect_dependency_names(root, pkg.as_ref(), workspace.is_monorepo);

    let (test_framework, test_framework_ambiguous) = detect_test_framework(&dependency_names);
    let ui_framework = detect_ui_framework(&dependency_names);

    ProjectDetection {
        info: ProjectInfo {
            flags: fallow_types::flag_set!(ProjectInfoFlags {
                IS_MONOREPO: workspace.is_monorepo,
                HAS_TYPESCRIPT: has_typescript,
                HAS_STORYBOOK: has_storybook,
                TEST_FRAMEWORK_AMBIGUOUS: test_framework_ambiguous,
                HAS_LOCAL_SCHEMA: has_local_schema,
            }),
            workspace_patterns: workspace.patterns,
            workspace_tool: workspace.tool,
            test_framework,
            ui_framework,
            package_manager,
        },
        dependency_names,
    }
}

/// True when a version-aligned local config schema is available at
/// `node_modules/fallow/schema.json` under `root`. Filesystem-only check
/// (not the workspace-wide dependency union `collect_dependency_names`
/// builds): in a pnpm monorepo where `fallow` is declared only in a
/// workspace member, there is no root `node_modules/fallow`, so keying on
/// this existence check avoids emitting a root-relative path that fails to
/// resolve.
pub fn has_local_schema_file(root: &Path) -> bool {
    root.join("node_modules/fallow/schema.json").exists()
}

/// Collect dependency names from the root `package.json` plus, for a monorepo,
/// every workspace member's `package.json`.
///
/// Framework and test-framework detection read this union so a monorepo whose
/// frameworks live in workspace packages (the common case, e.g. Next.js in
/// `apps/web` rather than the root) is detected, not just root-level tooling.
/// Non-monorepo projects skip the workspace walk entirely and see only the root
/// dependencies, so their detection is behavior-identical to before.
///
/// Workspace discovery is routed through the engine, not the config crate
/// directly, per the `crates/cli` architecture boundary.
pub fn collect_dependency_names(
    root: &Path,
    root_pkg: Option<&PackageJson>,
    is_monorepo: bool,
) -> Vec<String> {
    let mut names: Vec<String> = root_pkg
        .map(PackageJson::all_dependency_names)
        .unwrap_or_default();
    if !is_monorepo {
        return names;
    }
    for member in crate::discover::discover_workspace_packages(root) {
        if member.root.as_path() == root {
            continue;
        }
        if let Ok(pkg) = PackageJson::load(&member.root.join("package.json")) {
            names.extend(pkg.all_dependency_names());
        }
    }
    names.sort();
    names.dedup();
    names
}

/// Detect the monorepo flag, workspace package patterns, and workspace tool.
///
/// A settings-only `pnpm-workspace.yaml` (no `packages` globs and no
/// `package.json` `workspaces`) does not declare a monorepo. When
/// `package.json` declares `workspaces`, prefer explicit package manager
/// evidence (`packageManager`, then lockfiles in `PackageManager::detect`
/// order: Bun, pnpm, Yarn, npm) before falling back to `npm`.
fn detect_workspace_shape(
    root: &Path,
    pkg: Option<&PackageJson>,
    package_manager: Option<&str>,
) -> WorkspaceShape {
    let has_pnpm_workspace_file = root.join("pnpm-workspace.yaml").exists();
    let pnpm_patterns = if has_pnpm_workspace_file {
        read_pnpm_workspace_patterns(root)
    } else {
        Vec::new()
    };
    let pkg_workspace_patterns = pkg.map(PackageJson::workspace_patterns).unwrap_or_default();
    let has_pnpm_workspaces = !pnpm_patterns.is_empty();
    let has_pkg_workspaces = !pkg_workspace_patterns.is_empty();
    let is_monorepo = has_pnpm_workspaces || has_pkg_workspaces;

    let patterns = if has_pnpm_workspaces && pkg_workspace_patterns.is_empty() {
        pnpm_patterns
    } else {
        pkg_workspace_patterns
    };

    let tool = if !is_monorepo {
        None
    } else if has_pnpm_workspaces {
        Some("pnpm".to_string())
    } else {
        package_manager
            .map(str::to_owned)
            .or_else(|| fallow_config::PackageManager::detect(root).map(|pm| pm.name().to_owned()))
            .or_else(|| has_pnpm_workspace_file.then(|| "pnpm".to_string()))
            .or_else(|| Some("npm".to_string()))
    };

    WorkspaceShape {
        is_monorepo,
        patterns,
        tool,
    }
}

/// Detect the primary test framework label and whether the choice is ambiguous
/// (more than one of vitest / jest / @playwright/test present).
fn detect_test_framework(all_deps: &[String]) -> (Option<String>, bool) {
    let has_vitest = all_deps.iter().any(|d| d == "vitest");
    let has_jest = all_deps.iter().any(|d| d == "jest");
    let has_playwright = all_deps.iter().any(|d| d == "@playwright/test");
    let count = u8::from(has_vitest) + u8::from(has_jest) + u8::from(has_playwright);

    let framework = if has_vitest {
        Some("Vitest".to_string())
    } else if has_jest {
        Some("Jest".to_string())
    } else if has_playwright {
        Some("Playwright".to_string())
    } else {
        None
    };
    (framework, count > 1)
}

/// Detect the primary UI framework label from the dependency name set.
fn detect_ui_framework(all_deps: &[String]) -> Option<String> {
    if all_deps.iter().any(|d| d == "react" || d == "react-dom") {
        Some("React".to_string())
    } else if all_deps.iter().any(|d| d == "vue") {
        Some("Vue".to_string())
    } else if all_deps.iter().any(|d| d == "svelte") {
        Some("Svelte".to_string())
    } else if all_deps.iter().any(|d| d == "@angular/core") {
        Some("Angular".to_string())
    } else {
        None
    }
}

/// Read workspace patterns from `pnpm-workspace.yaml`.
fn read_pnpm_workspace_patterns(root: &Path) -> Vec<String> {
    fallow_config::read_pnpm_workspace(root)
        .map(|content| fallow_config::pnpm_workspace_packages(&content))
        .unwrap_or_default()
}

/// Build a JSON config string tailored to the detected project.
///
/// Used by `fallow init` (where this is the canonical scaffold) and by
/// `fallow fix`'s missing-config fallback (so the seed file produced when
/// auto-applying duplicate-export config rules matches what `fallow init`
/// would have written, framework detection and all).
///
/// # Panics
///
/// Panics if the JSON serializer rejects the scaffold built from JSON literals.
#[expect(
    clippy::expect_used,
    reason = "init config is built from json literals and serializes infallibly"
)]
pub fn build_json_config(info: &ProjectInfo) -> String {
    // The detection-derived base ($schema, entry, workspaces.patterns,
    // ignorePatterns) comes from the shared `fallow setup recommend` core so init and
    // recommend can never drift on it. init layers its human-oriented scaffold
    // (the rules heuristic + the commented duplication template) on top.
    let mut config = proposed_config_value(info);
    add_json_rules_config(&mut config, info);

    let mut output = serde_json::to_string_pretty(&config)
        .expect("config built from json! literals is always serializable");
    insert_json_duplication_template(&mut output);
    insert_json_rules_disclosure(&mut output, info);
    insert_json_header_comment(&mut output);
    output.push('\n');
    output
}

/// Prepend a one-line JSONC-provenance comment so readers know the `//` comments
/// are intentional: fallow parses `.fallowrc.json` as JSONC, but generic JSON
/// tooling (editor linters, `JSON.parse`) may reject the comments. `$schema` is
/// always the first key, so the anchor is stable.
fn insert_json_header_comment(output: &mut String) {
    *output = output.replacen(
        "{\n  \"$schema\":",
        "{\n  // This file is JSONC: fallow reads these comments; generic JSON tools may not.\n  \"$schema\":",
        1,
    );
}

fn add_json_rules_config(config: &mut serde_json::Value, info: &ProjectInfo) {
    let mut rules = serde_json::Map::new();
    if info.test_framework.is_some() {
        rules.insert("unused-dependency".to_string(), serde_json::json!("warn"));
    }
    config["rules"] = serde_json::Value::Object(rules);
}

fn insert_json_duplication_template(output: &mut String) {
    *output = output.replacen(
        "  \"rules\":",
        "  \"duplication\": {\n    // Seed override: changed from default 2 to 3 to hide pair-only clones\n    // on a first run. Lower to 2 to report every duplicate pair.\n    \"minOccurrences\": 3\n    // Common additions (uncomment to enable):\n    // \"ignore\": [\n    //   \"**/lib/**\",          // for repos that publish transpiled output to lib/\n    //   \"**/legacy/**\",       // for repos with legacy-build artifacts\n    //   \"**/__generated__/**\", // Relay, GraphQL Code Generator\n    //   \"**/generated/**\"     // OpenAPI, Protobuf codegen\n    // ]\n  },\n  \"rules\":",
        1,
    );
}

fn insert_json_rules_disclosure(output: &mut String, info: &ProjectInfo) {
    let Some(framework) = &info.test_framework else {
        return;
    };
    let comment = format!(
        "    // Seed override: lowered from default \"error\" to \"warn\" because {framework} was detected.\n    // Remove this override to restore the default \"error\" severity.\n    \"unused-dependency\":"
    );
    *output = output.replacen("    \"unused-dependency\":", &comment, 1);
}

/// The entry-point glob extensions for a project.
fn entry_extensions(info: &ProjectInfo) -> &'static str {
    if info.flags.contains(ProjectInfoFlags::HAS_TYPESCRIPT) {
        "{ts,tsx,js,jsx}"
    } else {
        "{js,jsx,mjs}"
    }
}

/// Local schema path for npm consumers: version-aligned with the installed
/// `fallow` package, works offline, and does not trigger VS Code's
/// untrusted-remote-schema prompt (issue #1794). Only emitted when
/// `ProjectInfo::has_local_schema` confirms the file actually exists.
pub const LOCAL_SCHEMA_PATH: &str = "./node_modules/fallow/schema.json";

/// Remote schema fallback for installs with no local `node_modules/fallow`
/// (cargo, homebrew, or a bare binary).
pub const REMOTE_SCHEMA_URL: &str =
    "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json";

/// Build the safe, detection-derived proposed config (pure; no filesystem).
///
/// Only settings fallow can decide with confidence go here: entry points (the
/// `src/index`/`src/main` convention), workspace packages for a monorepo, and a
/// Storybook ignore. Framework rule severities are deliberately NOT written:
/// fallow's detectors self-gate on the framework, so the rules auto-activate at
/// their defaults when the framework is present, and writing them would risk a
/// wrong uniform assumption on a heterogeneous monorepo (panel finding).
pub fn proposed_config_value(info: &ProjectInfo) -> serde_json::Value {
    let ext = entry_extensions(info);
    let schema_url = if info.flags.contains(ProjectInfoFlags::HAS_LOCAL_SCHEMA) {
        LOCAL_SCHEMA_PATH
    } else {
        REMOTE_SCHEMA_URL
    };
    let mut config = serde_json::json!({
        "$schema": schema_url,
        "entry": [format!("src/index.{ext}"), format!("src/main.{ext}")],
    });
    if info.flags.contains(ProjectInfoFlags::IS_MONOREPO) && !info.workspace_patterns.is_empty() {
        // The loader's WorkspaceConfig field is `patterns`; `packages` is
        // silently dropped (unknown keys are ignored), so scoping would be lost.
        config["workspaces"] = serde_json::json!({ "patterns": info.workspace_patterns });
    }
    if info.flags.contains(ProjectInfoFlags::HAS_STORYBOOK) {
        config["ignorePatterns"] = serde_json::json!([".storybook/**"]);
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_bun_workspaces_from_package_manager_and_lockfile() {
        let both = tempfile::tempdir().unwrap();
        std::fs::write(
            both.path().join("package.json"),
            r#"{"private":true,"packageManager":"bun@1.3.1","workspaces":["packages/*","apps/*"]}"#,
        )
        .unwrap();
        std::fs::write(both.path().join("bun.lock"), "{}").unwrap();
        let info = detect_project(both.path());
        assert!(info.flags.contains(ProjectInfoFlags::IS_MONOREPO));
        assert_eq!(info.workspace_tool.as_deref(), Some("bun"));
        assert_eq!(info.workspace_label(), Some("bun"));
        assert_eq!(info.workspace_patterns, ["packages/*", "apps/*"]);

        let lock_only = tempfile::tempdir().unwrap();
        std::fs::write(
            lock_only.path().join("package.json"),
            r#"{"private":true,"workspaces":["packages/*"]}"#,
        )
        .unwrap();
        std::fs::write(lock_only.path().join("bun.lock"), "{}").unwrap();
        let info = detect_project(lock_only.path());
        assert!(info.flags.contains(ProjectInfoFlags::IS_MONOREPO));
        assert_eq!(info.workspace_tool.as_deref(), Some("bun"));
        assert_eq!(info.workspace_label(), Some("bun"));
    }

    #[test]
    fn settings_only_pnpm_workspace_yaml_is_not_a_monorepo() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("package.json"), r#"{"name":"single-pkg"}"#).unwrap();
        std::fs::write(
            dir.path().join("pnpm-workspace.yaml"),
            "minimumReleaseAge: 1440\nonlyBuiltDependencies:\n  - esbuild\n",
        )
        .unwrap();

        let info = detect_project(dir.path());
        assert!(!info.flags.contains(ProjectInfoFlags::IS_MONOREPO));
        assert_eq!(info.workspace_tool, None);
        assert_eq!(info.workspace_label(), None);
        assert!(info.workspace_patterns.is_empty());
    }

    #[test]
    fn seed_adjustments_and_jsonc_disclose_overrides_against_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"app","devDependencies":{"vitest":"^3"}}"#,
        )
        .unwrap();

        let info = detect_project(dir.path());
        let adjustments = init_seed_adjustments(&info);
        assert_eq!(adjustments.len(), 2);
        assert_eq!(adjustments[0].setting, "duplication.minOccurrences");
        assert_eq!(adjustments[0].seed_value, "3");
        assert_eq!(adjustments[0].default_value, "2");
        assert_eq!(adjustments[1].setting, "rules.unused-dependency");
        assert_eq!(adjustments[1].seed_value, "warn");
        assert_eq!(adjustments[1].default_value, "error");

        let jsonc = build_json_config(&info);
        assert!(
            jsonc.contains("changed from default 2 to 3"),
            "JSONC must disclose minOccurrences override: {jsonc}"
        );
        assert!(
            jsonc.contains("lowered from default \"error\" to \"warn\" because Vitest"),
            "JSONC must disclose unused-dependency override: {jsonc}"
        );
    }
}
