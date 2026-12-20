//! Unit tests for the TanStack Router / Start plugin.

use std::io::Write as _;

use super::*;

// ---------------------------------------------------------------------------
// Plugin trait accessors (lines 169-178, 178-193)
// ---------------------------------------------------------------------------

#[test]
fn used_exports_returns_both_route_dirs_and_lazy_variants() {
    let plugin = TanstackRouterPlugin;
    let rules = plugin.used_exports();
    assert!(
        rules
            .iter()
            .any(|(pat, _)| *pat == "src/routes/**/*.{ts,tsx,js,jsx}"),
        "expected src/routes standard pattern"
    );
    assert!(
        rules
            .iter()
            .any(|(pat, _)| *pat == "app/routes/**/*.{ts,tsx,js,jsx}"),
        "expected app/routes standard pattern"
    );
    assert!(
        rules
            .iter()
            .any(|(pat, _)| *pat == "src/routes/**/*.lazy.{ts,tsx,js,jsx}"),
        "expected lazy pattern"
    );
    // lazy variants carry only the subset of exports
    let lazy_exports = rules
        .iter()
        .find(|(pat, _)| *pat == "src/routes/**/*.lazy.{ts,tsx,js,jsx}")
        .map_or(&[][..], |(_, exports)| *exports);
    assert!(
        lazy_exports.contains(&"component"),
        "lazy exports missing component"
    );
    assert!(
        !lazy_exports.contains(&"loader"),
        "lazy exports must not include loader"
    );
}

#[test]
fn used_export_rules_covers_both_default_route_dirs() {
    let plugin = TanstackRouterPlugin;
    let rules = plugin.used_export_rules();
    assert!(
        rules
            .iter()
            .any(|r| r.path.pattern == "src/routes/**/*.{ts,tsx,js,jsx}"),
        "expected src/routes rule"
    );
    assert!(
        rules
            .iter()
            .any(|r| r.path.pattern == "app/routes/**/*.{ts,tsx,js,jsx}"),
        "expected app/routes rule"
    );
}

// ---------------------------------------------------------------------------
// resolve_config: non-tsr-config path falls back to bundler config (197-201)
// ---------------------------------------------------------------------------

#[test]
fn resolve_config_on_unknown_bundler_config_returns_default() {
    let plugin = TanstackRouterPlugin;
    // vite.config.ts without a tanstackRouter() call -> empty PluginResult
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        "export default {};",
        Path::new("/project"),
    );
    assert!(result.entry_patterns.is_empty());
}

#[test]
fn resolve_config_on_bundler_config_with_tanstack_router_call_extracts_routes_dir() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { tanstackRouter } from "@tanstack/router-plugin/vite";
export default {
  plugins: [tanstackRouter({ routesDirectory: "./custom/routes" })],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    assert!(
        result.replace_entry_patterns,
        "should replace entry patterns"
    );
    assert!(
        result
            .entry_patterns
            .iter()
            .any(|r| r.pattern == "custom/routes/**/*.{ts,tsx,js,jsx}"),
        "custom routes dir pattern missing: {:?}",
        result.entry_patterns,
    );
}

// ---------------------------------------------------------------------------
// tsr.config.json: virtualRouteConfig as inline JSON object (lines 330-336,
// 477-503)
// ---------------------------------------------------------------------------

#[test]
fn tsr_config_with_inline_virtual_route_config_extracts_file_entries() {
    let plugin = TanstackRouterPlugin;
    let source = r#"{
        "routesDirectory": "./src/routes",
        "virtualRouteConfig": {
            "type": "rootRoute",
            "file": "root.tsx",
            "children": [
                { "type": "route", "path": "/about", "file": "about.tsx" }
            ]
        }
    }"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/tsr.config.json"),
        source,
        Path::new("/project"),
    );
    assert!(
        result.replace_entry_patterns,
        "should replace entry patterns"
    );
    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    assert!(
        patterns.iter().any(|p| p.contains("root.tsx")),
        "root.tsx missing from entry patterns: {patterns:?}"
    );
    assert!(
        patterns.iter().any(|p| p.contains("about.tsx")),
        "about.tsx missing from entry patterns: {patterns:?}"
    );
}

#[test]
fn collect_json_file_properties_traverses_array_children() {
    let source = r#"{
        "routesDirectory": "./src/routes",
        "virtualRouteConfig": [
            { "file": "a.tsx" },
            { "file": "b.tsx" }
        ]
    }"#;
    let files = collect_inline_virtual_route_files(source);
    assert!(
        files.contains(&"a.tsx".to_string()),
        "a.tsx missing: {files:?}"
    );
    assert!(
        files.contains(&"b.tsx".to_string()),
        "b.tsx missing: {files:?}"
    );
}

#[test]
fn collect_json_file_properties_ignores_non_file_leaves() {
    // A scalar at the top level (not object/array) should yield nothing.
    let source = r#"{ "virtualRouteConfig": "not-an-object" }"#;
    let files = collect_inline_virtual_route_files(source);
    assert!(files.is_empty(), "expected no files: {files:?}");
}

#[test]
fn collect_inline_virtual_route_files_returns_empty_on_invalid_json() {
    let files = collect_inline_virtual_route_files("not json at all");
    assert!(files.is_empty());
}

// ---------------------------------------------------------------------------
// resolve_bundler_virtual_route_config: inline object expression (line 394)
// ---------------------------------------------------------------------------

