//! Join the results of the two forms of one config.

use std::hash::Hash;

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::{config_parser::read_forms, mocha::MochaFiles};
use super::{EmptyEntryPatterns, PluginResult, push_missing};

/// Add the values of a list that can be long.
fn push_unknown<T: Eq + Hash>(target: &mut Vec<T>, incoming: Vec<T>) {
    let known: FxHashSet<&T> = target.iter().collect();
    let added: Vec<T> = incoming
        .into_iter()
        .filter(|item| !known.contains(item))
        .collect();
    target.extend(added);
}

impl PluginResult {
    /// Resolve a config with `resolve`, in both forms when it has two.
    pub(in crate::plugins) fn of_forms(resolve: impl FnMut() -> Self) -> Self {
        read_forms(resolve, Self::add_original)
    }

    #[cfg(test)]
    pub(in crate::plugins) fn of_fixture(
        source: &str,
        path: &std::path::Path,
        mut resolve: impl FnMut(&super::super::config_parser::ParsedConfigAst<'_, '_>) -> Self + Send,
    ) -> Self {
        super::super::config_parser::ParsedConfigAst::with(source, path, |ast| {
            Self::of_forms(|| resolve(ast))
        })
    }

    /// The rewritten form decides the target of a prefix, and of each longer
    /// prefix, such as `@app/ui` for `@app`. A list of configs can give a prefix
    /// more targets, but only one has effect. The original form then decides when
    /// one of the configs still has its target.
    fn add_original_aliases(&mut self, mut aliases: Vec<(String, String)>, checked: Vec<String>) {
        let mut targets: FxHashMap<&str, FxHashSet<&str>> = FxHashMap::default();
        for (prefix, target) in &self.path_aliases {
            targets.entry(prefix).or_default().insert(target);
        }
        for (prefix, target) in &aliases {
            if let Some(known) = targets.get(prefix.as_str())
                && known.len() > 1
                && known.contains(target.as_str())
            {
                targets.remove(prefix.as_str());
            }
        }
        let decided: FxHashSet<String> = targets.into_keys().map(str::to_string).collect();
        // An unresolved import reports only below a checked prefix.
        self.checked_alias_prefixes.retain(|prefix| {
            checked.contains(prefix) || !aliases.iter().any(|(name, _)| name == prefix)
        });
        let is_decided = |prefix: &str| {
            // `@app$` matches only the import `@app`.
            let name = prefix.strip_suffix('$').unwrap_or(prefix);
            decided.contains(prefix)
                || decided.contains(name)
                || name.match_indices('/').any(|(end, _)| {
                    decided.contains(&name[..end]) || decided.contains(&name[..=end])
                })
        };
        let checked = checked
            .into_iter()
            .filter(|prefix| !is_decided(prefix))
            .collect();
        push_missing(&mut self.checked_alias_prefixes, checked);
        aliases.retain(|(prefix, _)| !is_decided(prefix));
        let names: FxHashSet<&str> = aliases.iter().map(|(prefix, _)| &**prefix).collect();
        self.path_aliases
            .retain(|(prefix, _)| !names.contains(prefix.as_str()));
        self.path_aliases.extend(aliases);
    }

