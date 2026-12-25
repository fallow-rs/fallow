//! Plugin path aliases from a workspace package apply only to the files of
//! that package. Two SvelteKit apps both map `$lib` to their own `src/lib`,
//! and two Nuxt apps both map `~/` to their own source directory.

use super::common::create_config;
use std::path::Path;

const APPS: [&str; 2] = ["alpha", "beta"];

fn write(root: &Path, path: &str, source: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    std::fs::write(path, source).expect("fixture file");
}

fn workspace_root() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("project");
    write(
        dir.path(),
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","workspaces":["apps/*"]}"#,
    );
    dir
}

/// Write one SvelteKit app. `files_lib` sets `kit.files.lib` when present.
fn sveltekit_app(root: &Path, app: &str, with_tsconfig: bool, files_lib: Option<&str>) {
    let lib = files_lib.unwrap_or("src/lib");
    write(
        root,
        &format!("apps/{app}/package.json"),
        &format!(
            r#"{{"name":"{app}","private":true,"type":"module","devDependencies":{{"@sveltejs/kit":"^2.16.0","svelte":"^5.0.0","vite":"^6.2.6"}}}}"#
        ),
    );
    let kit = files_lib.map_or_else(String::new, |dir| format!("files: {{ lib: '{dir}' }}"));
    write(
        root,
        &format!("apps/{app}/svelte.config.js"),
        &format!("export default {{ kit: {{ {kit} }} }};\n"),
    );
    if with_tsconfig {
        write(
            root,
            &format!("apps/{app}/tsconfig.json"),
            &format!(
                r#"{{"compilerOptions":{{"paths":{{"$lib":["./{lib}"],"$lib/*":["./{lib}/*"]}}}}}}"#
            ),
        );
    }
    write(
        root,
        &format!("apps/{app}/{lib}/shared.svelte.ts"),
        &format!("export const {app} = $state({{ app: '{app}' }});\n"),
    );
    write(
        root,
        &format!("apps/{app}/{lib}/util.ts"),
        &format!("export const util = '{app}';\n"),
    );
    write(
        root,
        &format!("apps/{app}/src/routes/+page.svelte"),
        &format!(
            "<script lang=\"ts\">\n\timport {{ util }} from '$lib/util';\n\timport {{ {app} }} from '$lib/shared.svelte';\n</script>\n<p>{{util}} {{{app}.app}}</p>\n"
        ),
    );
}

fn nuxt_app(root: &Path, app: &str) {
    write(
        root,
        &format!("apps/{app}/package.json"),
        &format!(
            r#"{{"name":"{app}","private":true,"type":"module","dependencies":{{"nuxt":"^3.0.0"}}}}"#
        ),
    );
    write(
        root,
        &format!("apps/{app}/nuxt.config.ts"),
        "export default defineNuxtConfig({});\n",
    );
    write(
        root,
        &format!("apps/{app}/app/utils/format.ts"),
        &format!("export const format = '{app}';\n"),
    );
    write(
        root,
        &format!("apps/{app}/app/app.vue"),
        "<script setup lang=\"ts\">\nimport { format } from '~/utils/format';\n</script>\n<template><p>{{ format }}</p></template>\n",
    );
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .expect("project-relative path")
        .to_string_lossy()
        .replace('\\', "/")
}

/// The project-relative targets of each import edge of `from`.
fn imports_of(root: &Path, from: &str) -> Vec<String> {
    let config = create_config(root.to_path_buf());
    let graph = crate::common::trace(&config)
        .expect("analysis with graph")
        .graph
        .expect("retained graph");
    let graph = graph.graph_for_test();
    let source = graph
        .modules()
        .iter()
        .find(|module| relative(root, &module.path) == from)
        .unwrap_or_else(|| panic!("importer discovered: {from}"));
    let mut targets: Vec<String> = graph
        .edges_for(source.file_id)
        .into_iter()
        .map(|target| relative(root, &graph.modules()[target.0 as usize].path))
        .collect();
    targets.sort();
    targets
}

fn unused_files(root: &Path) -> Vec<String> {
    let config = create_config(root.to_path_buf());
    let mut files: Vec<String> = crate::run(&config)
        .expect("analysis")
        .unused_files
        .iter()
        .map(|file| relative(root, &file.file.path))
        .collect();
    files.sort();
    files
}

/// The `(file, specifier)` pairs of each unresolved-import finding.
fn unresolved_imports(root: &Path) -> Vec<(String, String)> {
    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis");
    assert!(
        results.unlisted_dependencies.is_empty(),
        "an alias import is not a package import"
    );
    let mut imports: Vec<(String, String)> = results
        .unresolved_imports
        .iter()
        .map(|finding| {
            (
                relative(root, &finding.import.path),
                finding.import.specifier.clone(),
            )
        })
        .collect();
    imports.sort();
    imports
}

fn assert_each_app_imports_its_own_lib(root: &Path, lib: &str) {
    for app in APPS {
        assert_eq!(
            imports_of(root, &format!("apps/{app}/src/routes/+page.svelte")),
            vec![
                format!("apps/{app}/{lib}/shared.svelte.ts"),
                format!("apps/{app}/{lib}/util.ts"),
            ],
            "the {app} page must import only from its own $lib"
        );
    }
    assert_eq!(unused_files(root), Vec::<String>::new());
}

#[test]
fn sveltekit_lib_alias_stays_in_its_workspace_with_tsconfig_paths() {
    let dir = workspace_root();
    for app in APPS {
        sveltekit_app(dir.path(), app, true, None);
    }
    assert_each_app_imports_its_own_lib(dir.path(), "src/lib");
}

#[test]
fn sveltekit_lib_alias_stays_in_its_workspace_without_tsconfig_paths() {
    let dir = workspace_root();
    for app in APPS {
        sveltekit_app(dir.path(), app, false, None);
    }
    assert_each_app_imports_its_own_lib(dir.path(), "src/lib");
}

#[test]
fn sveltekit_lib_alias_follows_kit_files_lib() {
    let dir = workspace_root();
    for app in APPS {
        sveltekit_app(dir.path(), app, false, Some("src/library"));
    }
    assert_each_app_imports_its_own_lib(dir.path(), "src/library");
}

#[test]
fn sveltekit_lib_alias_does_not_fall_back_to_another_workspace() {
    let dir = workspace_root();
    for app in APPS {
        sveltekit_app(dir.path(), app, false, None);
    }
    std::fs::remove_file(dir.path().join("apps/alpha/src/lib/shared.svelte.ts"))
        .expect("remove alpha rune module");

    let imports = imports_of(dir.path(), "apps/alpha/src/routes/+page.svelte");
    assert_eq!(imports, vec!["apps/alpha/src/lib/util.ts".to_string()]);
    assert_eq!(unused_files(dir.path()), Vec::<String>::new());
    assert_eq!(
        unresolved_imports(dir.path()),
        vec![(
            "apps/alpha/src/routes/+page.svelte".to_string(),
            "$lib/shared.svelte".to_string(),
        )],
        "a missing $lib target must be an unresolved import"
    );
}

#[test]
fn root_alias_still_applies_inside_a_workspace() {
    let dir = workspace_root();
    write(
        dir.path(),
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","workspaces":["apps/*"],"devDependencies":{"vite":"^6.2.6"}}"#,
    );
    write(
        dir.path(),
        "vite.config.ts",
        "import { fileURLToPath } from 'node:url';\nexport default { resolve: { alias: { '@shared': fileURLToPath(new URL('./shared', import.meta.url)) } } };\n",
    );
    write(dir.path(), "shared/tokens.ts", "export const tokens = 1;\n");
    for app in APPS {
        sveltekit_app(dir.path(), app, false, None);
        write(
            dir.path(),
            &format!("apps/{app}/src/lib/util.ts"),
            "import { tokens } from '@shared/tokens';\nexport const util = tokens;\n",
        );
    }
    for app in APPS {
        assert_eq!(
            imports_of(dir.path(), &format!("apps/{app}/src/lib/util.ts")),
            vec!["shared/tokens.ts".to_string()],
            "a root alias must still apply to the files of {app}"
        );
    }
}

#[test]
fn nuxt_source_alias_stays_in_its_workspace() {
    let dir = workspace_root();
    for app in APPS {
        nuxt_app(dir.path(), app);
    }
    for app in APPS {
        assert_eq!(
            imports_of(dir.path(), &format!("apps/{app}/app/app.vue")),
            vec![format!("apps/{app}/app/utils/format.ts")],
            "the {app} app must import only from its own source directory"
        );
    }
}

#[test]
fn nuxt_source_alias_does_not_fall_back_to_another_workspace() {
    let dir = workspace_root();
    for app in APPS {
        nuxt_app(dir.path(), app);
    }
    std::fs::remove_file(dir.path().join("apps/alpha/app/utils/format.ts"))
        .expect("remove alpha format module");

    assert_eq!(
        imports_of(dir.path(), "apps/alpha/app/app.vue"),
        Vec::<String>::new()
    );
    assert_eq!(
        unresolved_imports(dir.path()),
        vec![(
            "apps/alpha/app/app.vue".to_string(),
            "~/utils/format".to_string(),
        )]
    );
}

const NUXT_ROOT_PACKAGE: &str = r#"{"name":"repro","private":true,"type":"module","workspaces":["docs"],"dependencies":{"nuxt":"^4.0.0"}}"#;
const NUXT_DOCS_PACKAGE: &str =
    r#"{"name":"docs","private":true,"type":"module","dependencies":{"nuxt":"^4.0.0"}}"#;

/// Issue #7215: the root plugin run also reads `docs/nuxt.config.ts`.
#[test]
fn nested_nuxt_config_paths_start_at_the_nested_app() {
    let dir = tempfile::tempdir().expect("project");
    write(dir.path(), "package.json", NUXT_ROOT_PACKAGE);
    write(
        dir.path(),
        "nuxt.config.ts",
        "export default defineNuxtConfig({});\n",
    );
    write(dir.path(), "app/app.vue", "<template><p /></template>\n");
    write(dir.path(), "docs/package.json", NUXT_DOCS_PACKAGE);
    write(
        dir.path(),
        "docs/nuxt.config.ts",
        "export default defineNuxtConfig({ srcDir: 'app', css: ['~/assets/css/main.css'] });\n",
    );
    write(
        dir.path(),
        "docs/app/app.vue",
        "<template><p /></template>\n",
    );
    for css in [
        "app/assets/css/main.css",
        "docs/app/assets/css/main.css",
        "docs/app/assets/css/other.css",
    ] {
        write(dir.path(), css, "p { color: red; }\n");
    }

    assert_eq!(
        unused_files(dir.path()),
        vec![
            "app/assets/css/main.css".to_string(),
            "docs/app/assets/css/other.css".to_string(),
        ]
    );
}

const LABEL_PAGE: &str = "<script setup lang=\"ts\">\nimport { label } from '~/utils/label';\n</script>\n<template><p>{{ label }}</p></template>\n";

/// The `srcDir` of a nested app or a local layer moves only its own `~/`.
#[test]
fn nested_nuxt_source_dir_keeps_the_root_source_alias() {
    let dir = tempfile::tempdir().expect("project");
    write(dir.path(), "package.json", NUXT_ROOT_PACKAGE);
    write(dir.path(), "docs/package.json", NUXT_DOCS_PACKAGE);
    write(
        dir.path(),
        "nuxt.config.ts",
        "export default defineNuxtConfig({});\n",
    );
    for nested in ["docs", "layers/base"] {
        write(
            dir.path(),
            &format!("{nested}/nuxt.config.ts"),
            "export default defineNuxtConfig({ srcDir: 'src' });\n",
        );
    }
    for source_dir in ["app", "docs/src", "layers/base/src"] {
        write(
            dir.path(),
            &format!("{source_dir}/pages/index.vue"),
            LABEL_PAGE,
        );
        write(
            dir.path(),
            &format!("{source_dir}/utils/label.ts"),
            "export const label = 'label';\n",
        );
    }

    for source_dir in ["app", "docs/src", "layers/base/src"] {
        assert_eq!(
            imports_of(dir.path(), &format!("{source_dir}/pages/index.vue")),
            vec![format!("{source_dir}/utils/label.ts")],
            "`~/` of {source_dir} must point to {source_dir}"
        );
    }
}

/// With the framework also at the root, one plugin run reads both app configs.
#[test]
fn sveltekit_lib_alias_stays_in_its_package_when_the_root_uses_sveltekit() {
    let dir = tempfile::tempdir().expect("project");
    write(
        dir.path(),
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","workspaces":["apps/*"],"devDependencies":{"@sveltejs/kit":"^2.16.0"}}"#,
    );
    for app in APPS {
        sveltekit_app(dir.path(), app, false, None);
    }
    for app in APPS {
        assert_eq!(
            imports_of(dir.path(), &format!("apps/{app}/src/routes/+page.svelte")),
            vec![
                format!("apps/{app}/src/lib/shared.svelte.ts"),
                format!("apps/{app}/src/lib/util.ts"),
            ],
            "the {app} page must import only from its own library"
        );
    }
}

/// Nuxt merges the config of a layer into the app, so `~/` in the config names
/// a file of the app. In a source file of the layer, `~/` names a file of the
/// layer, unless the app turns `experimental.localLayerAliases` off.
#[test]
fn nuxt_layer_config_aliases_point_to_the_app() {
    for (app_config, layer_aliases) in [
        ("{}", true),
        ("{ experimental: { localLayerAliases: false } }", false),
    ] {
        let dir = tempfile::tempdir().expect("project");
        write(dir.path(), "package.json", NUXT_ROOT_PACKAGE);
        write(
            dir.path(),
            "nuxt.config.ts",
            &format!("export default defineNuxtConfig({app_config});\n"),
        );
        write(
            dir.path(),
            "layers/base/nuxt.config.ts",
            "export default defineNuxtConfig({ css: ['~/assets/main.css'] });\n",
        );
        write(
            dir.path(),
            "layers/plain/nuxt.config.ts",
            "export default defineNuxtConfig({});\n",
        );
        for layer in ["base", "plain"] {
            write(
                dir.path(),
                &format!("layers/{layer}/app/pages/{layer}.vue"),
                LABEL_PAGE,
            );
        }
        for source_dir in ["app", "layers/base/app", "layers/plain/app"] {
            write(
                dir.path(),
                &format!("{source_dir}/assets/main.css"),
                "p { color: red; }\n",
            );
            write(
                dir.path(),
                &format!("{source_dir}/utils/label.ts"),
                "export const label = 'label';\n",
            );
        }

        for layer in ["base", "plain"] {
            let imported = if layer_aliases {
                format!("layers/{layer}/app/utils/label.ts")
            } else {
                "app/utils/label.ts".to_string()
            };
            assert_eq!(
                imports_of(dir.path(), &format!("layers/{layer}/app/pages/{layer}.vue")),
                vec![imported],
                "app config {app_config}"
            );
        }
        assert_eq!(
            unused_files(dir.path()),
            vec![
                "layers/base/app/assets/main.css".to_string(),
                "layers/plain/app/assets/main.css".to_string(),
            ],
            "app config {app_config}"
        );
    }
}

/// The paths of a nested app can leave the directory of its config. A path
/// that leaves the project names no file of the project.
#[test]
fn nested_nuxt_source_dir_outside_the_config_directory() {
    let dir = tempfile::tempdir().expect("project");
    write(dir.path(), "package.json", NUXT_ROOT_PACKAGE);
    write(
        dir.path(),
        "nuxt.config.ts",
        "export default defineNuxtConfig({});\n",
    );
    write(dir.path(), "app/app.vue", "<template><p /></template>\n");
    write(
        dir.path(),
        "docs/nuxt.config.ts",
        "export default defineNuxtConfig({ srcDir: '../client', css: ['~~/../used.css', '~~/../../unused.css'] });\n",
    );
    write(dir.path(), "client/pages/index.vue", LABEL_PAGE);
    write(
        dir.path(),
        "client/utils/label.ts",
        "export const label = 'label';\n",
    );
    for css in ["used.css", "unused.css"] {
        write(dir.path(), css, "p { color: red; }\n");
    }

    assert_eq!(
        imports_of(dir.path(), "client/pages/index.vue"),
        vec!["client/utils/label.ts".to_string()]
    );
    assert_eq!(unused_files(dir.path()), vec!["unused.css".to_string()]);
}

/// A shared source file that a package bundles uses the configured alias of
/// that package, also when the root has the same framework.
#[test]
fn shared_source_file_uses_the_configured_alias_of_the_package() {
    let dir = tempfile::tempdir().expect("project");
    write(
        dir.path(),
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","workspaces":["apps/*"],"devDependencies":{"@sveltejs/kit":"^2.16.0"}}"#,
    );
    sveltekit_app(dir.path(), "alpha", false, Some("library"));
    write(
        dir.path(),
        "apps/alpha/src/routes/+page.svelte",
        "<script>import { shared } from '../../../../common/shared'; import { alpha } from '$lib/shared.svelte'; shared; alpha;</script>\n",
    );
    write(
        dir.path(),
        "common/shared.ts",
        "import { util } from '$lib/util';\nexport const shared = util;\n",
    );

    assert_eq!(
        imports_of(dir.path(), "common/shared.ts"),
        vec!["apps/alpha/library/util.ts".to_string()]
    );
    assert_eq!(unresolved_imports(dir.path()), vec![]);
}

/// A shared alias keeps its check: a missing `#layers/<name>/` target reports
/// in a file outside the package that names the layer.
#[test]
fn shared_source_file_reports_a_missing_layer_target() {
    let dir = tempfile::tempdir().expect("project");
    write(dir.path(), "package.json", NUXT_ROOT_PACKAGE);
    write(dir.path(), "docs/package.json", NUXT_DOCS_PACKAGE);
    write(
        dir.path(),
        "docs/nuxt.config.ts",
        "export default defineNuxtConfig({ extends: ['./base'] });\n",
    );
    write(
        dir.path(),
        "docs/base/nuxt.config.ts",
        "export default defineNuxtConfig({ $meta: { name: 'demo' } });\n",
    );
    write(
        dir.path(),
        "docs/app/app.vue",
        "<script setup>\nimport { shared } from '../../common/shared';\n</script>\n<template><p>{{ shared }}</p></template>\n",
    );
    write(
        dir.path(),
        "common/shared.ts",
        "import { gone } from '#layers/demo/gone';\nexport const shared = gone;\n",
    );

    assert_eq!(
        unresolved_imports(dir.path()),
        vec![(
            "common/shared.ts".to_string(),
            "#layers/demo/gone".to_string()
        )]
    );
}

/// The `/` alias of a Mintlify site names the root directory of that site. In a
/// component outside the site, `/` keeps its meaning in the app.
#[test]
fn site_root_alias_does_not_apply_outside_the_site() {
    let dir = tempfile::tempdir().expect("project");
    write(
        dir.path(),
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","main":"src/main.ts","devDependencies":{"vite":"^6.0.0"}}"#,
    );
    write(
        dir.path(),
        "docs/docs.json",
        r#"{"$schema":"https://mintlify.com/docs.json"}"#,
    );
    write(
        dir.path(),
        "src/main.ts",
        "import App from './App.vue';\nApp;\n",
    );
    write(
        dir.path(),
        "src/App.vue",
        "<script setup>\nimport { label } from '/src/label.ts';\n</script>\n<template>{{ label }}</template>\n",
    );
    for file in ["src/label.ts", "docs/src/label.ts"] {
        write(dir.path(), file, "export const label = 'label';\n");
    }

    assert_eq!(
        imports_of(dir.path(), "src/App.vue"),
        vec!["src/label.ts".to_string()]
    );
}

/// Vite serves the source directory of the app at `/`, also for the components
/// of a layer.
#[test]
fn root_relative_import_of_a_layer_component_starts_at_the_app() {
    let dir = tempfile::tempdir().expect("project");
    write(dir.path(), "package.json", NUXT_ROOT_PACKAGE);
    for config in ["nuxt.config.ts", "layers/ui/nuxt.config.ts"] {
        write(dir.path(), config, "export default defineNuxtConfig({});\n");
    }
    write(
        dir.path(),
        "app/assets/label.ts",
        "export const label = 'label';\n",
    );
    write(
        dir.path(),
        "layers/ui/components/Label.vue",
        "<script setup>\nimport { label } from '/assets/label.ts';\n</script>\n<template>{{ label }}</template>\n",
    );

    assert_eq!(
        imports_of(dir.path(), "layers/ui/components/Label.vue"),
        vec!["app/assets/label.ts".to_string()]
    );
}