#[test]
fn bundler_config_virtual_route_config_as_inline_object_with_route_calls() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { tanstackRouter } from "@tanstack/router-plugin/vite";
import { rootRoute, route } from "@tanstack/virtual-file-routes";
export default {
  plugins: [tanstackRouter({
virtualRouteConfig: rootRoute("root.tsx", [
  route("/about", "about.tsx"),
]),
  })],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    assert!(
        patterns.iter().any(|p| p.contains("root.tsx")),
        "root.tsx not found: {patterns:?}"
    );
    assert!(
        patterns.iter().any(|p| p.contains("about.tsx")),
        "about.tsx not found: {patterns:?}"
    );
}

#[test]
fn bundler_config_virtual_route_config_as_variable_reference() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { tanstackRouter } from "@tanstack/router-plugin/vite";
import { rootRoute, index } from "@tanstack/virtual-file-routes";
const routes = rootRoute("root.tsx", [index("index.tsx")]);
export default {
  plugins: [tanstackRouter({ virtualRouteConfig: routes })],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    assert!(
        patterns.iter().any(|p| p.contains("root.tsx")),
        "root.tsx missing: {patterns:?}"
    );
    assert!(
        patterns.iter().any(|p| p.contains("index.tsx")),
        "index.tsx missing: {patterns:?}"
    );
}

// ---------------------------------------------------------------------------
// find_variable_init_expression: identifier not found (line 573-577)
// ---------------------------------------------------------------------------

#[test]
fn bundler_config_virtual_route_config_unknown_variable_yields_no_routes() {
    let plugin = TanstackRouterPlugin;
    // virtualRouteConfig references an identifier that is never declared.
    let source = r#"
import { tanstackRouter } from "@tanstack/router-plugin/vite";
export default {
  plugins: [tanstackRouter({ virtualRouteConfig: undeclaredVariable })],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    // Should not panic; virtual route config should be empty so standard
    // route patterns are produced instead.
    assert!(result.replace_entry_patterns);
}

// ---------------------------------------------------------------------------
// RouterPluginCallCollector: namespace import + require forms (606-680)
// ---------------------------------------------------------------------------

#[test]
fn bundler_config_router_plugin_via_namespace_import() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import * as tsr from "@tanstack/router-plugin/vite";
export default {
  plugins: [tsr.tanstackRouter({ routesDirectory: "./pages" })],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    assert!(result.replace_entry_patterns);
    assert!(
        result
            .entry_patterns
            .iter()
            .any(|r| r.pattern == "pages/**/*.{ts,tsx,js,jsx}"),
        "namespace import route dir missing: {:?}",
        result.entry_patterns
    );
}

#[test]
fn bundler_config_legacy_tanstack_router_vite_alias_honors_ignore_prefix() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { TanStackRouterVite } from "@tanstack/router-plugin/vite";
export default {
  plugins: [TanStackRouterVite({ routeFileIgnorePrefix: "__excluded__" })],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    assert!(result.replace_entry_patterns);
    let standard = result
        .entry_patterns
        .iter()
        .find(|r| r.pattern == "src/routes/**/*.{ts,tsx,js,jsx}")
        .expect("standard route pattern missing");
    assert!(
        standard
            .exclude_globs
            .iter()
            .any(|g| g == "src/routes/**/__excluded__*"),
        "legacy alias should exclude the configured prefix, got: {:?}",
        standard.exclude_globs
    );
    assert!(
        !standard
            .exclude_globs
            .iter()
            .any(|g| g == "src/routes/**/-*"),
        "legacy alias override should not keep the default dash exclusion, got: {:?}",
        standard.exclude_globs
    );
}

#[test]
fn bundler_config_tanstack_start_nested_router_honors_ignore_prefix() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { defineConfig } from "vite";
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default defineConfig({
  plugins: [
tanstackStart({ router: { routeFileIgnorePrefix: "__excluded__" } }),
  ],
});
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    assert!(result.replace_entry_patterns);
    let standard = result
        .entry_patterns
        .iter()
        .find(|r| r.pattern == "src/routes/**/*.{ts,tsx,js,jsx}")
        .expect("standard route pattern missing");
    assert!(
        standard
            .exclude_globs
            .iter()
            .any(|g| g == "src/routes/**/__excluded__*"),
        "tanstackStart nested router prefix should be honored, got: {:?}",
        standard.exclude_globs
    );
    assert!(
        !standard
            .exclude_globs
            .iter()
            .any(|g| g == "src/routes/**/-*"),
        "tanstackStart override should drop the default dash exclusion, got: {:?}",
        standard.exclude_globs
    );
}

#[test]
fn bundler_config_tanstack_start_without_router_option_yields_no_route_options() {
    let plugin = TanstackRouterPlugin;
    // A plain tanstackStart() with no router override must not produce a
    // bundler PluginResult, so the static default-prefix rules remain.
    let source = r#"
import { defineConfig } from "vite";
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default defineConfig({
  plugins: [tanstackStart({ server: { build: {} } })],
});
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    assert!(
        result.entry_patterns.is_empty(),
        "plain tanstackStart should fall back to default static rules: {:?}",
        result.entry_patterns
    );
}

