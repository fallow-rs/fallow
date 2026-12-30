//! Plugin-owned facts about whether a package's production output is
//! self-contained.
//!
//! The `dev-dependencies-in-production` rule skips packages whose framework
//! plugin proves that production output bundles or traces `devDependencies`
//! instead of resolving them from `node_modules` at runtime. Each framework
//! answers from its own manifest and config semantics; plugins that do not
//! answer leave the strict check active.

use std::path::Path;

use fallow_config::PackageJson;
use oxc_ast::ast::{
    ArrowFunctionBody, AssignmentTarget, BindingPattern, CallExpression,
    ExportDefaultDeclarationKind, Expression, FunctionBody, MemberExpression, ObjectExpression,
    ObjectPropertyKind, Program, Statement, VariableDeclarationKind,
};
use rustc_hash::FxHashSet;

use crate::discover::project_read;
use crate::scripts::command_args::{
    package_has_server_start_script, package_scripts_pass_explicit_config,
    package_scripts_run_vite_ssr,
};

use super::config_parser::{self, ParsedConfigAst};
use super::{AggregatedPluginResult, PluginResult};

/// Whether a plugin's config or manifest shows that the package's production
/// output is self-contained.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ProductionOutputBundling {
    /// This plugin or config makes no claim about production bundling.
    #[default]
    Unknown,
    /// This plugin knows the production output does not resolve `devDependencies`
    /// from `node_modules` at runtime.
    SelfContained,
    /// This config or manifest disproves self-contained output (for example
    /// Astro `output: "server"` or Vite `build.lib`), overriding `SelfContained`.
    ExternalRuntime,
}

/// Framework and server-runtime plugins that own the application build of a
/// package. When any of these plugins is active in the same scope as `vite`,
/// `vite` stands down instead of classifying the package as a pure client SPA.
const VITE_SUPERSEDING_FRAMEWORK_PLUGINS: &[&str] = &[
    "adonis",
    "analog",
    "angular",
    "astro",
    "browser-extension",
    "capacitor",
    "docusaurus",
    "dumi",
    "egg",
    "electron",
    "eleventy",
    "ember",
    "expo",
    "expo-router",
    "fumadocs",
    "gatsby",
    "ionic",
    "kibana",
    "nestjs",
    "nextjs",
    "nitro",
    "nodemon",
    "nuxt",
    "opennext-cloudflare",
    "pm2",
    "qwik",
    "react-native",
    "react-router",
    "redwoodsdk",
    "remix",
    "rspress",
    "serverless-framework",
    "solid-start",
    "sveltekit",
    "vite-ruby",
    "vitepress",
    "waku",
    "wrangler",
    "wxt",
];

/// Astro server adapter packages. Their presence indicates an on-demand server
/// runtime rather than static-only output when no `astro.config.*` proves
/// otherwise.
const ASTRO_ADAPTER_PACKAGES: &[&str] = &[
    "@astrojs/node",
    "@astrojs/vercel",
    "@astrojs/netlify",
    "@astrojs/cloudflare",
    "@astrojs/deno",
    "@astrojs/aws-amplify",
    "@astrojs/sst",
];

/// Packages in `package.json` or `vite.config.*` that indicate a server, SSR,
/// or backend-coupled runtime rather than a standalone client Vite SPA.
const VITE_NON_SPA_PACKAGES: &[&str] = &[
    "@analogjs/platform",
    "@analogjs/vite-plugin-angular",
    "@cloudflare/vite-plugin",
    "@hapi/hapi",
    "@hono/vite-build",
    "@hono/vite-dev-server",
    "@react-router/dev",
    "@remix-run/dev",
    "@sveltejs/kit",
    "@tanstack/react-start",
    "@tanstack/solid-start",
    "astro",
    "electron-vite",
    "express",
    "fastify",
    "hono",
    "koa",
    "laravel-vite-plugin",
    "nitro",
    "rwsdk",
    "vike",
    "vinxi",
    "vite-plugin-electron",
    "vite-plugin-node",
    "vite-plugin-ruby",
    "vite-plugin-ssr",
    "waku",
];

/// Nuxt config filenames probed when distinguishing a Nuxt app from a
/// `@nuxt/kit` module-authoring project.
pub(super) const NUXT_CONFIG_FILES: &[&str] = &[
    "nuxt.config.ts",
    "nuxt.config.js",
    "nuxt.config.mjs",
    "nuxt.config.cjs",
    "nuxt.config.mts",
    "nuxt.config.cts",
];

const SVELTEKIT_CONFIG_FILES: &[&str] = &[
    "svelte.config.js",
    "svelte.config.cjs",
    "svelte.config.mjs",
    "svelte.config.ts",
];

