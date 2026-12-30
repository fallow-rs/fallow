//! Parsing and extraction of `node_modules/.bin/<name>` and
//! `node_modules/<package>/...` paths from shell command arguments.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use super::{rebase_path, resolve, shell, strip_surrounding_quotes, tool_name};

/// The `.bin` directory segment on disk.
const BIN_DIR_SEGMENT: &str = "node_modules/.bin/";

/// Shells whose `-c` option runs an inline shell command string.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash"];

/// Commands that delete their path arguments. Such an argument does not use the
/// package that the path names.
const DELETE_COMMANDS: &[&str] = &["rm", "rmdir", "unlink", "rimraf"];

/// Maximum nesting depth for `sh -c "sh -c '...'"` scans.
const MAX_SHELL_C_DEPTH: usize = 4;

/// A parsed path inside a `node_modules` directory.
pub(super) enum NodeModulesPath<'a> {
    /// A binary shim under `node_modules/.bin/<name>`.
    Bin(NodeModulesBinPath<'a>),
    /// A direct file path under `node_modules/<package>/...` or
    /// `node_modules/@scope/<package>/...`.
    Package(NodeModulesPackagePath<'a>),
}

impl<'a> NodeModulesPath<'a> {
    /// Parse `path` as a `.bin` binary path or a direct package file path.
    ///
    /// `.bin` paths take precedence so they continue to resolve through
    /// binary-name and symlink lookup without ever crediting `.bin`.
    pub(super) fn parse(path: &'a str) -> Option<Self> {
        if let Some(bin) = NodeModulesBinPath::parse(path) {
            return Some(Self::Bin(bin));
        }
        NodeModulesPackagePath::parse(path).map(Self::Package)
    }
}

/// A path that names a file inside `node_modules/<package>/...` or
/// `node_modules/@scope/<package>/...`.
pub(super) struct NodeModulesPackagePath<'a> {
    /// Optional npm scope including the leading `@` (for example `@scope`).
    scope: Option<&'a str>,
    /// The package directory name (for example `typescript-native` or `pkg`).
    name: &'a str,
}

impl<'a> NodeModulesPackagePath<'a> {
    /// Parse `path`, or return `None` when it does not name a file inside a
    /// valid npm package under `node_modules`.
    pub(super) fn parse(path: &'a str) -> Option<Self> {
        let (base, after_nm) = split_package_dir_segment(path)?;
        if !is_valid_bin_base(base) || has_hidden_node_modules_dir(base) {
            return None;
        }
        let (scope, name, subpath) = split_package_and_subpath(after_nm)?;
        if !is_valid_package_parts(scope, name) || !is_valid_package_subpath(subpath) {
            return None;
        }
        Some(Self { scope, name })
    }

    /// Return the normalized npm package name (`<name>` or `@scope/<name>`).
    pub(super) fn package_name(&self) -> String {
        match self.scope {
            Some(scope) => format!("{scope}/{}", self.name),
            None => self.name.to_string(),
        }
    }
}

/// A path that names a binary in a `node_modules/.bin` directory.
pub(super) struct NodeModulesBinPath<'a> {
    /// The directory that holds `node_modules`, relative to the script root.
    pub(super) base: &'a str,
    /// The binary file name as written (for example `protoc-gen-ts_proto.cmd`).
    pub(super) raw_name: &'a str,
    /// The binary name without a Windows shim extension (`.cmd`, `.exe`,
    /// `.bat`, `.ps1`).
    pub(super) name: &'a str,
}

impl<'a> NodeModulesBinPath<'a> {
    /// Parse `path`, or return `None` when it does not name a `.bin` entry.
    pub(super) fn parse(path: &'a str) -> Option<Self> {
        let (base, raw_name) = split_bin_dir_segment(path)?;
        if !is_valid_bin_base(base) || !is_valid_bin_name(raw_name) {
            return None;
        }
        let name = strip_windows_bin_extension(raw_name);
        Some(Self {
            base,
            raw_name,
            name,
        })
    }

