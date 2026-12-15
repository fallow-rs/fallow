//! openapi-ts plugin.
//!
//! Detects `@hey-api/openapi-ts` projects, marks c12 `openapi-ts` config files
//! as always used, and parses JS, TS, JSON, and JSONC configs to credit
//! dependencies and scripts referenced by `output.postProcess`, `output.format`,
//! and `output.lint`.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use oxc_ast::ast::{Expression, ObjectExpression, Program, Statement};
use rustc_hash::{FxHashMap, FxHashSet};

use super::config_parser::{self, lexical_normalize};
use super::{Plugin, PluginResult};
use crate::discover::project_read;
use crate::scripts;

const ENABLERS: &[&str] = &["@hey-api/openapi-ts"];

const CONFIG_PATTERNS: &[&str] = &[
    "openapi-ts.config.{ts,mts,cts,js,mjs,cjs}",
    "openapi-ts.config.{json,jsonc}",
    ".config/openapi-ts.{ts,mts,cts,js,mjs,cjs}",
    ".config/openapi-ts.{json,jsonc}",
    ".config/openapi-ts.config.{ts,mts,cts,js,mjs,cjs}",
    ".config/openapi-ts.config.{json,jsonc}",
];

const ALWAYS_USED: &[&str] = &[
    "openapi-ts.config.{ts,mts,cts,js,mjs,cjs,json,jsonc,json5,yaml,yml,toml}",
    ".config/openapi-ts.{ts,mts,cts,js,mjs,cjs,json,jsonc,json5,yaml,yml,toml}",
    ".config/openapi-ts.config.{ts,mts,cts,js,mjs,cjs,json,jsonc,json5,yaml,yml,toml}",
    ".openapi-tsrc",
];

const TOOLING_DEPENDENCIES: &[&str] = &["@hey-api/openapi-ts"];

/// Marker embedded in the synthetic script placeholder for non-static `args`
/// elements. Ending in `.js` makes script runtimes stop positional script search
/// at the dynamic argument instead of advancing into trailing data arguments,
/// while the marker lets us strip the placeholder from credited outputs.
const DYNAMIC_ARG_MARKER: &str = "__fallow_dynamic__";
const DYNAMIC_ARG_PLACEHOLDER: &str = "__fallow_dynamic__.js";

define_plugin! {
    struct OpenapiTsPlugin => "openapi-ts",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(config_path, source, root) {
        let mut result = PluginResult::default();
        if let Ok(relative) = config_path.strip_prefix(root) {
            let normalized = relative.to_string_lossy().replace('\\', "/");
            if !normalized.is_empty() {
                result.always_used_files.push(globset::escape(&normalized));
            }
        }

        let (imports, extracted) = config_parser::with_config_ast(source, config_path, |ast| {
            let imports = ast.imports();
            let extracted = ast
                .read(|program| Some(collect_post_process(program)))
                .unwrap_or_default();
            (imports, extracted)
        })
        .unwrap_or_default();

        let mut packages: FxHashSet<String> = imports
            .iter()
            .map(|import| crate::resolve::extract_package_name(import))
            .chain(extracted.preset_packages)
            .collect();

        let base_dir = command_base_dir(config_path, root);
        let mut seen_setup_files: FxHashSet<PathBuf> = FxHashSet::default();
        for cmd in &extracted.commands {
            credit_post_process_command(
                cmd,
                root,
                base_dir,
                &mut packages,
                &mut seen_setup_files,
                &mut result.setup_files,
            );
        }

        let mut packages: Vec<String> = packages.into_iter().collect();
        packages.sort_unstable();
        result.referenced_dependencies.extend(packages);
        result
    },
}

#[derive(Default)]
struct ExtractedPostProcess {
    preset_packages: Vec<String>,
    commands: Vec<PostProcessCommand>,
}

struct PostProcessCommand {
    command: String,
    args: Vec<String>,
}

/// Directory in which `@hey-api/openapi-ts` executes `postProcess` commands:
/// the nearest ancestor from `config_path`'s parent up to `root` that owns a
/// `package.json`, or `root` itself.
fn command_base_dir<'a>(config_path: &'a Path, root: &'a Path) -> &'a Path {
    let mut dir = config_path.parent().unwrap_or(root);
    while dir != root && dir.starts_with(root) {
        if project_read::is_probed_file(&dir.join("package.json")) {
            return dir;
        }
        match dir.parent() {
            Some(parent) => dir = parent,
            None => break,
        }
    }
    root
}

