use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use fallow_types::discover::{EntryPoint, EntryPointSource};

use super::dockerfile_paths::DockerfilePaths;
use super::entry_points::{EntryProbe, resolve_script_entry_path};
use super::parse_scripts::{
    CommandRefContext, ScriptFileRefs, collect_rebased, extract_script_file_refs_with_modules,
    looks_like_script_file,
};
use crate::scripts::shell_helpers::{
    heredoc_delimiter, script_file_commands, without_shell_comment,
};
use crate::scripts::{DeclaredScriptCall, MAX_SCRIPT_EXPANSIONS, MAX_SCRIPT_INDIRECTION_DEPTH};

/// The Dockerfile instructions that run a command.
const DOCKERFILE_COMMANDS: &[&str] = &["RUN ", "CMD ", "ENTRYPOINT "];

/// Discover entry points from infrastructure config files (Dockerfile, Procfile, fly.toml).
///
/// These files reference source files as entry points for processes that run outside
/// the main JS/TS build pipeline (workers, migrations, cron jobs, etc.).
pub fn discover_infrastructure_entry_points(
    root: &Path,
    context: CommandRefContext<'_>,
) -> Vec<EntryPoint> {
    let _span = tracing::info_span!("discover_infrastructure_entry_points").entered();
    let file_refs = collect_infrastructure_file_refs(root, context);

    if file_refs.paths.is_empty() {
        return Vec::new();
    }

    let entries = resolve_infrastructure_file_refs(root, &file_refs);
    log_infrastructure_entries(&entries);
    entries
}

/// The syntax of an infrastructure file.
#[derive(Clone, Copy)]
enum InfrastructureFormat {
    Dockerfile,
    Procfile,
    FlyToml,
}

/// Call `read` with the content of each infrastructure file of the project,
/// one file at a time.
fn read_infrastructure_files(root: &Path, mut read: impl FnMut(InfrastructureFormat, &str)) {
    for content in read_dockerfiles(root) {
        read(InfrastructureFormat::Dockerfile, &content);
    }
    if let Some(content) = super::project_read::read_project_file(root, &root.join("Procfile")) {
        read(InfrastructureFormat::Procfile, &content);
    }
    for entry in super::project_read::read_project_dir(root, root)
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if (name_str == "fly.toml" || (name_str.starts_with("fly.") && name_str.ends_with(".toml")))
            && let Some(content) = super::project_read::read_project_file(root, &entry.path())
        {
            read(InfrastructureFormat::FlyToml, &content);
        }
    }
}

/// The content of each Dockerfile in the infrastructure directories.
fn read_dockerfiles(root: &Path) -> impl Iterator<Item = String> {
    infrastructure_search_dirs(root)
        .into_iter()
        .flat_map(move |dir| {
            super::project_read::read_project_dir(root, &dir)
                .into_iter()
                .flatten()
                .flatten()
        })
        .filter(|entry| is_dockerfile(&entry.file_name().to_string_lossy()))
        .filter_map(move |entry| super::project_read::read_project_file(root, &entry.path()))
}

/// Call `read` with the commands of each infrastructure file of the project,
/// once for each project directory in which commands of the file start.
pub fn read_infrastructure_commands(root: &Path, mut read: impl FnMut(&str, &[String])) {
    read_infrastructure_files(root, |format, content| {
        let commands: Vec<String> = match format {
            InfrastructureFormat::Dockerfile => {
                let mut commands: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for command in dockerfile_instructions(root, content, DOCKERFILE_COMMANDS) {
                    commands.entry(command.dir).or_default().push(command.text);
                }
                for (dir, commands) in &commands {
                    read(dir, commands);
                }
                return;
            }
            InfrastructureFormat::Procfile => {
                procfile_commands(content).map(str::to_string).collect()
            }
            InfrastructureFormat::FlyToml => fly_toml_commands(content)
                .into_iter()
                .map(|command| command.text)
                .collect(),
        };
        read("", &commands);
    });
}

fn collect_infrastructure_file_refs(root: &Path, context: CommandRefContext<'_>) -> ScriptFileRefs {
    let mut file_refs = ScriptFileRefs::default();
    let words = CommandRefContext {
        ignored: context.ignored,
        scripts: &context.scripts.with_own_budget(),
    };
    read_infrastructure_files(root, |format, content| {
        file_refs.append(match format {
            InfrastructureFormat::Dockerfile => {
                extract_dockerfile_file_refs(root, content, context, words)
            }
            InfrastructureFormat::Procfile => extract_procfile_file_refs(content, context),
            InfrastructureFormat::FlyToml => extract_fly_toml_file_refs(content, context, words),
        });
    });
    file_refs
}

fn infrastructure_search_dirs(root: &Path) -> Vec<PathBuf> {
    // The root needs no probe. A probe reads the listing of the parent folder,
    // and a shared listing of the temp folder can predate a test project in it.
    std::iter::once(root.to_path_buf())
        .chain(
            ["config", "docker", "deploy", ".docker"]
                .iter()
                .map(|d| root.join(d))
                .filter(|d| super::project_read::is_probed_dir(d)),
        )
        .collect()
}