    /// Return the package that the `.bin` symlink of this directory points to.
    pub(super) fn linked_package(&self, root: &Path) -> Option<String> {
        if self.base.contains(['$', '`']) {
            return None;
        }
        let base = if self.base.contains('\\') {
            Cow::Owned(self.base.replace('\\', "/"))
        } else {
            Cow::Borrowed(self.base)
        };
        let bin_dir = root.join(base.as_ref()).join(BIN_DIR_SEGMENT);
        read_link_package(&bin_dir.join(self.raw_name)).or_else(|| {
            (self.raw_name != self.name)
                .then(|| read_link_package(&bin_dir.join(self.name)))
                .flatten()
        })
    }
}

fn read_link_package(link: &Path) -> Option<String> {
    let target = match std::fs::read_link(link) {
        Ok(target) => {
            crate::discover::project_read::record_traced_symlink(link);
            target
        }
        Err(error) => {
            if error.kind() == std::io::ErrorKind::NotFound {
                crate::discover::project_read::record_traced_missing(link);
            }
            return None;
        }
    };
    resolve::extract_package_from_bin_path(&target)
}

/// A pnpm shim can name a store or workspace path instead of the installed package.
pub(super) struct InstalledBin {
    pub(super) package: Option<String>,
    pub(super) shim_target: Option<PathBuf>,
}

/// Read the first installed command in workspace and project search order.
pub(super) fn installed_bin(roots: &[&Path], name: &str) -> Option<InstalledBin> {
    if !is_valid_bin_name(name) || name.contains(':') {
        return None;
    }
    let (path, metadata) = roots.iter().find_map(|root| {
        let path = root.join(BIN_DIR_SEGMENT).join(name);
        match path.symlink_metadata() {
            Ok(metadata) => Some((path, metadata)),
            Err(error) => {
                if error.kind() == std::io::ErrorKind::NotFound {
                    crate::discover::project_read::record_traced_missing(&path);
                }
                None
            }
        }
    })?;
    if metadata.is_symlink() {
        return Some(InstalledBin {
            package: read_link_package(&path),
            shim_target: None,
        });
    }
    if !metadata.is_file() {
        return None;
    }
    let bytes = fallow_io::read_guard::read_bytes_bounded_prechecked(&path, 64 * 1024).ok()?;
    crate::discover::project_read::record_traced_file_bytes(&path, &bytes);
    let shim = std::str::from_utf8(&bytes).ok()?;
    let target = shim
        .lines()
        .find_map(|line| line.strip_prefix("# cmd-shim-target="))
        .or_else(|| {
            // Older shims name the script only in the exec command.
            shim.lines().find_map(|line| {
                let exec = line.trim_start().strip_prefix("exec ")?;
                let (_, script) = exec.rsplit_once("\"$basedir/")?;
                let script = script.split_once('"')?.0;
                script.starts_with("../").then_some(script)
            })
        })?;
    Some(InstalledBin {
        package: resolve::extract_package_from_bin_path(Path::new(target)),
        shim_target: Some(path.parent()?.join(target)),
    })
}

/// Rebase a relative `node_modules/.bin/<name>` path against `dir`.
///
/// Absolute paths and shell-expanded prefixes (`$PWD/...`, `$(pwd)/...`) stay
/// unchanged because they do not resolve relative to `dir`.
pub(super) fn rebase_bin_path(dir: &str, path: &str) -> String {
    if is_non_relative_bin_path(path) {
        return path.to_string();
    }
    let normalized = if path.contains('\\') {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        Cow::Borrowed(path)
    };
    rebase_path(dir, normalized.as_ref())
}

