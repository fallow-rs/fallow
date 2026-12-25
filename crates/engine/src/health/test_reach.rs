//! Test reachability for production-mode health runs.
//!
//! Production mode keeps test, story and dev files out of discovery, so the
//! analysis graph has no test entry points. The static coverage estimate
//! behind CRAP and coverage gaps then marks every function as untested. This
//! module builds a graph of the full project, test files included, and maps
//! the analysis file ids onto it. Findings still come from the production
//! file set only.
//!
//! A health run builds this graph at most one time. File scoring and the
//! runtime coverage signal index use the same graph.

use fallow_config::{ResolvedConfig, ResolvedConfigFlags, WorkspaceInfo};
use std::path::Path;

use rustc_hash::FxHashMap;

use crate::discover::FileId;
use crate::module_graph::{RetainedModuleGraph, StaticTestCoverage};
use crate::session::AnalysisSession;

/// Graph of the full project plus a map from analysis file ids to its ids.
///
/// The type is opaque. Downstream crates get it through the health seams and
/// give it back to engine helpers such as
/// [`crate::module_graph::module_value_exports_with_test_reach`].
#[derive(Debug)]
pub struct TestReachGraph {
    graph: RetainedModuleGraph,
    file_map: FxHashMap<FileId, FileId>,
}

impl TestReachGraph {
    /// Build the graph when `config` is a production run. Returns `None`
    /// outside production mode, and also when building the full-project module
    /// graph fails. In that case the caller keeps the analysis graph.
    fn for_production(
        config: &ResolvedConfig,
        workspaces: &[WorkspaceInfo],
        file_paths: &FxHashMap<FileId, &std::path::PathBuf>,
    ) -> Option<Self> {
        if !config.production() {
            return None;
        }
        let mut full_config = config.clone();
        full_config.runtime = full_config.runtime.without(ResolvedConfigFlags::PRODUCTION);
        let session =
            AnalysisSession::from_config_with_workspaces(full_config, workspaces.to_vec());
        let graph = session
            .build_module_graph()
            .inspect_err(|error| {
                tracing::warn!(
                    "cannot build the full-project graph for production test reachability: {error}"
                );
            })
            .ok()?;
        let files = session.files();
        let ids_by_path: FxHashMap<&Path, FileId> = files
            .iter()
            .map(|file| (file.path.as_path(), file.id))
            .collect();
        let file_map = file_paths
            .iter()
            .filter_map(|(id, path)| {
                ids_by_path
                    .get(path.as_path())
                    .map(|full_id| (*id, *full_id))
            })
            .collect();
        Some(Self { graph, file_map })
    }

    pub(crate) fn static_test_coverage(&self) -> StaticTestCoverage<'_> {
        StaticTestCoverage::mapped(self.graph.as_graph(), &self.file_map)
    }
}

/// The test reachability graph of one health run, built on first use.
///
/// File scoring and the runtime coverage seam share one instance. The first
/// call to [`SharedTestReach::get`] builds the graph, and later calls reuse
/// it. A run that does not call `get` builds nothing. Both callers run while
/// git churn loads on a different thread, so the build overlaps that load.
pub struct SharedTestReach<'a> {
    config: &'a ResolvedConfig,
    workspaces: &'a [WorkspaceInfo],
    file_paths: &'a FxHashMap<FileId, &'a std::path::PathBuf>,
    graph: std::cell::OnceCell<Option<TestReachGraph>>,
}

impl<'a> SharedTestReach<'a> {
    pub const fn new(
        config: &'a ResolvedConfig,
        workspaces: &'a [WorkspaceInfo],
        file_paths: &'a FxHashMap<FileId, &'a std::path::PathBuf>,
    ) -> Self {
        Self {
            config,
            workspaces,
            file_paths,
            graph: std::cell::OnceCell::new(),
        }
    }

    /// The graph, built on the first call. `None` outside production mode.
    pub fn get(&self) -> Option<&TestReachGraph> {
        self.graph
            .get_or_init(|| {
                TestReachGraph::for_production(self.config, self.workspaces, self.file_paths)
            })
            .as_ref()
    }
}

