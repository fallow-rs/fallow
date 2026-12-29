//! The feature flag walk, the component contract scans, the test signal scan and
//! the checked create scan run only when the parse needs their facts, and the parse cache serves an entry only to a run
//! whose needs the entry covers.
use std::path::Path;

use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::extract::{FlagPatterns, ModuleInfo};
use fallow_types::shared_state::ExtractionMode;
use fallow_types::source_fingerprint::SourceFingerprint;

use crate::cache::CacheStore;
use crate::{ParseNeeds, parse_all_files_with_mode};

const TSX: &str = "export function Card({ flag }: { flag?: boolean }) { return <p>{String(flag)}</p>; }\n\
export const enabled = process.env.FEATURE_CHECKOUT === \"1\";\n\
it(\"renders\", () => {});\n\
export const add = async (db, name) => (await db.tag.findFirst({ where: { name } })) ?? db.tag.create({ data: { name } });\n";

const NO_FACTS: ParseNeeds = crate::ParseNeeds::empty();

const SCANS: ParseNeeds = NO_FACTS
    .with(crate::ParseNeeds::FLAGS)
    .with(crate::ParseNeeds::COMPONENT_CONTRACTS)
    .with(crate::ParseNeeds::TEST_SIGNALS)
    .with(crate::ParseNeeds::CHECKED_CREATES)
    .with(crate::ParseNeeds::SECURITY);

fn parse_with(path: &str, source: &str, flags: bool, component_contracts: bool) -> ModuleInfo {
    crate::module_parse::parse_source_without_bom(
        FileId(0),
        Path::new(path),
        source,
        0,
        false,
        &crate::module_parse::ExtractionOptions {
            flag_patterns: &FlagPatterns::default(),
            mode: ExtractionMode::Standard,
            needs: fallow_types::flag_set!(crate::ParseNeeds {
                FLAGS: flags,
                COMPONENT_CONTRACTS: component_contracts,
                SECURITY: true,
            }),
            observer: None,
        },
    )
}

const fn has_flag_facts(module: &ModuleInfo) -> bool {
    !module.flag_uses.is_empty()
}

const fn has_contracts(module: &ModuleInfo) -> bool {
    module.component_contracts.is_some()
}

fn has_test_signals(module: &ModuleInfo) -> bool {
    module
        .test_signals
        .as_ref()
        .is_some_and(|facts| !facts.signals.is_empty())
}

#[test]
fn the_flag_walk_follows_the_extraction_option() {
    for flags in [false, true] {
        let module = parse_with("Card.tsx", TSX, flags, true);
        assert_eq!(has_flag_facts(&module), flags, "flags {flags}");
        assert!(has_contracts(&module), "the contract option stays on");
    }
}

#[test]
fn the_contract_scans_follow_the_extraction_option() {
    let sources = [
        ("Card.tsx", TSX),
        (
            "Card.vue",
            "<script setup lang=\"ts\">const props = defineProps<{ flag?: boolean }>();</script><template><p>{{ props.flag }}</p></template>",
        ),
        (
            "Card.gts",
            "import Component from '@glimmer/component'; interface Signature { Args: { flag?: boolean } }; export default class Card extends Component<Signature> { get flag() { return this.args.flag; } }",
        ),
        (
            "page.astro",
            "---\nimport Card from './Card.astro';\ninterface Props { flag?: boolean }\nconst { flag } = Astro.props;\n---\n<Card flag={flag} />\n",
        ),
        ("index.html", "<my-card flag></my-card>\n"),
    ];
    for (path, source) in sources {
        for component_contracts in [false, true] {
            let module = parse_with(path, source, true, component_contracts);
            assert_eq!(
                has_contracts(&module),
                component_contracts,
                "{path} with component_contracts {component_contracts}"
            );
        }
    }
}

fn write_source(root: &Path) -> DiscoveredFile {
    let path = root.join("Card.tsx");
    std::fs::write(&path, TSX).expect("write source");
    DiscoveredFile {
        id: FileId(0),
        path,
        size_bytes: u64::try_from(TSX.len()).expect("source length fits u64"),
    }
}

fn parse(files: &[DiscoveredFile], store: &CacheStore, needs: ParseNeeds) -> crate::ParseResult {
    parse_all_files_with_mode(
        files,
        Some(store),
        needs,
        None,
        &FlagPatterns::default(),
        ExtractionMode::Standard,
    )
}

fn record(store: &mut CacheStore, file: &DiscoveredFile, module: &ModuleInfo, needs: ParseNeeds) {
    let metadata = std::fs::metadata(&file.path).expect("read metadata");
    store.record_module(
        &file.path,
        module,
        SourceFingerprint::from_metadata(&metadata),
        needs,
    );
}

