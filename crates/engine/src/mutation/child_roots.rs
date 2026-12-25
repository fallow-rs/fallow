//! The source files that a test file names only in its text, for example in
//! the script of a `bun -e` child or in the CLI path of a `node` child.
//!
//! A child process can load a source file that no static import of the test
//! file reaches. The plan treats each such path as a root of the test file,
//! so the dry run runs the test file and the child coverage of the runner
//! counts the hits of the child for the test (#6028).
//!
//! The scan reads the text of the test file without its comments, because a
//! child loads no path of a comment (#7197). Each run of path characters that
//! holds a `/` or `\` or ends with a source extension is a path. The scan
//! skips a path that is the specifier of an import, a re-export, a
//! `require()` or a mock of the test file, because the test process itself
//! loads or replaces that module. A path resolves only to a module of the
//! graph, so the scan reads no other file.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use fallow_types::discover::FileId;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::layout::Layout;
use crate::graph::ModuleGraph;
use crate::source::ModuleInfo;

/// The extensions that a module specifier without an extension can have.
const SOURCE_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// The source extension of a TypeScript file for each JavaScript extension
/// that an ESM specifier of TypeScript source uses (`./a.js` for `a.ts`).
const SCRIPT_TO_TYPESCRIPT: &[(&str, &[&str])] = &[
    ("js", &["ts", "tsx"]),
    ("jsx", &["tsx"]),
    ("mjs", &["mts"]),
    ("cjs", &["cts"]),
];

/// The graph modules that each test file of `tests` names in its text,
/// without the test file. A test file with no such module has no entry.
pub(super) fn child_roots(
    graph: &ModuleGraph,
    root: &Path,
    tests: &FxHashSet<FileId>,
    modules: &FxHashMap<FileId, &ModuleInfo>,
) -> FxHashMap<FileId, Vec<FileId>> {
    if tests.is_empty() {
        return FxHashMap::default();
    }
    let paths: FxHashMap<&Path, FileId> = graph
        .modules()
        .iter()
        .map(|node| (dunce::simplified(&node.path), node.file_id))
        .collect();
    let names = module_names(paths.keys().copied());
    let mut tests: Vec<FileId> = tests.iter().copied().collect();
    tests.sort_unstable_by_key(|test| test.0);
    tests
        .par_iter()
        .filter_map(|&test| {
            let path = dunce::simplified(&graph.module(test)?.path);
            let text = std::fs::read_to_string(path).ok()?;
            let mut specifiers = own_specifiers(modules.get(&test).copied());
            let is_candidate = |token: &str, specifiers: &FxHashSet<&str>| {
                !specifiers.contains(token) && names.contains(stem(token))
            };
            // Most tests name no candidate, so they need no parse.
            if !path_tokens(&text).any(|token| is_candidate(&token, &specifiers)) {
                return None;
            }
            let text = without_comments(path, &text);
            specifiers.extend(mock_specifiers(&text));
            let tokens: FxHashSet<Cow<'_, str>> = path_tokens(&text)
                .filter(|token| is_candidate(token, &specifiers))
                .collect();
            if tokens.is_empty() {
                return None;
            }
            let bases = bases(path, root);
            let mut targets: Vec<FileId> = tokens
                .iter()
                .flat_map(|token| resolve(token, &bases, &paths))
                .filter(|&target| target != test)
                .collect();
            targets.sort_unstable_by_key(|target| target.0);
            targets.dedup();
            (!targets.is_empty()).then_some((test, targets))
        })
        .collect()
}