const ASTRO_CONFIG_FILES: &[&str] = &[
    "astro.config.ts",
    "astro.config.js",
    "astro.config.mjs",
    "astro.config.cjs",
    "astro.config.mts",
    "astro.config.cts",
];

/// Maximum top-level `const` hops when resolving a strict static config object.
const MAX_STRICT_BINDING_HOPS: u8 = 4;

impl PluginResult {
    /// Record `bundling` for the package root itself (from
    /// `resolve_package_json`).
    pub(super) fn set_production_output_bundling(&mut self, bundling: ProductionOutputBundling) {
        if bundling != ProductionOutputBundling::Unknown {
            self.production_output_bundling
                .push((String::new(), bundling));
        }
    }

    /// Record `bundling` for the directory of `config_path` relative to `root`.
    /// A config outside `root` (such as a root-fallback config read during a
    /// workspace run) is ignored so it cannot leak into the workspace.
    pub(super) fn set_config_production_output_bundling(
        &mut self,
        config_path: &Path,
        root: &Path,
        bundling: ProductionOutputBundling,
    ) {
        if bundling == ProductionOutputBundling::Unknown {
            return;
        }
        let Some(scope) = config_scope_relative_to_root(config_path, root) else {
            return;
        };
        self.production_output_bundling.push((scope, bundling));
    }
}

impl AggregatedPluginResult {
    /// Return `true` when an active framework plugin proves that the package at
    /// `scope` (`""` for the root project, or the workspace prefix) builds a
    /// self-contained production output.
    ///
    /// When a higher-level framework plugin is active in the same `scope`,
    /// `vite` stands down so that framework owns the verdict. Any active
    /// non-`vite` plugin reporting `ExternalRuntime` in `scope` vetoes the
    /// exemption across all plugins for that scope.
    #[must_use]
    pub(crate) fn has_self_contained_production_output(&self, scope: &str) -> bool {
        let vite_superseded = self.active_plugin_scopes.iter().any(|(plugin, p_scope)| {
            p_scope == scope && VITE_SUPERSEDING_FRAMEWORK_PLUGINS.contains(&plugin.as_str())
        });

        let mut self_contained: FxHashSet<&str> = FxHashSet::default();
        let mut external_runtime: FxHashSet<&str> = FxHashSet::default();
        let mut framework_veto = false;
        for (entry_scope, plugin, state) in &self.production_output_bundling {
            if entry_scope != scope || (plugin == "vite" && vite_superseded) {
                continue;
            }
            match state {
                ProductionOutputBundling::SelfContained => {
                    self_contained.insert(plugin.as_str());
                }
                ProductionOutputBundling::ExternalRuntime => {
                    external_runtime.insert(plugin.as_str());
                    if plugin != "vite" {
                        framework_veto = true;
                    }
                }
                ProductionOutputBundling::Unknown => {}
            }
        }

        !framework_veto
            && self_contained
                .iter()
                .any(|plugin| !external_runtime.contains(plugin))
    }
}

/// Apply `ws_prefix` to every package-relative scope in
/// `production_output_bundling`.
pub(super) fn prefix_production_output_bundling(
    entries: &mut [(String, String, ProductionOutputBundling)],
    ws_prefix: &str,
) {
    if ws_prefix.is_empty() {
        return;
    }
    for (scope, _, _) in entries {
        if scope.is_empty() {
            *scope = ws_prefix.to_string();
        } else {
            *scope = format!("{ws_prefix}/{scope}");
        }
    }
}