#[test]
fn an_entry_without_the_scans_is_not_served_to_a_run_that_needs_them() {
    let project = tempfile::tempdir().expect("create project");
    let files = [write_source(project.path())];
    let mut store = CacheStore::new(project.path());

    let first = parse(&files, &store, NO_FACTS);
    let module = first.modules.first().expect("first parse produces module");
    assert!(!has_flag_facts(module) && !has_contracts(module) && !has_test_signals(module));
    record(&mut store, &files[0], module, NO_FACTS);

    for needs in [
        NO_FACTS.with(crate::ParseNeeds::FLAGS),
        NO_FACTS
            .with(crate::ParseNeeds::COMPONENT_CONTRACTS)
            .with(crate::ParseNeeds::SECURITY),
        NO_FACTS.with(crate::ParseNeeds::TEST_SIGNALS),
        NO_FACTS.with(crate::ParseNeeds::CHECKED_CREATES),
    ] {
        let second = parse(&files, &store, needs);
        assert_eq!(second.cache_misses, 1, "{needs:?}");
        let module = second
            .modules
            .first()
            .expect("second parse produces module");
        assert_eq!(
            has_flag_facts(module),
            needs.contains(crate::ParseNeeds::FLAGS)
        );
        assert_eq!(
            has_contracts(module),
            needs.contains(crate::ParseNeeds::COMPONENT_CONTRACTS)
        );
        assert_eq!(
            has_test_signals(module),
            needs.contains(crate::ParseNeeds::TEST_SIGNALS)
        );
        assert_eq!(
            module.checked_creates.is_some(),
            needs.contains(crate::ParseNeeds::CHECKED_CREATES)
        );
    }
}

#[test]
fn a_run_without_the_scans_keeps_the_stored_facts_of_the_entry() {
    let project = tempfile::tempdir().expect("create project");
    let files = [write_source(project.path())];
    let mut store = CacheStore::new(project.path());

    let full = parse(&files, &store, SCANS);
    let module = full.modules.first().expect("full parse produces module");
    record(&mut store, &files[0], module, SCANS);

    let lean = parse(&files, &store, NO_FACTS);
    assert_eq!(lean.cache_hits, 1);
    let lean_module = lean.modules.first().expect("lean parse produces module");
    record(&mut store, &files[0], lean_module, NO_FACTS);

    let again = parse(&files, &store, SCANS);
    assert_eq!(again.cache_hits, 1);
    let module = again.modules.first().expect("hit produces module");
    assert!(has_flag_facts(module) && has_contracts(module) && has_test_signals(module));
}

fn parse_with_security(path: &str, source: &str, security: bool) -> ModuleInfo {
    crate::module_parse::parse_source_without_bom(
        FileId(0),
        Path::new(path),
        source,
        0,
        false,
        &crate::module_parse::ExtractionOptions {
            flag_patterns: &FlagPatterns::default(),
            mode: ExtractionMode::Standard,
            needs: crate::ParseNeeds::empty().with_value(crate::ParseNeeds::SECURITY, security),
            observer: None,
        },
    )
}

fn has_security_facts(module: &ModuleInfo) -> bool {
    !module.security_sinks().is_empty()
        || module.security_sinks_skipped() != 0
        || !module.security_unresolved_callee_sites().is_empty()
        || !module.inert_function_exports().is_empty()
        || !module.tainted_bindings().is_empty()
        || !module.sanitized_sink_args().is_empty()
        || !module.security_control_sites().is_empty()
}

const SECURITY_SOURCES: [(&str, &str); 4] = [
    (
        "app.ts",
        "import { exec } from 'node:child_process';\n\
             import DOMPurify from 'dompurify';\n\
             export function run(req) {\n\
               const cmd = req.query.cmd;\n\
               exec(cmd);\n\
               handlers[req.body.name](cmd);\n\
               document.body.innerHTML = DOMPurify.sanitize(req.body.html);\n\
               new Function(req.body.code);\n\
             }\n\
             export function pick(value) { return { value }; }\n",
    ),
    (
        "View.tsx",
        "export function View({ html }) { return <div dangerouslySetInnerHTML={{ __html: html }} />; }\n",
    ),
    (
        "App.vue",
        "<script setup>\nconst userHtml = window.location.hash;\n</script>\n\
             <template>\n  <article v-html=\"userHtml\"></article>\n</template>\n",
    ),
    (
        "App.svelte",
        "<script>\n  export let html = location.hash;\n</script>\n{@html html}\n",
    ),
];

#[test]
fn the_security_capture_runs_only_when_the_parse_needs_it() {
    for (path, source) in SECURITY_SOURCES {
        assert!(
            has_security_facts(&parse_with_security(path, source, true)),
            "{path} has security facts with the capture on"
        );
        let module = parse_with_security(path, source, false);
        assert!(
            !has_security_facts(&module),
            "{path} has no security facts with the capture off"
        );
    }
}

