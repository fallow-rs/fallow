//! Next.js framework plugin.
//!
//! Detects Next.js projects and marks App Router/Pages Router convention files,
//! middleware, instrumentation, and metadata files as entry points.
//! Parses next.config to extract pageExtensions and referenced dependencies.

use std::path::{Path, PathBuf};

use super::module_request::{module_request, push_local_module};
use super::{Plugin, PluginResult, UsedExportRule, config_parser};

const REACT_COMPILER_BABEL_PLUGIN: &str = "babel-plugin-react-compiler";

// Base route-segment exports shared by every App Router segment, including
// metadata routes. Metadata routes use this macro directly because Next.js
// does not accept `dynamicParams` on metadata routes, and re-exports
// `generateStaticParams` into the generated metadata route handler.
macro_rules! app_route_segment_exports {
    ($($export:literal),* $(,)?) => {
        &[
            $($export,)*
            "generateStaticParams",
            "dynamic",
            "revalidate",
            "fetchCache",
            "runtime",
            "preferredRegion",
            "maxDuration",
        ]
    };
}

// Route-segment exports for App Router pages, layouts, and route handlers.
// These segments accept `dynamicParams` in addition to the base segment config.
macro_rules! dynamic_route_segment_exports {
    ($($export:literal),* $(,)?) => {
        app_route_segment_exports!($($export,)* "dynamicParams")
    };
}

// UI route-segment exports shared by App Router `page` and `layout` files.
macro_rules! ui_route_segment_exports {
    ($($export:literal),* $(,)?) => {
        dynamic_route_segment_exports!(
            "default",
            "metadata",
            "generateMetadata",
            "viewport",
            "generateViewport",
            "instant",
            "prefetch",
            "ensureStatic",
            "experimental_ppr",
            $($export,)*
        )
    };
}

const PAGE_EXPORTS: &[&str] = ui_route_segment_exports!("unstable_dynamicStaleTime");
const LAYOUT_EXPORTS: &[&str] = ui_route_segment_exports!();
const ROUTE_EXPORTS: &[&str] =
    dynamic_route_segment_exports!("GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS");
const PAGES_ROUTER_EXPORTS: &[&str] = &[
    "default",
    "getStaticProps",
    "getStaticPaths",
    "getServerSideProps",
    "config",
];
const PAGES_APP_EXPORTS: &[&str] = &["default", "reportWebVitals"];
const PAGES_API_EXPORTS: &[&str] = &["default", "config"];
const DEFAULT_ONLY_EXPORTS: &[&str] = &["default"];
const FALLBACK_EXPORTS: &[&str] = &[
    "default",
    "metadata",
    "generateMetadata",
    "viewport",
    "generateViewport",
];
const MIDDLEWARE_EXPORTS: &[&str] = &["default", "middleware", "config"];
const PROXY_EXPORTS: &[&str] = &["default", "proxy", "config"];
pub(super) const INSTRUMENTATION_EXPORTS: &[&str] = &["register", "onRequestError"];
pub(super) const INSTRUMENTATION_CLIENT_EXPORTS: &[&str] = &["onRouterTransitionStart"];
const MDX_COMPONENT_EXPORTS: &[&str] = &["useMDXComponents"];

const ICON_EXPORTS: &[&str] =
    app_route_segment_exports!("default", "size", "contentType", "generateImageMetadata");
const OG_IMAGE_EXPORTS: &[&str] = app_route_segment_exports!(
    "default",
    "size",
    "contentType",
    "generateImageMetadata",
    "alt",
);
// Next.js matches `manifest` and `robots` only at the app root, so
// `generateStaticParams` has no effect there, but crediting it stays safe.
const MANIFEST_EXPORTS: &[&str] = app_route_segment_exports!("default");
const SITEMAP_EXPORTS: &[&str] = app_route_segment_exports!("default", "generateSitemaps");
const ROBOTS_EXPORTS: &[&str] = app_route_segment_exports!("default");

const PAGE_EXTENSION_BASE_PATTERNS: &[&str] = &[
    "app/**/page",
    "app/**/layout",
    "app/**/loading",
    "app/**/error",
    "app/**/not-found",
    "app/**/template",
    "app/**/default",
    "app/**/route",
    "app/**/global-error",
    "app/**/forbidden",
    "app/**/unauthorized",
    "app/global-not-found",
    "app/**/opengraph-image",
    "app/**/opengraph-image[0-9]",
    "app/**/twitter-image",
    "app/**/twitter-image[0-9]",
    "app/**/icon",
    "app/**/icon[0-9]",
    "app/**/apple-icon",
    "app/**/apple-icon[0-9]",
    "app/**/manifest",
    "app/**/sitemap",
    "app/**/robots",
    "pages/**/*",
    "pages/_app",
    "pages/_document",
    "pages/api/**/*",
    "middleware",
    "proxy",
    "instrumentation",
    "instrumentation-client",
    "src/app/**/page",
    "src/app/**/layout",
    "src/app/**/loading",
    "src/app/**/error",
    "src/app/**/not-found",
    "src/app/**/template",
    "src/app/**/default",
    "src/app/**/route",
    "src/app/**/global-error",
    "src/app/**/forbidden",
    "src/app/**/unauthorized",
    "src/app/global-not-found",
    "src/app/**/opengraph-image",
    "src/app/**/opengraph-image[0-9]",
    "src/app/**/twitter-image",
    "src/app/**/twitter-image[0-9]",
    "src/app/**/icon",
    "src/app/**/icon[0-9]",
    "src/app/**/apple-icon",
    "src/app/**/apple-icon[0-9]",
    "src/app/**/manifest",
    "src/app/**/sitemap",
    "src/app/**/robots",
    "src/pages/**/*",
    "src/pages/_app",
    "src/pages/_document",
    "src/pages/api/**/*",
    "src/middleware",
    "src/proxy",
    "src/instrumentation",
    "src/instrumentation-client",
];