#[test]
fn bundler_config_tanstack_start_empty_ignore_prefix_disables_exclusion() {
    let plugin = TanstackRouterPlugin;
    // routeFileIgnorePrefix: "" is TanStack's documented way to disable the
    // default dash ignore. The nested Start path must thread the empty
    // override through and emit no prefix exclusion glob, not fall back to
    // the default dash.
    let source = r#"
import { defineConfig } from "vite";
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default defineConfig({
  plugins: [
tanstackStart({ router: { routeFileIgnorePrefix: "" } }),
  ],
});
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    assert!(result.replace_entry_patterns);
    let standard = result
        .entry_patterns
        .iter()
        .find(|r| r.pattern == "src/routes/**/*.{ts,tsx,js,jsx}")
        .expect("standard route pattern missing");
    assert!(
        !standard
            .exclude_globs
            .iter()
            .any(|g| g == "src/routes/**/-*"),
        "empty prefix override must not keep the default dash exclusion, got: {:?}",
        standard.exclude_globs
    );
    assert!(
        !standard.exclude_globs.iter().any(|g| g.ends_with("/**/*")),
        "empty prefix override must emit no prefix exclusion glob, got: {:?}",
        standard.exclude_globs
    );
}

#[test]
fn bundler_config_router_plugin_via_destructured_require() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
const { tanstackRouter } = require("@tanstack/router-plugin/vite");
module.exports = {
  plugins: [tanstackRouter({ routesDirectory: "./pages" })],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/webpack.config.js"),
        source,
        Path::new("/project"),
    );
    assert!(result.replace_entry_patterns);
    assert!(
        result
            .entry_patterns
            .iter()
            .any(|r| r.pattern == "pages/**/*.{ts,tsx,js,jsx}"),
        "require destructure route dir missing: {:?}",
        result.entry_patterns
    );
}

// ---------------------------------------------------------------------------
// VirtualRouteCallCollector: require-based virtual file routes (719-798)
// ---------------------------------------------------------------------------

#[test]
fn virtual_route_collector_via_destructured_require() {
    let source = r#"
const { rootRoute, route } = require("@tanstack/virtual-file-routes");
module.exports = rootRoute("root.tsx", [route("/about", "about.tsx")]);
"#;
    let path = Path::new("virtual.routes.js");
    let refs = ParsedConfigAst::with(source, path, collect_virtual_route_call_refs);
    assert!(
        refs.route_files.contains(&"root.tsx".to_string()),
        "root.tsx missing: {:?}",
        refs.route_files
    );
    assert!(
        refs.route_files.contains(&"about.tsx".to_string()),
        "about.tsx missing: {:?}",
        refs.route_files
    );
}

#[test]
fn virtual_route_collector_via_namespace_require() {
    let source = r#"
const vfr = require("@tanstack/virtual-file-routes");
module.exports = vfr.rootRoute("root.tsx", [vfr.physical("routes/admin", "admin")]);
"#;
    let path = Path::new("virtual.routes.js");
    let refs = ParsedConfigAst::with(source, path, collect_virtual_route_call_refs);
    assert!(
        refs.route_files.contains(&"root.tsx".to_string()),
        "root.tsx missing: {:?}",
        refs.route_files
    );
    assert!(
        refs.physical_dirs.contains(&"admin".to_string()),
        "admin dir missing: {:?}",
        refs.physical_dirs
    );
}

#[test]
fn virtual_route_collector_ignores_non_virtual_file_routes_require() {
    let source = r#"
const { rootRoute } = require("@tanstack/some-other-package");
module.exports = rootRoute("root.tsx");
"#;
    let path = Path::new("virtual.routes.js");
    let refs = ParsedConfigAst::with(source, path, collect_virtual_route_call_refs);
    // The helper binding should not have been registered, so no files.
    assert!(refs.route_files.is_empty());
}

// ---------------------------------------------------------------------------
// VirtualRouteCallCollector: namespace member call (lines 804-817)
// ---------------------------------------------------------------------------

#[test]
fn virtual_route_helper_via_namespace_member_call() {
    let source = r#"
import * as vfr from "@tanstack/virtual-file-routes";
export default vfr.rootRoute("root.tsx", [
  vfr.index("index.tsx"),
  vfr.layout("layout.tsx", [vfr.route("/about", "about.tsx")]),
  vfr.physical("./physical-routes", "phys"),
]);
"#;
    let path = Path::new("routes.ts");
    let refs = ParsedConfigAst::with(source, path, collect_virtual_route_call_refs);
    assert!(
        refs.route_files.contains(&"root.tsx".to_string()),
        "root.tsx missing: {:?}",
        refs.route_files
    );
    assert!(
        refs.route_files.contains(&"index.tsx".to_string()),
        "index.tsx missing: {:?}",
        refs.route_files
    );
    assert!(
        refs.route_files.contains(&"layout.tsx".to_string()),
        "layout.tsx missing: {:?}",
        refs.route_files
    );
    assert!(
        refs.route_files.contains(&"about.tsx".to_string()),
        "about.tsx missing: {:?}",
        refs.route_files
    );
    assert!(
        refs.physical_dirs.contains(&"phys".to_string()),
        "phys dir missing: {:?}",
        refs.physical_dirs
    );
}

// ---------------------------------------------------------------------------
// string_arg: template literal form (lines 839-841)
// ---------------------------------------------------------------------------

#[test]
fn virtual_route_call_with_template_literal_string_argument() {
    // rootRoute accepts a template literal with no expressions as a file arg.
    let source = r#"
import { rootRoute } from "@tanstack/virtual-file-routes";
export default rootRoute(`root.tsx`);
"#;
    let path = Path::new("routes.ts");
    let refs = ParsedConfigAst::with(source, path, collect_virtual_route_call_refs);
    assert!(
        refs.route_files.contains(&"root.tsx".to_string()),
        "template literal arg not captured: {:?}",
        refs.route_files
    );
}

// ---------------------------------------------------------------------------
// require_source: non-call-expression fast path (line 847-848)
// ---------------------------------------------------------------------------