/// Resolve the file references of the infrastructure commands. Only a module
/// that a script runtime runs can name a directory with an index file.
fn resolve_infrastructure_file_refs(root: &Path, file_refs: &ScriptFileRefs) -> Vec<EntryPoint> {
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut entries: Vec<EntryPoint> = file_refs
        .paths
        .iter()
        .filter_map(|file_ref| {
            let probe = if file_refs.modules.contains(file_ref) {
                EntryProbe::ScriptModule
            } else {
                EntryProbe::ScriptPath
            };
            resolve_script_entry_path(
                root,
                file_ref,
                &canonical_root,
                EntryPointSource::InfrastructureConfig,
                probe,
            )
        })
        .collect();

    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries.dedup_by(|a, b| a.path == b.path);
    entries
}

fn log_infrastructure_entries(entries: &[EntryPoint]) {
    if !entries.is_empty() {
        tracing::info!(
            count = entries.len(),
            "infrastructure entry points discovered"
        );
    }
}

/// Check if a filename is a Dockerfile.
fn is_dockerfile(name: &str) -> bool {
    name == "Dockerfile"
        || (name.starts_with("Dockerfile.") && !name.ends_with(".dockerignore"))
        || name.ends_with(".Dockerfile")
}

/// Return `true` when any discovered Dockerfile under `root` runs a
/// production-only package install (`--prod`, `--production`, `--omit=dev`).
#[must_use]
pub fn has_production_only_install_dockerfile(root: &Path) -> bool {
    read_dockerfiles(root).any(|content| dockerfile_installs_production_only(root, &content))
}

/// Return `true` when any `RUN` instruction in `content` runs a production-only
/// package install.
fn dockerfile_installs_production_only(root: &Path, content: &str) -> bool {
    dockerfile_instructions(root, content, &["RUN "])
        .any(|cmd| crate::scripts::command_args::script_installs_production_only(&cmd.text))
}

/// Strip leading BuildKit `RUN` flags such as `--mount=type=cache,...`,
/// `--network=...`, or `--security=...`.
fn strip_dockerfile_run_flags(mut command: &str) -> &str {
    loop {
        let trimmed = command.trim_start();
        if let Some(rest) = trimmed
            .strip_prefix("--mount=")
            .or_else(|| trimmed.strip_prefix("--network="))
            .or_else(|| trimmed.strip_prefix("--security="))
        {
            command = rest
                .split_once(char::is_whitespace)
                .map_or("", |(_, tail)| tail);
        } else {
            return trimmed;
        }
    }
}

/// The command of a Dockerfile instruction or of a fly.toml key.
#[derive(Default)]
struct InfrastructureCommand {
    text: String,
    /// The words of an exec form without the reading of a shell. A script can
    /// take a file from its arguments in many ways (`shift`, `f="$1"`), and a
    /// program such as `env` can start the shell. The file references of the
    /// words count too, but not an install, which can be in a comment.
    words: Option<String>,
    /// Whether the text is the script of a here-document.
    is_heredoc: bool,
    /// The project directory in which the command starts. Empty for the
    /// project root.
    dir: String,
}

impl InfrastructureCommand {
    /// The command of an exec form (`["cmd", "arg"]`).
    fn from_exec_form(form: &str) -> Self {
        let words = exec_form_words(form);
        let is_script_only = shell_script(&words).is_some_and(|(_, args)| args.is_empty());
        let text = parse_exec_form(form);
        let words = Some(exec_words(form).join(" "));
        Self {
            words: words.filter(|words| !is_script_only && *words != text),
            text,
            ..Self::default()
        }
    }

    /// This command with project paths for its container paths, when it starts
    /// in the project directory `dir`.
    fn started_in(&self, dir: &str, paths: &DockerfilePaths<'_>) -> Self {
        Self {
            text: if self.is_heredoc {
                paths.localize_lines(&self.text, dir)
            } else {
                paths.localize(&self.text, dir)
            },
            words: self.words.as_ref().map(|text| paths.localize(text, dir)),
            is_heredoc: self.is_heredoc,
            dir: dir.to_string(),
        }
    }

    /// `text`, and then `words`.
    fn texts(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.text.as_str()).chain(self.words.as_deref())
    }
}

/// The instructions whose here-documents are the content of files.
const DOCKERFILE_FILE_INSTRUCTIONS: &[&str] = &["COPY ", "ADD "];

/// Extract normalized commands from Dockerfile instructions matching `keywords`.
///
/// Joins `\` line continuations, strips BuildKit `RUN` flags, and decodes JSON
/// exec form (`["cmd", "arg"]`). The here-document of `RUN <<EOF` is a script,
/// and any other here-document is data.
///
/// A command that starts in a subdirectory of the project comes twice. The first
/// one starts in the project root, because the image can hold other files than
/// the `COPY` instructions tell.
fn dockerfile_instructions<'a>(
    root: &'a Path,
    content: &'a str,
    keywords: &'a [&'a str],
) -> impl Iterator<Item = InfrastructureCommand> + 'a {
    let lines: Vec<&'a str> = content.lines().collect();
    let mut i = 0;
    let mut paths = DockerfilePaths::new(root);
    std::iter::from_fn(move || {
        let command = next_dockerfile_command(&lines, &mut i, &mut paths, keywords)?;
        let dir = paths.start_dir();
        let moved = (!dir.is_empty()).then(|| command.started_in(&dir, &paths));
        Some(std::iter::once(command.started_in("", &paths)).chain(moved))
    })
    .flatten()
}