/// The used-export rules that follow `pageExtensions`, as base patterns without
/// an extension. Each base also applies below `src/`.
const PAGE_EXTENSION_USED_EXPORTS: &[(&str, &[&str])] = &[
    ("app/**/page", PAGE_EXPORTS),
    ("app/**/layout", LAYOUT_EXPORTS),
    ("app/**/loading", DEFAULT_ONLY_EXPORTS),
    ("app/**/error", DEFAULT_ONLY_EXPORTS),
    ("app/**/not-found", FALLBACK_EXPORTS),
    ("app/**/template", DEFAULT_ONLY_EXPORTS),
    ("app/**/default", PAGE_EXPORTS),
    ("app/**/route", ROUTE_EXPORTS),
    ("app/**/global-error", DEFAULT_ONLY_EXPORTS),
    ("app/**/forbidden", FALLBACK_EXPORTS),
    ("app/**/unauthorized", FALLBACK_EXPORTS),
    ("app/global-not-found", FALLBACK_EXPORTS),
    ("app/**/icon", ICON_EXPORTS),
    ("app/**/icon[0-9]", ICON_EXPORTS),
    ("app/**/apple-icon", ICON_EXPORTS),
    ("app/**/apple-icon[0-9]", ICON_EXPORTS),
    ("app/**/opengraph-image", OG_IMAGE_EXPORTS),
    ("app/**/opengraph-image[0-9]", OG_IMAGE_EXPORTS),
    ("app/**/twitter-image", OG_IMAGE_EXPORTS),
    ("app/**/twitter-image[0-9]", OG_IMAGE_EXPORTS),
    ("app/**/manifest", MANIFEST_EXPORTS),
    ("app/**/sitemap", SITEMAP_EXPORTS),
    ("app/**/robots", ROBOTS_EXPORTS),
    ("pages/**/*", PAGES_ROUTER_EXPORTS),
    ("pages/_app", PAGES_APP_EXPORTS),
    ("pages/api/**/*", PAGES_API_EXPORTS),
    ("middleware", MIDDLEWARE_EXPORTS),
    ("proxy", PROXY_EXPORTS),
    ("instrumentation", INSTRUMENTATION_EXPORTS),
    ("instrumentation-client", INSTRUMENTATION_CLIENT_EXPORTS),
];

/// `@next/mdx` finds `mdx-components` with fixed extensions, so these rules
/// stay when a config replaces the static rules.
const MDX_COMPONENTS_PATTERNS: &[&str] = &[
    "mdx-components.{ts,tsx,js,jsx}",
    "src/mdx-components.{ts,tsx,js,jsx}",
];

fn page_extension_used_export_rules(scope: &str, ext_str: &str) -> Vec<UsedExportRule> {
    let mut rules: Vec<UsedExportRule> = ["", "src/"]
        .iter()
        .flat_map(|src| {
            PAGE_EXTENSION_USED_EXPORTS
                .iter()
                .map(move |(base, exports)| {
                    UsedExportRule::new(
                        format!("{scope}{src}{base}.{{{ext_str}}}"),
                        exports.iter().copied(),
                    )
                })
        })
        .collect();
    rules.extend(MDX_COMPONENTS_PATTERNS.iter().map(|pattern| {
        UsedExportRule::new(
            format!("{scope}{pattern}"),
            MDX_COMPONENT_EXPORTS.iter().copied(),
        )
    }));
    rules
}

/// The glob prefix of the config directory relative to `root`: empty for a
/// config at the root, `apps/web/` for a nested config. `None` when the
/// config is outside `root`.
fn config_dir_scope(config_path: &std::path::Path, root: &std::path::Path) -> Option<String> {
    let dir = config_path.parent()?;
    let dir = if dir.is_absolute() {
        dir.strip_prefix(root).ok()?
    } else {
        dir
    };
    let mut scope = String::new();
    for component in dir.components() {
        scope.push_str(&globset::escape(&component.as_os_str().to_string_lossy()));
        scope.push('/');
    }
    Some(scope)
}

/// The options that list packages by name. Next.js 15 renamed
/// `serverComponentsExternalPackages`.
const PACKAGE_LISTS: &[&[&str]] = &[
    &["transpilePackages"],
    &["serverExternalPackages"],
    &["experimental", "serverComponentsExternalPackages"],
];

/// The options that name one module, which Next.js loads at build or run time.
const CONFIG_MODULE_PATHS: &[&[&str]] = &[
    &["images", "loaderFile"],
    &["cacheHandler"],
    &["experimental", "incrementalCacheHandlerPath"],
];

/// The options that hold one cache handler module for each cache name.
const CACHE_HANDLERS_PATHS: &[&[&str]] = &[&["cacheHandlers"], &["experimental", "cacheHandlers"]];

/// Credit the image loader and the cache handlers of the config.
fn add_config_modules(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let mut modules: Vec<PathBuf> = CONFIG_MODULE_PATHS
        .iter()
        .filter_map(|path| ast.path(path))
        .collect();
    for path in CACHE_HANDLERS_PATHS {
        modules.extend(ast.object_keys(path).iter().filter_map(|name| {
            let handler: Vec<&str> = path.iter().copied().chain([name.as_str()]).collect();
            ast.path(&handler)
        }));
    }
    let config_dir = ast
        .path
        .parent()
        .filter(|dir| dir.is_absolute())
        .unwrap_or(root);
    for module in modules {
        let module = config_parser::path_to_config_string(&module);
        if let Some(package) = module_request(&module) {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(package));
        } else {
            // Next.js joins `loaderFile` to the project directory, so a
            // leading slash does not make the path absolute.
            let is_filesystem_path = Path::new(&module).starts_with(root);
            let relative = if is_filesystem_path {
                module.as_str()
            } else {
                module.trim_start_matches('/')
            };
            push_local_module(result, config_dir, relative);
        }
    }
}

