use std::fs;
use std::path::Path;

use fallow_config::{ResolvedConfig, WorkspaceDiagnosticKind};
use fallow_engine::session::AnalysisSession;

use super::PluginRegistry;
use crate::plugins::{MarkdownDialect, MarkdownSource, Plugin, PluginContext};

struct Pages(MarkdownDialect);

impl Plugin for Pages {
    fn name(&self) -> &'static str {
        "pages"
    }

    fn enablers(&self) -> &'static [&'static str] {
        &["pages"]
    }

    fn markdown_sources(&self, _ctx: &PluginContext<'_>) -> Vec<MarkdownSource> {
        vec![MarkdownSource {
            glob: "docs/**/*.md".into(),
            dialect: self.0,
        }]
    }
}

fn configure(root: &Path, dialect: MarkdownDialect) -> ResolvedConfig {
    let mut registry = PluginRegistry::new(Vec::new());
    registry.plugins.push(Box::new(Pages(dialect)));
    let mut config = crate::test_config::default_config(root);
    config.force_include_entry_exports();
    registry.configure_markdown_sources(&mut config, &[]);
    config
}

#[test]
fn markdown_requires_an_active_declaration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("docs")).unwrap();
    fs::write(root.join("index.ts"), "export {};").unwrap();
    fs::write(root.join("docs/foo.ts"), "export const foo = 1;").unwrap();
    fs::write(root.join("docs/start.md"), "import './foo'\n").unwrap();
    let assert_no_markdown = |session: &AnalysisSession| {
        assert!(
            !session
                .files()
                .iter()
                .any(|file| file.path.ends_with("start.md"))
        );
        let results = session.analyze_dead_code().unwrap().results;
        assert!(
            results
                .unused_files
                .iter()
                .any(|f| f.file.path.ends_with("foo.ts"))
        );
    };
    assert_no_markdown(&AnalysisSession::load(root, None).unwrap());
    assert_no_markdown(
        &AnalysisSession::from_resolved_config(configure(root, MarkdownDialect::Mdx)).unwrap(),
    );
}

const PAGE: &str = r#"# Guide
```vue
<script setup>import './example';</script>
import './example'
export const exampleOnly = (value) => value * 7 + 10;
```

<script setup lang="ts">import * as Icons from './vue';
export const scriptOnly = (value: number) => value * 2 + 1;</script>
<Icons.Button />
import { Chart } from './mdx'
export const statementOnly = (value) => value * 3 + 2;
"#;