fn is_non_relative_bin_path(path: &str) -> bool {
    path.starts_with(['/', '\\', '$', '`'])
        || matches!(
            path.as_bytes(),
            [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic()
        )
}

/// Split `path` around the rightmost `node_modules<sep>.bin<sep>` segment.
fn split_bin_dir_segment(path: &str) -> Option<(&str, &str)> {
    const NODE_MODULES: &str = "node_modules";
    for (start, _) in path.rmatch_indices(NODE_MODULES) {
        let base = &path[..start];
        if !base.is_empty() && !base.ends_with(['/', '\\']) {
            continue;
        }
        if let Some(name) = strip_dot_bin_prefix(&path[start + NODE_MODULES.len()..]) {
            return Some((base, name));
        }
    }
    None
}

/// Strip `<sep>.bin<sep>` from `rest` where `<sep>` is `/` or `\`.
fn strip_dot_bin_prefix(rest: &str) -> Option<&str> {
    let after_first_sep = rest.strip_prefix('/').or_else(|| rest.strip_prefix('\\'))?;
    let after_dot_bin = after_first_sep.strip_prefix(".bin")?;
    after_dot_bin
        .strip_prefix('/')
        .or_else(|| after_dot_bin.strip_prefix('\\'))
}

/// Return `true` when `base` can precede `node_modules/.bin/` as a path prefix.
///
/// Rejects URLs (`https://...`) and prose strings such as `check ./` while
/// allowing spaces inside rooted or relative directory paths (`./my app/`,
/// `C:\Program Files\app\`) and command substitutions (`$(git rev-parse
/// --show-toplevel)/`).
fn is_valid_bin_base(base: &str) -> bool {
    if base.contains("://") {
        return false;
    }
    if !base.contains(char::is_whitespace) {
        return true;
    }
    if (base.starts_with("$(") && base.ends_with(")/"))
        || (base.starts_with('`') && base.ends_with("`/"))
    {
        return true;
    }
    if !starts_with_path_prefix(base) {
        return false;
    }
    base.split(['/', '\\']).all(|segment| {
        !segment.starts_with(char::is_whitespace)
            && !segment.ends_with(char::is_whitespace)
            && !segment.contains(" .")
            && !segment.contains("\t.")
    })
}

fn starts_with_path_prefix(path: &str) -> bool {
    ["./", "../", ".\\", "..\\", "/", "\\"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
        || matches!(
            path.as_bytes(),
            [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic()
        )
}

/// Return `true` when `name` is a single literal binary file name.
///
/// Preserves non-ASCII binary names while excluding path separators, globs,
/// shell variables, quotes, and command delimiters.
fn is_valid_bin_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.chars().any(is_disallowed_bin_name_char)
}

const fn is_disallowed_bin_name_char(ch: char) -> bool {
    ch.is_control()
        || ch.is_whitespace()
        || matches!(
            ch,
            '/' | '\\'
                | '$'
                | '*'
                | '?'
                | '['
                | ']'
                | '{'
                | '}'
                | '('
                | ')'
                | '`'
                | '\''
                | '"'
                | ';'
                | '&'
                | '|'
                | '<'
                | '>'
                | '='
                | ','
        )
}

/// Strip a Windows `.bin` shim extension (`.cmd`, `.exe`, `.bat`, `.ps1`).
fn strip_windows_bin_extension(name: &str) -> &str {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return name;
    };
    if !stem.is_empty()
        && matches!(
            ext.to_ascii_lowercase().as_str(),
            "cmd" | "exe" | "bat" | "ps1"
        )
    {
        stem
    } else {
        name
    }
}

/// Split `path` around the rightmost `node_modules<sep>` segment.
pub(super) fn split_package_dir_segment(path: &str) -> Option<(&str, &str)> {
    const NODE_MODULES: &str = "node_modules";
    for (start, _) in path.rmatch_indices(NODE_MODULES) {
        let base = &path[..start];
        if !base.is_empty() && !base.ends_with(['/', '\\']) {
            continue;
        }
        let rest = &path[start + NODE_MODULES.len()..];
        if let Some(after_sep) = rest.strip_prefix('/').or_else(|| rest.strip_prefix('\\')) {
            return Some((base, after_sep));
        }
    }
    None
}

/// Return `true` when `base` enters a dot-directory directly under
/// `node_modules` (for example `node_modules/.pnpm/...`).
fn has_hidden_node_modules_dir(base: &str) -> bool {
    const NODE_MODULES: &str = "node_modules";
    base.match_indices(NODE_MODULES).any(|(start, _)| {
        let prefix = &base[..start];
        (prefix.is_empty() || prefix.ends_with(['/', '\\']))
            && base[start + NODE_MODULES.len()..]
                .strip_prefix(['/', '\\'])
                .is_some_and(|after| after.starts_with('.'))
    })
}

/// Split `path` at the first `/` or `\`.
fn split_first_path_segment(path: &str) -> Option<(&str, &str)> {
    let idx = path.find(['/', '\\'])?;
    Some((&path[..idx], &path[idx + 1..]))
}

/// Split the suffix after `node_modules/` into `(scope, package_name, subpath)`.
fn split_package_and_subpath(after_nm: &str) -> Option<(Option<&str>, &str, &str)> {
    let (first, rest) = split_first_path_segment(after_nm)?;
    if first.starts_with('@') {
        let (name, subpath) = split_first_path_segment(rest)?;
        Some((Some(first), name, subpath))
    } else {
        Some((None, first, rest))
    }
}

/// Return `true` when `segment` is a valid npm scope or package name segment.
///
/// Rejects dot-directories (`.bin`, `.pnpm`, `.vite`, `.cache`), double
/// underscores, globs, shell variables, whitespace, and non-package characters.
fn is_valid_npm_segment(segment: &str) -> bool {
    !segment.is_empty()
        && !segment.starts_with('.')
        && !segment.starts_with("__")
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && segment.bytes().any(|b| b.is_ascii_alphanumeric())
}

/// Return `true` when `(scope, name)` forms a valid npm package name.
fn is_valid_package_parts(scope: Option<&str>, name: &str) -> bool {
    if !is_valid_npm_segment(name) {
        return false;
    }
    match scope {
        Some(scope) => scope.strip_prefix('@').is_some_and(is_valid_npm_segment),
        None => name.bytes().any(|b| b.is_ascii_alphabetic()),
    }
}

/// Return `true` when `subpath` is a non-empty literal relative file path
/// inside a package directory without traversal segments, globs, or spaces.
fn is_valid_package_subpath(subpath: &str) -> bool {
    !subpath.is_empty()
        && subpath.split(['/', '\\']).all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && !segment.chars().any(is_disallowed_bin_name_char)
        })
}

