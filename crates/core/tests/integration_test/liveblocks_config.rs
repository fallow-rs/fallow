use super::common::create_config;

/// A shared package declares the Liveblocks packages and an app holds the
/// config file. The file counts as used, and its unused export stays reported.
/// A JavaScript file declares no global types, so it stays reported too.
#[test]
fn liveblocks_config_of_a_sibling_workspace_keeps_its_unused_exports_reported() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    for (path, contents) in [
        (
            "package.json",
            r#"{ "name": "live", "private": true, "workspaces": ["apps/*", "packages/*"] }"#,
        ),
        (
            "apps/app/package.json",
            r#"{ "name": "app", "private": true, "main": "index.ts",
                "dependencies": { "collab": "workspace:*" } }"#,
        ),
        (
            "apps/app/index.ts",
            "import { room } from 'collab';\n\
             import { useUsedHook } from './liveblocks.config';\n\
             console.log(room, useUsedHook);\n",
        ),
        (
            "apps/app/liveblocks.config.ts",
            "declare global { interface Liveblocks { Presence: {} } }\n\
             export const useUsedHook = 1;\n\
             export const useUnusedHook = 1;\n",
        ),
        (
            "apps/other/package.json",
            r#"{ "name": "other", "private": true, "main": "index.ts" }"#,
        ),
        ("apps/other/index.ts", "console.log(1);\n"),
        (
            "apps/other/liveblocks.config.ts",
            "declare global { interface Liveblocks { Presence: {} } }\nexport {};\n",
        ),
        ("apps/other/old/liveblocks.config.js", "export {};\n"),
        (
            "packages/collab/package.json",
            r#"{ "name": "collab", "main": "index.ts",
                "dependencies": { "@liveblocks/client": "1.0.0" } }"#,
        ),
        (
            "packages/collab/index.ts",
            "import { createClient } from '@liveblocks/client';\n\
             export const room = createClient;\n",
        ),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }

    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");

    let exports: Vec<&str> = results
        .unused_exports
        .iter()
        .map(|finding| finding.export.export_name.as_str())
        .collect();
    assert_eq!(exports, ["useUnusedHook"]);
    let files: Vec<_> = results
        .unused_files
        .iter()
        .map(|finding| finding.file.path.file_name().expect("file name"))
        .collect();
    assert_eq!(files, ["liveblocks.config.js"]);
}