#[test]
fn markdown_dialect_selects_the_same_imports_and_clones_after_a_cache_change() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("docs")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"dependencies":{"pages":"*"}}"#,
    )
    .unwrap();
    fs::write(root.join("index.ts"), "export const control = 1;").unwrap();
    fs::write(root.join("README.md"), "import './docs/example';").unwrap();
    fs::write(
        root.join("docs/vue.ts"),
        "export const Button = 1; export const extra = 2;",
    )
    .unwrap();
    fs::write(
        root.join("docs/mdx.ts"),
        "export const Chart = 1; export const extra = 3;",
    )
    .unwrap();
    fs::write(root.join("docs/example.ts"), "export const example = 4;").unwrap();
    for name in ["start.md", "end.md"] {
        fs::write(root.join("docs").join(name), PAGE).unwrap();
    }
    for (dialect, used, unused, clone_line) in [
        (MarkdownDialect::VueScriptBlocks, "vue.ts", "mdx.ts", 9),
        (MarkdownDialect::Mdx, "mdx.ts", "vue.ts", 12),
    ] {
        let config = configure(root, dialect);
        let mut dupes = config.duplication.clone();
        dupes.ignore_imports = false;
        dupes.min_tokens = 10;
        dupes.min_lines = 1;
        dupes.min_corpus_size_for_token_cache = 0;
        let session = AnalysisSession::from_resolved_config(config).unwrap();
        assert!(
            !session
                .files()
                .iter()
                .any(|file| file.path.ends_with("README.md"))
        );
        assert_eq!(session.parsed_parts(false).cache_hits, 0);
        let results = session.analyze_dead_code().unwrap().results;
        let warm = AnalysisSession::from_resolved_config(configure(root, dialect)).unwrap();
        assert!(warm.parsed_parts(false).cache_hits > 0);
        let is_unused = |name: &str| {
            results
                .unused_files
                .iter()
                .any(|f| f.file.path.ends_with(name))
        };
        assert!(is_unused("example.ts") && is_unused(unused), "{dialect:?}");
        assert!(
            !is_unused(used) && !is_unused("start.md") && !is_unused("end.md"),
            "{dialect:?}"
        );
        let unused_exports = &results.unused_exports;
        assert!(
            unused_exports
                .iter()
                .any(|e| e.export.path.ends_with(used) && e.export.export_name == "extra")
        );
        assert!(
            !unused_exports
                .iter()
                .any(|e| e.export.path.ends_with(used) && e.export.export_name != "extra")
        );
        assert!(
            !unused_exports.iter().any(|e| e
                .export
                .path
                .extension()
                .is_some_and(|ext| ext == "md"))
        );

        let report = session
            .find_duplication_with_defaults(&dupes, Some(&session.config().cache_dir))
            .report;
        let pages: Vec<_> = report
            .clone_groups
            .iter()
            .flat_map(|group| &group.instances)
            .filter(|instance| instance.file.extension().is_some_and(|ext| ext == "md"))
            .collect();
        assert!(!pages.is_empty(), "{dialect:?}");
        assert!(
            pages
                .iter()
                .all(|page| page.start_line == clone_line - 1 && page.end_line == clone_line),
            "{pages:?}"
        );
        let status = fallow_engine::cache_status::inspect_parse_cache(session.config());
        assert_eq!(status.rejection, None);
    }
}

#[test]
fn markdown_size_limit_applies_even_without_a_project_limit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("docs")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"dependencies":{"pages":"*"}}"#,
    )
    .unwrap();
    let limit = 1024 * 1024;
    for (name, size) in [("full.md", limit), ("large.md", limit + 1)] {
        fs::File::create(root.join("docs").join(name))
            .unwrap()
            .set_len(size)
            .unwrap();
    }
    let mut config = configure(root, MarkdownDialect::Mdx);
    config.max_file_size_bytes = None;
    let session = AnalysisSession::from_resolved_config(config).unwrap();
    assert!(
        session
            .files()
            .iter()
            .any(|file| file.path.ends_with("full.md"))
    );
    assert!(
        !session
            .files()
            .iter()
            .any(|file| file.path.ends_with("large.md"))
    );
    assert!(session.workspace_diagnostics().iter().any(|d| {
        d.path.ends_with("large.md")
            && matches!(d.kind, WorkspaceDiagnosticKind::SkippedLargeFile { size_bytes } if size_bytes == limit + 1)
            && d.message.contains("1 MiB") && !d.message.contains("--max-file-size")
    }));
}

#[test]
fn markdown_declarations_follow_package_boundaries_and_ignores() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut workspaces = Vec::new();
    for name in ["site", "library"] {
        let package = root.join(name);
        fs::create_dir_all(package.join("docs")).unwrap();
        fs::write(package.join("docs/start.md"), "import './foo'").unwrap();
        fs::write(package.join("docs/hidden.md"), "import './bar'").unwrap();
        workspaces.push(fallow_config::WorkspaceInfo {
            root: package,
            name: name.to_owned(),
            is_internal_dependency: false,
        });
    }
    fs::write(
        root.join("site/package.json"),
        r#"{"dependencies":{"pages":"*"}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"ignorePatterns":["**/hidden.md"]}"#,
    )
    .unwrap();
    let mut registry = PluginRegistry::new(Vec::new());
    registry.plugins.push(Box::new(Pages(MarkdownDialect::Mdx)));
    let mut config = crate::test_config::default_config(root);
    registry.configure_markdown_sources(&mut config, &workspaces);
    let session = AnalysisSession::from_resolved_config(config).unwrap();
    let paths: Vec<_> = session.files().iter().map(|file| &file.path).collect();
    assert_eq!(paths, [&root.join("site/docs/start.md")]);
}