/// The directory of `config_path` relative to `root` using `/` separators, or
/// `None` when `config_path` lies outside `root`.
fn config_scope_relative_to_root(config_path: &Path, root: &Path) -> Option<String> {
    let dir = config_path.parent()?;
    let rel = if dir.is_absolute() {
        dir.strip_prefix(root).ok()?
    } else {
        dir
    };
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(seg) => parts.push(seg.to_string_lossy()),
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// SvelteKit bundles `devDependencies` into build output for every app adapter,
/// keeping `dependencies` external for `adapter-node`. Libraries packaged with
/// `@sveltejs/package` (`svelte-package`) ship unbundled `src/lib` files and
/// veto the exemption. A package without `src/routes` or a SvelteKit/Vite
/// config file at `root` (for example a monorepo root hoisting `@sveltejs/kit`)
/// makes no claim.
pub(super) fn sveltekit_package_bundling(
    pkg: &PackageJson,
    root: &Path,
) -> ProductionOutputBundling {
    let deps = pkg.all_dependency_names();
    if deps.iter().any(|d| d == "@sveltejs/package") {
        return ProductionOutputBundling::ExternalRuntime;
    }
    let runs_svelte_package = pkg.scripts.as_ref().is_some_and(|scripts| {
        scripts
            .values()
            .any(|script| script.split_whitespace().any(|t| t == "svelte-package"))
    });
    if runs_svelte_package {
        return ProductionOutputBundling::ExternalRuntime;
    }
    let owns_app = project_read::is_probed_dir(&root.join("src/routes"))
        || SVELTEKIT_CONFIG_FILES
            .iter()
            .any(|name| project_read::probed_exists(&root.join(name)));
    if owns_app {
        ProductionOutputBundling::SelfContained
    } else {
        ProductionOutputBundling::Unknown
    }
}

/// Nitro compiles production builds into a self-contained `.output` directory.
/// Requires Nitro config, server directories or a server entry at `root`, so a
/// monorepo root hoisting `nitro` or `nitropack` makes no claim. The `nitro`
/// plugin detects the server entry.
pub(super) fn nitro_package_bundling(
    root: &Path,
    has_server_entry: bool,
) -> ProductionOutputBundling {
    let owns_app = has_server_entry
        || super::nitro::CONFIG_FILES
            .iter()
            .any(|name| project_read::probed_exists(&root.join(name)))
        || ["routes", "api", "server"]
            .iter()
            .any(|dir| project_read::is_probed_dir(&root.join(dir)));
    if owns_app {
        ProductionOutputBundling::SelfContained
    } else {
        ProductionOutputBundling::Unknown
    }
}

/// Nuxt builds on Nitro's self-contained `.output` directory. Nuxt module
/// authoring projects (`@nuxt/kit` without `nuxt`, `@nuxt/module-builder`, or
/// `src/module.{ts,js}`) ship unbundled modules and veto the exemption across
/// plugins (including `nitro`).
pub(super) fn nuxt_package_bundling(pkg: &PackageJson, root: &Path) -> ProductionOutputBundling {
    let deps = pkg.all_dependency_names();
    if deps.iter().any(|d| d == "@nuxt/module-builder") {
        return ProductionOutputBundling::ExternalRuntime;
    }
    if project_read::probed_exists(&root.join("src/module.ts"))
        || project_read::probed_exists(&root.join("src/module.js"))
    {
        return ProductionOutputBundling::ExternalRuntime;
    }
    let has_nuxt_config = NUXT_CONFIG_FILES
        .iter()
        .any(|name| project_read::probed_exists(&root.join(name)));
    let has_nuxt_dep = deps.iter().any(|d| d == "nuxt");
    if !has_nuxt_dep && !has_nuxt_config {
        return ProductionOutputBundling::ExternalRuntime;
    }
    let owns_app = has_nuxt_config
        || ["app.vue", "app/app.vue"]
            .iter()
            .any(|file| project_read::probed_exists(&root.join(file)))
        || ["pages", "app/pages", "server"]
            .iter()
            .any(|dir| project_read::is_probed_dir(&root.join(dir)));
    if owns_app {
        ProductionOutputBundling::SelfContained
    } else {
        ProductionOutputBundling::Unknown
    }
}

/// Next.js is self-contained only when `next.config.*` statically sets
/// `output: "export"`. Any other or unreadable `next.config.*` returns
/// `ExternalRuntime` so conflicting configs (for example `next.config.js`
/// alongside a stale `next.config.ts`) decline the exemption.
pub(super) fn nextjs_config_bundling(ast: &ParsedConfigAst<'_, '_>) -> ProductionOutputBundling {
    let is_static_export = ast
        .read(|program| {
            let obj = strict_static_config_object(program, &["defineConfig"])?;
            if object_has_spread_or_dynamic_key(obj) {
                return Some(false);
            }
            let output = config_parser::property_expr(obj, "output")?;
            Some(string_literal_value(output).as_deref() == Some("export"))
        })
        .unwrap_or(false);
    if is_static_export {
        ProductionOutputBundling::SelfContained
    } else {
        ProductionOutputBundling::ExternalRuntime
    }
}

/// Astro defaults to static HTML output when no server adapter is declared,
/// no script passes an explicit `--config` / `-c` file, and `root` owns an
/// Astro app (`src/pages` or `astro.config.*`).
pub(super) fn astro_package_bundling(pkg: &PackageJson, root: &Path) -> ProductionOutputBundling {
    if package_scripts_pass_explicit_config(pkg, &["astro"]) {
        return ProductionOutputBundling::ExternalRuntime;
    }
    let deps = pkg.all_dependency_names();
    if deps
        .iter()
        .any(|d| ASTRO_ADAPTER_PACKAGES.contains(&d.as_str()))
    {
        return ProductionOutputBundling::Unknown;
    }
    let owns_app = project_read::is_probed_dir(&root.join("src/pages"))
        || ASTRO_CONFIG_FILES
            .iter()
            .any(|name| project_read::probed_exists(&root.join(name)));
    if owns_app {
        ProductionOutputBundling::SelfContained
    } else {
        ProductionOutputBundling::Unknown
    }
}

/// Evaluate `astro.config.*` for static-only output. Any configured `adapter`,
/// non-`"static"` `output`, spread, dynamic key, or unreadable config returns
/// `ExternalRuntime` so Astro 4 `hybrid`/`server` and Astro 5 adapter-backed
/// `static` builds stay strict.
pub(super) fn astro_config_bundling(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
) -> ProductionOutputBundling {
    ast.query(|ast| {
        ast.read(|program| {
            let obj = strict_static_config_object(program, &["defineConfig"])?;
            if object_has_spread_or_dynamic_key(obj) {
                return Some(ProductionOutputBundling::ExternalRuntime);
            }
            if config_parser::property_expr(obj, "adapter")
                .is_some_and(|expr| !is_null_or_undefined(expr))
            {
                return Some(ProductionOutputBundling::ExternalRuntime);
            }
            if let Some(output) = config_parser::property_expr(obj, "output")
                && string_literal_value(output).as_deref() != Some("static")
            {
                return Some(ProductionOutputBundling::ExternalRuntime);
            }
            Some(ProductionOutputBundling::SelfContained)
        })
        .unwrap_or(ProductionOutputBundling::ExternalRuntime)
    })
    .unwrap_or(ProductionOutputBundling::ExternalRuntime)
}

/// Evaluate `package.json` and `root/index.html` for a pure client Vite SPA.
///
/// Manifest library/entry fields (`main`, `module`, `bin`, `exports`), server
/// or SSR packages, explicit `--config`/`-c` script configs, `vite build --ssr`,
/// or a Node/Bun/Deno `start`/`serve` script return `ExternalRuntime`,
/// preventing any `vite.config.*` from claiming self-contained output.
/// Otherwise, an `index.html` at `root` yields `SelfContained`; absence of
/// `index.html` yields `Unknown` so a `vite.config.*` with custom `root` or
/// HTML `input` can still answer.
pub(super) fn vite_package_bundling(pkg: &PackageJson, root: &Path) -> ProductionOutputBundling {
    if pkg.main.is_some() || pkg.module.is_some() || pkg.exports.is_some() || pkg.bin.is_some() {
        return ProductionOutputBundling::ExternalRuntime;
    }
    let deps = pkg.all_dependency_names();
    if deps
        .iter()
        .any(|d| VITE_NON_SPA_PACKAGES.contains(&d.as_str()))
    {
        return ProductionOutputBundling::ExternalRuntime;
    }
    if package_scripts_run_vite_ssr(pkg)
        || package_scripts_pass_explicit_config(pkg, &["vite", "rolldown-vite", "vp"])
        || package_has_server_start_script(pkg, false)
    {
        return ProductionOutputBundling::ExternalRuntime;
    }
    if project_read::probed_exists(&root.join("index.html")) {
        ProductionOutputBundling::SelfContained
    } else {
        ProductionOutputBundling::Unknown
    }
}

/// Evaluate a parsed `vite.config.*` for pure client SPA bundling.
///
/// Any library build (`build.lib`), SSR build (`build.ssr`, `ssr`), non-client
/// `environments`, explicit `external`, non-HTML bundler `input`, server/SSR
/// plugin import, spread, dynamic key, or unreadable config returns
/// `ExternalRuntime`.
pub(super) fn vite_config_bundling(
    ast: &ParsedConfigAst<'_, '_>,
    root: &Path,
) -> ProductionOutputBundling {
    if vite_imports_non_spa_plugin(ast) {
        return ProductionOutputBundling::ExternalRuntime;
    }
    let Some((verdict, has_html_input)) = ast.read(inspect_vite_config_program) else {
        return ProductionOutputBundling::ExternalRuntime;
    };
    if verdict == ProductionOutputBundling::ExternalRuntime {
        return verdict;
    }
    if has_html_input {
        return ProductionOutputBundling::SelfContained;
    }
    if let Some(custom_root) = super::vite::vite_root(ast, root)
        && project_read::probed_exists(&root.join(custom_root).join("index.html"))
    {
        return ProductionOutputBundling::SelfContained;
    }
    ProductionOutputBundling::Unknown
}

fn vite_imports_non_spa_plugin(ast: &ParsedConfigAst<'_, '_>) -> bool {
    ast.imports_and_requires().iter().any(|spec| {
        let pkg = crate::resolve::extract_package_name(spec);
        VITE_NON_SPA_PACKAGES.contains(&pkg.as_str())
    })
}

fn inspect_vite_config_program(program: &Program<'_>) -> Option<(ProductionOutputBundling, bool)> {
    let obj = strict_static_config_object(program, &["defineConfig"])?;
    if object_has_spread_or_dynamic_key(obj) {
        return Some((ProductionOutputBundling::ExternalRuntime, false));
    }
    if config_parser::property_expr(obj, "ssr").is_some_and(|expr| !is_disabled_or_undefined(expr))
    {
        return Some((ProductionOutputBundling::ExternalRuntime, false));
    }
    if let Some(envs) = config_parser::property_expr(obj, "environments")
        && !is_client_only_environments(envs)
    {
        return Some((ProductionOutputBundling::ExternalRuntime, false));
    }
    let has_html_input = if let Some(build) = config_parser::property_expr(obj, "build") {
        let Some(build_html) = inspect_vite_build_expr(build) else {
            return Some((ProductionOutputBundling::ExternalRuntime, false));
        };
        build_html
    } else {
        false
    };
    Some((ProductionOutputBundling::Unknown, has_html_input))
}

/// Inspect a Vite `build` object. Returns `None` when the build configures a
/// library, SSR, externalized packages, non-HTML bundler inputs, or unreadable
/// structure; returns `Some(has_html_input)` otherwise.
fn inspect_vite_build_expr(expr: &Expression<'_>) -> Option<bool> {
    if is_disabled_or_undefined(expr) {
        return Some(false);
    }
    let build = config_parser::object_expression(expr)?;
    if object_has_spread_or_dynamic_key(build) {
        return None;
    }
    if config_parser::property_expr(build, "lib")
        .is_some_and(|value| !is_disabled_or_undefined(value))
    {
        return None;
    }
    if config_parser::property_expr(build, "ssr")
        .is_some_and(|value| !is_disabled_or_undefined(value))
    {
        return None;
    }
    let mut has_html_input = false;
    for key in super::vite::BUNDLER_OPTIONS_KEYS {
        let Some(opts_expr) = config_parser::property_expr(build, key) else {
            continue;
        };
        has_html_input |= inspect_bundler_options_expr(opts_expr)?;
    }
    Some(has_html_input)
}

fn inspect_bundler_options_expr(expr: &Expression<'_>) -> Option<bool> {
    if is_disabled_or_undefined(expr) {
        return Some(false);
    }
    let opts = config_parser::object_expression(expr)?;
    if object_has_spread_or_dynamic_key(opts) {
        return None;
    }
    if config_parser::property_expr(opts, "external")
        .is_some_and(|value| !is_disabled_or_undefined(value) && !is_empty_array(value))
    {
        return None;
    }
    let Some(input_expr) = config_parser::property_expr(opts, "input") else {
        return Some(false);
    };
    if is_disabled_or_undefined(input_expr) {
        return Some(false);
    }
    let inputs = collect_static_input_strings(input_expr)?;
    if inputs.is_empty() || !inputs.iter().all(|path| is_html_entry_path(path)) {
        return None;
    }
    Some(true)
}

fn is_client_only_environments(expr: &Expression<'_>) -> bool {
    if is_disabled_or_undefined(expr) {
        return true;
    }
    let Some(envs) = config_parser::object_expression(expr) else {
        return false;
    };
    if object_has_spread_or_dynamic_key(envs) {
        return false;
    }
    envs.properties.iter().all(|prop| {
        let Some(prop) = prop.as_property() else {
            return false;
        };
        if !prop.key.static_name().is_some_and(|name| name == "client") {
            return false;
        }
        let Some(client) = config_parser::object_expression(&prop.value) else {
            return is_disabled_or_undefined(&prop.value);
        };
        if object_has_spread_or_dynamic_key(client) {
            return false;
        }
        if let Some(consumer) = config_parser::property_expr(client, "consumer")
            && string_literal_value(consumer).as_deref() != Some("client")
        {
            return false;
        }
        config_parser::property_expr(client, "build")
            .is_none_or(|build| inspect_vite_build_expr(build).is_some())
    })
}

fn collect_static_input_strings(expr: &Expression<'_>) -> Option<Vec<String>> {
    match expr.get_inner_expression() {
        Expression::ArrayExpression(arr) => {
            let mut out = Vec::with_capacity(arr.elements.len());
            for elem in &arr.elements {
                let s = elem
                    .as_expression()
                    .and_then(config_parser::expression_to_path_string)?;
                out.push(s);
            }
            Some(out)
        }
        Expression::ObjectExpression(obj) => {
            if object_has_spread_or_dynamic_key(obj) {
                return None;
            }
            let mut out = Vec::with_capacity(obj.properties.len());
            for prop in &obj.properties {
                let prop = prop.as_property()?;
                let s = config_parser::expression_to_path_string(&prop.value)?;
                out.push(s);
            }
            Some(out)
        }
        other => string_literal_value(other)
            .or_else(|| config_parser::expression_to_path_string(other))
            .map(|s| vec![s]),
    }
}

fn is_html_entry_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
}