    /// Add what the plugin finds in the original form of the config. The rewrite
    /// of an export can then add a file or a package, but take none away. The
    /// original form decides whether the config replaces the defaults of the
    /// plugin.
    fn add_original(&mut self, original: Self) {
        let Self {
            entry_patterns,
            replace_entry_patterns,
            empty_entry_patterns,
            accumulate_config_entry_patterns,
            replace_used_export_rules,
            used_exports,
            entry_export_credits,
            used_class_members,
            referenced_dependencies,
            package_referenced_dependencies,
            required_dependencies,
            always_used_files,
            path_aliases,
            scoped_path_aliases,
            wildcard_aliases,
            checked_alias_prefixes,
            setup_files,
            mocha_files,
            marked_files,
            test_alias_files,
            fixture_patterns,
            scss_include_paths,
            style_load_paths,
            static_dir_mappings,
            framework_static_dir_mappings,
            provided_dependencies,
            // The rewritten form has the messages about the config.
            config_diagnostics: _,
            federation_sources,
            jsx_import_sources,
            jsx_package_credits,
            tsconfig_jsx_dirs,
            tsconfig_references,
            web_server_app_dirs,
            production_output_bundling,
        } = original;
        // A config without a pattern keeps the defaults, also when the
        // rewritten form adds a pattern.
        self.replace_entry_patterns = replace_entry_patterns
            && (!entry_patterns.is_empty()
                || empty_entry_patterns == EmptyEntryPatterns::RemoveDefaults);
        self.empty_entry_patterns = empty_entry_patterns;
        self.accumulate_config_entry_patterns |= accumulate_config_entry_patterns;
        self.replace_used_export_rules = replace_used_export_rules && !used_exports.is_empty();
        push_unknown(&mut self.entry_patterns, entry_patterns);
        push_missing(&mut self.used_exports, used_exports);
        push_missing(&mut self.entry_export_credits, entry_export_credits);
        push_missing(&mut self.used_class_members, used_class_members);
        push_unknown(&mut self.referenced_dependencies, referenced_dependencies);
        push_missing(
            &mut self.package_referenced_dependencies,
            package_referenced_dependencies,
        );
        push_missing(&mut self.required_dependencies, required_dependencies);
        push_unknown(&mut self.always_used_files, always_used_files);
        self.add_original_aliases(path_aliases, checked_alias_prefixes);
        self.scoped_path_aliases
            .retain(|alias| !scoped_path_aliases.contains(alias));
        self.scoped_path_aliases.extend(scoped_path_aliases);
        push_missing(&mut self.wildcard_aliases, wildcard_aliases);
        push_unknown(&mut self.setup_files, setup_files);
        self.mocha_files = match (self.mocha_files.take(), mocha_files) {
            (Some(files), Some(original)) => Some(Box::new(MochaFiles::join(&files, &original))),
            (files, original) => files.or(original),
        };
        self.marked_files.extend(marked_files);
        push_unknown(&mut self.test_alias_files, test_alias_files);
        push_missing(&mut self.fixture_patterns, fixture_patterns);
        push_missing(&mut self.scss_include_paths, scss_include_paths);
        push_missing(&mut self.style_load_paths, style_load_paths);
        push_missing(&mut self.static_dir_mappings, static_dir_mappings);
        push_missing(
            &mut self.framework_static_dir_mappings,
            framework_static_dir_mappings,
        );
        push_missing(&mut self.provided_dependencies, provided_dependencies);
        push_missing(&mut self.federation_sources, federation_sources);
        push_missing(&mut self.jsx_import_sources, jsx_import_sources);
        push_missing(&mut self.jsx_package_credits, jsx_package_credits);
        push_missing(&mut self.tsconfig_jsx_dirs, tsconfig_jsx_dirs);
        push_missing(&mut self.tsconfig_references, tsconfig_references);
        push_missing(&mut self.web_server_app_dirs, web_server_app_dirs);
        push_missing(
            &mut self.production_output_bundling,
            production_output_bundling,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::super::{
        Plugin, docusaurus::DocusaurusPlugin, jest::JestPlugin, nextjs::NextJsPlugin,
        playwright::PlaywrightPlugin, rstest::RstestPlugin, webpack::WebpackPlugin,
    };

    /// Each function hides `used` from the reader of the rewritten config, and
    /// adds the value `added` that only the rewritten config shows.
    #[test]
    fn a_config_function_adds_values_and_takes_none_away() {
        let cases: [(&dyn Plugin, &str, &str, &str); 6] = [
            (
                &WebpackPlugin,
                "webpack.config.ts",
                "{ module: { rules: [{ test: /x/, loader: 'used' }] } }",
                "{ entry: './added', module: { rules: isCi ? [] : o.module.rules } }",
            ),
            (
                &WebpackPlugin,
                "webpack.config.ts",
                "{ entry: { main: './used' as const } }",
                "{ entry: { app: isCi ? './x' : o.entry.main, other: './added' } }",
            ),
            (
                &WebpackPlugin,
                "webpack.config.ts",
                "{ entry: './used' }",
                "{ entry() { return [o.entry, ...scan()]; }, module: { rules: [{ loader: 'added' }] } }",
            ),
            (
                &JestPlugin,
                "jest.config.ts",
                "{ setupFiles: ['./used'] }",
                "{ globalSetup: './added', projects: [{ setupFiles: [...new Set(o.setupFiles)] }] }",
            ),
            (
                &JestPlugin,
                "jest.config.ts",
                "{ testEnvironment: 'used' }",
                "{ globalSetup: './added', projects: [{ testEnvironment: isCi ? 'x' : o.testEnvironment }] }",
            ),
            (
                &PlaywrightPlugin,
                "playwright.config.ts",
                "{ testMatch: '**/*.used.ts' }",
                "{ ...(isCi && { retries: 2 }), ...o, globalSetup: './added' }",
            ),
        ];
        for (plugin, file, argument, value) in cases {
            let source = format!(
                "function make(o) {{ return {value}; }}
                 export default make({argument});"
            );
            let result = plugin.resolve_fixture(
                &Path::new("/project").join(file),
                &source,
                Path::new("/project"),
            );
            let found = format!("{result:?}");
            assert!(found.contains("used"), "{source}: {found}");
            assert!(found.contains("added"), "{source}: {found}");
        }
    }

    /// The original form shows only the target of `node`.
    #[test]
    fn an_alias_of_the_original_form_stays_when_a_config_still_has_it() {
        let root = Path::new("/project");
        let path = root.join("webpack.config.js");
        let source = "const web = { resolve: { alias: { '@': './web' } } };
            const node = { resolve: { alias: { '@': './node' } } };
            const make = (last) => [web, last];
            module.exports = make(node);";
        let original = "module.exports = { resolve: { alias: { '@': './node' } } };";
        let expected = WebpackPlugin.resolve_fixture(&path, original, root);
        let result = WebpackPlugin.resolve_fixture(&path, source, root);
        assert_eq!(result.path_aliases, expected.path_aliases);

        // Each config replaces the target of `node`.
        let source = "const web = { resolve: { alias: { '@': './web' } } };
            const node = { resolve: { alias: { '@': './node' } } };
            const make = (last) => [web, { ...last, resolve: { alias: { '@': './other' } } }];
            module.exports = make(node);";
        let original = "module.exports = [{ resolve: { alias: { '@': './web' } } },
            { resolve: { alias: { '@': './other' } } }];";
        let expected = WebpackPlugin.resolve_fixture(&path, original, root);
        let result = WebpackPlugin.resolve_fixture(&path, source, root);
        assert_eq!(result.path_aliases, expected.path_aliases);

        let source = "const node = { resolve: { alias: { '@': './node' } } };
            module.exports = Object.assign(node, { resolve: { alias: { '@': './release' } } });";
        let original = "module.exports = { resolve: { alias: { '@': './release' } } };";
        let expected = WebpackPlugin.resolve_fixture(&path, original, root);
        let result = WebpackPlugin.resolve_fixture(&path, source, root);
        assert_eq!(result.path_aliases, expected.path_aliases);
    }

    /// The original form does not show the `presets` that a name gives.
    #[test]
    fn an_export_specifier_keeps_the_defaults_of_the_original_form() {
        let source = "const presets = [['classic', { docs: { path: 'guides' } }]];
            const config = { title: 'x', presets };
            export { config as default };";
        let root = Path::new("/project");
        let path = root.join("docusaurus.config.ts");
        let result = DocusaurusPlugin.resolve_fixture(&path, source, root);
        assert!(!result.replace_entry_patterns);
    }

    /// The rewritten form spreads a call, so it does not show the extensions.
    #[test]
    fn the_original_form_decides_whether_the_defaults_stay() {
        let source = "const make = (o) => ({ ...wrap(o), reactStrictMode: true });
            module.exports = make({ pageExtensions: ['page.js'] });";
        let root = Path::new("/project");
        let result = NextJsPlugin.resolve_fixture(&root.join("next.config.js"), source, root);
        assert!(result.replace_entry_patterns);
        assert!(result.replace_used_export_rules);

        // Neither form shows the directory that `path.join` gives.
        let source =
            "const make = (o) => ({ projects: [...o.projects, { include: ['smoke.js'] }] });
            module.exports = make({ projects: [path.join(__dirname, 'ui')] });";
        let result = RstestPlugin.resolve_fixture(&root.join("rstest.config.js"), source, root);
        assert!(!result.entry_patterns.is_empty());
        assert!(!result.replace_entry_patterns);
    }
}