#[test]
fn virtual_route_collector_skips_non_call_expression_init() {
    // Declarator initialised with a literal, not a call expression.
    let source = r#"
const { rootRoute } = "@tanstack/virtual-file-routes";
"#;
    let path = Path::new("routes.ts");
    // Should not panic; no bindings recorded so no files.
    let refs = ParsedConfigAst::with(source, path, collect_virtual_route_call_refs);
    assert!(refs.route_files.is_empty());
}

// ---------------------------------------------------------------------------
// route_dir_exclusions: ignore pattern branch (lines 1019-1021)
// ---------------------------------------------------------------------------

#[test]
fn route_rules_with_empty_ignore_prefix_produce_no_prefix_exclusion_glob() {
    let rule = route_dir_rule("src/routes", "", "", None, RouteFileKind::Standard);
    // Empty ignore prefix: no exclusion globs for the prefix pattern.
    assert!(
        !rule.exclude_globs.iter().any(|g| g.ends_with("/**/*")),
        "unexpected exclusion glob: {:?}",
        rule.exclude_globs
    );
}

#[test]
fn route_dir_exclusions_appends_segment_regex_when_ignore_pattern_set() {
    let exclusions =
        route_dir_exclusions("src/routes", DEFAULT_ROUTE_FILE_IGNORE_PREFIX, Some("^__"));
    assert!(
        exclusions.segment_regexes.contains(&"^__".to_string()),
        "segment regex not added: {:?}",
        exclusions.segment_regexes
    );
}

#[test]
fn route_dir_exclusions_empty_ignore_pattern_skips_segment_regex() {
    let exclusions = route_dir_exclusions("src/routes", DEFAULT_ROUTE_FILE_IGNORE_PREFIX, None);
    assert!(exclusions.segment_regexes.is_empty());
}

// ---------------------------------------------------------------------------
// apply_virtual_route_config: lazy route used-export rule (lines 466-472)
// ---------------------------------------------------------------------------

#[test]
fn virtual_route_file_ending_in_lazy_gets_lazy_exports() {
    let rule = virtual_route_used_export_rule(
        "src/routes/about.lazy.tsx",
        "src/routes/about.lazy.tsx".to_string(),
    );
    assert!(
        rule.exports.contains(&"component".to_string()),
        "lazy exports missing component: {:?}",
        rule.exports
    );
    assert!(
        !rule.exports.contains(&"loader".to_string()),
        "lazy export rule should not include loader: {:?}",
        rule.exports
    );
}

#[test]
fn virtual_route_file_not_lazy_gets_full_route_exports() {
    let rule =
        virtual_route_used_export_rule("src/routes/about.tsx", "src/routes/about.tsx".to_string());
    assert!(
        rule.exports.contains(&"loader".to_string()),
        "standard route missing loader: {:?}",
        rule.exports
    );
    assert!(
        rule.exports.contains(&"default".to_string()),
        "standard route missing default: {:?}",
        rule.exports
    );
}

// ---------------------------------------------------------------------------
// add_virtual_route_refs: normalizes paths relative to base dir (416-427)
// ---------------------------------------------------------------------------

#[test]
fn add_virtual_route_refs_normalizes_route_file_relative_to_base_dir() {
    let mut config = VirtualRouteConfig::default();
    let refs = VirtualRouteRefs {
        route_files: vec!["./about.tsx".to_string()],
        physical_dirs: vec!["./admin".to_string()],
    };
    add_virtual_route_refs(&mut config, refs, "src/routes");
    assert_eq!(config.route_files, vec!["src/routes/about.tsx".to_string()]);
    assert_eq!(config.physical_dirs, vec!["src/routes/admin".to_string()]);
}

#[test]
fn add_virtual_route_refs_skips_absolute_paths() {
    let mut config = VirtualRouteConfig::default();
    let refs = VirtualRouteRefs {
        route_files: vec!["/absolute/root.tsx".to_string()],
        physical_dirs: vec![],
    };
    add_virtual_route_refs(&mut config, refs, "src/routes");
    assert!(
        config.route_files.is_empty(),
        "absolute paths should be skipped: {:?}",
        config.route_files
    );
}

// ---------------------------------------------------------------------------
// tsr.config.json: virtualRouteConfig as file path string (lines 320-328)
// ---------------------------------------------------------------------------

#[cfg_attr(miri, ignore)]
#[test]
fn tsr_config_virtual_route_config_as_file_path_string() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let routes_dir = root.join("src");
    std::fs::create_dir_all(&routes_dir).expect("create dir");
    let virtual_path = routes_dir.join("routes.ts");
    let mut f = std::fs::File::create(&virtual_path).expect("create file");
    writeln!(
        f,
        r#"import {{ rootRoute }} from "@tanstack/virtual-file-routes";
export default rootRoute("root.tsx");"#
    )
    .expect("write");

    let plugin = TanstackRouterPlugin;
    let source = r#"{ "virtualRouteConfig": "./src/routes.ts" }"#;
    let result = plugin.resolve_fixture(&root.join("tsr.config.json"), source, root);
    let patterns: Vec<String> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.replace('\\', "/"))
        .collect();
    assert!(
        patterns.iter().any(|p| p.contains("routes.ts")),
        "virtual config file not in entry patterns: {patterns:?}"
    );
    assert!(
        patterns.iter().any(|p| p.contains("root.tsx")),
        "root.tsx from virtual config file not in entry patterns: {patterns:?}"
    );
}