/// Resolve an unambiguous static config object from `program`.
///
/// Accepts only a single `export default` or single `module.exports = ...`
/// with no subsequent writes to `module.exports`, allowlisted transparent
/// single-argument wrappers (such as `defineConfig`), single-return factory
/// callbacks, and unmutated top-level `const` bindings. Rejects conditionals,
/// multi-branch functions, `mergeConfig` / unknown wrappers, and mutated
/// bindings so callers fail closed.
pub(super) fn strict_static_config_object<'a>(
    program: &'a Program<'a>,
    transparent_wrappers: &[&str],
) -> Option<&'a ObjectExpression<'a>> {
    let export_expr = single_exported_config_expr(program)?;
    resolve_strict_expr(
        program,
        export_expr,
        transparent_wrappers,
        MAX_STRICT_BINDING_HOPS,
    )
}

fn single_exported_config_expr<'a>(program: &'a Program<'a>) -> Option<&'a Expression<'a>> {
    let mut found: Option<&Expression<'a>> = None;
    for stmt in &program.body {
        match stmt {
            Statement::ExportDefaultDeclaration(decl) => {
                if found.is_some() {
                    return None;
                }
                match &decl.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                        let body = func.body.as_ref()?;
                        found = Some(single_top_level_return_expr(body)?);
                    }
                    other => found = Some(other.as_expression()?),
                }
            }
            Statement::ExpressionStatement(expr_stmt) => {
                if let Expression::AssignmentExpression(assign) = &expr_stmt.expression {
                    if config_parser::is_module_exports_target(&assign.left) {
                        if found.is_some() {
                            return None;
                        }
                        found = Some(&assign.right);
                    } else if target_mutates_module_exports(&assign.left) {
                        return None;
                    }
                } else if expression_mutates_module_exports(&expr_stmt.expression) {
                    return None;
                }
            }
            _ => {}
        }
    }
    found
}