/// Append entry paths from `entries` to `out`, omitting direct
/// `node_modules/<package>/...` paths that name dependency files rather than
/// project entry points.
pub(super) fn extend_non_package_entries(out: &mut Vec<String>, entries: &[String]) {
    out.extend(
        entries
            .iter()
            .filter(|path| NodeModulesPackagePath::parse(path).is_none())
            .cloned(),
    );
}

/// Extract a `node_modules/.bin/<name>` or `node_modules/<package>/...` path
/// from one decoded shell token.
///
/// Matches a direct path token (`./node_modules/.bin/tool`,
/// `node_modules/pkg/bin/cli.js`) and the value side of a `=` flag or
/// assignment (`--plugin=./node_modules/.bin/tool`,
/// `--require=./node_modules/pkg/register.js`, `BIN=./node_modules/.bin/tool`).
/// Rejects URLs (`https://example.org/?file=node_modules/...`) and tokens
/// whose prefix before `=` contains whitespace, such as a quoted prose string
/// `"example --plugin=./node_modules/.bin/tool"`.
fn bin_path_from_token(token: &str) -> Option<&str> {
    let token = strip_surrounding_quotes(token);
    if token.contains("://") {
        return None;
    }
    if let Some((prefix, value)) = token.rsplit_once('=')
        && !prefix.is_empty()
        && !prefix.contains(char::is_whitespace)
    {
        let value = strip_surrounding_quotes(value);
        if NodeModulesPath::parse(value).is_some() {
            return Some(value);
        }
    }
    NodeModulesPath::parse(token).map(|_| token)
}

/// Return `true` when the raw source word at `word.start` begins an unquoted
/// shell comment (`#`).
fn is_comment_word(segment: &str, word: &shell::ShellWord<'_>) -> bool {
    segment.as_bytes().get(word.start) == Some(&b'#')
}

/// Deduplicated collector that preserves insertion order in O(1) per entry.
#[derive(Default)]
struct BinPathCollector {
    seen: FxHashSet<String>,
    paths: Vec<String>,
}

impl BinPathCollector {
    fn push(&mut self, path: &str) {
        if !self.seen.contains(path) {
            let owned = path.to_string();
            self.seen.insert(owned.clone());
            self.paths.push(owned);
        }
    }