define_plugin!(
    struct NextJsPlugin => "nextjs",
    enablers: &["next"],
    entry_patterns: &[
        "app/**/page.{ts,tsx,js,jsx}",
        "app/**/layout.{ts,tsx,js,jsx}",
        "app/**/loading.{ts,tsx,js,jsx}",
        "app/**/error.{ts,tsx,js,jsx}",
        "app/**/not-found.{ts,tsx,js,jsx}",
        "app/**/template.{ts,tsx,js,jsx}",
        "app/**/default.{ts,tsx,js,jsx}",
        "app/**/route.{ts,tsx,js,jsx}",
        "app/**/global-error.{ts,tsx,js,jsx}",
        "app/**/forbidden.{ts,tsx,js,jsx}",
        "app/**/unauthorized.{ts,tsx,js,jsx}",
        "app/global-not-found.{ts,tsx,js,jsx}",
        "app/**/opengraph-image.{ts,tsx,js,jsx}",
        "app/**/opengraph-image[0-9].{ts,tsx,js,jsx}",
        "app/**/twitter-image.{ts,tsx,js,jsx}",
        "app/**/twitter-image[0-9].{ts,tsx,js,jsx}",
        "app/**/icon.{ts,tsx,js,jsx}",
        "app/**/icon[0-9].{ts,tsx,js,jsx}",
        "app/**/apple-icon.{ts,tsx,js,jsx}",
        "app/**/apple-icon[0-9].{ts,tsx,js,jsx}",
        "app/**/manifest.{ts,tsx,js,jsx}",
        "app/**/sitemap.{ts,tsx,js,jsx}",
        "app/**/robots.{ts,tsx,js,jsx}",
        "pages/**/*.{ts,tsx,js,jsx}",
        "src/app/**/page.{ts,tsx,js,jsx}",
        "src/app/**/layout.{ts,tsx,js,jsx}",
        "src/app/**/loading.{ts,tsx,js,jsx}",
        "src/app/**/error.{ts,tsx,js,jsx}",
        "src/app/**/not-found.{ts,tsx,js,jsx}",
        "src/app/**/template.{ts,tsx,js,jsx}",
        "src/app/**/default.{ts,tsx,js,jsx}",
        "src/app/**/route.{ts,tsx,js,jsx}",
        "src/app/**/global-error.{ts,tsx,js,jsx}",
        "src/app/**/forbidden.{ts,tsx,js,jsx}",
        "src/app/**/unauthorized.{ts,tsx,js,jsx}",
        "src/app/global-not-found.{ts,tsx,js,jsx}",
        "src/app/**/opengraph-image.{ts,tsx,js,jsx}",
        "src/app/**/opengraph-image[0-9].{ts,tsx,js,jsx}",
        "src/app/**/twitter-image.{ts,tsx,js,jsx}",
        "src/app/**/twitter-image[0-9].{ts,tsx,js,jsx}",
        "src/app/**/icon.{ts,tsx,js,jsx}",
        "src/app/**/icon[0-9].{ts,tsx,js,jsx}",
        "src/app/**/apple-icon.{ts,tsx,js,jsx}",
        "src/app/**/apple-icon[0-9].{ts,tsx,js,jsx}",
        "src/app/**/manifest.{ts,tsx,js,jsx}",
        "src/app/**/sitemap.{ts,tsx,js,jsx}",
        "src/app/**/robots.{ts,tsx,js,jsx}",
        "src/pages/**/*.{ts,tsx,js,jsx}",
        "middleware.{ts,js}",
        "src/middleware.{ts,js}",
        "proxy.{ts,js}",
        "src/proxy.{ts,js}",
        "instrumentation.{ts,js}",
        "instrumentation-client.{ts,js}",
        "src/instrumentation.{ts,js}",
        "src/instrumentation-client.{ts,js}",
    ],
    config_patterns: &["next.config.{ts,mts,js,mjs,cjs}"],
    always_used: &[
        "next.config.{ts,mts,js,mjs,cjs}",
        "next-env.d.ts",
        "favicon.ico",
        "mdx-components.{ts,tsx,js,jsx}",
        "src/mdx-components.{ts,tsx,js,jsx}",
        "src/i18n/request.{ts,js}",
        "src/i18n/routing.{ts,js}",
        "i18n/request.{ts,js}",
        "i18n/routing.{ts,js}",
    ],
    tooling_dependencies: &[
        "next",
        "@next/font",
        "@next/mdx",
        "@next/bundle-analyzer",
        "@next/env",
        "server-only",
        "client-only",
    ],
    used_exports: [
        ("app/**/page.{ts,tsx,js,jsx}", PAGE_EXPORTS),
        ("app/**/layout.{ts,tsx,js,jsx}", LAYOUT_EXPORTS),
        ("app/**/loading.{ts,tsx,js,jsx}", DEFAULT_ONLY_EXPORTS),
        ("app/**/error.{ts,tsx,js,jsx}", DEFAULT_ONLY_EXPORTS),
        ("app/**/not-found.{ts,tsx,js,jsx}", FALLBACK_EXPORTS),
        ("app/**/template.{ts,tsx,js,jsx}", DEFAULT_ONLY_EXPORTS),
        ("app/**/default.{ts,tsx,js,jsx}", PAGE_EXPORTS),
        ("app/**/route.{ts,tsx,js,jsx}", ROUTE_EXPORTS),
        ("app/**/global-error.{ts,tsx,js,jsx}", DEFAULT_ONLY_EXPORTS),
        ("app/**/forbidden.{ts,tsx,js,jsx}", FALLBACK_EXPORTS),
        ("app/**/unauthorized.{ts,tsx,js,jsx}", FALLBACK_EXPORTS),
        ("app/global-not-found.{ts,tsx,js,jsx}", FALLBACK_EXPORTS),
        ("pages/**/*.{ts,tsx,js,jsx}", PAGES_ROUTER_EXPORTS),
        ("pages/_app.{ts,tsx,js,jsx}", PAGES_APP_EXPORTS),
        ("pages/api/**/*.{ts,tsx,js,jsx}", PAGES_API_EXPORTS),
        ("src/app/**/page.{ts,tsx,js,jsx}", PAGE_EXPORTS),
        ("src/app/**/layout.{ts,tsx,js,jsx}", LAYOUT_EXPORTS),
        ("src/app/**/loading.{ts,tsx,js,jsx}", DEFAULT_ONLY_EXPORTS),
        ("src/app/**/error.{ts,tsx,js,jsx}", DEFAULT_ONLY_EXPORTS),
        ("src/app/**/not-found.{ts,tsx,js,jsx}", FALLBACK_EXPORTS),
        ("src/app/**/template.{ts,tsx,js,jsx}", DEFAULT_ONLY_EXPORTS),
        ("src/app/**/default.{ts,tsx,js,jsx}", PAGE_EXPORTS),
        ("src/app/**/route.{ts,tsx,js,jsx}", ROUTE_EXPORTS),
        ("src/app/**/global-error.{ts,tsx,js,jsx}", DEFAULT_ONLY_EXPORTS),
        ("src/app/**/forbidden.{ts,tsx,js,jsx}", FALLBACK_EXPORTS),
        ("src/app/**/unauthorized.{ts,tsx,js,jsx}", FALLBACK_EXPORTS),
        ("src/app/global-not-found.{ts,tsx,js,jsx}", FALLBACK_EXPORTS),
        ("src/pages/**/*.{ts,tsx,js,jsx}", PAGES_ROUTER_EXPORTS),
        ("src/pages/_app.{ts,tsx,js,jsx}", PAGES_APP_EXPORTS),
        ("src/pages/api/**/*.{ts,tsx,js,jsx}", PAGES_API_EXPORTS),
        ("middleware.{ts,js}", MIDDLEWARE_EXPORTS),
        ("src/middleware.{ts,js}", MIDDLEWARE_EXPORTS),
        ("proxy.{ts,js}", PROXY_EXPORTS),
        ("src/proxy.{ts,js}", PROXY_EXPORTS),
        ("instrumentation.{ts,js}", INSTRUMENTATION_EXPORTS),
        ("src/instrumentation.{ts,js}", INSTRUMENTATION_EXPORTS),
        ("instrumentation-client.{ts,js}", INSTRUMENTATION_CLIENT_EXPORTS),
        ("src/instrumentation-client.{ts,js}", INSTRUMENTATION_CLIENT_EXPORTS),
        ("mdx-components.{ts,tsx,js,jsx}", MDX_COMPONENT_EXPORTS),
        ("src/mdx-components.{ts,tsx,js,jsx}", MDX_COMPONENT_EXPORTS),
        ("app/**/icon.{ts,tsx,js,jsx}", ICON_EXPORTS),
        ("app/**/icon[0-9].{ts,tsx,js,jsx}", ICON_EXPORTS),
        ("app/**/apple-icon.{ts,tsx,js,jsx}", ICON_EXPORTS),
        ("app/**/apple-icon[0-9].{ts,tsx,js,jsx}", ICON_EXPORTS),
        ("app/**/opengraph-image.{ts,tsx,js,jsx}", OG_IMAGE_EXPORTS),
        ("app/**/opengraph-image[0-9].{ts,tsx,js,jsx}", OG_IMAGE_EXPORTS),
        ("app/**/twitter-image.{ts,tsx,js,jsx}", OG_IMAGE_EXPORTS),
        ("app/**/twitter-image[0-9].{ts,tsx,js,jsx}", OG_IMAGE_EXPORTS),
        ("app/**/manifest.{ts,tsx,js,jsx}", MANIFEST_EXPORTS),
        ("app/**/sitemap.{ts,tsx,js,jsx}", SITEMAP_EXPORTS),
        ("app/**/robots.{ts,tsx,js,jsx}", ROBOTS_EXPORTS),
        ("src/app/**/icon.{ts,tsx,js,jsx}", ICON_EXPORTS),
        ("src/app/**/icon[0-9].{ts,tsx,js,jsx}", ICON_EXPORTS),
        ("src/app/**/apple-icon.{ts,tsx,js,jsx}", ICON_EXPORTS),
        ("src/app/**/apple-icon[0-9].{ts,tsx,js,jsx}", ICON_EXPORTS),
        ("src/app/**/opengraph-image.{ts,tsx,js,jsx}", OG_IMAGE_EXPORTS),
        ("src/app/**/opengraph-image[0-9].{ts,tsx,js,jsx}", OG_IMAGE_EXPORTS),
        ("src/app/**/twitter-image.{ts,tsx,js,jsx}", OG_IMAGE_EXPORTS),
        ("src/app/**/twitter-image[0-9].{ts,tsx,js,jsx}", OG_IMAGE_EXPORTS),
        ("src/app/**/manifest.{ts,tsx,js,jsx}", MANIFEST_EXPORTS),
        ("src/app/**/sitemap.{ts,tsx,js,jsx}", SITEMAP_EXPORTS),
        ("src/app/**/robots.{ts,tsx,js,jsx}", ROBOTS_EXPORTS),
    ],
    resolve_config(ast, root) {
        let config_path = ast.path;
        ast.query(|ast| {
            let mut result = PluginResult::default();

            let imports = ast.imports();
            for imp in &imports {
                let dep = crate::resolve::extract_package_name(imp);
                result.referenced_dependencies.push(dep);
            }

            add_config_modules(&mut result, ast, root);

            // A fully static list replaces the default route patterns. A list with
            // a spread or a computed element only adds the extensions it shows,
            // because the hidden extensions can include the defaults.
            let static_extensions = ast
                .static_string_array(&["pageExtensions"])
                .filter(|extensions| !extensions.is_empty());
            let replaces_defaults = static_extensions.is_some();
            let page_extensions =
                static_extensions.unwrap_or_else(|| ast.string_array(&["pageExtensions"]));
            if !page_extensions.is_empty() {
                // The root run also reads the next.config of a nested app. Its
                // patterns then apply below its own directory, and they must not
                // replace the defaults of the root app.
                let Some(scope) = config_dir_scope(config_path, root) else {
                    return result;
                };
                let ext_str = page_extensions.join(",");
                for base in PAGE_EXTENSION_BASE_PATTERNS {
                    result.push_entry_pattern(format!("{scope}{base}.{{{ext_str}}}"));
                }
                result.used_exports = page_extension_used_export_rules(&scope, &ext_str);
                let replaces_defaults = replaces_defaults && scope.is_empty();
                result.replace_entry_patterns = replaces_defaults;
                result.replace_used_export_rules = replaces_defaults;
                result.accumulate_config_entry_patterns = true;
            }

            for key_path in PACKAGE_LISTS {
                for package in ast.string_array(key_path) {
                    result
                        .referenced_dependencies
                        .push(crate::resolve::extract_package_name(&package));
                }
            }

            // Next.js loads each SWC plugin package named in this tuple list.
            result
                .referenced_dependencies
                .extend(ast.swc_plugin_dependencies(&["experimental", "swcPlugins"]));

            if ast.truthy_bool_or_object(&["reactCompiler"]) {
                result
                    .referenced_dependencies
                    .push(REACT_COMPILER_BABEL_PLUGIN.to_string());
            }

            super::turbopack_alias::apply(&mut result, ast, root);
            super::nextjs_modules::apply(&mut result, ast, root);

            result.set_config_production_output_bundling(
                config_path,
                root,
                super::production_output::nextjs_config_bundling(ast),
            );

            // `@module-federation/nextjs-mf` registers the plugin inside the
            // `webpack(config)` hook of this same file, so the Federation reader has
            // to run over `next.config.*` as it runs over a bundler config.
            super::module_federation::apply_bundler_options(
                &mut result,
                ast,
                root,
                super::module_federation::FederationBase::default(),
                "nextjs",
            );

            result
        }).unwrap_or_else(|| {
            let mut result = PluginResult::default();
            result.set_config_production_output_bundling(
                config_path,
                root,
                super::ProductionOutputBundling::ExternalRuntime,
            );
            result
        })
    },
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_enabled_with_next_dep() {
        let plugin = NextJsPlugin;
        let deps = vec!["next".to_string(), "react".to_string()];
        assert!(plugin.is_enabled_with_deps(&deps, Path::new("/project")));
    }

    #[test]
    fn is_not_enabled_without_next() {
        let plugin = NextJsPlugin;
        let deps = vec!["react".to_string(), "react-dom".to_string()];
        assert!(!plugin.is_enabled_with_deps(&deps, Path::new("/project")));
    }

    #[test]
    fn entry_patterns_include_app_router_and_pages() {
        let plugin = NextJsPlugin;
        let patterns = plugin.entry_patterns();
        assert!(patterns.iter().any(|p| p.contains("app/**/page")));
        assert!(patterns.iter().any(|p| p.contains("pages/**/*")));
        assert!(patterns.iter().any(|p| p.contains("middleware")));
        assert!(patterns.iter().any(|p| p.contains("global-not-found")));
    }

    #[test]
    fn entry_patterns_include_src_variants() {
        let plugin = NextJsPlugin;
        let patterns = plugin.entry_patterns();
        assert!(patterns.iter().any(|p| p.starts_with("src/app")));
        assert!(patterns.iter().any(|p| p.starts_with("src/pages")));
        assert!(patterns.contains(&"src/middleware.{ts,js}"));
    }

    #[test]
    fn always_used_includes_mdx_component_provider() {
        let plugin = NextJsPlugin;
        let patterns = plugin.always_used();
        assert!(patterns.contains(&"mdx-components.{ts,tsx,js,jsx}"));
        assert!(patterns.contains(&"src/mdx-components.{ts,tsx,js,jsx}"));
    }

    #[test]
    fn used_exports_includes_route_http_methods() {
        let plugin = NextJsPlugin;
        let exports = plugin.used_exports();
        let route_entry = exports
            .iter()
            .find(|(pat, _)| *pat == "app/**/route.{ts,tsx,js,jsx}");
        assert!(route_entry.is_some(), "should have route file used exports");
        let (_, methods) = route_entry.unwrap();
        assert!(methods.contains(&"GET"));
        assert!(methods.contains(&"POST"));
        assert!(methods.contains(&"DELETE"));
        assert!(methods.contains(&"runtime"));
        assert!(methods.contains(&"revalidate"));
    }

    #[test]
    fn route_handlers_credit_generate_static_params_and_segment_config() {
        let plugin = NextJsPlugin;
        let rules = plugin.used_export_rules();

        let route_paths = [
            "app/route.ts",
            "app/[lang]/agents.md/route.ts",
            "app/[lang]/cookbook-llms.mdx/[[...slug]]/route.ts",
            "app/(app)/llm/[[...slug]]/route.ts",
            "app/og.png/route.tsx",
            "src/app/llms.mdx/docs/[[...slug]]/route.ts",
            "src/app/og/docs/[...slug]/route.tsx",
        ];

        for path in route_paths {
            let matched: Vec<&UsedExportRule> = rules
                .iter()
                .filter(|rule| {
                    super::super::CompiledPathRule::for_used_export_rule(&rule.path, "test")
                        .is_some_and(|compiled| compiled.matches(path))
                })
                .collect();
            assert!(
                !matched.is_empty(),
                "{path} should match a route handler used-export rule"
            );

            for expected in [
                "GET",
                "POST",
                "PUT",
                "PATCH",
                "DELETE",
                "HEAD",
                "OPTIONS",
                "generateStaticParams",
                "dynamic",
                "dynamicParams",
                "revalidate",
                "fetchCache",
                "runtime",
                "preferredRegion",
                "maxDuration",
            ] {
                assert!(
                    matched
                        .iter()
                        .any(|rule| rule.exports.iter().any(|e| e == expected)),
                    "{path} should credit {expected}"
                );
            }

            // `config` is a Pages Router and middleware export, not an App Router route export.
            assert!(
                matched
                    .iter()
                    .all(|rule| rule.exports.iter().all(|e| e != "config")),
                "{path} should not credit Pages Router `config`"
            );
        }
    }

    #[test]
    fn used_exports_include_segment_config_and_special_files() {
        let plugin = NextJsPlugin;
        let exports = plugin.used_exports();

        let page_entry = exports
            .iter()
            .find(|(pat, _)| *pat == "app/**/page.{ts,tsx,js,jsx}")
            .expect("should have app page used exports");
        assert!(page_entry.1.contains(&"revalidate"));
        assert!(page_entry.1.contains(&"viewport"));
        assert!(page_entry.1.contains(&"generateMetadata"));

        let proxy_entry = exports
            .iter()
            .find(|(pat, _)| *pat == "src/proxy.{ts,js}")
            .expect("should have proxy used exports");
        assert!(proxy_entry.1.contains(&"proxy"));
        assert!(proxy_entry.1.contains(&"config"));

        let instrumentation_entry = exports
            .iter()
            .find(|(pat, _)| *pat == "instrumentation.{ts,js}")
            .expect("should have instrumentation used exports");
        assert!(instrumentation_entry.1.contains(&"register"));
        assert!(instrumentation_entry.1.contains(&"onRequestError"));

        let loading_entry = exports
            .iter()
            .find(|(pat, _)| *pat == "app/**/loading.{ts,tsx,js,jsx}")
            .expect("should have loading used exports");
        assert!(loading_entry.1.contains(&"default"));

        let mdx_entry = exports
            .iter()
            .find(|(pat, _)| *pat == "mdx-components.{ts,tsx,js,jsx}")
            .expect("should have mdx-components used exports");
        assert!(mdx_entry.1.contains(&"useMDXComponents"));
    }

    #[test]
    fn page_and_layout_exports_include_instant_and_prefetch_segment_config() {
        let plugin = NextJsPlugin;
        let exports = plugin.used_exports();
        let lookup = |pattern: &str| -> &[&str] {
            exports
                .iter()
                .find(|(pat, _)| *pat == pattern)
                .unwrap_or_else(|| panic!("should have used exports for {pattern}"))
                .1
        };

        for prefix in ["app", "src/app"] {
            let page = lookup(&format!("{prefix}/**/page.{{ts,tsx,js,jsx}}"));
            assert!(page.contains(&"instant"));
            assert!(page.contains(&"prefetch"));
            assert!(page.contains(&"unstable_dynamicStaleTime"));

            // Next.js loads the `default` file of a slot as a page.
            assert_eq!(
                lookup(&format!("{prefix}/**/default.{{ts,tsx,js,jsx}}")),
                page
            );

            let layout = lookup(&format!("{prefix}/**/layout.{{ts,tsx,js,jsx}}"));
            assert!(layout.contains(&"instant"));
            assert!(layout.contains(&"prefetch"));
            // Next.js rejects `unstable_dynamicStaleTime` in layout files.
            assert!(!layout.contains(&"unstable_dynamicStaleTime"));

            let route = lookup(&format!("{prefix}/**/route.{{ts,tsx,js,jsx}}"));
            assert!(!route.contains(&"instant"));
            assert!(!route.contains(&"prefetch"));
        }
    }

    #[test]
    fn fallback_files_include_supported_metadata_exports() {
        let plugin = NextJsPlugin;
        let exports = plugin.used_exports();
        let fallback_patterns = [
            "app/**/not-found.{ts,tsx,js,jsx}",
            "app/**/forbidden.{ts,tsx,js,jsx}",
            "app/**/unauthorized.{ts,tsx,js,jsx}",
            "app/global-not-found.{ts,tsx,js,jsx}",
            "src/app/**/not-found.{ts,tsx,js,jsx}",
            "src/app/**/forbidden.{ts,tsx,js,jsx}",
            "src/app/**/unauthorized.{ts,tsx,js,jsx}",
            "src/app/global-not-found.{ts,tsx,js,jsx}",
        ];

        for pattern in fallback_patterns {
            let (_, used) = exports
                .iter()
                .find(|(candidate, _)| *candidate == pattern)
                .unwrap_or_else(|| panic!("missing fallback pattern {pattern}"));

            assert_eq!(*used, FALLBACK_EXPORTS, "unexpected exports for {pattern}");
        }
    }

    #[test]
    fn unsupported_special_files_remain_default_only() {
        let plugin = NextJsPlugin;
        let exports = plugin.used_exports();
        let default_only_patterns = [
            "app/**/loading.{ts,tsx,js,jsx}",
            "app/**/error.{ts,tsx,js,jsx}",
            "app/**/template.{ts,tsx,js,jsx}",
            "app/**/global-error.{ts,tsx,js,jsx}",
            "src/app/**/loading.{ts,tsx,js,jsx}",
            "src/app/**/error.{ts,tsx,js,jsx}",
            "src/app/**/template.{ts,tsx,js,jsx}",
            "src/app/**/global-error.{ts,tsx,js,jsx}",
        ];

        for pattern in default_only_patterns {
            let (_, used) = exports
                .iter()
                .find(|(candidate, _)| *candidate == pattern)
                .unwrap_or_else(|| panic!("missing special-file pattern {pattern}"));

            assert_eq!(
                *used, DEFAULT_ONLY_EXPORTS,
                "unexpected exports for {pattern}"
            );
        }
    }

    #[test]
    fn metadata_routes_include_supported_segment_config_exports() {
        let plugin = NextJsPlugin;
        let exports = plugin.used_exports();
        let metadata_route_patterns = [
            "app/**/opengraph-image.{ts,tsx,js,jsx}",
            "app/**/twitter-image.{ts,tsx,js,jsx}",
            "app/**/icon.{ts,tsx,js,jsx}",
            "app/**/apple-icon.{ts,tsx,js,jsx}",
            "app/**/manifest.{ts,tsx,js,jsx}",
            "app/**/sitemap.{ts,tsx,js,jsx}",
            "app/**/robots.{ts,tsx,js,jsx}",
            "src/app/**/opengraph-image.{ts,tsx,js,jsx}",
            "src/app/**/twitter-image.{ts,tsx,js,jsx}",
            "src/app/**/icon.{ts,tsx,js,jsx}",
            "src/app/**/apple-icon.{ts,tsx,js,jsx}",
            "src/app/**/manifest.{ts,tsx,js,jsx}",
            "src/app/**/sitemap.{ts,tsx,js,jsx}",
            "src/app/**/robots.{ts,tsx,js,jsx}",
        ];

        for pattern in metadata_route_patterns {
            let (_, used) = exports
                .iter()
                .find(|(candidate, _)| *candidate == pattern)
                .unwrap_or_else(|| panic!("missing metadata route pattern {pattern}"));

            for config_export in [
                "dynamic",
                "revalidate",
                "fetchCache",
                "runtime",
                "preferredRegion",
                "maxDuration",
                "generateStaticParams",
            ] {
                assert!(
                    used.contains(&config_export),
                    "{pattern} should credit {config_export}"
                );
            }
            assert!(
                !used.contains(&"dynamicParams"),
                "{pattern} should not credit dynamicParams"
            );
        }
    }

    #[test]
    fn image_loader_and_cache_handlers_are_used_files() {
        let root = std::env::temp_dir().join("fallow-next-modules");
        let result = NextJsPlugin.resolve_fixture(
            &root.join("next.config.mjs"),
            r#"export default {
                images: { loader: "custom", loaderFile: "/lib/image-loader.js" },
                cacheHandler: "./cache/handler.js",
                cacheHandlers: {
                    default: require.resolve("./cache/default.js"),
                    remote: "@acme/cache-handler",
                },
            };"#,
            &root,
        );
        assert_eq!(
            result.setup_files,
            [
                root.join("lib").join("image-loader.js"),
                root.join("cache").join("handler.js"),
                root.join("cache").join("default.js"),
            ]
        );
        assert_eq!(result.referenced_dependencies, ["@acme/cache-handler"]);
    }

    #[test]
    fn page_and_layout_credit_experimental_ppr() {
        assert!(PAGE_EXPORTS.contains(&"experimental_ppr"));
        assert!(LAYOUT_EXPORTS.contains(&"experimental_ppr"));
        assert!(!ROUTE_EXPORTS.contains(&"experimental_ppr"));
    }

    #[test]
    fn resolve_config_page_extensions() {
        let source = r#"
            export default {
                pageExtensions: ["tsx", "mdx"]
            };
        "#;
        let plugin = NextJsPlugin;
        let result =
            plugin.resolve_fixture(Path::new("next.config.ts"), source, Path::new("/project"));
        assert!(
            !result.entry_patterns.is_empty(),
            "pageExtensions should generate entry patterns"
        );
        assert!(
            result.entry_patterns.iter().any(|p| p.contains("tsx,mdx")),
            "entry patterns should use the custom extensions: {:?}",
            result.entry_patterns
        );
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|p| p.starts_with("app/**/page")),
            "should include app router page pattern"
        );
        assert!(
            result.entry_patterns.iter().any(|p| p.starts_with("proxy")),
            "should include proxy when pageExtensions is customized"
        );
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|p| p.starts_with("app/global-not-found")),
            "should include global-not-found when pageExtensions is customized"
        );
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|p| p.starts_with("pages/api/**/*")),
            "should include pages/api when pageExtensions is customized"
        );
    }

    #[test]
    fn resolve_config_page_extensions_wrapped_named_const() {
        // The official @next/mdx idiom: a separate `const nextConfig` passed to a
        // wrapper call. The page entry patterns must still pick up the custom
        // mdx extension. Regression for #1642.
        let source = r#"
            import createMDX from "@next/mdx";
            const nextConfig = { pageExtensions: ["ts", "tsx", "md", "mdx"] };
            const withMDX = createMDX({});
            export default withMDX(nextConfig);
        "#;
        let plugin = NextJsPlugin;
        let result =
            plugin.resolve_fixture(Path::new("next.config.mjs"), source, Path::new("/project"));
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|p| p.starts_with("app/**/page") && p.contains("mdx")),
            "wrapped named-const config should still yield mdx page entry patterns: {:?}",
            result.entry_patterns
        );
    }

    #[test]
    fn resolve_config_page_extensions_through_conditional_wrapper() {
        let source = r#"
            import withBundleAnalyzer from "@next/bundle-analyzer";
            import { withSentryConfig } from "@sentry/nextjs";
            const isDev = process.env.NODE_ENV === "development";
            const nextConfig: NextConfig = { pageExtensions: ["page.tsx", "api.ts"] };
            export default withBundleAnalyzer()(
                isDev ? nextConfig : (withSentryConfig(nextConfig, { silent: true }) as NextConfig),
            );
        "#;
        let plugin = NextJsPlugin;
        let result =
            plugin.resolve_fixture(Path::new("next.config.ts"), source, Path::new("/project"));
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|p| p.starts_with("app/**/page") && p.contains("page.tsx,api.ts")),
            "a conditional config should still yield the custom page entry patterns: {:?}",
            result.entry_patterns
        );
    }

    #[test]
    fn resolve_config_page_extensions_replace_static_defaults() {
        let source = r#"
            const routes = ["page.tsx"];
            export default {
                pageExtensions: [...routes, "mdx"]
            };
        "#;
        let plugin = NextJsPlugin;
        let result =
            plugin.resolve_fixture(Path::new("next.config.ts"), source, Path::new("/project"));
        assert!(result.replace_entry_patterns);
        assert!(result.accumulate_config_entry_patterns);
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|p| p.pattern == "pages/**/*.{page.tsx,mdx}"),
            "entry patterns should use the custom extensions: {:?}",
            result.entry_patterns
        );
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|p| p.pattern == "app/**/opengraph-image.{page.tsx,mdx}"),
            "metadata routes should use the custom extensions: {:?}",
            result.entry_patterns
        );
        assert!(result.replace_used_export_rules);
        for (pattern, export) in [
            ("pages/**/*.{page.tsx,mdx}", "getStaticProps"),
            ("src/app/**/page.{page.tsx,mdx}", "generateMetadata"),
            ("app/**/route.{page.tsx,mdx}", "generateStaticParams"),
            ("middleware.{page.tsx,mdx}", "middleware"),
            ("mdx-components.{ts,tsx,js,jsx}", "useMDXComponents"),
        ] {
            assert!(
                result
                    .used_exports
                    .iter()
                    .any(|rule| rule.path.pattern == pattern
                        && rule.exports.iter().any(|e| e == export)),
                "used exports should credit {export} in {pattern}: {:?}",
                result.used_exports
            );
        }
    }

    /// A spread or a computed element hides part of the extension list. The
    /// static defaults must stay, or every route with a hidden extension
    /// becomes an unused file.
    #[test]
    fn resolve_config_partial_page_extensions_keep_static_defaults() {
        for page_extensions in [
            r#"[...defaultExtensions, "mdx"]"#,
            r#"["mdx", EXTRA_EXTENSION]"#,
            r#"["mdx", `${prefix}.tsx`]"#,
        ] {
            let source = format!(
                "import {{ defaultExtensions }} from \"./extensions\";\n\
                 export default {{ pageExtensions: {page_extensions} }};"
            );
            let plugin = NextJsPlugin;
            let result =
                plugin.resolve_fixture(Path::new("next.config.ts"), &source, Path::new("/project"));
            assert!(
                !result.replace_entry_patterns,
                "a partial list must not replace the defaults: {page_extensions}"
            );
            // A later replacing config keeps only the patterns of earlier
            // configs that were recorded as config patterns.
            assert!(
                result.accumulate_config_entry_patterns,
                "a partial list must record its patterns: {page_extensions}"
            );
            assert!(
                result
                    .entry_patterns
                    .iter()
                    .any(|p| p.pattern == "app/**/page.{mdx}"),
                "the readable extensions still add patterns: {page_extensions}: {:?}",
                result.entry_patterns
            );
        }
    }

    /// A list with a change that the reader cannot follow is not complete, so
    /// it must not replace the defaults.
    #[test]
    fn resolve_config_page_extensions_with_unknown_changes_keep_static_defaults() {
        for changes in [
            "const alias = list; alias.push('tsx');",
            "for (const extension of extra) list.push(extension);",
            "list.splice(0, 1, 'tsx');",
        ] {
            let source = format!(
                "const list = ['page.tsx']; list.push('mdx'); {changes}\n\
                 export default {{ pageExtensions: list }};"
            );
            let result = NextJsPlugin.resolve_fixture(
                Path::new("next.config.ts"),
                &source,
                Path::new("/project"),
            );
            assert!(!result.replace_entry_patterns, "{changes}");
        }
    }

    #[test]
    fn resolve_config_nested_page_extensions_scope_patterns_and_keep_defaults() {
        let source = r#"export default { pageExtensions: ["page.tsx"] };"#;
        let plugin = NextJsPlugin;
        // Windows reads `/project` as relative, because it has no drive
        // letter. The temp dir is absolute on every platform.
        let root = std::env::temp_dir().join("project");
        let result = plugin.resolve_fixture(
            &root.join("apps").join("web").join("next.config.ts"),
            source,
            &root,
        );
        assert!(!result.replace_entry_patterns);
        assert!(!result.replace_used_export_rules);
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|p| p.pattern == "apps/web/pages/**/*.{page.tsx}"),
            "entry patterns should apply below the config directory: {:?}",
            result.entry_patterns
        );
        assert!(
            result
                .entry_patterns
                .iter()
                .all(|p| p.pattern.starts_with("apps/web/")),
            "no pattern should apply to the root app: {:?}",
            result.entry_patterns
        );
        assert!(
            result
                .used_exports
                .iter()
                .all(|rule| rule.path.pattern.starts_with("apps/web/")),
            "no used-export rule should apply to the root app: {:?}",
            result.used_exports
        );
    }

    #[test]
    fn resolve_config_page_extensions_with_type_assertion_replace_defaults() {
        let source = r#"
            export default {
                pageExtensions: ["page.tsx"] as const
            };
        "#;
        let plugin = NextJsPlugin;
        let result =
            plugin.resolve_fixture(Path::new("next.config.ts"), source, Path::new("/project"));
        assert!(result.replace_entry_patterns);
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|p| p.pattern == "pages/**/*.{page.tsx}"),
            "entry patterns should use the asserted extensions: {:?}",
            result.entry_patterns
        );
    }

    /// `@module-federation/nextjs-mf` registers the plugin inside the
    /// `webpack(config)` hook, and the Next.js plugin owns `next.config.*`, so
    /// the exposed target reaches the report through this reader only.
    #[test]
    fn next_config_webpack_hook_exposes_become_entry_patterns() {
        let source = r#"
            const NextFederationPlugin = require("@module-federation/nextjs-mf");
            module.exports = {
                pageExtensions: ["tsx"],
                webpack(config, options) {
                    config.plugins.push(
                        new NextFederationPlugin({
                            name: "shop",
                            filename: "static/chunks/remoteEntry.js",
                            exposes: { "./pages-map": "./pages-map.js" },
                            remotes: remotes(options.isServer),
                        }),
                    );
                    return config;
                },
            };
        "#;
        let plugin = NextJsPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/project/next.config.js"),
            source,
            Path::new("/project"),
        );
        let patterns: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();
        assert!(
            patterns.contains(&"pages-map.js"),
            "the exposed target is an entry point, got {patterns:?}"
        );
        assert!(
            patterns.iter().any(|pattern| pattern.contains("tsx")),
            "the Next.js reader still contributes its own patterns, got {patterns:?}"
        );
        let recorded: Vec<(&str, &str, &str)> = result
            .config_diagnostics
            .iter()
            .map(|diagnostic| {
                (
                    diagnostic.plugin.as_str(),
                    diagnostic.key.as_str(),
                    diagnostic.reason.as_str(),
                )
            })
            .collect();
        assert_eq!(
            recorded,
            vec![("nextjs", "remotes", "not-object-literal")],
            "the unreadable key names the config the user must edit"
        );
    }

    /// A `next.config.*` without Federation options gains nothing, so the reader
    /// cannot make a Next.js project report differently.
    #[test]
    fn next_config_without_federation_options_gains_nothing() {
        let source = r"
            export default {
                reactStrictMode: true,
                webpack(config) {
                    config.plugins.push(new MyPlugin({ exposes: 1 }));
                    return config;
                },
            };
        ";
        let plugin = NextJsPlugin;
        let result = plugin.resolve_fixture(
            Path::new("/project/next.config.ts"),
            source,
            Path::new("/project"),
        );
        assert!(
            result.entry_patterns.is_empty(),
            "{:?}",
            result.entry_patterns
        );
        assert!(result.config_diagnostics.is_empty());
        assert!(result.provided_dependencies.is_empty());
    }

    #[test]
    fn resolve_config_extracts_import_deps() {
        let source = r#"
            import withMDX from "@next/mdx";
            export default withMDX({});
        "#;
        let plugin = NextJsPlugin;
        let result =
            plugin.resolve_fixture(Path::new("next.config.mjs"), source, Path::new("/project"));
        assert!(
            result
                .referenced_dependencies
                .contains(&"@next/mdx".to_string()),
            "should extract @next/mdx as a referenced dependency"
        );
    }

    #[test]
    fn resolve_config_empty_source() {
        let source = "";
        let plugin = NextJsPlugin;
        let result =
            plugin.resolve_fixture(Path::new("next.config.ts"), source, Path::new("/project"));
        assert!(result.entry_patterns.is_empty());
        assert!(result.referenced_dependencies.is_empty());
    }

    #[test]
    fn resolve_config_experimental_swc_plugins_are_referenced_dependencies() {
        let source = r#"
            const nextConfig = {
                experimental: {
                    swcPlugins: [
                        ["@lingui/swc-plugin", { runtimeModules: {} }],
                        ["@acme/swc-plugin/wasm", {}],
                        ["./local-plugin.wasm", {}],
                    ],
                },
            };
            export default withSomething(nextConfig);
        "#;
        let deps = NextJsPlugin
            .resolve_fixture(Path::new("next.config.ts"), source, Path::new("/project"))
            .referenced_dependencies;
        assert!(deps.contains(&"@lingui/swc-plugin".to_string()), "{deps:?}");
        assert!(deps.contains(&"@acme/swc-plugin".to_string()), "{deps:?}");
        assert!(
            !deps.iter().any(|dep| dep.contains("local-plugin")),
            "a relative SWC plugin path is not a package: {deps:?}"
        );
    }

    #[test]
    fn server_external_packages_are_referenced_dependencies() {
        for source in [
            r#"export default { serverExternalPackages: ["shiki", "@acme/db/client"] };"#,
            r#"module.exports = {
                experimental: { serverComponentsExternalPackages: ["shiki", "@acme/db/client"] },
            };"#,
        ] {
            let result = NextJsPlugin.resolve_fixture(
                Path::new("next.config.js"),
                source,
                Path::new("/project"),
            );
            assert_eq!(result.referenced_dependencies, ["shiki", "@acme/db"]);
        }
    }

    #[test]
    fn resolve_config_transpile_packages_are_referenced_dependencies() {
        let source = r#"
            export default {
                transpilePackages: ["@acme/ui", "lodash-es"]
            };
        "#;
        let plugin = NextJsPlugin;
        let result =
            plugin.resolve_fixture(Path::new("next.config.ts"), source, Path::new("/project"));
        assert!(
            result
                .referenced_dependencies
                .contains(&"@acme/ui".to_string())
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"lodash-es".to_string())
        );
    }

    #[test]
    fn resolve_config_react_compiler_true_references_babel_plugin() {
        let source = r#"
            import { defineConfig } from "next/config";

            export default defineConfig({
                reactCompiler: true,
            });
        "#;
        let plugin = NextJsPlugin;
        let result =
            plugin.resolve_fixture(Path::new("next.config.ts"), source, Path::new("/project"));

        assert!(
            result
                .referenced_dependencies
                .contains(&REACT_COMPILER_BABEL_PLUGIN.to_string())
        );
    }

    #[test]
    fn resolve_config_react_compiler_false_does_not_reference_babel_plugin() {
        let source = r"
            export default {
                reactCompiler: false,
            };
        ";
        let plugin = NextJsPlugin;
        let result =
            plugin.resolve_fixture(Path::new("next.config.ts"), source, Path::new("/project"));

        assert!(
            !result
                .referenced_dependencies
                .contains(&REACT_COMPILER_BABEL_PLUGIN.to_string())
        );
    }

    #[test]
    fn tooling_dependencies_include_server_client_only() {
        let plugin = NextJsPlugin;
        let tooling = plugin.tooling_dependencies();
        assert!(tooling.contains(&"server-only"));
        assert!(tooling.contains(&"client-only"));
    }
}