fn resolve_strict_expr<'a>(
    program: &'a Program<'a>,
    expr: &'a Expression<'a>,
    transparent_wrappers: &[&str],
    hops_left: u8,
) -> Option<&'a ObjectExpression<'a>> {
    match expr.get_inner_expression() {
        Expression::ObjectExpression(obj) => Some(obj),
        Expression::Identifier(id) => {
            let next_hops = hops_left.checked_sub(1)?;
            let name = id.name.as_str();
            let init = single_unmutated_const_init(program, name)?;
            resolve_strict_expr(program, init, transparent_wrappers, next_hops)
        }
        Expression::CallExpression(call) => {
            if call.arguments.len() != 1 || !is_transparent_wrapper(call, transparent_wrappers) {
                return None;
            }
            let arg = call.arguments.first()?.as_expression()?;
            resolve_strict_expr(program, arg, transparent_wrappers, hops_left)
        }
        Expression::ArrowFunctionExpression(arrow) => {
            let inner = match &arrow.body {
                ArrowFunctionBody::FunctionBody(body) => single_top_level_return_expr(body)?,
                body => body.as_expression()?,
            };
            resolve_strict_expr(program, inner, transparent_wrappers, hops_left)
        }
        Expression::FunctionExpression(func) => {
            let body = func.body.as_ref()?;
            let inner = single_top_level_return_expr(body)?;
            resolve_strict_expr(program, inner, transparent_wrappers, hops_left)
        }
        _ => None,
    }
}