/// The next command from line `i`. `paths` follows the instructions before it.
fn next_dockerfile_command(
    lines: &[&str],
    i: &mut usize,
    paths: &mut DockerfilePaths<'_>,
    keywords: &[&str],
) -> Option<InfrastructureCommand> {
    while *i < lines.len() {
        let line = lines[*i].trim();
        if let Some(start) = strip_dockerfile_keywords(line, &["FROM "]) {
            paths.from(&join_dockerfile_lines(start, lines, i));
            continue;
        }
        if let Some(start) = strip_dockerfile_keywords(line, &["WORKDIR "]) {
            paths.workdir(&join_dockerfile_lines(start, lines, i));
            continue;
        }
        let command = strip_dockerfile_keywords(line, keywords);
        let Some(start) =
            command.or_else(|| strip_dockerfile_keywords(line, DOCKERFILE_FILE_INSTRUCTIONS))
        else {
            *i += 1;
            continue;
        };
        let text = join_dockerfile_lines(start, lines, i);
        let body = skip_heredocs(&text, lines, i);
        if command.is_none() {
            paths.copy(&text);
            continue;
        }
        let text = strip_dockerfile_run_flags(text.trim());
        let script = body.filter(|_| runs_heredoc(text));
        if text.starts_with('[') {
            return Some(InfrastructureCommand::from_exec_form(text));
        }
        return Some(InfrastructureCommand {
            is_heredoc: script.is_some(),
            text: script.map_or_else(
                || without_shell_comment(text).to_string(),
                |script| script_text(&script.join("\n")),
            ),
            ..InfrastructureCommand::default()
        });
    }
    None
}

/// The instruction that starts with `start` at line `i`, with the lines that
/// continue it. `i` moves to the line after it.
fn join_dockerfile_lines(start: &str, lines: &[&str], i: &mut usize) -> String {
    let mut text = start.to_string();
    *i += 1;
    while text.ends_with('\\') {
        text.pop();
        // Docker drops a comment line between the lines of a command.
        while lines
            .get(*i)
            .is_some_and(|line| line.trim_start().starts_with('#'))
        {
            *i += 1;
        }
        let Some(line) = lines.get(*i) else { break };
        text.push(' ');
        text.push_str(line.trim());
        *i += 1;
    }
    text
}

/// Move `i` after the here-documents that `text` opens, and return the lines of
/// the first one. A here-document without its end word is not one.
fn skip_heredocs<'a>(text: &str, lines: &[&'a str], i: &mut usize) -> Option<Vec<&'a str>> {
    let mut first = None;
    let mut rest = text;
    while let Some(word) = heredoc_delimiter(rest) {
        let body = lines.get(*i..)?;
        let end = body.iter().position(|line| line.trim() == word)?;
        first.get_or_insert_with(|| body[..end].to_vec());
        *i += end + 1;
        rest = &rest[rest.find("<<")? + "<<".len()..];
    }
    first
}

/// Whether `command` runs its here-document as a shell script: `<<EOF`,
/// `bash <<EOF` or `<<EOF bash`.
fn runs_heredoc(command: &str) -> bool {
    let program = without_heredoc(command);
    let mut words = program.split_whitespace();
    words.next().is_none_or(is_shell) && words.all(|word| word.starts_with('-'))
}

/// `line` without the `<<EOF` that opens a here-document.
fn without_heredoc(line: &str) -> String {
    let (Some(word), Some(start)) = (heredoc_delimiter(line), line.find("<<")) else {
        return line.to_string();
    };
    let end = line[start..].find(&word).map(|at| start + at + word.len());
    let rest = end.map_or("", |end| line[end..].trim_start_matches(['\'', '"']));
    format!("{}{rest}", &line[..start])
}

fn is_shell(program: &str) -> bool {
    let name = program.rsplit('/').next().unwrap_or_default();
    matches!(name, "sh" | "bash" | "zsh" | "dash" | "ash")
}

/// The commands of a shell script, without its comments and the text of its
/// here-documents. The result has no `<<EOF`, so a reader does not take the
/// commands after it for the text.
fn script_text(script: &str) -> String {
    let lines: Vec<String> = script_file_commands(script)
        .iter()
        .map(|line| without_heredoc(line))
        .collect();
    lines.join("\n")
}

/// Extract file path references from Dockerfile RUN/CMD/ENTRYPOINT instructions.
///
/// Handles both shell form (`CMD node file.js`) and exec form (`CMD ["node", "file.js"]`).
/// Multi-line commands with `\` continuation are joined. `words` is the context of
/// [`InfrastructureCommand::words`].
fn extract_dockerfile_file_refs(
    root: &Path,
    content: &str,
    context: CommandRefContext<'_>,
    words: CommandRefContext<'_>,
) -> ScriptFileRefs {
    let mut refs = ScriptFileRefs::default();
    for command in dockerfile_instructions(root, content, DOCKERFILE_COMMANDS) {
        // `analyze_ci_scripts` follows each `cd` of a script and finds its files.
        if command.is_heredoc {
            continue;
        }
        for (text, context) in command.texts().zip([context, words]) {
            let context = CommandRefContext {
                ignored: context.ignored,
                scripts: &context.scripts.in_dir(&command.dir),
            };
            collect_rebased(&command.dir, &mut refs, |refs| {
                refs.append(extract_script_file_refs_with_modules(text, context));
                refs.extend(extract_flag_value_file_refs(text, context), false);
            });
        }
    }
    refs
}