    fn finish(self) -> Vec<String> {
        self.paths
    }
}

/// Extract `node_modules/.bin/<name>` paths from a slice of decoded tokens
/// before `limit` (stopping at any unquoted `#` comment).
pub(super) fn token_range_bin_paths(
    segment: &str,
    words: &[shell::ShellWord<'_>],
    tokens: &[&str],
    range: std::ops::Range<usize>,
) -> Vec<String> {
    let mut collector = BinPathCollector::default();
    for i in range {
        if let Some(word) = words.get(i)
            && is_comment_word(segment, word)
        {
            break;
        }
        if let Some(&token) = tokens.get(i)
            && let Some(path) = bin_path_from_token(token)
        {
            collector.push(path);
        }
    }
    collector.finish()
}

/// Extract `node_modules/.bin/<name>` paths from tokens starting at `from` and
/// any unparsed segment tail after `words` (stopping at an unquoted `#`
/// comment).
pub(super) fn segment_suffix_bin_paths(
    segment: &str,
    words: &[shell::ShellWord<'_>],
    tokens: &[&str],
    from: usize,
) -> Vec<String> {
    let mut collector = BinPathCollector::default();
    let mut hit_comment = false;
    for (i, word) in words.iter().enumerate() {
        if is_comment_word(segment, word) {
            hit_comment = true;
            break;
        }
        if i >= from
            && let Some(path) = bin_path_from_token(tokens[i])
        {
            collector.push(path);
        }
    }
    if !hit_comment {
        collect_tail_bin_paths(segment, words, &mut collector);
    }
    collector.finish()
}

/// Extract all `node_modules/.bin/<name>` path arguments from one command
/// segment.
///
/// Scans decoded tokens (skipping `command_idx`, which is credited as the
/// command binary itself), unparsed segment tails after dynamic substitutions
/// such as `$(pwd)/node_modules/.bin/<name>`, and inline command strings
/// passed to `sh -c` / `bash -c` / `zsh -c` / `dash -c`.
pub(super) fn segment_bin_path_args(
    segment: &str,
    words: &[shell::ShellWord<'_>],
    tokens: &[&str],
    command_idx: Option<usize>,
) -> Vec<String> {
    if command_idx.is_some_and(|idx| deletes_arguments(tokens[idx])) {
        return Vec::new();
    }
    let mut collector = BinPathCollector::default();
    let comment_idx = words.iter().position(|word| is_comment_word(segment, word));
    let limit = comment_idx.unwrap_or(words.len());
    for (i, &token) in tokens[..limit].iter().enumerate() {
        if command_idx == Some(i) {
            continue;
        }
        if let Some(path) = bin_path_from_token(token) {
            collector.push(path);
        }
    }

    if comment_idx.is_none() {
        collect_tail_bin_paths(segment, words, &mut collector);
    }
    if let Some(idx) = command_idx
        && idx < limit
        && let Some(inline) = shell_c_command_or_tail(
            segment,
            &words[..limit],
            &tokens[..limit],
            idx,
            comment_idx.is_none(),
        )
    {
        collect_shell_c_bin_paths(inline.as_ref(), 0, &mut collector);
    }

    collector.finish()
}

fn deletes_arguments(command: &str) -> bool {
    DELETE_COMMANDS.contains(&tool_name(command))
}

/// Scan the portion of `segment` that `shell::split_words` stopped before (at
/// `$(...)` or backticks) for `node_modules/.bin/<name>` tokens.
fn collect_tail_bin_paths(
    segment: &str,
    words: &[shell::ShellWord<'_>],
    out: &mut BinPathCollector,
) {
    let tail = unparsed_tail(segment, words);
    if tail.is_empty() || !tail.contains("node_modules") {
        return;
    }
    for word in split_tail_words(tail) {
        if let Some(path) = bin_path_from_token(word) {
            out.push(path);
        }
    }
}

fn unparsed_tail<'a>(segment: &'a str, words: &[shell::ShellWord<'_>]) -> &'a str {
    let parsed_end = words.last().map_or(0, |word| word.end);
    segment[parsed_end..].trim_start()
}

/// Split a shell segment tail into whitespace-separated balanced words while
/// keeping quoted strings, `$(...)` substitutions, and backtick substitutions
/// intact. Stops at an unquoted `#` comment or an unbalanced word.
fn split_tail_words(source: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut rest = source.trim_start();
    while !rest.is_empty() && !rest.starts_with('#') {
        let Some(end) = tail_word_end(rest) else {
            break;
        };
        words.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    words
}

/// State machine for scanning one shell word in an unparsed segment tail.
#[derive(Default)]
struct TailWordScan {
    quote: Option<u8>,
    paren_depth: usize,
    in_backtick: bool,
}

impl TailWordScan {
    const fn is_balanced(&self) -> bool {
        self.quote.is_none() && self.paren_depth == 0 && !self.in_backtick
    }

    /// Consume one or two bytes at `i` and return the next byte index.
    fn step(&mut self, bytes: &[u8], i: usize) -> usize {
        let b = bytes[i];
        if self.in_backtick {
            return self.step_backtick(b, bytes.len(), i);
        }
        if b == b'\\' && self.quote == Some(b'"') {
            return (i + 2).min(bytes.len());
        }
        if b == b'\'' || b == b'"' {
            self.toggle_quote(b);
            return i + 1;
        }
        if self.quote != Some(b'\'') {
            return self.step_unquoted_or_double(bytes, i);
        }
        i + 1
    }

    fn step_backtick(&mut self, b: u8, len: usize, i: usize) -> usize {
        if b == b'\\' {
            return (i + 2).min(len);
        }
        if b == b'`' {
            self.in_backtick = false;
        }
        i + 1
    }

    fn toggle_quote(&mut self, b: u8) {
        if self.quote.is_none() {
            self.quote = Some(b);
        } else if self.quote == Some(b) {
            self.quote = None;
        }
    }

    fn step_unquoted_or_double(&mut self, bytes: &[u8], i: usize) -> usize {
        match bytes[i] {
            b'`' => {
                self.in_backtick = true;
                i + 1
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                self.paren_depth += 1;
                i + 2
            }
            b'(' if self.paren_depth > 0 => {
                self.paren_depth += 1;
                i + 1
            }
            b')' if self.paren_depth > 0 => {
                self.paren_depth -= 1;
                i + 1
            }
            _ => i + 1,
        }
    }
}

fn tail_word_end(source: &str) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut scan = TailWordScan::default();
    let mut i = 0;
    while i < bytes.len() {
        if scan.is_balanced() && bytes[i].is_ascii_whitespace() {
            return Some(i);
        }
        i = scan.step(bytes, i);
    }
    scan.is_balanced().then_some(bytes.len())
}

/// Return the inline command string of `sh -c <cmd>` (or `bash`, `zsh`,
/// `dash`), including combined short flags such as `-ec`, `-o pipefail -c`,
/// and double-quoted commands containing `$(...)` where `split_words` stopped
/// before the command word.
fn shell_c_command_or_tail<'a>(
    segment: &'a str,
    words: &[shell::ShellWord<'_>],
    tokens: &[&'a str],
    idx: usize,
    allow_tail: bool,
) -> Option<Cow<'a, str>> {
    if !SHELLS.contains(&tool_name(tokens[idx])) {
        return None;
    }
    let mut i = idx + 1;
    while let Some(&flag) = tokens.get(i) {
        if matches!(flag, "-o" | "+o") {
            i += 2;
        } else if is_c_flag(flag) {
            if let Some(&cmd) = tokens.get(i + 1) {
                return Some(Cow::Borrowed(cmd));
            }
            if !allow_tail {
                return None;
            }
            let raw = split_tail_words(unparsed_tail(segment, words))
                .into_iter()
                .next()?;
            return Some(decode_shell_c_word(raw));
        } else if flag.starts_with(['-', '+']) && flag != "--" {
            i += 1;
        } else {
            return None;
        }
    }
    None
}

/// Strip outer quotes and double-quote escapes from a `sh -c` word taken from
/// an unparsed segment tail.
fn decode_shell_c_word(raw: &str) -> Cow<'_, str> {
    if let Some(inner) = raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return Cow::Borrowed(inner);
    }
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return Cow::Borrowed(raw);
    };
    if !inner.contains('\\') {
        return Cow::Borrowed(inner);
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next()
        {
            if !matches!(next, '"' | '\\' | '$' | '`' | '\n') {
                out.push('\\');
            }
            if next != '\n' {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    Cow::Owned(out)
}

/// Return `true` when `flag` is `-c` or a short flag cluster containing `c`,
/// such as `-ec` or `-lc`.
fn is_c_flag(flag: &str) -> bool {
    flag.strip_prefix('-').is_some_and(|letters| {
        !letters.is_empty()
            && letters.bytes().all(|b| b.is_ascii_alphabetic())
            && letters.contains('c')
    })
}

/// Recursively scan a `sh -c` inline command string for `node_modules/.bin`
/// paths in both command and argument positions.
fn collect_shell_c_bin_paths(script: &str, depth: usize, out: &mut BinPathCollector) {
    if depth >= MAX_SHELL_C_DEPTH {
        return;
    }
    for segment in shell::split_shell_operators(script) {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        let expanded = shell::command_text(segment);
        let segment = expanded.as_ref();
        let words = shell::split_words(segment);
        let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
        let comment_idx = words.iter().position(|word| is_comment_word(segment, word));
        let limit = comment_idx.unwrap_or(words.len());
        let command_idx = shell::skip_initial_wrappers(&tokens[..limit], 0);
        if let Some(idx) = command_idx
            && deletes_arguments(tokens[idx])
        {
            // The command itself can be a `.bin` path, such as rimraf.
            if let Some(path) = bin_path_from_token(tokens[idx]) {
                out.push(path);
            }
            continue;
        }
        for &token in &tokens[..limit] {
            if let Some(path) = bin_path_from_token(token) {
                out.push(path);
            }
        }
        if comment_idx.is_none() {
            collect_tail_bin_paths(segment, &words, out);
        }
        if let Some(inner_idx) = command_idx
            && let Some(nested) = shell_c_command_or_tail(
                segment,
                &words[..limit],
                &tokens[..limit],
                inner_idx,
                comment_idx.is_none(),
            )
        {
            collect_shell_c_bin_paths(nested.as_ref(), depth + 1, out);
        }
    }
}

/// Normalize a script-extracted file path into a project-relative entry pattern.
///
/// `ws_prefix` is the workspace package's path relative to the project root
/// (empty string for root-level package.json scripts). `raw` is the path as it
/// appeared in the script (e.g., `./scripts/deploy.ts`, `scripts/deploy.ts`).
///
/// Returns `None` when:
/// - The path is absolute or escapes the project root. Parent segments may
///   resolve above the workspace package as long as they stay inside the
///   project root (e.g., `apps/api/../../top.ts` becomes `top.ts`).
///
/// Matches existing behaviour for `config_files` (workspace-prefix join) but
/// additionally normalizes `..` segments via [`Path::components`] so paths like
/// `apps/api/../shared/scripts/deploy.ts` collapse to `apps/shared/scripts/deploy.ts`
/// instead of being passed verbatim to globset (which does not normalize).
#[must_use]
pub fn normalize_script_entry_pattern(ws_prefix: &str, raw: &str) -> Option<String> {
    let trimmed = raw.trim_start_matches("./");
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return None;
    }
    let combined = if ws_prefix.is_empty() {
        trimmed.to_string()
    } else {
        format!("{}/{}", ws_prefix.trim_end_matches('/'), trimmed)
    };

    let mut stack: Vec<&str> = Vec::new();
    let mut segments = combined.split('/').peekable();
    while let Some(segment) = segments.next() {
        match segment {
            // A trailing slash is tolerated (`scripts/deploy/`), but an
            // internal empty segment means a doubled separator that is not
            // real path syntax (issue #2592: a jq filter's `//` operator
            // misclassified as a file path must not have it silently
            // collapsed into a single `/` here).
            "" if segments.peek().is_some() => return None,
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            other => stack.push(other),
        }
    }

    if stack.is_empty() {
        None
    } else {
        Some(stack.join("/"))
    }
}
