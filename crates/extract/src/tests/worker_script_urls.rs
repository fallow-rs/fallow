//! String URLs of `Worker` and `SharedWorker` constructors.

use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::{ImportLoadKind, ModuleInfo, SemanticFact};

use crate::parse_source_to_module;

fn parse(filename: &str, source: &str) -> ModuleInfo {
    parse_source_to_module(FileId(0), Path::new(filename), source, 0, false)
}

/// Each worker URL with the host text at its span and the load kind that
/// the span gets.
fn worker_urls(source: &str, info: &ModuleInfo) -> Vec<(String, String, Option<ImportLoadKind>)> {
    info.semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            SemanticFact::WorkerScriptUrl(url) => Some(url),
            _ => None,
        })
        .map(|url| {
            let kind = info.semantic_facts.iter().find_map(|fact| match fact {
                SemanticFact::ImportLoadKindOverride(o) if o.span_start == url.span_start => {
                    Some(o.kind)
                }
                _ => None,
            });
            let text = source[url.span_start as usize..url.span_end as usize].to_string();
            (url.source.clone(), text, kind)
        })
        .collect()
}

#[test]
fn inline_html_worker_url_maps_to_the_page_span() {
    let source =
        "<html><body>\n<script>\nconst w = new Worker('w.js');\n</script>\n</body></html>\n";
    let info = parse("index.html", source);
    assert_eq!(
        worker_urls(source, &info),
        vec![(
            "./w.js".to_string(),
            "'w.js'".to_string(),
            Some(ImportLoadKind::OutOfThread)
        )]
    );
}

#[test]
fn worker_url_forms() {
    let source = r#"
new Worker("worker.js?rev=a:b#x");
new SharedWorker(`/shared.js`);
new Worker("@app/task.js");
new Worker("my%20worker.js");
new Worker("no-extension");
new Worker("./inline.js?v=" + version);
const held = `./held.js?v=${version}`;
new SharedWorker(held);
new Worker("https://cdn.example/w.js");
new Worker("blob:abc");
new Worker("");
"#;
    let info = parse("app.js", source);
    let sources: Vec<String> = worker_urls(source, &info)
        .into_iter()
        .map(|(url, _, _)| url)
        .collect();
    assert_eq!(
        sources,
        vec![
            "./worker.js",
            "/shared.js",
            "./@app/task.js",
            "./my worker.js",
            "./inline.js",
            "./held.js",
        ]
    );
}

#[test]
fn local_worker_binding_gives_no_worker_url() {
    let source =
        "class Worker { constructor(url) { console.log(url); } }\nnew Worker('unused.js');\n";
    let info = parse("app.js", source);
    assert!(worker_urls(source, &info).is_empty());
    assert!(!info.semantic_facts.iter().any(|fact| matches!(
        fact,
        SemanticFact::ImportLoadKindOverride(o) if o.kind == ImportLoadKind::OutOfThread
    )));
}
