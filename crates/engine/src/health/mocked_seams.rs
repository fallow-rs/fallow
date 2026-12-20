//! Mocked seams: imports that every reaching test replaces with a mock.
//!
//! A mock of a module that does I/O, reads the clock, the environment or
//! browser storage, or renders a UI component is a normal test practice.
//! Such a collaborator is not reported. The check reads the source text of
//! the collaborator and of the project files that it loads. A match in a
//! comment only removes an entry, so the filter errs toward fewer entries.

use std::path::Path;

use fallow_graph::graph::ModuleGraph;
use fallow_output::{MockedSeam, MockedSeamFinding};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::FileId;
use crate::module_graph::StaticTestCoverage;

/// The largest project-file closure of a collaborator that the filter reads.
/// A larger closure is not reported.
const MAX_CLOSURE_FILES: usize = 256;

/// Node.js built-in modules that reach outside the process.
const NODE_IO_MODULES: [&str; 12] = [
    "child_process",
    "cluster",
    "dgram",
    "dns",
    "fs",
    "http",
    "http2",
    "https",
    "net",
    "sqlite",
    "tls",
    "worker_threads",
];

/// Packages for network clients, process control, inter-process messages, message queues, cloud
/// services, logs, telemetry and random identifiers. An entry that ends with
/// `/` matches each package of that scope. Other entries also match their
/// subpaths.
const EFFECT_PACKAGES: [&str; 47] = [
    "@apollo/client",
    "@aws-sdk/",
    "@azure/",
    "@datadog/",
    "@electron/",
    "@google-cloud/",
    "@opentelemetry/",
    "@segment/",
    "@sentry/",
    "@supabase/supabase-js",
    "@trpc/client",
    "@upstash/",
    "@urql/core",
    "amqplib",
    "axios",
    "bunyan",
    "cross-fetch",
    "cross-spawn",
    "electron",
    "execa",
    "firebase",
    "firebase-admin",
    "got",
    "graphql-request",
    "ioredis",
    "isomorphic-fetch",
    "kafkajs",
    "ky",
    "loglevel",
    "mixpanel-browser",
    "nanoid",
    "node-fetch",
    "nodemailer",
    "ofetch",
    "pino",
    "posthog-js",
    "posthog-node",
    "redis",
    "shelljs",
    "socket.io-client",
    "stripe",
    "superagent",
    "undici",
    "urql",
    "uuid",
    "winston",
    "ws",
];

/// Global functions for network, the clock and randomness. A call can have
/// spaces or type arguments before its parenthesis, so a marker matches the
/// name followed by `(` or `<`.
const EFFECT_CALLS: [&str; 8] = [
    "Bun.spawn",
    "Date.now",
    "EventSource",
    "Math.random",
    "WebSocket",
    "fetch",
    "randomUUID",
    "sendBeacon",
];

/// Global names for network, browser storage, the clock and the environment.
const EFFECT_NAMES: [&str; 7] = [
    "XMLHttpRequest",
    "import.meta.env",
    "indexedDB",
    "localStorage",
    "new Date()",
    "process.env",
    "sessionStorage",
];

/// Calls that can load the real module after the hoisted mock. A test file
/// that makes one of them can run the importer with the real collaborator,
/// so its seams are not reported.
const UNMOCK_CALLS: [&str; 3] = ["doUnmock", "isolateModules", "resetModules"];

/// File extensions of UI component files. A test that mocks a child
/// component to render its parent in isolation is a normal practice.
const COMPONENT_EXTENSIONS: [&str; 6] = ["astro", "jsx", "mdx", "svelte", "tsx", "vue"];