/// The code of `text` with a space in place of the hashbang line and of each
/// comment. A component file keeps only its script blocks. After a fatal
/// syntax error, only the comments before the error are known. The text stays
/// as it is when the parser does not support the file type.
fn without_comments<'a>(path: &Path, text: &'a str) -> Cow<'a, str> {
    let Some(layout) = Layout::from_path(&path.to_string_lossy()) else {
        return Cow::Borrowed(text);
    };
    let (code, kind) = layout.parse_view(text);
    let mut removed: Vec<(usize, usize)> =
        fallow_extract::parse_bounded_or_default(&code, kind.source_type(), |parsed| {
            let hashbang = parsed.program.hashbang.iter().map(|hashbang| hashbang.span);
            let comments = parsed.program.comments.iter().map(|comment| comment.span);
            hashbang
                .chain(comments)
                .map(|span| (span.start as usize, span.end as usize))
                .collect()
        });
    if removed.is_empty() {
        return code;
    }
    removed.sort_unstable();
    let mut kept = String::with_capacity(code.len());
    let mut position = 0;
    for (start, end) in removed {
        if start >= position {
            kept.push_str(&code[position..start]);
            kept.push(' ');
            position = end;
        }
    }
    kept.push_str(&code[position..]);
    Cow::Owned(kept)
}

/// The specifiers of the imports, re-exports, dynamic imports and `require()`
/// calls of a module. A `vi.mock` target is an import of the module too.
fn own_specifiers(module: Option<&ModuleInfo>) -> FxHashSet<&str> {
    let Some(module) = module else {
        return FxHashSet::default();
    };
    module
        .imports
        .iter()
        .map(|import| import.source.as_str())
        .chain(module.re_exports.iter().map(|item| item.source.as_str()))
        .chain(
            module
                .dynamic_imports
                .iter()
                .map(|item| item.source.as_str()),
        )
        .chain(module.require_calls.iter().map(|item| item.source.as_str()))
        .collect()
}

/// The string argument of each `mock(` and `Mock(` call in `text`, for
/// example `./a` of `vi.mock("./a", ...)` or of `jest.doMock('./a')`. The
/// graph resolves such a mock after extraction, so [`own_specifiers`] does
/// not hold it in each case.
fn mock_specifiers(text: &str) -> FxHashSet<&str> {
    ["mock(", "Mock("]
        .iter()
        .flat_map(|call| text.match_indices(call))
        .filter_map(|(start, call)| {
            let rest = text[start + call.len()..].trim_start();
            let quote = rest
                .chars()
                .next()
                .filter(|ch| matches!(ch, '"' | '\'' | '`'))?;
            let body = &rest[1..];
            body.find(quote).map(|end| &body[..end])
        })
        .collect()
}

/// The [`stem`] of the file name of each module, and the stem of the
/// directory name of each `index` module. A token whose stem is not in the
/// set names no module, so the scan skips it without a path lookup.
fn module_names<'a>(paths: impl Iterator<Item = &'a Path>) -> FxHashSet<&'a str> {
    let mut names = FxHashSet::default();
    for path in paths {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let file_stem = stem(name);
        names.insert(file_stem);
        if file_stem == "index"
            && let Some(dir) = path
                .parent()
                .and_then(Path::file_name)
                .and_then(|dir| dir.to_str())
        {
            names.insert(stem(dir));
        }
    }
    names
}

/// The last part of a path token up to its first `.`: `a` for `./src/a.js`.
fn stem(token: &str) -> &str {
    let name = token.rsplit('/').next().unwrap_or(token);
    name.split('.').next().unwrap_or(name)
}

/// The directory of the test file and each directory above it, up to and
/// including `root`. A child can run in any of them.
fn bases(test: &Path, root: &Path) -> Vec<PathBuf> {
    let root = dunce::simplified(root);
    let mut bases = Vec::new();
    let mut dir = test.parent();
    while let Some(current) = dir {
        if !current.starts_with(root) {
            break;
        }
        bases.push(current.to_path_buf());
        if current == root {
            break;
        }
        dir = current.parent();
    }
    bases
}

/// True for a byte of a relative file path in a string. A `\` separates
/// the parts of a Windows path, also in its escaped form `\\`.
const fn is_path_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'\\' | b'.' | b'_' | b'-' | b'@' | b'+')
}

