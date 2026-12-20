//! The code of one test file that can read an export of another module.
//!
//! A test file reads export `N` of a module only through code that it runs
//! and that names `N` across a module boundary:
//!
//! - an import of `N` (under any local name) that module code or an entered
//!   function of a loaded file names;
//! - a re-export of a loaded file that forwards `N` as `M`, when such code
//!   can read `M`;
//! - a namespace import whose member `N`, or whose whole object (a use
//!   other than a static member), module code or an entered function reads.
//!   A `node:` module is not a project module, so its namespace does not
//!   count;
//! - a dynamic import that code takes apart (`const { N } = await
//!   import('./m')`, `import('./m').then(({ N }) => ...)`) and that names
//!   `N`, in module code or in an entered function;
//! - code that loads a module by a value (another dynamic import, a `require`
//!   call, `import m = require()`, `import.meta.glob`, `importActual`, a mock
//!   factory) or that gives a namespace to other modules (`export * as ns`),
//!   in module code or in an entered function, and a use of the `exports`
//!   or `module` object of a CommonJS wrapper;
//! - an export named `then`, because a module runner awaits the module
//!   object;
//! - each such construct of the test file itself, or of a reached script
//!   file without probes (a file that the runner config also loads). Such
//!   a file is equal to the record, but the record does not show which of
//!   its code ran, so each part of it counts as run. A file without an
//!   outline (a component file, a file that does not parse) reads each
//!   export.
//!
//! Other code cannot get the binding of `N`: a module scope is private, and
//! a static import or a re-export names each binding. So when none of this
//! code exists, a change of `N` (a new export, a new value of an exported
//! constant, new parameters of an exported function) cannot change the run
//! of the test file before it enters a changed function. The source of an
//! import does not count, so an import of `N` from each module counts: the
//! rule needs no module resolution, and a re-export chain ends in an import
//! of `N` somewhere.
//!
//! A name clash of two `export *` statements needs no reader under Babel
//! CommonJS: the load of the file with the statements can throw. So a new or a
//! removed export name keeps the test file when a file that it runs has two
//! or more such statements (see [`Readers::star_merger`]).

use std::collections::BTreeSet;
use std::sync::Arc;

use fallow_engine::mutation::{MEMBER_CALL, Outline, OutlineBody};

/// The extensions of a reached file without probes that cannot hold code
/// that imports a module.
const DATA_EXTENSIONS: [&str; 18] = [
    "json", "json5", "jsonc", "css", "scss", "sass", "less", "pcss", "svg", "txt", "yaml", "yml",
    "toml", "png", "jpg", "jpeg", "gif", "webp",
];

/// True for a `node:` specifier. A bare name such as `path` can be an alias
/// of a project file, so it does not count.
fn is_builtin(source: &str) -> bool {
    source.starts_with("node:")
}

/// True when a reached file without probes at `path` can hold code that
/// reads an export.
pub(super) fn may_run_code(path: &str) -> bool {
    let extension = path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    !extension.is_some_and(|ext| DATA_EXTENSIONS.contains(&ext.as_str()))
}

/// True when the namespace `local` has a use in `uses` that can read
/// `name`: the static member `name`, or another use (`*`).
fn reads_member(uses: &[(String, String)], local: &str, name: &str) -> bool {
    uses.iter()
        .any(|(used, member)| used == local && (member == "*" || member == name))
}

fn named(list: &[String], name: &str) -> bool {
    list.binary_search_by(|item| item.as_str().cmp(name))
        .is_ok()
}

/// A loaded file with probes: its recorded outline, its current outline,
/// and the functions of the recorded outline that the test file entered.
pub(super) struct Loaded<'s> {
    pub recorded: &'s Outline,
    pub current: Outline,
    pub entered: Vec<&'s OutlineBody>,
    /// True when the current outline differs from the recorded one.
    pub changed: bool,
}

/// The exported names under which the re-exports of `outline` forward
/// `name`.
fn forwarded_as<'o>(outline: &'o Outline, name: &str) -> impl Iterator<Item = &'o str> {
    let start = outline
        .forwards
        .partition_point(|(imported, _)| imported.as_str() < name);
    outline.forwards[start..]
        .iter()
        .take_while(move |(imported, _)| imported == name)
        .map(|(_, exported)| exported.as_str())
}