fn collect_post_process(program: &Program<'_>) -> ExtractedPostProcess {
    let mut extracted = ExtractedPostProcess::default();
    for config in find_openapi_configs(program) {
        let Some(output) = config_parser::property_expr(config, "output") else {
            continue;
        };
        collect_output_expr(output, &mut extracted);
    }
    extracted
}

fn find_openapi_configs<'a>(program: &'a Program<'a>) -> Vec<&'a ObjectExpression<'a>> {
    let objects = config_parser::find_config_objects(program);
    if !objects.is_empty() {
        return objects;
    }
    // Wrapped JSON array configs (`([{ ... }, { ... }])`) parse as an
    // ExpressionStatement rather than an export declaration.
    for stmt in &program.body {
        if let Statement::ExpressionStatement(expr_stmt) = stmt
            && let Some(array) = config_parser::array_expression(&expr_stmt.expression)
        {
            return array
                .elements
                .iter()
                .filter_map(|el| {
                    el.as_expression()
                        .and_then(config_parser::object_expression)
                })
                .collect();
        }
    }
    Vec::new()
}

fn collect_output_expr(expr: &Expression<'_>, extracted: &mut ExtractedPostProcess) {
    if let Some(output_obj) = config_parser::object_expression(expr) {
        collect_output_object(output_obj, extracted);
        return;
    }
    if let Some(array) = config_parser::array_expression(expr) {
        for element in &array.elements {
            if let Some(output_obj) = element
                .as_expression()
                .and_then(config_parser::object_expression)
            {
                collect_output_object(output_obj, extracted);
            }
        }
    }
}

fn collect_output_object(output: &ObjectExpression<'_>, extracted: &mut ExtractedPostProcess) {
    let mut has_post_process = false;
    if let Some(post_process) = config_parser::property_expr(output, "postProcess")
        && let Some(array) = config_parser::array_expression(post_process)
    {
        has_post_process = !array.elements.is_empty();
        for element in &array.elements {
            let Some(expr) = element.as_expression() else {
                continue;
            };
            collect_post_process_item(expr, extracted);
        }
    }

    // `@hey-api/openapi-ts` ignores deprecated `format` and `lint` when
    // `postProcess` is non-empty.
    if has_post_process {
        return;
    }

    if let Some(format) = config_parser::property_string(output, "format")
        && let Some(pkg) = legacy_format_package(format.as_str())
    {
        extracted.preset_packages.push(pkg.to_string());
    }

    if let Some(lint) = config_parser::property_string(output, "lint")
        && let Some(pkg) = legacy_lint_package(lint.as_str())
    {
        extracted.preset_packages.push(pkg.to_string());
    }
}