/// Extract file path references from flag values like `--alias:name=./path.ts`.
///
/// Build tools (esbuild, webpack, etc.) use flag values that reference source files.
/// This extracts paths from `--key=value` patterns where the value looks like a source file.
/// A segment that calls a declared package.json script
/// (`npm run gen -- --input=src/a.ts`) resolves to the command it runs first,
/// so `ignoreCommandEntries` applies to the command of the script body.
fn extract_flag_value_file_refs(command: &str, context: CommandRefContext<'_>) -> Vec<String> {
    let mut refs = Vec::new();
    let mut expansions = 0;
    collect_flag_value_file_refs(command, context, 0, &mut expansions, &mut refs);
    refs
}

fn collect_flag_value_file_refs(
    command: &str,
    context: CommandRefContext<'_>,
    depth: usize,
    expansions: &mut usize,
    refs: &mut Vec<String>,
) {
    for segment in command.split(&['&', '|', ';'][..]) {
        let tokens: Vec<&str> = segment.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        match crate::scripts::declared_script_call(&tokens, context.scripts) {
            Some(DeclaredScriptCall::NoFileRefs) => continue,
            Some(DeclaredScriptCall::Command(body)) => {
                if depth < MAX_SCRIPT_INDIRECTION_DEPTH && *expansions < MAX_SCRIPT_EXPANSIONS {
                    *expansions += 1;
                    collect_flag_value_file_refs(&body, context, depth + 1, expansions, refs);
                }
                continue;
            }
            Some(DeclaredScriptCall::InPackages(commands)) => {
                for command in &commands {
                    if depth >= MAX_SCRIPT_INDIRECTION_DEPTH || *expansions >= MAX_SCRIPT_EXPANSIONS
                    {
                        break;
                    }
                    *expansions += 1;
                    let scripts = context.scripts.for_package_command(command);
                    let mut package_refs = Vec::new();
                    collect_flag_value_file_refs(
                        &command.command,
                        CommandRefContext {
                            ignored: context.ignored,
                            scripts: &scripts,
                        },
                        depth + 1,
                        expansions,
                        &mut package_refs,
                    );
                    refs.extend(
                        package_refs
                            .iter()
                            .map(|path| crate::scripts::rebase_path(&command.dir, path)),
                    );
                }
                continue;
            }
            Some(DeclaredScriptCall::UnknownBody) | None => {}
        }
        let invoked = crate::scripts::invoked_command(&tokens, 0, context.scripts);
        if let Some(invoked) = &invoked
            && (context.ignored.contains(tokens[invoked.index]) || invoked.runs_in_other_packages())
        {
            continue;
        }
        // A script runtime gives its flag values to no file, except the
        // modules that its loading flags name. `extract_script_file_refs_with_modules`
        // reads those (issue #3967).
        let binary = invoked
            .as_ref()
            .map_or(tokens[0], |invoked| tokens[invoked.index]);
        if crate::scripts::is_script_runtime(binary) {
            continue;
        }
        for token in tokens {
            if !token.starts_with('-') {
                continue;
            }
            if let Some((_key, value)) = token.split_once('=')
                && looks_like_script_file(value)
                && !crate::scripts::is_glob(value)
            {
                refs.extend(match &invoked {
                    Some(invoked) => invoked.file_refs(value),
                    None => vec![value.to_string()],
                });
            }
        }
    }
}

/// Strip a matching Dockerfile instruction keyword and return the rest.
fn strip_dockerfile_keywords<'a>(line: &'a str, keywords: &[&str]) -> Option<&'a str> {
    for keyword in keywords {
        // `get` returns `None` when the keyword length falls inside a
        // multi-byte character, so non-ASCII lines cannot panic here.
        if let Some(prefix) = line.get(..keyword.len())
            && prefix.eq_ignore_ascii_case(keyword)
        {
            return Some(&line[keyword.len()..]);
        }
    }
    None
}

/// Parse Docker/TOML exec form `["cmd", "arg1", "arg2"]` into a shell-like command string.
///
/// The process gets each word as it is, so a word with a space or a shell
/// operator is quoted. A shell with a `-c` option (`["sh", "-c", "a && b"]`)
/// gives the command that it runs, with the words after it as `$0`, `$1` and
/// so on.
fn parse_exec_form(s: &str) -> String {
    let words = exec_form_words(s);
    if let Some((command, args)) = shell_script(&words) {
        return with_positional_args(&script_text(command), args);
    }
    exec_text(&words)
}

fn exec_form_words(form: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(form.trim()).unwrap_or_else(|_| exec_words(form))
}

/// `words` as one shell command.
fn exec_text(words: &[String]) -> String {
    let words: Vec<String> = words
        .iter()
        .map(|word| {
            if word.contains(|ch: char| ch.is_whitespace() || "&|;<>`'\"".contains(ch)) {
                crate::scripts::quote_word(word)
            } else {
                word.clone()
            }
        })
        .collect();
    words.join(" ")
}

