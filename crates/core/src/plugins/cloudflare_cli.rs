//! Cloudflare's cf CLI loads cloudflare.config.ts and bundles the modules
//! named by worker.entrypoint or imported with the cf-worker attribute.

use std::path::{Path, PathBuf};

use fallow_extract::JsText;
use oxc_ast::ast::{Expression, Statement};

use super::{Plugin, PluginResult, config_parser, module_request};
use crate::discover::project_read;

pub const CONFIG: &str = "cloudflare.config.ts";

pub struct CloudflareCliPlugin;

impl Plugin for CloudflareCliPlugin {
    fn name(&self) -> &'static str {
        "cloudflare-cli"
    }

    fn is_enabled_with_files(
        &self,
        _deps: &[String],
        _root: &Path,
        files: &[PathBuf],
        _index: Option<&super::registry::ConfigCandidateIndex>,
    ) -> bool {
        // A Worker directory need not have its own package.json.
        files.iter().any(|path| path.ends_with(CONFIG))
    }

    fn discovered_configs_only(&self) -> bool {
        true
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        &["**/cloudflare.config.ts"]
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        &[CONFIG]
    }

    fn always_used(&self) -> &'static [&'static str] {
        self.config_patterns()
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        &["cf"]
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        ast.read(|program| {
            let mut result = PluginResult::default();
            if let Some(entry) = config_parser::find_config_object(program)
                .and_then(|obj| config_parser::property_expr(obj, "worker"))
                .and_then(worker_entrypoint)
            {
                add_worker(&mut result, &entry, ast.path, root);
            }
            // Production excludes the root config from the source graph.
            for statement in &program.body {
                let Statement::ImportDeclaration(import) = statement else {
                    continue;
                };
                if !import.import_kind.is_type()
                    && import.with_clause.as_ref().is_some_and(|clause| {
                        clause.with_entries.iter().any(|attribute| {
                            attribute.key.as_js_str() == "type"
                                && attribute.value.value == "cf-worker"
                        })
                    })
                {
                    let source = import.source.value.text();
                    if module_request::is_local_module_specifier(&source) {
                        add_worker(&mut result, &source, ast.path, root);
                    }
                }
            }
            Some(result)
        })
        .unwrap_or_default()
    }
}

fn worker_entrypoint(worker: &Expression<'_>) -> Option<String> {
    let worker = worker.get_inner_expression();
    if let Expression::CallExpression(call) = worker
        && !matches!(&call.callee, Expression::Identifier(id) if id.name == "defineWorker")
    {
        return None;
    }
    let obj = config_parser::extract_object_from_expression(worker)?;
    config_parser::property_string(obj, "entrypoint")
}

fn add_worker(result: &mut PluginResult, source: &str, config: &Path, root: &Path) {
    let dir = config.parent().unwrap_or(root);
    let path = config_parser::lexical_normalize(&dir.join(source));
    if source.is_empty() || !path.starts_with(project_read::config_project_root(root)) {
        return;
    }
    let file = module_request::resolve_local_module(dir, source);
    if let Ok(relative) = file.strip_prefix(root) {
        let pattern = globset::escape(&config_parser::path_to_config_string(relative));
        result.push_entry_export_credit(pattern.clone(), ["default"]);
        result.push_entry_pattern(pattern);
    } else if let Some(relative) = config_parser::parent_relative_path(&file, root) {
        let pattern = globset::escape(&relative);
        result.push_parent_relative_entry_export_credit(pattern.clone(), ["default"]);
        result.push_parent_relative_entry_pattern(pattern);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_literal_entrypoint_relative_to_config() {
        let result = CloudflareCliPlugin.resolve_fixture(
            Path::new("/repo/api/cloudflare.config.ts"),
            r#"export default defineConfig({ worker: { entrypoint: "./[id].ts" } });"#,
            Path::new("/repo"),
        );
        assert_eq!(result.entry_patterns, [globset::escape("api/[id].ts")]);
    }

    #[test]
    fn only_worker_imports_become_entries() {
        let result = CloudflareCliPlugin.resolve_fixture(
            Path::new("/repo/cloudflare.config.ts"),
            r#"
                import "./helper.ts";
                import * as external from "worker-kit" with { type: "cf-worker" };
                import data from "./data.json" with { type: "json" };
                import * as worker from "./worker.ts" with { type: "cf-worker" };
            "#,
            Path::new("/repo"),
        );
        assert_eq!(result.entry_patterns, ["worker.ts"]);
    }
}