/// Find the mocked seams whose importer is one of `importers`, and drop the
/// seams whose mocked module does I/O or is a UI component.
pub(super) fn collect(
    test_coverage: StaticTestCoverage<'_>,
    importers: &[FileId],
    root: &Path,
) -> Vec<MockedSeamFinding> {
    let Some((graph, seams)) = test_coverage.mocked_seams(importers) else {
        return Vec::new();
    };
    let mut filter = EffectFilter::new(graph);
    let mut findings: Vec<MockedSeamFinding> = seams
        .into_iter()
        .filter(|seam| {
            !seam.mocking_tests.is_empty()
                && !seam
                    .mocking_tests
                    .iter()
                    .any(|&test| filter.can_unmock(test))
                && !filter.is_intentional_mock(seam.collaborator)
        })
        .filter_map(|seam| {
            let importer = graph.module(seam.importer)?.path.clone();
            let mocked_module = graph.module(seam.collaborator)?.path.clone();
            let (line, col) = import_position(&importer, seam.import_start);
            let mocking_tests = seam
                .mocking_tests
                .iter()
                .filter_map(|&test| graph.module(test).map(|node| node.path.clone()))
                .collect();
            Some(MockedSeamFinding::with_actions(
                MockedSeam {
                    importer,
                    line,
                    col,
                    mocked_module,
                    mocking_tests,
                },
                root,
            ))
        })
        .collect();
    fallow_types::sort_rows(&mut findings, |a, b| {
        a.seam
            .importer
            .cmp(&b.seam.importer)
            .then_with(|| a.seam.line.cmp(&b.seam.line))
            .then_with(|| a.seam.mocked_module.cmp(&b.seam.mocked_module))
    });
    findings
}

/// The 1-based line and 0-based column of a byte offset in a file.
fn import_position(path: &Path, offset: u32) -> (u32, u32) {
    let Ok(source) = std::fs::read_to_string(path) else {
        return (1, 0);
    };
    let offsets = fallow_types::extract::compute_line_offsets(&source);
    fallow_types::extract::byte_offset_to_line_col(&offsets, offset)
}

/// Memoized source checks over the files of one graph.
struct EffectFilter<'a> {
    graph: &'a ModuleGraph,
    file_effects: FxHashMap<FileId, bool>,
    test_unmocks: FxHashMap<FileId, bool>,
}

impl<'a> EffectFilter<'a> {
    fn new(graph: &'a ModuleGraph) -> Self {
        Self {
            graph,
            file_effects: FxHashMap::default(),
            test_unmocks: FxHashMap::default(),
        }
    }

    /// Whether the test file can load a real module after its hoisted mocks.
    /// A file that cannot be read counts as one that can.
    fn can_unmock(&mut self, test: FileId) -> bool {
        if let Some(&known) = self.test_unmocks.get(&test) {
            return known;
        }
        let unmocks = self.graph.module(test).is_none_or(|node| {
            std::fs::read_to_string(&node.path).map_or(true, |source| {
                UNMOCK_CALLS.iter().any(|call| names_call(&source, call))
            })
        });
        self.test_unmocks.insert(test, unmocks);
        unmocks
    }

    /// Whether a mock of `module` is a normal test practice: the module is a
    /// UI component, or it or a project file that it loads has an effect.
    fn is_intentional_mock(&mut self, module: FileId) -> bool {
        let Some(node) = self.graph.module(module) else {
            return true;
        };
        if is_component_file(&node.path) {
            return true;
        }
        let mut seen: FxHashSet<FileId> = FxHashSet::default();
        let mut stack = vec![module];
        while let Some(file) = stack.pop() {
            if !seen.insert(file) {
                continue;
            }
            if seen.len() > MAX_CLOSURE_FILES || self.has_effect(file) {
                return true;
            }
            stack.extend(self.graph.test_runtime_edges_for(file));
        }
        false
    }

    fn has_effect(&mut self, file: FileId) -> bool {
        if let Some(&known) = self.file_effects.get(&file) {
            return known;
        }
        let effect = self.graph.module(file).is_none_or(|node| {
            std::fs::read_to_string(&node.path).map_or(true, |source| source_has_effect(&source))
        });
        self.file_effects.insert(file, effect);
        effect
    }
}

fn is_component_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| COMPONENT_EXTENSIONS.contains(&ext))
}

