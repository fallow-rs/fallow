//! Exercise inspection and rendering with in-memory evidence.
use super::*;
use std::sync::atomic::{AtomicU8, Ordering};

const INSPECT_BENCH_TARGET: &str = "src/target.ts";
const INSPECT_BENCH_CALL_COUNT: usize = 6;
const INSPECT_BENCH_EXPORT_COUNT: usize = 8;
const INSPECT_BENCH_IMPORT_COUNT: usize = 4;
const INSPECT_BENCH_IMPORTED_BY_COUNT: usize = 6;
const INSPECT_BENCH_FILTERED_COUNT: usize = 16;

/// Evidence prepared outside the measured operation.
#[doc(hidden)]
pub struct InspectBenchmarkCorpus {
    traces: Traces,
    sections: Vec<(Section, Value)>,
}

struct Source<'a> {
    corpus: &'a InspectBenchmarkCorpus,
    seen: AtomicU8,
}

impl InspectHost for Source<'_> {}

impl EvidenceSource for Source<'_> {
    fn traces(&self) -> &Traces {
        &self.corpus.traces
    }
    fn section(&self, section: Section) -> ProgrammaticResult<evidence::SectionData> {
        let (index, (_, value)) = self
            .corpus
            .sections
            .iter()
            .enumerate()
            .find(|(_, item)| item.0 == section)
            .ok_or_else(|| ProgrammaticError::new(format!("unexpected section {section:?}"), 2))?;
        let bit = 1 << index;
        if self.seen.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
            return Err(ProgrammaticError::new(
                format!("duplicate section {section:?}"),
                2,
            ));
        }
        Ok(evidence::SectionData::plain(value.clone()))
    }
}

/// Build the file evidence for the inspection benchmark.
#[doc(hidden)]
pub fn create_inspect_benchmark_corpus(_root: &Path, _threads: usize) -> InspectBenchmarkCorpus {
    let exports = (0..INSPECT_BENCH_EXPORT_COUNT)
        .map(|index| json!({"name": format!("export_{index}")}))
        .collect::<Vec<_>>();
    let imports = (0..INSPECT_BENCH_IMPORT_COUNT)
        .map(|index| format!("src/dependency_{index}.ts"))
        .collect::<Vec<_>>();
    let imported_by = (0..INSPECT_BENCH_IMPORTED_BY_COUNT)
        .map(|index| format!("src/consumer_{index}.ts"))
        .collect::<Vec<_>>();
    let target_and_other = |key: &str| {
        (0..INSPECT_BENCH_FILTERED_COUNT * 2)
            .map(|index| {
                let file = if index % 2 == 0 {
                    INSPECT_BENCH_TARGET
                } else {
                    "src/unrelated.ts"
                };
                json!({key: file, "index": index})
            })
            .collect::<Vec<_>>()
    };
    let file_items = |kind: &str| {
        (0..INSPECT_BENCH_FILTERED_COUNT)
            .map(|index| json!({"file": INSPECT_BENCH_TARGET, "kind": kind, "index": index}))
            .collect::<Vec<_>>()
    };

    let file = json!({
        "is_reachable":true,"is_entry_point":false,"exports":exports,
        "imports_from":imports,"imported_by":imported_by,
    });
    let sections = vec![
        (
            Section::DeadCode,
            json!({"issues":file_items("unused_export"),"summary":{"total":INSPECT_BENCH_FILTERED_COUNT}}),
        ),
        (
            Section::Duplication,
            json!({"clone_groups":target_and_other("path"),"summary":{"groups":INSPECT_BENCH_FILTERED_COUNT*2},"stats":{"files":2}}),
        ),
        (
            Section::Complexity,
            json!({"findings":target_and_other("file"),"summary":{"findings":INSPECT_BENCH_FILTERED_COUNT*2},"stats":{"files":2}}),
        ),
        (
            Section::Security,
            json!({"findings":file_items("security"),"summary":{"total":INSPECT_BENCH_FILTERED_COUNT}}),
        ),
    ];
    InspectBenchmarkCorpus {
        traces: Traces {
            type_aware: crate::programmatic::TypeAwareOptions::default(),
            file,
            export: None,
            impact: Ok(json!({"in_diff":[INSPECT_BENCH_TARGET],"affected_not_shown":imported_by})),
            churn_cache_dir: None,
        },
        sections,
    }
}

