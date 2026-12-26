#![expect(
    clippy::expect_used,
    reason = "benches use expect to keep fixture setup concise"
)]
#![allow(
    clippy::significant_drop_tightening,
    reason = "the external Criterion macro owns the benchmark lifecycle"
)]

use std::hint::black_box;
use std::path::Path;
use std::thread;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use fallow_benchmarks::monorepo::create_realistic_monorepo;
use fallow_engine::programmatic::{
    AnalysisOptions, DeadCodeOptions, DuplicationOptions, ProjectInfoFlags, ProjectInfoOptions,
    run_dead_code, run_duplication, run_project_info,
};
use fallow_types::source_fingerprint::TIMESTAMP_SETTLE_WINDOW_NS;

#[path = "support/threads.rs"]
mod threads;

use threads::bench_threads;

fn analysis_options(root: &Path, no_cache: bool, production: bool) -> AnalysisOptions {
    AnalysisOptions {
        root: Some(root.to_path_buf()),
        no_cache,
        threads: Some(bench_threads()),
        production,
        production_override: production.then_some(true),
        ..AnalysisOptions::default()
    }
}

fn realistic_monorepo_dead_code_default(c: &mut Criterion) {
    let fixture = create_realistic_monorepo().expect("realistic monorepo fixture builds");
    let options = DeadCodeOptions {
        analysis: analysis_options(fixture.root(), true, false),
        ..DeadCodeOptions::default()
    };

    c.bench_function("realistic_monorepo_dead_code_default", |bencher| {
        bencher.iter(|| {
            let results = run_dead_code(&options).expect("default dead-code analysis succeeds");
            black_box(results.output.total_findings)
        });
    });
}

fn realistic_monorepo_dead_code_production(c: &mut Criterion) {
    let fixture = create_realistic_monorepo().expect("realistic monorepo fixture builds");
    let options = DeadCodeOptions {
        analysis: analysis_options(fixture.root(), true, true),
        ..DeadCodeOptions::default()
    };

    c.bench_function("realistic_monorepo_dead_code_production", |bencher| {
        bencher.iter(|| {
            let results = run_dead_code(&options).expect("production dead-code analysis succeeds");
            black_box(results.output.total_findings)
        });
    });
}

fn realistic_monorepo_workspace_plugin_discovery(c: &mut Criterion) {
    let fixture = create_realistic_monorepo().expect("realistic monorepo fixture builds");
    let options = ProjectInfoOptions {
        analysis: analysis_options(fixture.root(), true, false),
        flags: fallow_types::flag_set!(ProjectInfoFlags {
            ENTRY_POINTS: true,
            FILES: true,
            PLUGINS: true,
        }),
    };

    c.bench_function("realistic_monorepo_workspace_plugin_discovery", |bencher| {
        bencher.iter(|| {
            let info = run_project_info(&options).expect("workspace and plugin discovery succeeds");
            black_box((
                info.files.as_ref().map_or(0, Vec::len),
                info.entry_points.as_ref().map_or(0, Vec::len),
                info.plugins.as_ref().map_or(0, Vec::len),
            ))
        });
    });
}

fn realistic_monorepo_duplication_token_cache(c: &mut Criterion) {
    let fixture = create_realistic_monorepo().expect("realistic monorepo fixture builds");
    let options = DuplicationOptions {
        analysis: analysis_options(fixture.root(), false, false),
        ..DuplicationOptions::default()
    };

    // Wait past the fingerprint settle window so priming stores settled
    // metadata fingerprints and measured iterations hit the metadata-only path.
    thread::sleep(Duration::from_nanos(TIMESTAMP_SETTLE_WINDOW_NS) + Duration::from_millis(200));

    // Prime the on-disk duplication token cache outside the timed loop.
    let primed = run_duplication(&options).expect("duplication cache priming succeeds");
    assert!(
        !primed.clone_groups().is_empty(),
        "realistic monorepo corpus must produce duplication clone groups"
    );

    c.bench_function("realistic_monorepo_duplication_token_cache", |bencher| {
        bencher.iter(|| {
            let report = run_duplication(&options).expect("duplication analysis succeeds");
            black_box(report.clone_groups().len())
        });
    });
}

criterion_group!(
    benches,
    realistic_monorepo_dead_code_default,
    realistic_monorepo_dead_code_production,
    realistic_monorepo_workspace_plugin_discovery,
    realistic_monorepo_duplication_token_cache
);
criterion_main!(benches);