#[test]
fn an_entry_without_security_facts_is_not_served_to_a_security_run() {
    let project = tempfile::tempdir().expect("create project");
    let path = project.path().join("app.ts");
    let source = "import { exec } from 'node:child_process';\nexport function run(req) { exec(req.query.cmd); }\n";
    std::fs::write(&path, source).expect("write source");
    let files = [DiscoveredFile {
        id: FileId(0),
        path,
        size_bytes: u64::try_from(source.len()).expect("source length fits u64"),
    }];
    let security = NO_FACTS.with(crate::ParseNeeds::SECURITY);
    let mut store = CacheStore::new(project.path());

    let first = parse(&files, &store, NO_FACTS);
    let module = first.modules.first().expect("first parse produces module");
    assert!(!has_security_facts(module));
    record(&mut store, &files[0], module, NO_FACTS);

    let second = parse(&files, &store, security);
    assert_eq!(second.cache_hits, 0, "the entry lacks the security facts");
    let with_facts = second
        .modules
        .first()
        .expect("second parse produces module");
    assert!(has_security_facts(with_facts));
    record(&mut store, &files[0], with_facts, security);

    let third = parse(&files, &store, security);
    assert_eq!(third.cache_hits, 1, "the upgraded entry serves the run");
    assert_eq!(
        format!(
            "{:?}",
            third.modules.first().expect("module").security_sinks()
        ),
        format!("{:?}", with_facts.security_sinks())
    );

    let blind = parse(&files, &store, NO_FACTS);
    assert_eq!(blind.cache_hits, 1);
    assert!(
        !has_security_facts(blind.modules.first().expect("module")),
        "a hit of a run without the facts equals its fresh parse"
    );
}

/// The walk of a module, before `parse_source_without_bom` clears the
/// security fields.
fn walk_with_security(path: &str, source: &str, security: bool) -> ModuleInfo {
    crate::parse::parse_source_to_module_unbounded(
        FileId(0),
        Path::new(path),
        source,
        0,
        false,
        &crate::module_parse::ExtractionOptions {
            flag_patterns: &FlagPatterns::default(),
            mode: ExtractionMode::Standard,
            needs: crate::ParseNeeds::empty().with_value(crate::ParseNeeds::SECURITY, security),
            observer: None,
        },
    )
}

#[test]
fn the_script_walk_captures_no_security_facts_with_the_capture_off() {
    for (path, source) in &SECURITY_SOURCES[..2] {
        assert!(has_security_facts(&walk_with_security(path, source, true)));
        assert!(
            !has_security_facts(&walk_with_security(path, source, false)),
            "{path}: the visitor skips the capture"
        );
    }
}

#[test]
fn the_security_capture_changes_no_other_fact() {
    let extra = (
        "spawn.ts",
        "import { execFile } from 'node:child_process';\n\
         export async function build(req) {\n\
           execFile('git', ['status']);\n\
           await fetch(req.query.url);\n\
           globalThis.audit?.log(req.body);\n\
         }\n",
    );
    for (path, source) in SECURITY_SOURCES.into_iter().chain([extra]) {
        let mut on = walk_with_security(path, source, true);
        let mut off = walk_with_security(path, source, false);
        if path == extra.0 {
            assert!(!on.callee_uses.is_empty() && !on.command_invocations().is_empty());
        }
        for module in [&mut on, &mut off] {
            crate::module_parse::clear_security_facts(module);
        }
        assert_eq!(format!("{on:?}"), format!("{off:?}"), "{path}");
    }
}

#[test]
fn catch_param_shadowing_stays_active_when_security_is_off() {
    let source = r"
class Item {
    dead() {}
}
export async function run() {
    const target = './lazy';
    function getItems(): Item[] {
        return [];
    }
    try {
        throw new Error('x');
    } catch (target) {
        await import(target);
    }
    try {
        throw new Error('y');
    } catch (getItems) {
        for (const x of getItems()) {
            x.dead();
        }
    }
}
";
    let mut on = walk_with_security("catch_shadow.ts", source, true);
    let mut off = walk_with_security("catch_shadow.ts", source, false);
    assert!(
        off.dynamic_imports.is_empty(),
        "catch parameter must shadow const dynamic import target when security is off"
    );
    assert!(
        !off.member_accesses
            .iter()
            .any(|access| access.object == "Item" && access.member == "dead"),
        "catch parameter must shadow local array-returning function when security is off"
    );
    crate::module_parse::clear_security_facts(&mut on);
    crate::module_parse::clear_security_facts(&mut off);
    assert_eq!(format!("{on:?}"), format!("{off:?}"));
}

#[test]
fn package_paths_use_working_directory_bindings_without_optional_scans() {
    let source = r"
        const express = require('express');
        const root = process.cwd();
        express.static(root + '/node_modules/icons/dist');
        const fonts = `${root}/node_modules/fonts/dist`;
        function other(root) { return root + '/node_modules/shadow/dist' }
    ";
    for security in [false, true] {
        let module = parse_with_security("site.js", source, security);
        assert_eq!(module.package_path_references(), ["icons", "fonts"]);
    }
}