// ---------------------------------------------------------------------------
// layout helper: file as first arg when no path segment provided (lines 746-749)
// ---------------------------------------------------------------------------

#[test]
fn virtual_route_layout_with_file_as_first_arg() {
    let source = r#"
import { rootRoute, layout } from "@tanstack/virtual-file-routes";
export default rootRoute("root.tsx", [layout("layout.tsx")]);
"#;
    let path = Path::new("routes.ts");
    let refs = ParsedConfigAst::with(source, path, collect_virtual_route_call_refs);
    assert!(
        refs.route_files.contains(&"layout.tsx".to_string()),
        "layout.tsx missing from first-arg form: {:?}",
        refs.route_files
    );
}

#[test]
fn virtual_route_layout_with_path_segment_and_file_as_second_arg() {
    let source = r#"
import { rootRoute, layout } from "@tanstack/virtual-file-routes";
export default rootRoute("root.tsx", [layout("/dashboard", "dashboard-layout.tsx")]);
"#;
    let path = Path::new("routes.ts");
    let refs = ParsedConfigAst::with(source, path, collect_virtual_route_call_refs);
    assert!(
        refs.route_files
            .contains(&"dashboard-layout.tsx".to_string()),
        "dashboard-layout.tsx missing from second-arg form: {:?}",
        refs.route_files
    );
}

// ---------------------------------------------------------------------------
// physical helper: dir as first arg when no prefix is provided (lines 750-753)
// ---------------------------------------------------------------------------

#[test]
fn virtual_route_physical_with_dir_as_first_arg() {
    let source = r#"
import { rootRoute, physical } from "@tanstack/virtual-file-routes";
export default rootRoute("root.tsx", [physical("admin")]);
"#;
    let path = Path::new("routes.ts");
    let refs = ParsedConfigAst::with(source, path, collect_virtual_route_call_refs);
    assert!(
        refs.physical_dirs.contains(&"admin".to_string()),
        "admin dir missing from first-arg form: {:?}",
        refs.physical_dirs
    );
}

// ---------------------------------------------------------------------------
// normalize_project_relative edge cases (856-875)
// ---------------------------------------------------------------------------

#[test]
fn normalize_project_relative_rejects_empty_string() {
    assert!(normalize_project_relative("src/routes", "").is_none());
}

#[test]
fn normalize_project_relative_rejects_url_with_scheme() {
    assert!(normalize_project_relative("src/routes", "https://example.com/foo").is_none());
}

#[test]
fn normalize_project_relative_resolves_dotdot_components() {
    let result = normalize_project_relative("src/routes/sub", "../sibling.tsx");
    assert_eq!(
        result.as_deref().map(|s| s.replace('\\', "/")),
        Some("src/routes/sibling.tsx".to_string())
    );
}

#[test]
fn normalize_project_relative_with_empty_base_dir() {
    let result = normalize_project_relative("", "pages/home.tsx");
    assert_eq!(
        result.as_deref().map(|s| s.replace('\\', "/")),
        Some("pages/home.tsx".to_string())
    );
}

// ---------------------------------------------------------------------------
// Existing tests (unchanged)
// ---------------------------------------------------------------------------

#[test]
fn used_exports_cover_lazy_routes_without_inheriting_non_lazy_exports() {
    let lazy_rule = lazy_route_rule("src/routes", "", DEFAULT_ROUTE_FILE_IGNORE_PREFIX, None);
    let broad_rule =
        route_dir_used_export_rule("src/routes", "", DEFAULT_ROUTE_FILE_IGNORE_PREFIX, None);

    assert_eq!(
        lazy_rule.path.pattern,
        "src/routes/**/*.lazy.{ts,tsx,js,jsx}"
    );
    assert!(lazy_rule.exports.contains(&"Route".to_string()));
    assert!(lazy_rule.exports.contains(&"component".to_string()));
    assert!(
        broad_rule
            .path
            .exclude_globs
            .contains(&"src/routes/**/*.lazy.{ts,tsx,js,jsx}".to_string())
    );
}

#[test]
fn resolve_config_uses_custom_routes_directory() {
    let plugin = TanstackRouterPlugin;
    let result = plugin.resolve_fixture(
        Path::new("/project/tsr.config.json"),
        r#"{
            "routesDirectory": "./app/pages",
            "generatedRouteTree": "./app/routeTree.gen.ts",
            "routeFileIgnorePrefix": "-"
        }"#,
        Path::new("/project"),
    );

    assert!(result.replace_entry_patterns);
    assert!(
        result
            .entry_patterns
            .iter()
            .any(|rule| rule.pattern == "app/pages/**/*.{ts,tsx,js,jsx}"),
        "entry patterns: {:?}",
        result.entry_patterns
    );
    assert!(
        result
            .entry_patterns
            .iter()
            .any(|rule| rule.pattern == "app/routeTree.gen.ts")
    );
    assert!(
        result
            .entry_patterns
            .iter()
            .any(|rule| rule.pattern == "src/router.{ts,tsx,js,jsx}")
    );
}

#[test]
fn resolve_config_keeps_default_supporting_entries_with_custom_route_dir() {
    let plugin = TanstackRouterPlugin;
    let result = plugin.resolve_fixture(
        Path::new("/project/tsr.config.json"),
        r#"{
            "routesDirectory": "./app/pages"
        }"#,
        Path::new("/project"),
    );

    for expected in [
        "app/pages/**/*.{ts,tsx,js,jsx}",
        "src/routeTree.gen.ts",
        "src/routeTree.gen.js",
        "src/server.{ts,tsx,js,jsx}",
        "src/client.{ts,tsx,js,jsx}",
        "src/router.{ts,tsx,js,jsx}",
    ] {
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|rule| rule.pattern == expected),
            "missing supporting entry pattern {expected}: {:?}",
            result.entry_patterns
        );
    }
}

