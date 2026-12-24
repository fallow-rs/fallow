//! The service worker that the `pwa` key of a Nuxt config names.
//!
//! `@vite-pwa/nuxt` reads its options from the `pwa` key. A local module can
//! read the same key and call `VitePWA(...)` itself. No module imports the
//! source of the worker, so the file is an entry point (issue #7214).

use std::path::{Path, PathBuf};

use oxc_ast::ast::{Expression, ObjectExpression, Program};

use super::super::nitro::manifests_above;
use super::super::package_major::range_max_major;
use super::super::vite_plugin_pwa::{
    INJECT_MANIFEST, active_strategy, src_dir_worker, static_string, worker_entry_rule,
};
use super::{PluginResult, config_parser, default_nuxt_src_dir, extract_nuxt_src_dir};

const NUXT_MODULE: &str = "@vite-pwa/nuxt";
const VITE_PLUGIN: &str = "vite-plugin-pwa";
/// The first major of `@vite-pwa/nuxt` that reads `swSrc` and not `srcDir`.
const SW_SRC_MAJOR: u64 = 2;

/// The options that name the worker source, which depend on the package that
/// reads the `pwa` key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkerOptions {
    /// `@vite-pwa/nuxt` 2 and later.
    SwSrc,
    /// `vite-plugin-pwa`, which `@vite-pwa/nuxt` 1 also calls.
    SrcDir,
    /// The version of `@vite-pwa/nuxt` is not known. `swSrc` wins, because
    /// only version 2 reads it.
    Either,
}

impl WorkerOptions {
    /// `None` when no package reads the `pwa` key.
    fn of_project(app_dir: &Path, root: &Path, modules: &[String]) -> Option<Self> {
        manifests_above(app_dir, root)
            .find_map(|(_, pkg)| {
                if let Some(range) = pkg.concrete_dependency_specs(NUXT_MODULE).next() {
                    return Some(match range_max_major(NUXT_MODULE, range) {
                        Some(major) if major >= SW_SRC_MAJOR => Self::SwSrc,
                        Some(_) => Self::SrcDir,
                        None => Self::Either,
                    });
                }
                pkg.has_dependency(VITE_PLUGIN).then_some(Self::SrcDir)
            })
            .or_else(|| {
                let registers_module = modules.iter().any(|module| module == NUXT_MODULE);
                registers_module.then_some(Self::Either)
            })
    }
}

/// The option objects of `@vite-pwa/nuxt` 2 that hold `swSrc`, each with the
/// `strategies` values that select it.
const SW_SRC_OPTIONS: &[(&str, &[&str])] = &[
    ("injectManifest", &[INJECT_MANIFEST, "inject-manifest"]),
    ("buildSW", &["buildSW", "build-sw"]),
];

/// The source of the worker that one `pwa` value names.
enum WorkerSource {
    /// `srcDir` and `filename`. The base is the Nuxt source directory, which
    /// is the Vite root of a Nuxt app.
    SrcDir([String; 2]),
    /// `swSrc`. The base is the Nuxt root directory, and a Nuxt directory
    /// alias can start the path.
    SwSrc(String),
}

/// Add the worker of the `pwa` key. The value is an object or a constant. The
/// config can import the constant from a relative module.
pub(super) fn add_pwa_entry(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
    modules: &[String],
) {
    if !ast.source.contains("pwa") {
        return;
    }
    let app_dir = ast.path.parent().unwrap_or(root);
    let Some(options) = WorkerOptions::of_project(app_dir, root, modules) else {
        return;
    };
    let mut workers = Vec::new();
    ast.visit_config_objects(|config, program| {
        if let Some(property) = config_parser::find_property(config, "pwa") {
            workers.extend(read_pwa_value(&property.value, program, ast.path, options));
        }
    });
    if workers.is_empty() {
        return;
    }
    let src_dir = extract_nuxt_src_dir(ast, root).map_or_else(
        || app_dir.join(default_nuxt_src_dir(app_dir)),
        |dir| root.join(dir),
    );
    for worker in workers {
        let rule = match worker {
            WorkerSource::SrcDir(segments) => worker_entry_rule(&src_dir, &segments, root),
            WorkerSource::SwSrc(path) => {
                let (base, path) = sw_src_location(&path, app_dir, &src_dir);
                worker_entry_rule(&base, &[path], root)
            }
        };
        if let Some(rule) = rule
            && !result.entry_patterns.contains(&rule)
        {
            result.entry_patterns.push(rule);
        }
    }
}