fn validate_inspect_benchmark_bundle(bundle: &InspectOutput) -> Result<(), String> {
    let InspectIdentity::File(identity) = &bundle.identity else {
        return Err("inspect benchmark returned a symbol identity".to_string());
    };
    if identity.export_count != Some(INSPECT_BENCH_EXPORT_COUNT)
        || identity.import_count != Some(INSPECT_BENCH_IMPORT_COUNT)
        || identity.imported_by_count != Some(INSPECT_BENCH_IMPORTED_BY_COUNT)
    {
        return Err("inspect benchmark identity counts changed".to_string());
    }
    for (name, section) in [
        ("trace_file", &bundle.evidence.trace_file),
        ("dead_code", &bundle.evidence.dead_code),
        ("duplication", &bundle.evidence.duplication),
        ("complexity", &bundle.evidence.complexity),
        ("security", &bundle.evidence.security),
        ("impact_closure", &bundle.evidence.impact_closure),
    ] {
        if section.status != InspectSectionStatus::Ok {
            return Err(format!("inspect benchmark {name} evidence was not ok"));
        }
    }
    for (name, section) in [
        ("duplication", &bundle.evidence.duplication),
        ("complexity", &bundle.evidence.complexity),
    ] {
        let count = section
            .data
            .as_ref()
            .and_then(|data| data.get("matched_count"))
            .and_then(Value::as_u64);
        if count != Some(INSPECT_BENCH_FILTERED_COUNT as u64) {
            return Err(format!("inspect benchmark {name} filtering changed"));
        }
    }
    if !bundle.warnings.is_empty() {
        return Err("inspect benchmark unexpectedly emitted warnings".to_string());
    }
    Ok(())
}

/// Assemble, check and serialize one file report.
#[doc(hidden)]
pub fn benchmark_inspect_file_evidence_bundle_json(
    root: &Path,
    threads: usize,
    corpus: &InspectBenchmarkCorpus,
    run_id: Option<&str>,
) -> Result<(usize, usize), String> {
    let source = Source {
        corpus,
        seen: AtomicU8::new(0),
    };
    let opts = InspectOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_owned()),
            threads: Some(threads),
            no_cache: true,
            ..Default::default()
        },
        target: InspectTarget::File {
            file: INSPECT_BENCH_TARGET.to_owned(),
        },
        max_file_size: None,
        include_churn: false,
        symbol_chain: false,
        cloud: false,
        analysis_run_id: run_id,
    };
    let target = NormalizedTarget::new(root, &opts.target)?;
    let bundle = build_inspect_bundle(
        &source,
        &target,
        &opts,
        root,
        &source,
        InspectSemanticEvidence::default(),
    )
    .map_err(|error| error.message)?;
    validate_inspect_benchmark_bundle(&bundle)?;
    let value = fallow_output::serialize_inspect_json_output(bundle, run_id)
        .map_err(|error| error.to_string())?;
    if value.get("kind").and_then(Value::as_str) != Some("inspect-target") {
        return Err("inspect benchmark output kind changed".to_string());
    }
    let rendered = serde_json::to_vec(&value)
        .map_err(|error| format!("failed to render inspect benchmark JSON: {error}"))?;

    // The file trace and impact closure share the retained graph.
    let calls = 2 + source.seen.load(Ordering::Relaxed).count_ones() as usize;
    if calls != INSPECT_BENCH_CALL_COUNT {
        return Err("inspect benchmark section count changed".to_owned());
    }
    Ok((calls, rendered.len()))
}