/// The script of `sh -c <script>` and the words after it.
fn shell_script(words: &[String]) -> Option<(&str, &[String])> {
    if !is_shell(words.first()?) {
        return None;
    }
    let mut index = 1;
    let mut has_script = false;
    while let Some(option) = words.get(index).filter(|word| word.starts_with(['-', '+'])) {
        index += 1;
        if !option.starts_with("--") {
            has_script |= option.contains('c');
            // `-o` takes the name of an option (`-eo pipefail`).
            index += usize::from(option.ends_with('o'));
        }
    }
    let script = words.get(index).filter(|_| has_script)?;
    Some((script, &words[index + 1..]))
}

/// The longest script that the positional parameters can give.
const MAX_SCRIPT_BYTES: usize = 64 * 1024;

/// `script` with the positional parameters of `sh -c` replaced. The first of
/// `args` is `$0`, and `$@` holds the others. As in a shell, single quotes
/// keep a parameter, and the text of an argument is not read again. The script
/// can also read an argument in a form that is not resolved here (`shift`,
/// `${!n}`, `file="$1"`), so an argument without a use follows the script as a
/// word. A script that becomes too long keeps its parameters.
fn with_positional_args(script: &str, args: &[String]) -> String {
    if args.is_empty() {
        return script.to_string();
    }
    let mut out = String::new();
    let mut is_used = vec![false; args.len()];
    let (mut single, mut double) = (false, false);
    let mut rest = script;
    while let Some(ch) = rest.chars().next() {
        if out.len() > MAX_SCRIPT_BYTES {
            return with_words(script.to_string(), args.iter().skip(1));
        }
        let mut len = ch.len_utf8();
        match ch {
            '\\' if !single => {
                len += rest[len..].chars().next().map_or(0, char::len_utf8);
                out.push_str(&rest[..len]);
            }
            '"' if !single && !double && quoted_parameter(rest, args).is_some() => {
                if let Some((range, end)) = quoted_parameter(rest, args) {
                    is_used[range.clone()].fill(!sets_variable(&out));
                    let values = &args[range];
                    push_words(&mut out, values.iter().map(String::as_str));
                    len = end;
                }
            }
            '$' if !single => match parameter(rest, args) {
                Some((range, end)) => {
                    len = end;
                    is_used[range.clone()].fill(!sets_variable(&out));
                    let values = &args[range];
                    if double {
                        push_in_double_quotes(&mut out, values);
                    } else {
                        push_words(
                            &mut out,
                            values.iter().flat_map(|arg| arg.split_whitespace()),
                        );
                    }
                }
                None => out.push(ch),
            },
            _ => {
                single ^= ch == '\'' && !double;
                double ^= ch == '"' && !single;
                out.push(ch);
            }
        }
        rest = &rest[len..];
    }
    // `$0` is a name more often than an argument.
    let reads_name = ["${0", "=$0", "=\"$0"]
        .iter()
        .any(|form| script.contains(form));
    let first = usize::from(!reads_name);
    let unused = args.iter().zip(is_used).skip(first);
    with_words(
        out,
        unused.filter_map(|(arg, is_used)| (!is_used).then_some(arg)),
    )
}

/// `script` with each of `words` after it, up to a fixed length.
fn with_words<'a>(mut script: String, words: impl Iterator<Item = &'a String>) -> String {
    for word in words {
        if script.len() + word.len() > MAX_SCRIPT_BYTES {
            continue;
        }
        script.push(' ');
        script.push_str(&crate::scripts::quote_word(word));
    }
    script
}

/// Whether the next text of `script` is the value of a shell variable
/// (`file="$1"`). The script can use that variable as an argument.
fn sets_variable(script: &str) -> bool {
    let word = script
        .rsplit(|ch: char| ch.is_whitespace() || ";&|(".contains(ch))
        .next()
        .unwrap_or_default();
    word.trim_end_matches('"')
        .strip_suffix('=')
        .is_some_and(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
}

/// The arguments that a parameter at the start of `text` names (`$1`, `${10}`,
/// `$@`), and its length.
fn parameter(text: &str, args: &[String]) -> Option<(Range<usize>, usize)> {
    let body = text.strip_prefix('$')?;
    let (name, len) = match body.strip_prefix('{') {
        Some(body) => {
            let end = body.find('}')?;
            // `${1:?message}` and `${1:-default}` give an argument that has text.
            let name = &body[..end];
            let digits = name.bytes().take_while(u8::is_ascii_digit).count();
            let has_default = [":?", ":-", "?", "-"]
                .iter()
                .any(|form| name[digits..].starts_with(form));
            let index: Option<usize> = name[..digits].parse().ok();
            let has_text = index
                .and_then(|index| args.get(index))
                .is_some_and(|arg| !arg.is_empty());
            let name = if has_default && has_text {
                &name[..digits]
            } else {
                name
            };
            (name, end + "${}".len())
        }
        None => (body.get(..1)?, "$1".len()),
    };
    if matches!(name, "@" | "*") {
        return Some((1..args.len(), len));
    }
    let digits = !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit());
    let index: usize = name.parse().ok().filter(|_| digits)?;
    let range = if index < args.len() {
        index..index + 1
    } else {
        0..0
    };
    Some((range, len))
}

/// As [`parameter`], for a parameter with its own double quotes (`"$@"`).
fn quoted_parameter(text: &str, args: &[String]) -> Option<(Range<usize>, usize)> {
    let (range, len) = parameter(text.strip_prefix('"')?, args)?;
    let end = len + 1;
    text[end..].starts_with('"').then_some((range, end + 1))
}