/// The base directory and the rest of a `swSrc` path.
fn sw_src_location(path: &str, app_dir: &Path, src_dir: &Path) -> (PathBuf, String) {
    let aliases = [
        ("~/", src_dir),
        ("@/", src_dir),
        ("~~/", app_dir),
        ("@@/", app_dir),
    ];
    aliases
        .iter()
        .find_map(|(alias, dir)| Some((dir.to_path_buf(), path.strip_prefix(alias)?.to_string())))
        .unwrap_or_else(|| (app_dir.to_path_buf(), path.to_string()))
}

fn read_pwa_value(
    value: &Expression<'_>,
    program: &Program<'_>,
    config_path: &Path,
    worker_options: WorkerOptions,
) -> Option<WorkerSource> {
    if let Expression::Identifier(id) = value.get_inner_expression()
        && let Some((specifier, imported)) =
            config_parser::find_relative_import_binding(program, id.name.as_str())
    {
        let (path, source) = config_parser::resolve_sibling_module(config_path, &specifier)?;
        return config_parser::alias_resolve::read_module_export(
            &source,
            &path,
            imported.as_deref(),
            |value, program| read_local_value(value, program, worker_options),
        );
    }
    read_local_value(value, program, worker_options)
}

/// Read an options object, or the constant of `program` that holds it.
fn read_local_value(
    value: &Expression<'_>,
    program: &Program<'_>,
    worker_options: WorkerOptions,
) -> Option<WorkerSource> {
    let value = match value.get_inner_expression() {
        Expression::Identifier(id) => {
            config_parser::find_exported_init(program, Some(id.name.as_str()))?
                .get_inner_expression()
        }
        value => value,
    };
    match value {
        Expression::ObjectExpression(options) => worker_source(options, worker_options),
        _ => None,
    }
}

fn worker_source(
    options: &ObjectExpression<'_>,
    worker_options: WorkerOptions,
) -> Option<WorkerSource> {
    let strategy = active_strategy(options)?;
    if worker_options != WorkerOptions::SrcDir {
        let sw_src = SW_SRC_OPTIONS
            .iter()
            .find(|(_, strategies)| strategies.contains(&strategy.as_str()))
            .and_then(|(key, _)| config_parser::property_object(options, key))
            .and_then(|options| config_parser::find_property(options, "swSrc"));
        if let Some(sw_src) = sw_src {
            return static_string(&sw_src.value).map(WorkerSource::SwSrc);
        }
    }
    if worker_options == WorkerOptions::SwSrc || strategy != INJECT_MANIFEST {
        return None;
    }
    src_dir_worker(options).map(WorkerSource::SrcDir)
}

#[cfg(test)]
mod tests {
    use super::super::NuxtPlugin;
    use crate::plugins::Plugin;

    /// The entry rules for a `pwa` value of an app in `app/`.
    fn workers(pwa: &str) -> Vec<(String, bool)> {
        let temp = tempfile::tempdir().expect("project");
        std::fs::create_dir_all(temp.path().join("app")).expect("source directory");
        std::fs::create_dir_all(temp.path().join("config")).expect("config directory");
        std::fs::write(
            temp.path().join("config/pwa.ts"),
            "export const pwa: Options = {\n\
               disable: isDevelopment && process.env.DEV_PWA !== 'true',\n\
               strategies: 'injectManifest', srcDir: '../worker', filename: 'imported.ts',\n\
             };\n",
        )
        .expect("PWA options");
        let source = format!(
            "import {{ pwa as shared }} from './config/pwa';\n\
             export default defineNuxtConfig({{ modules: ['@vite-pwa/nuxt'], pwa: {pwa} }});\n"
        );
        NuxtPlugin
            .resolve_fixture(&temp.path().join("nuxt.config.ts"), &source, temp.path())
            .entry_patterns
            .into_iter()
            .map(|rule| (rule.pattern, rule.parent_relative))
            .collect()
    }