#[test]
fn route_rules_honor_route_file_prefix() {
    let route_rule = route_dir_used_export_rule(
        "app/pages",
        "route-",
        DEFAULT_ROUTE_FILE_IGNORE_PREFIX,
        None,
    );

    assert_eq!(
        route_rule.path.pattern,
        "app/pages/**/route-*.{ts,tsx,js,jsx}"
    );
    assert!(
        route_rule
            .path
            .exclude_globs
            .contains(&"app/pages/**/route-*.lazy.{ts,tsx,js,jsx}".to_string())
    );
}

#[test]
fn route_rules_preserve_segment_ignore_regexes() {
    let route_rule = route_dir_used_export_rule(
        "app/pages",
        "",
        DEFAULT_ROUTE_FILE_IGNORE_PREFIX,
        Some("^ignored\\."),
    );

    assert!(
        route_rule
            .path
            .exclude_globs
            .contains(&"app/pages/**/-*".to_string())
    );
    assert_eq!(
        route_rule.path.exclude_segment_regexes,
        vec!["^ignored\\.".to_string()]
    );
    assert!(route_rule.path.exclude_regexes.is_empty());
}

// ---------------------------------------------------------------------------
// tanstackStart: srcDirectory and entry options
// ---------------------------------------------------------------------------

#[test]
fn bundler_config_tanstack_start_src_directory_relocates_entries_and_routes() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { defineConfig } from "vite";
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default defineConfig({
  plugins: [
    tanstackStart({ srcDirectory: "app", router: { routesDirectory: "routes" } }),
  ],
});
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    assert!(result.replace_entry_patterns);
    assert!(result.replace_used_export_rules);

    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    for expected in [
        "app/routes/**/*.{ts,tsx,js,jsx}",
        "app/routes/**/*.lazy.{ts,tsx,js,jsx}",
        "app/routeTree.gen.ts",
        "app/routeTree.gen.js",
        "app/server.{ts,tsx,js,jsx,mts,mjs}",
        "app/client.{ts,tsx,js,jsx,mts,mjs}",
        "app/router.{ts,tsx,js,jsx,mts,mjs}",
        "app/start.{ts,tsx,js,jsx,mts,mjs}",
    ] {
        assert!(
            patterns.contains(&expected),
            "missing pattern {expected} in {patterns:?}"
        );
    }
    assert!(
        !patterns.iter().any(|p| p.starts_with("src/")),
        "srcDirectory: \"app\" must not emit src/ patterns: {patterns:?}"
    );
}

#[test]
fn bundler_config_tanstack_start_src_directory_without_router_option_normalizes_slashes() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { defineConfig } from "vite";
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default defineConfig({
  plugins: [tanstackStart({ srcDirectory: "./custom-app/" })],
});
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    assert!(result.replace_entry_patterns);
    assert!(result.replace_used_export_rules);

    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    for expected in [
        "custom-app/routes/**/*.{ts,tsx,js,jsx}",
        "custom-app/routeTree.gen.ts",
        "custom-app/client.{ts,tsx,js,jsx,mts,mjs}",
        "custom-app/router.{ts,tsx,js,jsx,mts,mjs}",
        "custom-app/server.{ts,tsx,js,jsx,mts,mjs}",
        "custom-app/start.{ts,tsx,js,jsx,mts,mjs}",
    ] {
        assert!(
            patterns.contains(&expected),
            "missing pattern {expected} in {patterns:?}"
        );
    }
}

#[test]
fn bundler_config_tanstack_start_custom_entries_resolve_against_src_directory() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { defineConfig } from "vite";
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default defineConfig({
  plugins: [
    tanstackStart({
      srcDirectory: "app",
      client: { entry: "./entry-client.tsx" },
      server: { entry: "entry-server" },
      start: { entry: "custom/start" },
      router: {
        entry: "custom-router.ts",
        routesDirectory: "pages",
        generatedRouteTree: "gen/routeTree.ts",
      },
    }),
  ],
});
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    for expected in [
        "app/pages/**/*.{ts,tsx,js,jsx}",
        "app/gen/routeTree.ts",
        "app/entry-client.tsx",
        "app/entry-server.{ts,tsx,js,jsx,mts,mjs}",
        "app/custom/start.{ts,tsx,js,jsx,mts,mjs}",
        "app/custom-router.ts",
    ] {
        assert!(
            patterns.contains(&expected),
            "missing pattern {expected} in {patterns:?}"
        );
    }
    for replaced in [
        "app/client.{ts,tsx,js,jsx,mts,mjs}",
        "app/server.{ts,tsx,js,jsx,mts,mjs}",
        "app/router.{ts,tsx,js,jsx,mts,mjs}",
        "app/start.{ts,tsx,js,jsx,mts,mjs}",
    ] {
        assert!(
            !patterns.contains(&replaced),
            "custom entry should replace default {replaced} in {patterns:?}"
        );
    }
}