fn is_transparent_wrapper(call: &CallExpression<'_>, wrappers: &[&str]) -> bool {
    match call.callee.get_inner_expression() {
        Expression::Identifier(id) => wrappers.contains(&id.name.as_str()),
        _ => false,
    }
}

/// Return the single return expression of `body` only when the entire body
/// contains exactly one `ReturnStatement` and it sits at the top level.
fn single_top_level_return_expr<'a>(body: &'a FunctionBody<'a>) -> Option<&'a Expression<'a>> {
    if count_returns_in_statements(&body.statements) != 1 {
        return None;
    }
    body.statements.iter().find_map(|stmt| match stmt {
        Statement::ReturnStatement(ret) => ret.argument.as_ref(),
        _ => None,
    })
}

/// Return the initializer of `const <name> = <init>` when there is exactly one
/// top-level `const` declaration for `name` and no top-level statement mutates
/// `name` or assigns to its properties.
fn single_unmutated_const_init<'a>(
    program: &'a Program<'a>,
    name: &str,
) -> Option<&'a Expression<'a>> {
    let mut init: Option<&Expression<'a>> = None;
    let mut decl_count = 0usize;
    for stmt in &program.body {
        if let Statement::VariableDeclaration(var_decl) = stmt {
            for declarator in &var_decl.declarations {
                if let BindingPattern::BindingIdentifier(id) = &declarator.id
                    && id.name == name
                {
                    decl_count += 1;
                    if var_decl.kind != VariableDeclarationKind::Const {
                        return None;
                    }
                    init = declarator.init.as_ref();
                }
            }
        }
        if statement_mutates_identifier(stmt, name) {
            return None;
        }
    }
    (decl_count == 1).then_some(init?)
}