fn collect_post_process_item(expr: &Expression<'_>, extracted: &mut ExtractedPostProcess) {
    if let Some(preset) = config_parser::expression_to_string(expr) {
        if let Some(pkg) = post_process_preset_package(preset.as_str()) {
            extracted.preset_packages.push(pkg.to_string());
        }
        return;
    }
    let Some(obj) = config_parser::object_expression(expr) else {
        return;
    };
    let Some(command) = config_parser::property_string(obj, "command") else {
        return;
    };
    let command = command.trim().to_string();
    if command.is_empty() {
        return;
    }
    let args = config_parser::property_expr(obj, "args")
        .and_then(config_parser::array_expression)
        .map(|array| {
            array
                .elements
                .iter()
                .map(|el| {
                    el.as_expression()
                        .and_then(config_parser::expression_to_string)
                        .unwrap_or_else(|| DYNAMIC_ARG_PLACEHOLDER.to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    extracted
        .commands
        .push(PostProcessCommand { command, args });
}

fn post_process_preset_package(preset: &str) -> Option<&'static str> {
    match preset {
        "biome:check" | "biome:format" | "biome:lint" => Some("@biomejs/biome"),
        "eslint" => Some("eslint"),
        "oxfmt" => Some("oxfmt"),
        "oxlint" => Some("oxlint"),
        "prettier" => Some("prettier"),
        _ => None,
    }
}

fn legacy_format_package(format: &str) -> Option<&'static str> {
    match format {
        "biome" => Some("@biomejs/biome"),
        "prettier" => Some("prettier"),
        _ => None,
    }
}

fn legacy_lint_package(lint: &str) -> Option<&'static str> {
    match lint {
        "biome" => Some("@biomejs/biome"),
        "eslint" => Some("eslint"),
        "oxlint" => Some("oxlint"),
        _ => None,
    }
}

fn normalize_windows_path_token(token: &str) -> Cow<'_, str> {
    if !token.contains('\\') || token.starts_with('-') || token.contains("://") {
        return Cow::Borrowed(token);
    }
    let looks_like_windows_path = token.starts_with(".\\")
        || token.starts_with("..\\")
        || token.contains("node_modules\\")
        || (!token.contains(char::is_whitespace)
            && token
                .rsplit('\\')
                .next()
                .is_some_and(|name| name.contains('.')));
    if looks_like_windows_path {
        Cow::Owned(token.replace('\\', "/"))
    } else {
        Cow::Borrowed(token)
    }
}

fn is_local_command_path(command: &str) -> bool {
    !command.is_empty()
        && !command.starts_with('/')
        && !command.starts_with('@')
        && !command.contains("node_modules/")
        && command.contains('/')
}

fn shell_quote(token: &str) -> String {
    if token.is_empty() {
        return "''".to_string();
    }
    let needs_quoting = token.chars().any(|c| {
        c.is_whitespace()
            || matches!(
                c,
                '\'' | '"' | '\\' | '|' | '&' | ';' | '(' | ')' | '<' | '>' | '$' | '`'
            )
    });
    if !needs_quoting {
        return token.to_string();
    }
    format!("'{}'", token.replace('\'', "'\\''"))
}

fn push_setup_file(path: PathBuf, seen: &mut FxHashSet<PathBuf>, setup_files: &mut Vec<PathBuf>) {
    if seen.insert(path.clone()) {
        setup_files.push(path);
    }
}

fn credit_post_process_command(
    cmd: &PostProcessCommand,
    root: &Path,
    base_dir: &Path,
    packages: &mut FxHashSet<String>,
    seen_setup_files: &mut FxHashSet<PathBuf>,
    setup_files: &mut Vec<PathBuf>,
) {
    let command = normalize_windows_path_token(&cmd.command);
    if is_local_command_path(&command) {
        if !command.contains("{{") && !command.contains(DYNAMIC_ARG_MARKER) {
            push_setup_file(
                lexical_normalize(&base_dir.join(command.as_ref())),
                seen_setup_files,
                setup_files,
            );
        }
        return;
    }

    let mut tokens = Vec::with_capacity(1 + cmd.args.len());
    tokens.push(shell_quote(&command));
    tokens.extend(
        cmd.args
            .iter()
            .map(|arg| shell_quote(&normalize_windows_path_token(arg))),
    );
    let command_line = tokens.join(" ");

    let analysis = scripts::analyze_command(&command_line, root, &FxHashMap::default());
    packages.extend(
        analysis
            .used_packages
            .into_iter()
            .filter(|pkg| !pkg.contains(DYNAMIC_ARG_MARKER)),
    );
    for file in analysis
        .config_files
        .into_iter()
        .chain(analysis.entry_files)
    {
        if file.contains("{{") || file.contains(DYNAMIC_ARG_MARKER) {
            continue;
        }
        push_setup_file(
            lexical_normalize(&base_dir.join(file)),
            seen_setup_files,
            setup_files,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    #[test]
    fn activates_only_for_hey_api_openapi_ts() {
        let plugin = OpenapiTsPlugin;
        let root = Path::new("/project");

        assert!(plugin.is_enabled_with_deps(&["@hey-api/openapi-ts".to_string()], root));
        assert!(!plugin.is_enabled_with_deps(&["openapi-typescript".to_string()], root));
        assert!(!plugin.is_enabled_with_deps(&["openapi-fetch".to_string()], root));
    }

    #[test]
    fn tooling_dependencies_contain_only_hey_api_openapi_ts() {
        let plugin = OpenapiTsPlugin;
        assert_eq!(plugin.tooling_dependencies(), &["@hey-api/openapi-ts"]);
    }

    #[test]
    fn config_patterns_cover_root_and_dot_config_c12_paths() {
        let plugin = OpenapiTsPlugin;
        let patterns = plugin.config_patterns();
        assert!(patterns.contains(&"openapi-ts.config.{ts,mts,cts,js,mjs,cjs}"));
        assert!(patterns.contains(&".config/openapi-ts.{ts,mts,cts,js,mjs,cjs}"));
        assert!(patterns.contains(&".config/openapi-ts.config.{ts,mts,cts,js,mjs,cjs}"));
    }

    #[test]
    fn resolve_config_extracts_post_process_command_scripts_and_packages() {
        let plugin = OpenapiTsPlugin;
        let root = Path::new("/project");
        let config_path = root.join("openapi-ts.config.ts");
        let source = r#"
import { defaultPlugins, defineConfig } from "@hey-api/openapi-ts";

export default defineConfig({
  input: "./openapi.json",
  output: {
    path: "./generated",
    postProcess: [
      { command: "bun", args: ["fmt", "--no-script", "{{path}}"] },
      { command: "bun", args: ["scripts/patch-api-client.ts"] },
      { command: "dprint", args: ["fmt", "{{path}}"] },
    ],
  },
  plugins: [...defaultPlugins, "@hey-api/client-fetch"],
});
"#;

        let result = plugin.resolve_config(&config_path, source, root);

        assert_eq!(
            result.setup_files,
            vec![PathBuf::from("/project/scripts/patch-api-client.ts")]
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"@hey-api/openapi-ts".to_string()),
            "got: {:?}",
            result.referenced_dependencies
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"dprint".to_string()),
            "got: {:?}",
            result.referenced_dependencies
        );
        assert!(
            !result.referenced_dependencies.contains(&"bun".to_string()),
            "bun runtime must not be credited as a package: {:?}",
            result.referenced_dependencies
        );
    }

    #[test]
    fn resolve_config_credits_post_process_presets() {
        let plugin = OpenapiTsPlugin;
        let root = Path::new("/project");
        let config_path = root.join("openapi-ts.config.ts");
        let source = r#"
export default {
  input: "./openapi.json",
  output: [
    "./generated/plain",
    {
      path: "./generated/v1",
      postProcess: ["biome:check", "eslint", "oxfmt", "oxlint", "prettier", "unknown-preset"],
    },
  ],
};
"#;

        let result = plugin.resolve_config(&config_path, source, root);

        assert_eq!(
            result.referenced_dependencies,
            vec!["@biomejs/biome", "eslint", "oxfmt", "oxlint", "prettier"]
        );
        assert!(
            result.setup_files.is_empty(),
            "presets should not seed setup files: {:?}",
            result.setup_files
        );
    }

    #[test]
    fn resolve_config_credits_legacy_format_and_lint_only_when_post_process_is_empty_or_absent() {
        let plugin = OpenapiTsPlugin;
        let root = Path::new("/project");
        let config_path = root.join("openapi-ts.config.ts");

        // Legacy fields alone (no postProcess)
        let legacy_only = r#"
export default {
  input: "./openapi.json",
  output: [
    { path: "./gen/a", format: "biome", lint: "oxlint" },
    { path: "./gen/b", format: "prettier", lint: "eslint", postProcess: [] },
  ],
};
"#;
        let legacy_result = plugin.resolve_config(&config_path, legacy_only, root);
        assert_eq!(
            legacy_result.referenced_dependencies,
            vec!["@biomejs/biome", "eslint", "oxlint", "prettier"]
        );

        // Non-empty postProcess overrides legacy format and lint
        let overridden = r#"
export default {
  input: "./openapi.json",
  output: {
    path: "./gen",
    format: "biome",
    lint: "eslint",
    postProcess: ["prettier"],
  },
};
"#;
        let overridden_result = plugin.resolve_config(&config_path, overridden, root);
        assert_eq!(overridden_result.referenced_dependencies, vec!["prettier"]);
    }

    #[test]
    fn resolve_config_supports_array_of_configs_local_commands_spaces_and_json() {
        let plugin = OpenapiTsPlugin;
        let root = Path::new("/project");

        let ts_source = r#"
import { defineConfig } from "@hey-api/openapi-ts";

export default defineConfig([
  {
    input: "./v1.json",
    output: {
      path: "./gen/v1",
      postProcess: [
        { command: "tsx", args: ["scripts/patch v1.ts", "{{path}}"] },
        { command: "./scripts/post-v1.ts", args: ["{{path}}"] },
      ],
    },
  },
  {
    input: "./v2.json",
    output: {
      path: "./gen/v2",
      postProcess: [
        { command: "node", args: ["--experimental-strip-types", "scripts/post-v2.ts", "{{path}}"] },
      ],
    },
  },
]);
"#;
        let ts_result = plugin.resolve_config(&root.join("openapi-ts.config.ts"), ts_source, root);
        assert_eq!(
            ts_result.setup_files,
            vec![
                PathBuf::from("/project/scripts/patch v1.ts"),
                PathBuf::from("/project/scripts/post-v1.ts"),
                PathBuf::from("/project/scripts/post-v2.ts"),
            ]
        );
        assert!(
            ts_result
                .referenced_dependencies
                .contains(&"tsx".to_string()),
            "got: {:?}",
            ts_result.referenced_dependencies
        );

        let json_source = r#"{
  "input": "./openapi.json",
  "output": {
    "path": "./generated",
    "postProcess": [
      { "command": "node", "args": ["scripts/from-json.mjs"] },
      "prettier"
    ]
  }
}"#;
        let json_result =
            plugin.resolve_config(&root.join("openapi-ts.config.json"), json_source, root);
        assert_eq!(
            json_result.setup_files,
            vec![PathBuf::from("/project/scripts/from-json.mjs")]
        );
        assert!(
            json_result
                .referenced_dependencies
                .contains(&"prettier".to_string()),
            "got: {:?}",
            json_result.referenced_dependencies
        );
    }

    #[test]
    fn resolve_config_handles_windows_paths_and_dynamic_script_positions() {
        let plugin = OpenapiTsPlugin;
        let root = Path::new("/project");
        let config_path = root.join("openapi-ts.config.ts");
        let source = r#"
declare const dynamicScript: string;
declare const dynamicEnv: string;

export default {
  input: "./openapi.json",
  output: {
    path: "./generated",
    postProcess: [
      { command: ".\\scripts\\direct-win.ts", args: ["{{path}}"] },
      { command: "bun", args: ["scripts\\win-patch.ts"] },
      { command: "node", args: [dynamicScript, "scripts/data.ts"] },
      { command: "node", args: ["--env-file", dynamicEnv, "scripts/after-env.ts"] },
    ],
  },
};
"#;

        let result = plugin.resolve_config(&config_path, source, root);
        assert_eq!(
            result.setup_files,
            vec![
                PathBuf::from("/project/scripts/direct-win.ts"),
                PathBuf::from("/project/scripts/win-patch.ts"),
                PathBuf::from("/project/scripts/after-env.ts"),
            ]
        );
        assert!(
            result.referenced_dependencies.is_empty(),
            "dynamic placeholder must not leak into referenced dependencies: {:?}",
            result.referenced_dependencies
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn resolve_config_anchors_nested_and_workspace_configs_to_package_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::create_dir_all(root.join(".config")).unwrap();
        std::fs::create_dir_all(root.join("packages/api")).unwrap();
        std::fs::write(root.join("packages/api/package.json"), "{}").unwrap();

        let plugin = OpenapiTsPlugin;
        let source = r#"
export default {
  input: "./openapi.json",
  output: {
    path: "./generated",
    postProcess: [{ command: "bun", args: ["scripts/patch.ts"] }],
  },
};
"#;

        // Subdirectory config without package.json resolves commands from root
        let nested = plugin.resolve_config(&root.join("config/openapi-ts.config.ts"), source, root);
        assert_eq!(nested.setup_files, vec![root.join("scripts/patch.ts")]);
        assert!(
            nested
                .always_used_files
                .contains(&"config/openapi-ts.config.ts".to_string()),
            "nested config should be marked always used: {:?}",
            nested.always_used_files
        );

        // `.config/openapi-ts.ts` resolves commands from root
        let dot_config = plugin.resolve_config(&root.join(".config/openapi-ts.ts"), source, root);
        assert_eq!(dot_config.setup_files, vec![root.join("scripts/patch.ts")]);

        // Workspace config with its own package.json resolves commands from the workspace package
        let ws = plugin.resolve_config(
            &root.join("packages/api/openapi-ts.config.ts"),
            source,
            root,
        );
        assert_eq!(
            ws.setup_files,
            vec![root.join("packages/api/scripts/patch.ts")]
        );
    }
}