/// Build the set of export names that have at least one test-reachable reference.
///
/// This is the per-function signal: if an export named "foo" has a reference from
/// a test-reachable module, the function "foo" is considered directly tested.
pub(super) fn build_test_referenced_exports(
    file_id: FileId,
    exports: &[fallow_graph::graph::ExportSymbol],
    test_coverage: StaticTestCoverage<'_>,
) -> rustc_hash::FxHashSet<String> {
    test_coverage.test_referenced_value_exports(file_id, exports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::{FallowConfig, OutputFormat};
    use fallow_types::extract::ExportName;

    #[test]
    fn production_test_reach_maps_test_referenced_exports_and_skips_non_production() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"test-reach-pin","main":"src/index.ts","devDependencies":{"vitest":"^3.0.0"}}"#,
        )
        .expect("write package.json");
        std::fs::write(
            root.join("src/index.ts"),
            "export function testedOnly() { return 1; }\nexport function untested() { return 2; }\n",
        )
        .expect("write index.ts");
        std::fs::write(
            root.join("src/index.test.ts"),
            "import { testedOnly } from './index';\nconsole.log(testedOnly());\n",
        )
        .expect("write index.test.ts");

        let non_prod = FallowConfig::default().resolve(
            root.to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            false,
            None,
        );
        let index_path = root.join("src/index.ts");
        let mut file_paths: FxHashMap<FileId, &std::path::PathBuf> = FxHashMap::default();
        file_paths.insert(FileId(0), &index_path);
        assert!(TestReachGraph::for_production(&non_prod, &[], &file_paths).is_none());

        let mut prod = non_prod;
        prod.runtime = prod.runtime.with(ResolvedConfigFlags::PRODUCTION);
        let reach = TestReachGraph::for_production(&prod, &[], &file_paths)
            .expect("production test reach graph");
        let coverage = reach.static_test_coverage();
        let full_id = reach.file_map[&FileId(0)];
        let node = &reach.graph.as_graph().modules()[full_id.0 as usize];
        assert!(node.is_test_reachable());
        let exports = &node.exports;
        let referenced = build_test_referenced_exports(FileId(0), exports, coverage);
        assert!(referenced.contains("testedOnly"));
        assert!(!referenced.contains("untested"));
        assert!(
            exports
                .iter()
                .any(|e| matches!(&e.name, ExportName::Named(name) if name == "untested"))
        );
    }

    #[test]
    fn production_test_reach_preserves_cross_workspace_test_imports() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("packages/lib/src")).expect("create lib");
        std::fs::create_dir_all(root.join("packages/app/src")).expect("create app");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"mono","private":true,"workspaces":["packages/*"],"devDependencies":{"vitest":"^3.0.0"}}"#,
        )
        .expect("write root pkg");
        std::fs::write(
            root.join("packages/lib/package.json"),
            r#"{"name":"@m/lib","main":"src/index.ts"}"#,
        )
        .expect("write lib pkg");
        std::fs::write(
            root.join("packages/lib/src/index.ts"),
            "export function shared() { return 42; }\n",
        )
        .expect("write lib index");
        std::fs::write(
            root.join("packages/app/package.json"),
            r#"{"name":"@m/app","dependencies":{"@m/lib":"*"}}"#,
        )
        .expect("write app pkg");
        std::fs::write(
            root.join("packages/app/src/app.test.ts"),
            "import { shared } from '@m/lib';\nconsole.log(shared());\n",
        )
        .expect("write app test");

        let mut config = FallowConfig::default().resolve(
            root.to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            false,
            None,
        );
        config.runtime = config.runtime.with(ResolvedConfigFlags::PRODUCTION);
        let (workspaces, _, _) =
            crate::project_config::collect_workspace_metadata(&config).expect("workspaces");
        assert_eq!(workspaces.len(), 2);

        let lib_path = root.join("packages/lib/src/index.ts");
        let mut file_paths: FxHashMap<FileId, &std::path::PathBuf> = FxHashMap::default();
        file_paths.insert(FileId(0), &lib_path);

        let reach = TestReachGraph::for_production(&config, &workspaces, &file_paths)
            .expect("monorepo test reach graph");
        let full_id = reach.file_map[&FileId(0)];
        let node = &reach.graph.as_graph().modules()[full_id.0 as usize];
        assert!(node.is_test_reachable());
        let referenced =
            build_test_referenced_exports(FileId(0), &node.exports, reach.static_test_coverage());
        assert!(referenced.contains("shared"));
    }
}