    #[test]
    fn the_worker_starts_at_the_source_directory_or_the_root_directory() {
        for (pwa, expected) in [
            (
                "{ strategies: 'injectManifest', srcDir: '../worker', filename: 'sw.ts' }",
                "worker/sw.ts",
            ),
            (
                "{ strategies: 'injectManifest', filename: 'sw.ts' }",
                "app/public/sw.ts",
            ),
            ("shared", "worker/imported.ts"),
            (
                "{ strategies: 'build-sw', buildSW: { swSrc: 'worker/sw.ts' } }",
                "worker/sw.ts",
            ),
            (
                "{ strategies: 'buildSW', buildSW: { swSrc: '~/sw.ts' as const } }",
                "app/sw.ts",
            ),
        ] {
            assert_eq!(workers(pwa), [(expected.to_string(), false)], "{pwa}");
        }
        assert_eq!(
            workers("{ strategies: 'injectManifest', srcDir: '../../shared', filename: 'sw.ts' }"),
            [("../shared/sw.ts".to_string(), true)]
        );
    }

    #[test]
    fn options_without_a_source_worker_add_no_entry() {
        for pwa in [
            "{ srcDir: '../worker', filename: 'sw.ts' }",
            "{ strategies: 'generateSW', srcDir: '../worker', filename: 'sw.ts' }",
            "{ strategies: 'injectManifest', disable: true, filename: 'sw.ts' }",
            "{ strategies: 'injectManifest', filename: workerName }",
            "{ strategies: 'injectManifest', injectManifest: { swSrc: workerName } }",
            "{ ...base, strategies: 'injectManifest', filename: 'sw.ts' }",
        ] {
            assert!(workers(pwa).is_empty(), "{pwa}");
        }
    }

    /// Version 1 passes the options to `vite-plugin-pwa`, and version 2 reads
    /// only `swSrc`. A project without these packages has no worker.
    #[test]
    fn the_installed_package_selects_the_options() {
        let pwa = "{ strategies: 'injectManifest', srcDir: '../worker', filename: 'sw.ts', \
                    injectManifest: { swSrc: 'worker/v2.js' } }";
        for (dependencies, expected) in [
            (r#""@vite-pwa/nuxt": "^2.0.5""#, Some("worker/v2.js")),
            (r#""@vite-pwa/nuxt": "^1.1.1""#, Some("worker/sw.ts")),
            (r#""@vite-pwa/nuxt": "catalog:""#, Some("worker/v2.js")),
            (r#""vite-plugin-pwa": "^1.2.0""#, Some("worker/sw.ts")),
            (r#""nuxt": "^4.0.0""#, None),
        ] {
            let temp = tempfile::tempdir().expect("project");
            std::fs::create_dir_all(temp.path().join("app")).expect("source directory");
            std::fs::write(
                temp.path().join("package.json"),
                format!(r#"{{"name":"app","dependencies":{{{dependencies}}}}}"#),
            )
            .expect("manifest");
            let result = NuxtPlugin.resolve_fixture(
                &temp.path().join("nuxt.config.ts"),
                &format!(
                    "const options = {pwa};\nexport default defineNuxtConfig({{ pwa: options }});\n"
                ),
                temp.path(),
            );
            let patterns: Vec<&str> = result
                .entry_patterns
                .iter()
                .map(|rule| rule.pattern.as_str())
                .collect();
            assert_eq!(patterns, Vec::from_iter(expected), "{dependencies}");
        }
    }
}