fn statement_mutates_identifier(stmt: &Statement<'_>, name: &str) -> bool {
    match stmt {
        Statement::ExpressionStatement(expr_stmt) => {
            expression_mutates_identifier(&expr_stmt.expression, name)
        }
        Statement::BlockStatement(block) => block
            .body
            .iter()
            .any(|s| statement_mutates_identifier(s, name)),
        Statement::IfStatement(if_stmt) => {
            statement_mutates_identifier(&if_stmt.consequent, name)
                || if_stmt
                    .alternate
                    .as_ref()
                    .is_some_and(|alt| statement_mutates_identifier(alt, name))
        }
        Statement::TryStatement(try_stmt) => {
            try_stmt
                .block
                .body
                .iter()
                .any(|s| statement_mutates_identifier(s, name))
                || try_stmt.handler.as_ref().is_some_and(|h| {
                    h.body
                        .body
                        .iter()
                        .any(|s| statement_mutates_identifier(s, name))
                })
                || try_stmt
                    .finalizer
                    .as_ref()
                    .is_some_and(|f| f.body.iter().any(|s| statement_mutates_identifier(s, name)))
        }
        Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                func.body.as_ref().is_some_and(|b| {
                    b.statements
                        .iter()
                        .any(|s| statement_mutates_identifier(s, name))
                })
            }
            other => other
                .as_expression()
                .is_some_and(|e| expression_mutates_identifier(e, name)),
        },
        Statement::FunctionDeclaration(func) => func.body.as_ref().is_some_and(|b| {
            b.statements
                .iter()
                .any(|s| statement_mutates_identifier(s, name))
        }),
        _ => false,
    }
}

fn expression_mutates_identifier(expr: &Expression<'_>, name: &str) -> bool {
    match expr.get_inner_expression() {
        Expression::AssignmentExpression(assign) => target_root_is(&assign.left, name),
        Expression::CallExpression(call) => {
            let mutates_via_assign = is_object_assign_call(call)
                && call
                    .arguments
                    .first()
                    .and_then(|arg| arg.as_expression())
                    .is_some_and(|first| expr_root_is(first, name));
            mutates_via_assign
                || call
                    .arguments
                    .iter()
                    .filter_map(|arg| arg.as_expression())
                    .any(|arg| expression_mutates_identifier(arg, name))
        }
        Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => body
                .statements
                .iter()
                .any(|s| statement_mutates_identifier(s, name)),
            body => body
                .as_expression()
                .is_some_and(|e| expression_mutates_identifier(e, name)),
        },
        Expression::FunctionExpression(func) => func.body.as_ref().is_some_and(|b| {
            b.statements
                .iter()
                .any(|s| statement_mutates_identifier(s, name))
        }),
        Expression::SequenceExpression(seq) => seq
            .expressions
            .iter()
            .any(|e| expression_mutates_identifier(e, name)),
        _ => false,
    }
}

fn target_mutates_module_exports(target: &AssignmentTarget<'_>) -> bool {
    let Some(member) = target.as_member_expression() else {
        return false;
    };
    let obj = member.object();
    member_is_module_exports(obj)
        || matches!(obj.get_inner_expression(), Expression::Identifier(id) if id.name == "exports")
}

