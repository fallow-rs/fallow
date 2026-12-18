//! The root plugin run resolves config files in parallel and merges the
//! results in a fixed order: the order of the active plugins, then the
//! order of the discovered files, then the order of the filesystem configs.

use std::path::{Path, PathBuf};

use fallow_config::PackageJson;

use super::PluginRegistry;

fn write(root: &Path, rel: &str, source: &str) -> PathBuf {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, source).expect("write");
    path
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn root_run_merges_configs_in_plugin_and_file_order() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "devDependencies": { "vite": "1", "@babel/core": "1" } }"#,
    );
    // The first config is much larger than the others, so its parse ends
    // last. A merge in the order of completion puts its import last.
    let padding = "const unused = [1, 2, 3].map((n) => n * 2);\n".repeat(2_000);
    let mut discovered = Vec::new();
    for name in ["a", "b", "c", "d"] {
        let body = if name == "a" { padding.as_str() } else { "" };
        discovered.push(write(
            root,
            &format!("packages/{name}/vite.config.ts"),
            &format!(
                "import x from 'dep-vite-{name}';\n{body}export default {{ plugins: [x()] }};"
            ),
        ));
    }
    write(root, ".babelrc", r#"{ "presets": ["dep-babel-rc"] }"#);
    write(
        root,
        ".babelrc.json",
        r#"{ "presets": ["dep-babel-rc-json"] }"#,
    );

    let pkg = PackageJson::load(&root.join("package.json")).expect("package.json");
    let result = PluginRegistry::default().run(&pkg, root, &discovered);

    let order: Vec<&str> = result
        .referenced_dependencies
        .iter()
        .map(String::as_str)
        .filter(|dep| dep.starts_with("dep-") || dep.starts_with("babel-preset-dep-"))
        .collect();
    assert_eq!(
        order,
        [
            "dep-vite-a",
            "dep-vite-b",
            "dep-vite-c",
            "dep-vite-d",
            "babel-preset-dep-babel-rc",
            "babel-preset-dep-babel-rc-json",
        ],
        "configs merge in plugin order, then file order"
    );
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn root_run_preserves_caller_tracing_dispatcher_on_pool_workers() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingWarnSubscriber(Arc<AtomicUsize>);

    impl tracing::Subscriber for CountingWarnSubscriber {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            if *event.metadata().level() == tracing::Level::WARN {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().to_path_buf();
    write(
        &root,
        "package.json",
        r#"{ "dependencies": { "repro-6933-lib": "1.0.0" } }"#,
    );
    let pkg = PackageJson::load(&root.join("package.json")).expect("package.json");
    let external: fallow_config::ExternalPluginDef =
        serde_json::from_str(r#"{ "name": "repro-6933", "enablers": ["repro-6933-libb"] }"#)
            .expect("external plugin");
    let registry = PluginRegistry::new(vec![external]);
    let warn_count = Arc::new(AtomicUsize::new(0));
    let subscriber = CountingWarnSubscriber(Arc::clone(&warn_count));

    // Run on a plain OS thread so `rayon::join` dispatches onto pool workers
    // that do not inherit this thread's local tracing dispatcher.
    std::thread::spawn(move || {
        tracing::subscriber::with_default(subscriber, || {
            registry
                .try_run(&pkg, &root, &[])
                .expect("try_run succeeds");
        });
    })
    .join()
    .expect("caller thread finishes");

    assert!(
        warn_count.load(Ordering::SeqCst) >= 1,
        "caller thread-local tracing subscriber must receive enabler typo warning from root plugin prelude"
    );
}
