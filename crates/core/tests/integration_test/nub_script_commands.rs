//! A package script can run a binary through `nub exec [--node] <binary>`
//! and a script through `nub run <script>` (issue #5628). Fallow reads the
//! binary and the script the same way as for `pnpm exec` and `pnpm run`.

use super::common::{create_config, fixture_path};

#[test]
fn nub_exec_and_nub_run_reach_the_wrapped_command() {
    let root = fixture_path("nub-script-commands");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let mut unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&config.root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    unused_files.sort();
    assert_eq!(
        unused_files,
        vec!["src/orphan.ts"],
        "`nub exec --node tsc -p types/` must make the files of types/tsconfig.json entry points"
    );

    let unused_dev_dependencies: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|dependency| dependency.dep.package_name.as_str())
        .collect();
    assert!(
        unused_dev_dependencies.is_empty(),
        "`nub run lint --format gha` must follow the `lint` script and credit \
         eslint-formatter-gha; `nub exec tsc` must credit typescript: {unused_dev_dependencies:?}"
    );
}