/// Whether the source text names an effect package or a global effect API.
fn source_has_effect(source: &str) -> bool {
    EFFECT_CALLS.iter().any(|call| names_call(source, call))
        || EFFECT_NAMES
            .iter()
            .any(|name| contains_at_boundary(source, name))
        || NODE_IO_MODULES.iter().any(|module| {
            names_specifier(source, module) || names_specifier(source, &format!("node:{module}"))
        })
        || crate::runner_entry::DATABASE_PACKAGES
            .iter()
            .chain(EFFECT_PACKAGES.iter())
            .any(|package| names_specifier(source, package))
}

/// Whether `source` holds a quoted module specifier for `spec` or one of its
/// subpaths. A `spec` that ends with `/` matches each specifier with that
/// prefix.
fn names_specifier(source: &str, spec: &str) -> bool {
    ['\'', '"', '`'].iter().any(|&quote| {
        let needle = format!("{quote}{spec}");
        source.match_indices(&needle).any(|(start, _)| {
            if spec.ends_with('/') {
                return true;
            }
            matches!(
                source[start + needle.len()..].chars().next(),
                Some(next) if next == quote || next == '/'
            )
        })
    })
}

/// Whether `source` calls `name`: the name at an identifier boundary,
/// optional whitespace, then `(` or `<`.
fn names_call(source: &str, name: &str) -> bool {
    boundary_matches(source, name)
        .any(|end| matches!(source[end..].trim_start().chars().next(), Some('(' | '<')))
}

/// The end offsets of each match of `marker` in `source` that does not
/// follow an identifier character.
fn boundary_matches<'a>(source: &'a str, marker: &'a str) -> impl Iterator<Item = usize> + 'a {
    source
        .match_indices(marker)
        .filter(|(start, _)| {
            source[..*start]
                .chars()
                .next_back()
                .is_none_or(|previous| !is_identifier_char(previous))
        })
        .map(|(start, _)| start + marker.len())
}

fn is_identifier_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_' || character == '$'
}

/// Whether `marker` occurs in `source` and does not follow an identifier
/// character, so `prefetch(` does not match `fetch(`.
fn contains_at_boundary(source: &str, marker: &str) -> bool {
    boundary_matches(source, marker).next().is_some()
}

#[cfg(test)]
mod tests {
    use super::{contains_at_boundary, names_call, names_specifier, source_has_effect};

    #[test]
    fn a_specifier_matches_itself_and_its_subpaths() {
        assert!(names_specifier("import x from 'axios';", "axios"));
        assert!(names_specifier(
            "import x from \"drizzle-orm/pg\";",
            "drizzle-orm"
        ));
        assert!(names_specifier(
            "import { S3 } from '@aws-sdk/client-s3';",
            "@aws-sdk/"
        ));
        assert!(!names_specifier("import x from 'axios-mock';", "axios"));
        assert!(!names_specifier("const axios = 1;", "axios"));
    }

    #[test]
    fn a_marker_needs_a_boundary_before_it() {
        assert!(contains_at_boundary("x=localStorage", "localStorage"));
        assert!(!contains_at_boundary("mylocalStorage", "localStorage"));
    }

    #[test]
    fn a_call_allows_spaces_and_type_arguments() {
        assert!(names_call("await fetch ('/orders')", "fetch"));
        assert!(names_call("fetch<Order>(url)", "fetch"));
        assert!(names_call("vi.doUnmock('./b')", "doUnmock"));
        assert!(!names_call("prefetch(url)", "fetch"));
        assert!(!names_call("const fetch = 1;", "fetch"));
    }

    #[test]
    fn pure_logic_has_no_effect() {
        assert!(!source_has_effect(
            "import { round } from './math';\nexport const total = (items) => round(items.length);\n"
        ));
        assert!(source_has_effect(
            "import { readFile } from 'node:fs/promises';"
        ));
        assert!(source_has_effect("export const now = () => Date.now();"));
        assert!(source_has_effect("const url = process.env.API_URL;"));
    }
}