#[test]
fn bundler_config_tanstack_start_src_directory_dot_and_brackets() {
    let plugin = TanstackRouterPlugin;
    let dot_source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default { plugins: [tanstackStart({ srcDirectory: "." })] };
"#;
    let dot_result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        dot_source,
        Path::new("/project"),
    );
    assert!(dot_result.replace_entry_patterns);
    let dot_patterns: Vec<&str> = dot_result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    for expected in [
        "routes/**/*.{ts,tsx,js,jsx}",
        "routeTree.gen.ts",
        "client.{ts,tsx,js,jsx,mts,mjs}",
        "router.{ts,tsx,js,jsx,mts,mjs}",
        "server.{ts,tsx,js,jsx,mts,mjs}",
        "start.{ts,tsx,js,jsx,mts,mjs}",
    ] {
        assert!(
            dot_patterns.contains(&expected),
            "dot srcDirectory missing {expected} in {dot_patterns:?}"
        );
    }
    assert!(
        !dot_patterns.iter().any(|p| p.starts_with('/')),
        "dot srcDirectory must not produce leading slash patterns: {dot_patterns:?}"
    );

    let bracket_source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default { plugins: [tanstackStart({ srcDirectory: "app[v2]" })] };
"#;
    let bracket_result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        bracket_source,
        Path::new("/project"),
    );
    let matches_any = |candidate: &str| {
        bracket_result.entry_patterns.iter().any(|rule| {
            fallow_config::compile_path_glob(&rule.pattern)
                .expect("valid glob")
                .compile_matcher()
                .is_match(candidate)
        })
    };
    assert!(matches_any("app[v2]/client.tsx"));
    assert!(matches_any("app[v2]/routes/index.tsx"));
    assert!(!matches_any("appv/client.tsx"));
    assert!(!matches_any("app2/routes/index.tsx"));
}

#[test]
fn bundler_config_tanstack_start_rejects_src_directory_path_traversal() {
    let plugin = TanstackRouterPlugin;
    for bad in ["../outside", "../../etc", "/etc/passwd", ""] {
        let source = format!(
            r#"
import {{ tanstackStart }} from "@tanstack/react-start/plugin/vite";
export default {{ plugins: [tanstackStart({{ srcDirectory: "{bad}" }})] }};
"#
        );
        let result = plugin.resolve_fixture(
            Path::new("/project/vite.config.ts"),
            &source,
            Path::new("/project"),
        );
        assert!(
            !result.replace_entry_patterns && result.entry_patterns.is_empty(),
            "invalid srcDirectory {bad:?} should not emit patterns: {:?}",
            result.entry_patterns
        );
    }

    let escaping_routes = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default {
  plugins: [tanstackStart({ srcDirectory: "app", router: { routesDirectory: "../../outside" } })],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        escaping_routes,
        Path::new("/project"),
    );
    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    assert!(
        patterns.contains(&"app/routes/**/*.{ts,tsx,js,jsx}"),
        "escaping routesDirectory should fall back to <srcDirectory>/routes: {patterns:?}"
    );
    assert!(
        !patterns.iter().any(|p| p.contains("outside")),
        "escaping routesDirectory must not emit outside path: {patterns:?}"
    );
}

#[test]
fn bundler_config_tanstack_start_default_src_resolves_router_options_under_src() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default {
  plugins: [
    tanstackStart({
      router: { routesDirectory: "pages", generatedRouteTree: "tree.gen.ts" },
    }),
  ],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    assert!(
        patterns.contains(&"src/pages/**/*.{ts,tsx,js,jsx}"),
        "router.routesDirectory should resolve relative to default src: {patterns:?}"
    );
    assert!(
        patterns.contains(&"src/tree.gen.ts"),
        "router.generatedRouteTree should resolve relative to default src: {patterns:?}"
    );
}

#[test]
fn bundler_config_tanstack_start_disable_types_rewrites_generated_route_tree_to_js() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default {
  plugins: [
    tanstackStart({
      srcDirectory: "app",
      router: { disableTypes: true, generatedRouteTree: "gen/tree.ts" },
    }),
  ],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    assert!(
        patterns.contains(&"app/gen/tree.js"),
        "disableTypes should rewrite .ts route tree to .js: {patterns:?}"
    );
    assert!(
        !patterns.contains(&"app/gen/tree.ts"),
        "disableTypes should not keep stale .ts route tree: {patterns:?}"
    );
}

#[test]
fn bundler_config_tanstack_start_leading_slash_and_empty_entry_overrides() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default {
  plugins: [
    tanstackStart({
      srcDirectory: "app",
      client: { entry: "/client.tsx" },
      server: { entry: "" },
    }),
  ],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    assert!(
        patterns.contains(&"app/client.tsx"),
        "leading-slash entry should resolve under srcDirectory: {patterns:?}"
    );
    assert!(
        patterns.contains(&"app/server.{ts,tsx,js,jsx,mts,mjs}"),
        "empty entry string should fall back to default entry under srcDirectory: {patterns:?}"
    );
}

#[test]
fn bundler_config_tanstack_start_all_rejected_entries_do_not_restore_src_defaults() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default {
  plugins: [
    tanstackStart({
      srcDirectory: "app",
      client: { entry: "../../outside-client.tsx" },
      server: { entry: "../../outside-server.ts" },
      router: { entry: "../../outside-router.tsx" },
      start: { entry: "../../outside-start.ts" },
    }),
  ],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    let patterns: Vec<&str> = result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    assert!(
        !patterns.iter().any(|p| p.starts_with("src/")),
        "rejected Start entries must not fall back to src/ defaults: {patterns:?}"
    );
    assert!(
        !patterns.iter().any(|p| p.contains("outside")),
        "rejected Start entries must not emit outside paths: {patterns:?}"
    );
}