impl Loaded<'_> {
    /// True when the code of this file that the test file ran can read
    /// `name` directly, without a re-export.
    fn reads(&self, name: &str) -> bool {
        if self
            .entered
            .iter()
            .any(|body| body.loads || named(&body.reads, name))
        {
            return true;
        }
        [self.recorded, &self.current].into_iter().any(|outline| {
            outline.skeleton_loads
                || named(&outline.skeleton_reads, name)
                || outline.imports.iter().any(|(local, import)| {
                    if import.name == "*" {
                        return !is_builtin(&import.source)
                            && (reads_member(&outline.skeleton_namespaces, local, name)
                                || self
                                    .entered
                                    .iter()
                                    .any(|body| reads_member(&body.namespaces, local, name)));
                    }
                    import.name == name
                        && (named(&outline.skeleton_refs, local)
                            || self.entered.iter().any(|body| named(&body.refs, local)))
                })
        })
    }
}

/// True when a file without probes with the outline `test` reads export
/// `name` directly. Each part of the file counts as run.
fn test_reads(test: &Outline, name: &str) -> bool {
    test.skeleton_loads
        || named(&test.skeleton_reads, name)
        || test
            .bodies
            .iter()
            .any(|body| body.loads || named(&body.reads, name))
        || test.imports.iter().any(|(local, import)| {
            if import.name == "*" {
                return !is_builtin(&import.source)
                    && (reads_member(&test.skeleton_namespaces, local, name)
                        || test
                            .bodies
                            .iter()
                            .any(|body| reads_member(&body.namespaces, local, name)));
            }
            import.name == name
        })
}

/// Adds to `called` each member name that the module code of `outline` or
/// one of `bodies` calls on a module object: a namespace import of a
/// project module, or a held module object (see [`MEMBER_CALL`]).
fn add_calls<'o>(
    outline: &Outline,
    bodies: impl Iterator<Item = &'o OutlineBody>,
    called: &mut BTreeSet<String>,
) {
    let project_namespace = |local: &str| {
        outline
            .imports
            .get(local)
            .is_some_and(|import| import.name == "*" && !is_builtin(&import.source))
    };
    let mut add = |reads: &[String], namespaces: &[(String, String)]| {
        called.extend(
            reads
                .iter()
                .filter_map(|read| read.strip_prefix(MEMBER_CALL))
                .map(str::to_owned),
        );
        called.extend(namespaces.iter().filter_map(|(local, member)| {
            member
                .strip_prefix(MEMBER_CALL)
                .filter(|_| project_namespace(local))
                .map(str::to_owned)
        }));
    };
    add(&outline.skeleton_reads, &outline.skeleton_namespaces);
    for body in bodies {
        add(&body.reads, &body.namespaces);
    }
}

/// The first code that [`Readers::reader`] finds that can read an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reader<'l> {
    /// Code of the file at this path, or a file without an outline, which
    /// reads each export.
    File(&'l str),
    /// The export is named `then`, and a module runner awaits each module
    /// object.
    Then,
}

/// The code of one test file that can read an export. See the module docs.
pub(super) struct Readers<'s, 'l> {
    pub loaded: &'l [Loaded<'s>],
    /// The path of each file of `loaded`, in the same order.
    pub paths: &'l [&'l str],
    /// The test file and each reached script file without probes. The
    /// record does not show which of their code ran, so each part counts.
    pub unprobed: Vec<&'l str>,
    /// Gives the outline of a file on disk, or `None` when it has none.
    pub outline: &'l dyn Fn(&str) -> Option<Arc<Outline>>,
}

