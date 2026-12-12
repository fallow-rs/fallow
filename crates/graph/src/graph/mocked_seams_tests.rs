use fallow_types::discover::FileId;

use super::MockedSeam;
use crate::graph::ModuleGraph;
use crate::graph::reachability::tests::{ReachabilityEdge, build_reachability_graph_with_edges};
use crate::resolve::ResolvedReplacedModuleTarget;

/// The shape of one fixture graph.
#[derive(Clone, Copy)]
struct Fixture {
    /// File 1 loads file 2 with `require()`.
    commonjs_seam: bool,
    /// Test file 5 imports file 1 and mocks nothing.
    unmocked_test: bool,
    /// Test file 3 imports file 2.
    collaborator_test: bool,
}

const BLIND: Fixture = Fixture {
    commonjs_seam: false,
    unmocked_test: false,
    collaborator_test: true,
};

/// File 0 tests file 1 and mocks file 2. File 1 imports file 2. File 4 is the
/// runtime root and imports file 1.
fn build(fixture: Fixture) -> ModuleGraph {
    let edge = |source, target, is_commonjs| ReachabilityEdge {
        source,
        target,
        is_commonjs,
        is_type_only: false,
    };
    let mut edges = vec![
        edge(0, 1, false),
        edge(1, 2, fixture.commonjs_seam),
        edge(4, 1, false),
    ];
    let mut tests = vec![0];
    if fixture.collaborator_test {
        edges.push(edge(3, 2, false));
        tests.push(3);
    }
    if fixture.unmocked_test {
        edges.push(edge(5, 1, false));
        tests.push(5);
    }
    let replacements = [ResolvedReplacedModuleTarget {
        source_file: FileId(0),
        target_file: FileId(2),
    }];
    build_reachability_graph_with_edges(6, &edges, &[4], &tests, &replacements)
}

fn seams(graph: &ModuleGraph) -> Vec<MockedSeam> {
    graph.mocked_seams(&|_| true)
}

#[test]
fn an_import_that_every_reaching_test_mocks_is_a_seam() {
    let found = seams(&build(BLIND));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].importer, FileId(1));
    assert_eq!(found[0].collaborator, FileId(2));
    assert_eq!(found[0].mocking_tests, vec![FileId(0)]);
}

#[test]
fn one_test_with_the_real_collaborator_clears_the_seam() {
    let graph = build(Fixture {
        unmocked_test: true,
        ..BLIND
    });
    assert!(seams(&graph).is_empty());
}

#[test]
fn a_require_edge_is_never_a_seam() {
    let graph = build(Fixture {
        commonjs_seam: true,
        ..BLIND
    });
    assert!(seams(&graph).is_empty());
}

#[test]
fn a_collaborator_without_tests_of_its_own_is_not_a_seam() {
    let graph = build(Fixture {
        collaborator_test: false,
        ..BLIND
    });
    assert!(seams(&graph).is_empty());
}

#[test]
fn the_scope_selects_the_importers() {
    let graph = build(BLIND);
    assert!(graph.mocked_seams(&|file| file != FileId(1)).is_empty());
}

#[test]
fn a_test_root_that_imports_its_own_mock_is_not_a_seam() {
    // Test file 0 also imports file 2 directly, the module that it mocks.
    let edge = |source, target| ReachabilityEdge {
        source,
        target,
        is_commonjs: false,
        is_type_only: false,
    };
    let edges = [edge(0, 1), edge(0, 2), edge(3, 2), edge(4, 1)];
    let replacements = [ResolvedReplacedModuleTarget {
        source_file: FileId(0),
        target_file: FileId(2),
    }];
    let graph = build_reachability_graph_with_edges(5, &edges, &[4, 0], &[0, 3], &replacements);
    let importers: Vec<FileId> = seams(&graph).iter().map(|seam| seam.importer).collect();
    assert!(!importers.contains(&FileId(0)), "{importers:?}");
}

#[test]
fn only_the_tests_that_reach_the_importer_are_mocking_tests() {
    // Test files 0 and 5 both mock file 2, so they share one profile. Only
    // test file 0 imports file 1.
    let edge = |source, target| ReachabilityEdge {
        source,
        target,
        is_commonjs: false,
        is_type_only: false,
    };
    let edges = [edge(0, 1), edge(1, 2), edge(3, 2), edge(4, 1), edge(5, 6)];
    let replacements = [0, 5].map(|test| ResolvedReplacedModuleTarget {
        source_file: FileId(test),
        target_file: FileId(2),
    });
    let graph = build_reachability_graph_with_edges(7, &edges, &[4], &[0, 3, 5], &replacements);
    let found = seams(&graph);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].mocking_tests, vec![FileId(0)]);
}

#[test]
fn each_seam_of_one_importer_keeps_its_mocking_tests() {
    // Test file 0 mocks files 2 and 5, which file 1 both imports. Test file
    // 3 imports both.
    let edge = |source, target| ReachabilityEdge {
        source,
        target,
        is_commonjs: false,
        is_type_only: false,
    };
    let edges = [
        edge(0, 1),
        edge(1, 2),
        edge(1, 5),
        edge(3, 2),
        edge(3, 5),
        edge(4, 1),
    ];
    let replacements = [2, 5].map(|target| ResolvedReplacedModuleTarget {
        source_file: FileId(0),
        target_file: FileId(target),
    });
    let graph = build_reachability_graph_with_edges(6, &edges, &[4], &[0, 3], &replacements);
    let found = seams(&graph);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found
            .iter()
            .all(|seam| seam.mocking_tests == vec![FileId(0)]),
        "{found:?}"
    );
}