fn expression_mutates_module_exports(expr: &Expression<'_>) -> bool {
    if let Expression::CallExpression(call) = expr.get_inner_expression()
        && is_object_assign_call(call)
    {
        return call
            .arguments
            .first()
            .and_then(|arg| arg.as_expression())
            .is_some_and(|first| {
                member_is_module_exports(first)
                    || matches!(first.get_inner_expression(), Expression::Identifier(id) if id.name == "exports")
            });
    }
    false
}

fn member_is_module_exports(expr: &Expression<'_>) -> bool {
    match expr.get_inner_expression() {
        Expression::StaticMemberExpression(member) => {
            member.property.name == "exports"
                && matches!(member.object.get_inner_expression(), Expression::Identifier(id) if id.name == "module")
        }
        Expression::ComputedMemberExpression(member) => {
            member
                .static_property_name()
                .is_some_and(|n| n == "exports")
                && matches!(member.object.get_inner_expression(), Expression::Identifier(id) if id.name == "module")
        }
        _ => false,
    }
}

fn is_object_assign_call(call: &CallExpression<'_>) -> bool {
    match call.callee.get_inner_expression() {
        Expression::StaticMemberExpression(member) => {
            member.property.name == "assign"
                && matches!(member.object.get_inner_expression(), Expression::Identifier(id) if id.name == "Object")
        }
        _ => false,
    }
}

fn target_root_is(target: &AssignmentTarget<'_>, name: &str) -> bool {
    match target {
        AssignmentTarget::AssignmentTargetIdentifier(id) => id.name == name,
        other => other
            .as_member_expression()
            .is_some_and(|member| member_root_is(member, name)),
    }
}

fn member_root_is(member: &MemberExpression<'_>, name: &str) -> bool {
    expr_root_is(member.object(), name)
}

fn expr_root_is(expr: &Expression<'_>, name: &str) -> bool {
    match expr.get_inner_expression() {
        Expression::Identifier(id) => id.name == name,
        Expression::StaticMemberExpression(member) => expr_root_is(&member.object, name),
        Expression::ComputedMemberExpression(member) => expr_root_is(&member.object, name),
        _ => false,
    }
}

fn count_returns_in_statements(statements: &[Statement<'_>]) -> usize {
    statements.iter().map(count_returns_in_statement).sum()
}

fn count_returns_in_statement(stmt: &Statement<'_>) -> usize {
    match stmt {
        Statement::ReturnStatement(_) => 1,
        Statement::BlockStatement(block) => count_returns_in_statements(&block.body),
        Statement::IfStatement(if_stmt) => {
            count_returns_in_statement(&if_stmt.consequent)
                + if_stmt
                    .alternate
                    .as_ref()
                    .map_or(0, count_returns_in_statement)
        }
        Statement::TryStatement(try_stmt) => {
            count_returns_in_statements(&try_stmt.block.body)
                + try_stmt
                    .handler
                    .as_ref()
                    .map_or(0, |h| count_returns_in_statements(&h.body.body))
                + try_stmt
                    .finalizer
                    .as_ref()
                    .map_or(0, |f| count_returns_in_statements(&f.body))
        }
        Statement::SwitchStatement(switch) => switch
            .cases
            .iter()
            .map(|case| count_returns_in_statements(&case.consequent))
            .sum(),
        _ => 0,
    }
}

/// Return `true` when `obj` has a spread (`...other`) or a computed property
/// whose key is not statically known (`{ [key]: value }`).
fn object_has_spread_or_dynamic_key(obj: &ObjectExpression<'_>) -> bool {
    obj.properties.iter().any(|prop| match prop {
        ObjectPropertyKind::SpreadProperty(_) => true,
        ObjectPropertyKind::ObjectProperty(prop) => {
            prop.key.is_computed() && prop.key.static_name().is_none()
        }
        ObjectPropertyKind::MethodProperty(prop) => {
            prop.key.is_computed() && prop.key.static_name().is_none()
        }
    })
}

fn string_literal_value(expr: &Expression<'_>) -> Option<String> {
    config_parser::expression_to_string(expr.get_inner_expression())
}

fn is_null_or_undefined(expr: &Expression<'_>) -> bool {
    match expr.get_inner_expression() {
        Expression::NullLiteral(_) => true,
        Expression::Identifier(id) => id.name == "undefined",
        _ => false,
    }
}

fn is_disabled_or_undefined(expr: &Expression<'_>) -> bool {
    let inner = expr.get_inner_expression();
    config_parser::is_disabled_expression(inner) || is_null_or_undefined(inner)
}

fn is_empty_array(expr: &Expression<'_>) -> bool {
    matches!(
        expr.get_inner_expression(),
        Expression::ArrayExpression(arr) if arr.elements.is_empty()
    )
}