impl<'l> Readers<'_, 'l> {
    /// The first code that the test file runs and that can read export
    /// `name` of another module, or `None` when no such code exists.
    pub(super) fn reader(&self, name: &str) -> Option<Reader<'l>> {
        self.reader_from(name, &mut BTreeSet::new())
    }

    /// True when a function that the test file ran can read `name` through
    /// `this`. A call of a member of a module object (`ns.run()`,
    /// `actual.run()`, `(await import('./m')).run()`) gives the module
    /// object to the function as `this`. A call of a named import (`run()`)
    /// gives no `this`: Vite and Babel call it as `(0, m.run)()`, and native
    /// modules give `undefined`.
    ///
    /// The function of a top-level declaration of `q` (see
    /// [`OutlineBody::binding`]) is the value of the export `q`, or of a name
    /// that a re-export forwards from `q`. Another function, such as a
    /// method, becomes the value of an export only through module code or
    /// through a mock property ([`Outline::opaque_exports`]). So a function
    /// that reads `this` counts only when code calls the name of its
    /// declaration as a member of a module object, or when code calls such a
    /// name that module code or a mock gives.
    fn this_reader(&self, name: &str) -> Option<&'l str> {
        let reads_name =
            |body: &OutlineBody| named(&body.this_reads, "*") || named(&body.this_reads, name);
        let mut users: Vec<(&'l str, &OutlineBody)> = Vec::new();
        let mut called: BTreeSet<String> = BTreeSet::new();
        let mut forwards: Vec<(String, String)> = Vec::new();
        let mut opaque: BTreeSet<String> = BTreeSet::new();
        let mut unprobed = Vec::new();
        for &path in &self.unprobed {
            let Some(outline) = (self.outline)(path) else {
                return Some(path);
            };
            unprobed.push((path, outline));
        }
        for (path, outline) in &unprobed {
            users.extend(
                outline
                    .bodies
                    .iter()
                    .filter(|body| reads_name(body))
                    .map(|body| (*path, body)),
            );
            add_calls(outline, outline.bodies.iter(), &mut called);
            forwards.extend(outline.forwards.iter().cloned());
            opaque.extend(outline.opaque_exports.iter().cloned());
        }
        for (&path, file) in self.paths.iter().zip(self.loaded) {
            users.extend(
                file.entered
                    .iter()
                    .copied()
                    .filter(|body| reads_name(body))
                    .map(|body| (path, body)),
            );
            for outline in [file.recorded, &file.current] {
                add_calls(outline, file.entered.iter().copied(), &mut called);
                forwards.extend(outline.forwards.iter().cloned());
                opaque.extend(outline.opaque_exports.iter().cloned());
            }
        }
        if users.is_empty() || called.is_empty() {
            return None;
        }
        // The names whose value a called name can be: the called names and
        // the names that re-exports forward as them.
        loop {
            let before = called.len();
            for (imported, exported) in &forwards {
                if called.contains(exported) {
                    called.insert(imported.clone());
                }
            }
            if called.len() == before {
                break;
            }
        }
        if opaque.contains("*") || called.iter().any(|called| opaque.contains(called)) {
            return users.first().map(|(path, _)| *path);
        }
        users
            .iter()
            .find(|(_, body)| {
                body.binding
                    .as_ref()
                    .is_some_and(|binding| called.contains(binding))
            })
            .map(|(path, _)| *path)
    }

    /// The first file that the test file runs and that has two or more
    /// `export * from` statements. Under Babel CommonJS each name of such a
    /// statement is a property that is not configurable, so a name that two
    /// of them give from two bindings makes the load throw. The rule does not
    /// resolve names, so it counts for each runner. A new or a removed export of any
    /// module can start or end such a clash, with no code that reads it.
    pub(super) fn star_merger(&self) -> Option<&'l str> {
        let many = |outline: &Outline| outline.star_exports >= 2;
        self.unprobed
            .iter()
            .copied()
            .find(|path| (self.outline)(path).is_none_or(|outline| many(&outline)))
            .or_else(|| {
                self.paths
                    .iter()
                    .zip(self.loaded)
                    .find(|(_, file)| many(file.recorded) || many(&file.current))
                    .map(|(path, _)| *path)
            })
    }

    /// [`Self::reader`] for one name of a re-export chain. A re-export that
    /// forwards `name` as `exported` changes only what `exported` gives, so
    /// it reads `name` when code can read `exported`. `seen` stops a cycle.
    fn reader_from(&self, name: &str, seen: &mut BTreeSet<String>) -> Option<Reader<'l>> {
        // A module runner awaits a module object, so a `then` export makes
        // each import of the module wait for it.
        if name == "then" {
            return Some(Reader::Then);
        }
        if !seen.insert(name.to_owned()) {
            return None;
        }
        if let Some(path) = self.this_reader(name) {
            return Some(Reader::File(path));
        }
        let mut forwarded: Vec<String> = Vec::new();
        for &path in &self.unprobed {
            let Some(outline) = (self.outline)(path) else {
                return Some(Reader::File(path));
            };
            if test_reads(&outline, name) {
                return Some(Reader::File(path));
            }
            forwarded.extend(forwarded_as(&outline, name).map(str::to_owned));
        }
        for (&path, file) in self.paths.iter().zip(self.loaded) {
            if file.reads(name) {
                return Some(Reader::File(path));
            }
            for outline in [file.recorded, &file.current] {
                forwarded.extend(forwarded_as(outline, name).map(str::to_owned));
            }
        }
        forwarded
            .iter()
            .find_map(|exported| self.reader_from(exported, seen))
    }
}