fn push_words<'a>(out: &mut String, words: impl Iterator<Item = &'a str>) {
    let words: Vec<String> = words.map(crate::scripts::quote_word).collect();
    out.push_str(&words.join(" "));
}

fn push_in_double_quotes(out: &mut String, values: &[String]) {
    for ch in values.join(" ").chars() {
        if matches!(ch, '"' | '$' | '`' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
}

/// The words of an exec form that is not valid JSON, such as a TOML array
/// with single quotes. A comma inside quotes does not split a word.
fn exec_words(s: &str) -> Vec<String> {
    let inner = s.trim().trim_start_matches('[').trim_end_matches(']');
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut current = String::new();
    for ch in inner.chars() {
        match ch {
            '"' | '\'' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                let t = current.trim().to_string();
                if !t.is_empty() {
                    parts.push(t);
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let t = current.trim().to_string();
    if !t.is_empty() {
        parts.push(t);
    }
    parts
}

/// Extract file path references from a Procfile.
fn extract_procfile_file_refs(content: &str, context: CommandRefContext<'_>) -> ScriptFileRefs {
    let mut refs = ScriptFileRefs::default();
    for command in procfile_commands(content) {
        refs.append(extract_script_file_refs_with_modules(command, context));
    }
    refs
}

/// The commands of a Procfile. Format: `process_type: command`
fn procfile_commands(content: &str) -> impl Iterator<Item = &str> {
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| Some(line.split_once(':')?.1.trim()))
        .map(without_shell_comment)
}

/// Extract file path references from fly.toml.
fn extract_fly_toml_file_refs(
    content: &str,
    context: CommandRefContext<'_>,
    words: CommandRefContext<'_>,
) -> ScriptFileRefs {
    let mut refs = ScriptFileRefs::default();
    for command in fly_toml_commands(content) {
        for (text, context) in command.texts().zip([context, words]) {
            refs.append(extract_script_file_refs_with_modules(text, context));
        }
    }
    refs
}

/// The commands of a fly.toml: `release_command`, `cmd` at any level, and all
/// keys under `[processes]`. The variables of `[env]` and `[build.args]` are data.
fn fly_toml_commands(content: &str) -> Vec<InfrastructureCommand> {
    let mut commands = Vec::new();
    let mut in_processes_section = false;
    let mut in_data_section = false;

    for line in content.lines() {
        // A comment of TOML has the form of a shell comment.
        let line = without_shell_comment(line.trim()).trim_end();
        if line.starts_with('[') {
            let section = line.trim_start_matches('[').split(']').next();
            let section = section
                .unwrap_or_default()
                .replace(['"', '\'', ' ', '\t'], "");
            let section = section.as_str();
            in_processes_section = section == "processes";
            in_data_section = matches!(section, "env" | "build.args");
            continue;
        }

        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            let value = value.trim().trim_matches('"').trim_matches('\'');

            let is_command = matches!(key, "release_command" | "cmd") && !in_data_section;
            if is_command || in_processes_section {
                commands.push(if value.starts_with('[') {
                    InfrastructureCommand::from_exec_form(value)
                } else {
                    InfrastructureCommand {
                        text: without_shell_comment(value).to_string(),
                        ..InfrastructureCommand::default()
                    }
                });
            }
        }
    }

    commands
}

#[cfg(test)]
#[path = "infrastructure_unicode_span_oracle.rs"]
mod unicode_span_oracle;

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_dockerfile_file_refs(content: &str, context: CommandRefContext<'_>) -> Vec<String> {
        super::extract_dockerfile_file_refs(Path::new("absent"), content, context, context).paths
    }

    fn extract_procfile_file_refs(content: &str, context: CommandRefContext<'_>) -> Vec<String> {
        super::extract_procfile_file_refs(content, context).paths
    }

    fn extract_fly_toml_file_refs(content: &str, context: CommandRefContext<'_>) -> Vec<String> {
        super::extract_fly_toml_file_refs(content, context, context).paths
    }

    /// A Procfile or a Dockerfile that links out of the project is not read.
    #[test]
    #[cfg(unix)]
    fn infrastructure_files_that_link_out_of_the_project_are_not_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(root.join("src/server.js"), "").expect("write");
        std::fs::write(outside.join("Procfile"), "web: node src/server.js\n").expect("write");
        std::fs::write(outside.join("Dockerfile"), "CMD node src/server.js\n").expect("write");
        std::os::unix::fs::symlink(outside.join("Procfile"), root.join("Procfile")).expect("link");
        std::os::unix::fs::symlink(&outside, root.join("docker")).expect("link");

        assert!(discover_infrastructure_entry_points(&root, CommandRefContext::NONE).is_empty());
    }

    #[test]
    fn dockerfile_detection() {
        assert!(is_dockerfile("Dockerfile"));
        assert!(is_dockerfile("Dockerfile.worker"));
        assert!(is_dockerfile("Dockerfile.dev"));
        assert!(is_dockerfile("app.Dockerfile"));
        assert!(!is_dockerfile("Dockerfile.dockerignore"));
        assert!(!is_dockerfile("README.md"));
        assert!(!is_dockerfile("docker-compose.yml"));
    }

    #[test]
    fn dockerfile_cmd_exec_form() {
        let refs = extract_dockerfile_file_refs(
            r#"CMD ["node", "scripts/server.js"]"#,
            CommandRefContext::NONE,
        );
        assert_eq!(refs, vec!["scripts/server.js"]);
    }

    #[test]
    fn dockerfile_entrypoint_exec_form() {
        let refs = extract_dockerfile_file_refs(
            r#"ENTRYPOINT ["node", "src/index.ts"]"#,
            CommandRefContext::NONE,
        );
        assert_eq!(refs, vec!["src/index.ts"]);
    }

    #[test]
    fn dockerfile_run_esbuild() {
        let refs = extract_dockerfile_file_refs(
            "RUN npx esbuild src/server/jobs/worker.ts --outfile=dist-worker/worker.mjs --bundle",
            CommandRefContext::NONE,
        );
        assert_eq!(
            refs,
            vec!["src/server/jobs/worker.ts", "dist-worker/worker.mjs"]
        );
    }

    #[test]
    fn dockerfile_multiline_run() {
        let refs = extract_dockerfile_file_refs(
            "RUN node \\\n  scripts/db-migrate.mjs \\\n  --verbose",
            CommandRefContext::NONE,
        );
        assert_eq!(refs, vec!["scripts/db-migrate.mjs"]);
    }

    #[test]
    fn dockerfile_skips_comments_and_other_instructions() {
        let content =
            "FROM node:20\n# This is a comment\nCOPY . .\nRUN node scripts/seed.ts\nEXPOSE 3000";
        let refs = extract_dockerfile_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["scripts/seed.ts"]);
    }

    #[test]
    fn dockerfile_case_insensitive() {
        let refs =
            extract_dockerfile_file_refs("run node scripts/migrate.ts", CommandRefContext::NONE);
        assert_eq!(refs, vec!["scripts/migrate.ts"]);
    }

    #[test]
    fn dockerfile_non_ascii_after_short_prefix_does_not_panic() {
        // Regression for #2896: a multi-byte char that straddles the keyword
        // length must not split a UTF-8 boundary.
        let content = "      \\'あいうえお\\',\nRUN node scripts/seed.ts\nCMDé\nRUNあ";
        let refs = extract_dockerfile_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["scripts/seed.ts"]);
    }

    #[test]
    fn dockerfile_no_file_refs() {
        let content = "FROM node:20\nRUN npm install\nRUN npm run build\nCMD [\"npm\", \"start\"]";
        let refs = extract_dockerfile_file_refs(content, CommandRefContext::NONE);
        assert!(refs.is_empty());
    }

    #[test]
    fn procfile_with_comments() {
        let refs = extract_procfile_file_refs(
            "# comment\nweb: node src/index.ts",
            CommandRefContext::NONE,
        );
        assert_eq!(refs, vec!["src/index.ts"]);
    }

    #[test]
    fn procfile_empty() {
        let refs = extract_procfile_file_refs("", CommandRefContext::NONE);
        assert!(refs.is_empty());
    }

    #[test]
    fn fly_toml_process_commands() {
        let content = "[processes]\nweb = \"node dist/server.js\"\nworker = \"node src/worker.ts\"";
        let refs = extract_fly_toml_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["dist/server.js", "src/worker.ts"]);
    }

    #[test]
    fn fly_toml_cmd() {
        let refs =
            extract_fly_toml_file_refs(r#"cmd = "node src/index.js""#, CommandRefContext::NONE);
        assert_eq!(refs, vec!["src/index.js"]);
    }

    #[test]
    fn fly_toml_ignores_non_process_keys() {
        let refs = extract_fly_toml_file_refs(r#"app = "my-app""#, CommandRefContext::NONE);
        assert!(refs.is_empty());
    }

    #[test]
    fn fly_toml_comments_and_sections() {
        let content = "# deploy config\n[deploy]\nrelease_command = \"node scripts/migrate.mjs\"";
        let refs = extract_fly_toml_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["scripts/migrate.mjs"]);
    }

    #[test]
    fn exec_form_with_commas_in_args() {
        assert_eq!(
            parse_exec_form(r#"["node", "--require=a,b", "server.js"]"#),
            "node --require=a,b server.js"
        );
    }

    #[test]
    fn fly_toml_exec_form_array() {
        let content = r#"cmd = ["node", "src/index.js"]"#;
        let refs = extract_fly_toml_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["src/index.js"]);
    }

    #[test]
    fn fly_toml_section_switching() {
        let content =
            "[processes]\nworker = \"node src/worker.ts\"\n[env]\nNODE_ENV = \"production\"";
        let refs = extract_fly_toml_file_refs(content, CommandRefContext::NONE);
        assert_eq!(refs, vec!["src/worker.ts"]);
    }

    #[test]
    fn dockerfile_runtime_loader_values_after_equals_stay_refs() {
        let mut refs = extract_dockerfile_file_refs(
            "RUN node --import=./app/instrument.mjs app/server.js\n\
             CMD [\"node\", \"--require=./app/setup.js\", \"app/worker.js\"]\n",
            CommandRefContext::NONE,
        );
        refs.sort();
        refs.dedup();
        assert_eq!(
            refs,
            vec![
                "./app/instrument.mjs",
                "./app/setup.js",
                "app/server.js",
                "app/worker.js"
            ]
        );
    }

    #[test]
    fn flag_value_file_refs_alias() {
        let refs = extract_flag_value_file_refs(
            "esbuild --alias:helper=./src/helper.ts app.js",
            CommandRefContext::NONE,
        );
        assert_eq!(refs, vec!["./src/helper.ts"]);
    }

    #[test]
    fn flag_value_file_refs_no_flags() {
        let refs = extract_flag_value_file_refs("node src/server.js", CommandRefContext::NONE);
        assert!(refs.is_empty(), "non-flag tokens should not match");
    }

    #[test]
    fn flag_value_file_refs_flag_without_file() {
        let refs = extract_flag_value_file_refs(
            "node --max-old-space-size=4096 server.js",
            CommandRefContext::NONE,
        );
        assert!(
            refs.is_empty(),
            "flag values that are not file paths should not match"
        );
    }

    #[test]
    fn exec_form_empty() {
        assert_eq!(parse_exec_form("[]"), "");
    }

    #[test]
    fn exec_form_single_quotes() {
        assert_eq!(parse_exec_form("['node', 'server.js']"), "node server.js");
    }

    mod integration {
        use super::*;

        #[test]
        fn discovers_dockerfile_cmd_entry_point() {
            let dir = tempfile::tempdir().expect("create temp dir");
            let src = dir.path().join("src");
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join("server.ts"), "export const s = 1;").unwrap();

            let dockerfile = "FROM node:20\nCOPY . .\nCMD node src/server.ts";
            std::fs::write(dir.path().join("Dockerfile"), dockerfile).unwrap();

            let entries = discover_infrastructure_entry_points(dir.path(), CommandRefContext::NONE);
            assert_eq!(entries.len(), 1);
            assert!(entries[0].path.ends_with("src/server.ts"));
            assert!(matches!(
                entries[0].source,
                EntryPointSource::InfrastructureConfig
            ));
        }

        #[test]
        fn discovers_procfile_entry_points() {
            let dir = tempfile::tempdir().expect("create temp dir");
            std::fs::write(dir.path().join("server.js"), "// server").unwrap();
            std::fs::write(dir.path().join("worker.js"), "// worker").unwrap();

            let procfile = "web: node server.js\nworker: node worker.js";
            std::fs::write(dir.path().join("Procfile"), procfile).unwrap();

            let entries = discover_infrastructure_entry_points(dir.path(), CommandRefContext::NONE);
            assert_eq!(entries.len(), 2);

            let paths: Vec<String> = entries
                .iter()
                .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
                .collect();
            assert!(paths.contains(&"server.js".to_string()));
            assert!(paths.contains(&"worker.js".to_string()));
        }

        #[test]
        fn no_infrastructure_files_returns_empty() {
            let dir = tempfile::tempdir().expect("create temp dir");
            let entries = discover_infrastructure_entry_points(dir.path(), CommandRefContext::NONE);
            assert!(entries.is_empty());
        }

        #[test]
        fn discovers_variant_dockerfile_names() {
            let dir = tempfile::tempdir().expect("create temp dir");
            let scripts = dir.path().join("scripts");
            std::fs::create_dir_all(&scripts).unwrap();
            std::fs::write(scripts.join("migrate.ts"), "// migrate").unwrap();

            let dockerfile = "FROM node:20\nRUN node scripts/migrate.ts";
            std::fs::write(dir.path().join("Dockerfile.worker"), dockerfile).unwrap();

            let entries = discover_infrastructure_entry_points(dir.path(), CommandRefContext::NONE);
            assert_eq!(entries.len(), 1);
            assert!(entries[0].path.ends_with("scripts/migrate.ts"));
        }

        #[test]
        fn detects_production_only_install_in_dockerfile() {
            let dir = tempfile::tempdir().expect("create temp dir");
            std::fs::write(dir.path().join("Dockerfile"), "FROM node:22\nRUN npm ci\n").unwrap();
            assert!(!has_production_only_install_dockerfile(dir.path()));

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM node:22\nRUN --mount=type=cache,id=pnpm,target=/pnpm/store \\\n  pnpm install --frozen-lockfile --prod\n",
            )
            .unwrap();
            assert!(has_production_only_install_dockerfile(dir.path()));

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM oven/bun:1\nRUN [\"bun\", \"install\", \"--production\"]\n",
            )
            .unwrap();
            assert!(has_production_only_install_dockerfile(dir.path()));

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM node:22\nRUN --mount=type=cache,target=/root/.npm [\"npm\",\"ci\",\"--omit=dev\"]\n",
            )
            .unwrap();
            assert!(has_production_only_install_dockerfile(dir.path()));

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM node:22\nRUN corepack pnpm -w install --prod\n",
            )
            .unwrap();
            assert!(has_production_only_install_dockerfile(dir.path()));

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM node:22\nRUN sh -c 'npm ci --omit=dev'\n",
            )
            .unwrap();
            assert!(has_production_only_install_dockerfile(dir.path()));
        }

        #[test]
        fn deduplicates_entry_points() {
            let dir = tempfile::tempdir().expect("create temp dir");
            std::fs::write(dir.path().join("server.js"), "// server").unwrap();

            std::fs::write(
                dir.path().join("Dockerfile"),
                "FROM node:20\nCMD node server.js",
            )
            .unwrap();
            std::fs::write(dir.path().join("Procfile"), "web: node server.js").unwrap();

            let entries = discover_infrastructure_entry_points(dir.path(), CommandRefContext::NONE);
            assert_eq!(
                entries.len(),
                1,
                "duplicate entry points should be deduplicated"
            );
        }
    }
}