/// The runs of path bytes in `text` that look like a relative file path:
/// the run holds a `/` or ends with a source extension. Each `\` becomes a
/// `/`, so the path parts of a Windows path stay together.
fn path_tokens(text: &str) -> impl Iterator<Item = Cow<'_, str>> {
    text.split(|ch: char| !ch.is_ascii() || !is_path_byte(ch as u8))
        .map(|token| {
            if token.contains('\\') {
                Cow::Owned(token.replace('\\', "/"))
            } else {
                Cow::Borrowed(token)
            }
        })
        .map(|token| match token {
            Cow::Borrowed(token) => Cow::Borrowed(token.trim_start_matches('/')),
            Cow::Owned(token) => Cow::Owned(token.trim_start_matches('/').to_owned()),
        })
        .filter(|token| {
            !token.is_empty()
                && (token.contains('/') || extension(token).is_some_and(is_source_extension))
        })
}

fn extension(token: &str) -> Option<&str> {
    let name = token.rsplit('/').next().unwrap_or(token);
    name.rsplit_once('.').map(|(_, extension)| extension)
}

fn is_source_extension(extension: &str) -> bool {
    SOURCE_EXTENSIONS.contains(&extension)
}

/// The graph modules that `token` names from each of `bases`: the path as
/// it is, the path with a source extension, the `index` file of the path as
/// a directory, or the TypeScript file of a JavaScript path. A child can run
/// in any base, so each base that gives a module counts.
fn resolve(token: &str, bases: &[PathBuf], paths: &FxHashMap<&Path, FileId>) -> Vec<FileId> {
    bases
        .iter()
        .filter_map(|base| resolve_from(&normalize(&base.join(token))?, paths))
        .collect()
}

/// The graph module that the normalized `path` names. See [`resolve`].
fn resolve_from(path: &Path, paths: &FxHashMap<&Path, FileId>) -> Option<FileId> {
    let found = |candidate: &Path| paths.get(candidate).copied();
    found(path)
        .or_else(|| {
            SOURCE_EXTENSIONS.iter().find_map(|extension| {
                let mut with = path.as_os_str().to_owned();
                with.push(".");
                with.push(extension);
                found(Path::new(&with))
            })
        })
        .or_else(|| {
            SOURCE_EXTENSIONS
                .iter()
                .find_map(|extension| found(&path.join(format!("index.{extension}"))))
        })
        .or_else(|| {
            let current = path.extension()?.to_str()?;
            let (_, typescript) = SCRIPT_TO_TYPESCRIPT
                .iter()
                .find(|(script, _)| *script == current)?;
            typescript
                .iter()
                .find_map(|extension| found(&path.with_extension(extension)))
        })
}

/// `path` without `.` and `..` parts, or `None` when a `..` part leaves the
/// file system root.
fn normalize(path: &Path) -> Option<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            other => normalized.push(other),
        }
    }
    Some(normalized)
}

#[cfg(test)]
mod tests {
    use super::{mock_specifiers, path_tokens, stem};

    #[test]
    fn a_mock_call_gives_its_specifier() {
        let text = "vi.mock(\"./a\", () => ({}));\njest.doMock( '../b' );\nvi.mock(name);";
        let mut specifiers: Vec<&str> = mock_specifiers(text).into_iter().collect();
        specifiers.sort_unstable();
        assert_eq!(specifiers, ["../b", "./a"]);
    }

    #[test]
    fn a_path_token_holds_a_slash_or_ends_with_a_source_extension() {
        let text = r#"spawn("bun", ["-e", 'import { a } from "./src/a"']); run(`${dir}/cli.ts`, process.execPath, "x.json", main.js, "src\\bin\\cli.js")"#;
        let tokens: Vec<String> = path_tokens(text).map(String::from).collect();
        assert_eq!(tokens, ["./src/a", "cli.ts", "main.js", "src//bin//cli.js"]);
    }

    #[test]
    fn the_stem_ends_at_the_first_dot_of_the_last_part() {
        assert_eq!(stem("./src/cli.v1"), "cli");
        assert_eq!(stem("src/a.test.ts"), "a");
    }
}
