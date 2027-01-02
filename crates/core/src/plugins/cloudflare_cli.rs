//! Cloudflare's cf CLI loads cloudflare.config.ts and bundles the modules
//! named by worker.entrypoint or imported with the cf-worker attribute.

use std::path::{Path, PathBuf};

use fallow_extract::JsText;
use oxc_ast::ast::{CallExpression, Expression, ObjectProperty, Statement};
use oxc_ast_visit::{Visit, walk};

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
            let mut workers = WorkerEntrypoints::default();
            workers.visit_program(program);
            for entry in &workers.paths {
                add_worker(&mut result, entry, ast.path, root);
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

/// The literal `entrypoint` paths of each Worker definition: a `worker` property
/// or a `defineWorker` call. A config can select a Worker by mode, or export one
/// for a binding, so each definition counts.
#[derive(Default)]
struct WorkerEntrypoints {
    in_worker: bool,
    paths: Vec<String>,
}

impl WorkerEntrypoints {
    fn add_paths(&mut self, value: &Expression<'_>) {
        let value = value.get_inner_expression();
        if let Expression::ConditionalExpression(choice) = value {
            self.add_paths(&choice.consequent);
            self.add_paths(&choice.alternate);
        } else if let Some(path) = config_parser::expression_to_string(value)
            && !self.paths.contains(&path)
        {
            self.paths.push(path);
        }
    }
}

impl<'a> Visit<'a> for WorkerEntrypoints {
    /// `bindings.worker({ entrypoint })` names an export and not a file, so only
    /// the arguments of `defineWorker` define a Worker.
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        let defines_worker =
            matches!(&call.callee, Expression::Identifier(id) if id.name == "defineWorker");
        let outer = std::mem::replace(&mut self.in_worker, defines_worker);
        walk::walk_call_expression(self, call);
        self.in_worker = outer;
    }

    fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
        let name = property.key.static_name();
        let key = name.as_ref().and_then(|name| name.as_str());
        if self.in_worker && key == Some("entrypoint") {
            self.add_paths(&property.value);
        }
        let outer = std::mem::replace(&mut self.in_worker, key == Some("worker"));
        walk::walk_object_property(self, property);
        self.in_worker = outer;
    }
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
    fn each_worker_definition_names_its_entrypoint() {
        let result = CloudflareCliPlugin.resolve_fixture(
            Path::new("/repo/cloudflare.config.ts"),
            r#"
                export const rooms = defineWorker({ entrypoint: "./rooms.ts" });
                const jobs = defineWorker(() => ({ entrypoint: "./jobs.ts" }));
                export default defineConfig(({ mode }) => {
                    if (mode === "jobs") return { worker: jobs };
                    if (mode === "admin") return { worker: { entrypoint: "./admin.ts" } };
                    return {
                        worker: {
                            entrypoint: mode === "test" ? "./test.ts" : "./main.ts",
                            env: {
                                ROOMS: bindings.worker({ worker: rooms, entrypoint: "Rooms" }),
                                SETTINGS: { entrypoint: "./settings.ts" },
                            },
                        },
                    };
                });
            "#,
            Path::new("/repo"),
        );
        let mut entries: Vec<_> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();
        entries.sort_unstable();
        assert_eq!(
            entries,
            ["admin.ts", "jobs.ts", "main.ts", "rooms.ts", "test.ts"]
        );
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