#[test]
fn bundler_config_tanstack_start_nested_config_does_not_replace_root_defaults() {
    let plugin = TanstackRouterPlugin;
    let source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default {
  plugins: [tanstackStart({ srcDirectory: "app" })],
};
"#;
    let result = plugin.resolve_fixture(
        Path::new("/project/examples/demo/vite.config.ts"),
        source,
        Path::new("/project"),
    );
    assert!(!result.replace_entry_patterns);
    assert!(!result.replace_used_export_rules);
    assert!(result.accumulate_config_entry_patterns);
    assert!(
        result
            .entry_patterns
            .iter()
            .any(|r| r.pattern == "examples/demo/app/client.{ts,tsx,js,jsx,mts,mjs}"),
        "nested Start config should emit prefixed entries: {:?}",
        result.entry_patterns
    );
}

#[cfg_attr(miri, ignore)]
#[test]
fn bundler_config_tanstack_start_virtual_route_file_resolves_against_routes_dir_and_escapes() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    std::fs::create_dir_all(root.join("config")).expect("create config dir");
    std::fs::write(
        root.join("config/routes.ts"),
        r#"import { rootRoute, index } from "@tanstack/virtual-file-routes";
export default rootRoute("root.tsx", [index("home.tsx"), index("../../../escape.tsx")]);"#,
    )
    .expect("write routes.ts");

    let plugin = TanstackRouterPlugin;
    let source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default {
  plugins: [
    tanstackStart({
      srcDirectory: "app[v2]",
      router: { routesDirectory: "pages", virtualRouteConfig: "config/routes.ts" },
    }),
  ],
};
"#;
    let result = plugin.resolve_fixture(&root.join("vite.config.ts"), source, root);
    let matches_entry = |candidate: &str| {
        result.entry_patterns.iter().any(|rule| {
            fallow_config::compile_path_glob(&rule.pattern)
                .expect("valid glob")
                .compile_matcher()
                .is_match(candidate)
        })
    };
    assert!(matches_entry("config/routes.ts"));
    assert!(matches_entry("app[v2]/pages/root.tsx"));
    assert!(matches_entry("app[v2]/pages/home.tsx"));
    assert!(!matches_entry("appv/pages/root.tsx"));
    assert!(!matches_entry("config/root.tsx"));
    assert!(!matches_entry("escape.tsx"));
    assert!(result.used_exports.iter().any(|rule| {
        fallow_config::compile_path_glob(&rule.path.pattern)
            .expect("valid glob")
            .compile_matcher()
            .is_match("app[v2]/pages/root.tsx")
    }));
}

#[test]
fn bundler_config_tanstack_start_const_expansion_dynamic_guard_and_multiple_calls() {
    let plugin = TanstackRouterPlugin;
    let const_source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
const srcDirectory = "app";
const client = { entry: "entry-client.tsx" };
export default { plugins: [tanstackStart({ srcDirectory, client })] };
"#;
    let const_result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        const_source,
        Path::new("/project"),
    );
    let const_patterns: Vec<&str> = const_result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    assert!(
        const_patterns.contains(&"app/entry-client.tsx"),
        "const srcDirectory and client should resolve: {const_patterns:?}"
    );

    let reassigned_source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
let opts = { srcDirectory: "old" };
opts = { srcDirectory: "app" };
export default { plugins: [tanstackStart(opts)] };
"#;
    let reassigned_result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        reassigned_source,
        Path::new("/project"),
    );
    assert!(
        !reassigned_result
            .entry_patterns
            .iter()
            .any(|r| r.pattern.starts_with("old/")),
        "reassigned let options must not credit stale initial value: {:?}",
        reassigned_result.entry_patterns
    );

    let dynamic_source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default {
  plugins: [tanstackStart({ srcDirectory: getSrcDir(), router: { routeFileIgnorePrefix: "__" } })],
};
"#;
    let dynamic_result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        dynamic_source,
        Path::new("/project"),
    );
    assert!(
        dynamic_result.entry_patterns.is_empty(),
        "dynamic srcDirectory must not fabricate src/ defaults: {:?}",
        dynamic_result.entry_patterns
    );

    let multi_source = r#"
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
export default {
  plugins: [
    process.env.MODE === "a"
      ? tanstackStart({ srcDirectory: "app-a" })
      : tanstackStart({ srcDirectory: "app-b" }),
  ],
};
"#;
    let multi_result = plugin.resolve_fixture(
        Path::new("/project/vite.config.ts"),
        multi_source,
        Path::new("/project"),
    );
    let multi_patterns: Vec<&str> = multi_result
        .entry_patterns
        .iter()
        .map(|r| r.pattern.as_str())
        .collect();
    assert!(
        multi_patterns.contains(&"app-a/client.{ts,tsx,js,jsx,mts,mjs}")
            && multi_patterns.contains(&"app-b/client.{ts,tsx,js,jsx,mts,mjs}"),
        "conditional Start calls should combine both branches: {multi_patterns:?}"
    );
}

#[test]
fn route_rules_escape_literal_glob_characters_in_prefixes() {
    let rule = route_dir_rule("app/routes", "", "[draft]", None, RouteFileKind::Standard);
    let excluded = fallow_config::compile_path_glob(&rule.exclude_globs[0])
        .expect("valid glob")
        .compile_matcher();
    assert!(excluded.is_match("app/routes/[draft]post.tsx"));
    assert!(!excluded.is_match("app/routes/about.tsx"));
}

#[test]
fn normalize_project_relative_rejects_excess_parent_traversal() {
    assert!(normalize_project_relative("app", "../../secret.tsx").is_none());
    assert!(normalize_project_relative("src/routes", "../../../outside.tsx").is_none());
}
