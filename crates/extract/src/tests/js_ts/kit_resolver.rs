//! A static path in a `createResolver(import.meta.url)` call of the Nuxt kit
//! names a project file (issue #7213).

use crate::tests::parse_ts as parse_source;

const KIT_IMPORT: &str = "import { createResolver } from 'nuxt/kit';\n";

/// The sources of the references that credit a whole module.
fn module_references(body: &str) -> Vec<String> {
    references_of(&format!("{KIT_IMPORT}{body}"))
}

fn references_of(source: &str) -> Vec<String> {
    parse_source(source)
        .dynamic_imports
        .iter()
        .filter(|import| import.is_speculative && import.local_name.is_some())
        .map(|import| import.source.clone())
        .collect()
}

#[test]
fn each_form_of_the_resolver_names_the_file() {
    for body in [
        "const { resolve } = createResolver(import.meta.url);\nresolve('./mocks/class');",
        "const { resolve: r } = createResolver(import.meta.dirname);\nr('mocks', 'class');",
        "const resolver = createResolver(import.meta.url);\nresolver.resolve('./mocks/class');",
        "createResolver(import.meta.url).resolve(`./mocks/class`);",
        "const { resolvePath } = createResolver(import.meta.url);\nawait resolvePath('./mocks/class');",
        "const { resolve } = createResolver(import.meta.url);\nconst dir = resolve('./mocks');\nresolve(dir, 'class');",
    ] {
        assert!(
            module_references(body).contains(&"./mocks/class".to_string()),
            "{body}"
        );
    }
}

#[test]
fn a_directory_argument_is_no_module() {
    let body = "const { resolve } = createResolver(import.meta.url);\n\
        resolve(resolve('./mocks'), 'class');\njoin(resolve('./mocks'), name);";
    assert_eq!(module_references(body), ["./mocks/class"]);
}

#[test]
fn resolve_path_accepts_a_directory_alias() {
    let body = "const { resolve, resolvePath } = createResolver(import.meta.url);\n\
        await resolvePath('~/class', { extensions });\nresolve('~/other', 'class');";
    assert_eq!(
        module_references(body),
        ["~/class", "./~/other/class"],
        "only `resolvePath` reads the alias"
    );
}

#[test]
fn a_call_in_a_nested_function_names_the_file() {
    let body = "const { resolve } = createResolver(import.meta.url);\n\
        export default defineNuxtConfig({ hooks: { 'vite:extendConfig'(config) {\n\
          config.resolve.alias.dep = resolve('./mocks/class');\n\
          const inner = createResolver(import.meta.url);\n\
          config.plugins.push({ resolveId: () => inner.resolve('../mocks/tiptap.ts') });\n\
        } } });";
    assert_eq!(
        module_references(body),
        ["./mocks/class", "../mocks/tiptap.ts"]
    );
}

#[test]
fn other_functions_and_dynamic_paths_name_no_file() {
    for body in [
        "const { resolve } = createResolver(import.meta.url);\nresolve(`./mocks/${name}`);",
        "const { resolve } = createResolver(import.meta.url);\nnew Promise((resolve) => resolve('./mocks/class'));",
        "const { resolve } = createResolver(nuxt.options.rootDir);\nresolve('./mocks/class');",
        "const { resolvePath } = createResolver(import.meta.url);\nresolvePath('some-package/class');",
        "const { resolve, resolvePath } = createResolver(import.meta.url);\nresolvePath('./class', { cwd: other });",
        "const { resolve } = createResolver(import.meta.url);\nreadFileSync(resolve('./class.ts'), 'utf8');",
        "const { resolve } = createResolver(import.meta.url);\nresolve('/mocks/class');",
    ] {
        assert!(module_references(body).is_empty(), "{body}");
    }
    let local_helper = "import { createResolver } from './resolver';\n\
        const { resolve } = createResolver(import.meta.url);\nresolve('./mocks/class');";
    assert!(references_of(local_helper).is_empty());
}

/// Issue #7378: a Nuxt module can build its runtime directory from a file URL.
#[test]
fn a_file_url_directory_is_a_base_of_the_resolver() {
    for directory in [
        "fileURLToPath(new URL('./runtime', import.meta.url))",
        "fileURLToPath(new URL('./runtime/', import.meta.url))",
        "new URL('./runtime/', import.meta.url).pathname",
    ] {
        for body in [
            format!("const dir = {directory};\nresolve(dir, 'plugin');"),
            format!("resolve({directory}, 'plugin');"),
        ] {
            let source = format!(
                "{KIT_IMPORT}import {{ fileURLToPath }} from 'node:url';\n\
                 const {{ resolve }} = createResolver(import.meta.url);\n{body}"
            );
            assert!(
                references_of(&source).contains(&"./runtime/plugin".to_string()),
                "{body}"
            );
        }
    }
}

#[test]
fn a_file_url_of_another_base_names_no_file() {
    for body in [
        "resolve(fileURLToPath(new URL('./runtime', base)), 'plugin');",
        "resolve(fileURLToPath(new URL('file:///runtime/', import.meta.url)), 'plugin');",
        "resolve(toPath(new URL('./runtime', import.meta.url)), 'plugin');",
    ] {
        let source = format!(
            "{KIT_IMPORT}import {{ fileURLToPath }} from 'node:url';\n\
             const {{ resolve }} = createResolver(import.meta.url);\n{body}"
        );
        assert!(
            !references_of(&source).contains(&"./runtime/plugin".to_string()),
            "{body}"
        );
    }
}
