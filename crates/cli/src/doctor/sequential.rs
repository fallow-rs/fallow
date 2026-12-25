//! Warn when project scripts or CI jobs run multiple fallow analysis commands
//! in sequence for the same scope instead of a single-pass `fallow` or
//! `fallow audit` run.

use std::path::Path;
use std::sync::OnceLock;

use fallow_config::yaml::YamlNode;
use fallow_output::{DoctorCheck, DoctorCheckCategory, DoctorCheckId, DoctorCheckStatus};

use super::commands::{
    is_fallow_launcher, read, shell_words, skip_package_runner, skip_shell_prefixes, unquote_word,
};

const GITHUB_WORKFLOWS_DIR: &str = ".github/workflows";
const GITLAB_CI_FILE: &str = ".gitlab-ci.yml";

/// GitLab CI top-level keywords that are not job definitions.
const GITLAB_RESERVED_KEYS: &[&str] = &[
    "after_script",
    "before_script",
    "cache",
    "default",
    "image",
    "include",
    "services",
    "spec",
    "stages",
    "variables",
    "workflow",
];

/// Effective execution scope of one fallow analysis invocation. Two invocations
/// only combine into a sequential warning when they share the same scope.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct RunScope {
    working_dir: String,
    root: Option<String>,
    config: Option<String>,
    workspace: Vec<String>,
    changed_workspaces: Option<String>,
    changed_since: Option<String>,
    production: bool,
}

type ScopeBuckets = Vec<(RunScope, Vec<&'static str>)>;

/// Saved state for a shell `if`/`elif`/`else`/`fi` control-flow block so
/// mutually exclusive branches take the maximum branch rather than summing.
struct BranchFrame {
    base: ScopeBuckets,
    base_cd_epoch: usize,
    branches: Vec<ScopeBuckets>,
}

/// Inspect `package.json` scripts and CI workflow files for sequential core
/// analysis invocations within the same run scope.
pub(super) fn check_sequential_invocations(root: &Path, checks: &mut Vec<DoctorCheck>) {
    check_package_json_scripts(root, checks);
    check_github_workflows(root, checks);
    check_gitlab_ci(root, checks);
}

fn check_package_json_scripts(root: &Path, checks: &mut Vec<DoctorCheck>) {
    let Some(text) = read(root, "package.json") else {
        return;
    };
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let Some(scripts) = parsed.get("scripts").and_then(serde_json::Value::as_object) else {
        return;
    };
    let mut entries: Vec<(&str, &str)> = scripts
        .iter()
        .filter_map(|(name, value)| value.as_str().map(|script| (name.as_str(), script)))
        .collect();
    entries.sort_unstable_by_key(|(name, _)| *name);

    for (name, script) in entries {
        for (_, invocations) in extract_scoped_invocations(script, "") {
            if invocations.len() >= 2 {
                push_warning(
                    checks,
                    &format!("package.json (scripts.{name})"),
                    &invocations,
                );
            }
        }
    }
}

fn check_github_workflows(root: &Path, checks: &mut Vec<DoctorCheck>) {
    let workflows_dir = root.join(GITHUB_WORKFLOWS_DIR);
    if fallow_io::path_guard::outside_link(root, &workflows_dir).is_some() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(&workflows_dir) else {
        return;
    };
    let mut filenames: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let is_yaml = Path::new(&name).extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("yml") || ext.eq_ignore_ascii_case("yaml")
            });
            is_yaml.then_some(name)
        })
        .collect();
    filenames.sort_unstable();

    for name in filenames {
        let rel_path = format!("{GITHUB_WORKFLOWS_DIR}/{name}");
        let Some(text) = read(root, &rel_path) else {
            continue;
        };
        let Ok(doc) = fallow_config::yaml::parse(&text) else {
            continue;
        };
        let Some(jobs) = doc.root().get("jobs").and_then(YamlNode::as_mapping) else {
            continue;
        };
        for (job_key, job_val) in jobs.iter() {
            let Some(job_name) = job_key.as_str() else {
                continue;
            };
            let Some(steps) = job_val.get("steps").and_then(YamlNode::as_sequence) else {
                continue;
            };
            check_github_job_steps(&rel_path, job_name, steps, checks);
        }
    }
}

fn check_github_job_steps<'a>(
    rel_path: &str,
    job_name: &str,
    steps: impl Iterator<Item = YamlNode<'a>>,
    checks: &mut Vec<DoctorCheck>,
) {
    // Group steps by normalized `if:` condition and `RunScope` so mutually
    // exclusive branches or distinct scopes (different `--root`, `--workspace`,
    // `working-directory`, etc.) do not combine into a false warning.
    let mut buckets: Vec<(String, RunScope, Vec<&'static str>)> = Vec::new();
    for step in steps {
        let Some(run_script) = step.get("run").and_then(YamlNode::as_str) else {
            continue;
        };
        let working_dir = step
            .get("working-directory")
            .and_then(YamlNode::as_str)
            .map_or("", str::trim);
        let scoped = extract_scoped_invocations(run_script, working_dir);
        if scoped.is_empty() {
            continue;
        }
        let condition = normalize_github_if(step.get("if").and_then(YamlNode::scalar_text));
        for (scope, invocations) in scoped {
            if let Some((_, _, list)) = buckets
                .iter_mut()
                .find(|(cond, existing_scope, _)| cond == &condition && existing_scope == &scope)
            {
                list.extend(invocations);
            } else {
                buckets.push((condition.clone(), scope, invocations));
            }
        }
    }

    for (_, _, invocations) in buckets {
        if invocations.len() >= 2 {
            push_warning(
                checks,
                &format!("{rel_path} (job '{job_name}')"),
                &invocations,
            );
        }
    }
}

/// Normalize a GitHub Actions `if:` expression. Empty, `always()`, `success()`,
/// and `!cancelled()` all execute on a normal run and map to the same bucket.
fn normalize_github_if(raw: Option<&str>) -> String {
    let Some(text) = raw else {
        return String::new();
    };
    let trimmed = text.trim();
    let unwrapped = trimmed
        .strip_prefix("${{")
        .and_then(|rest| rest.strip_suffix("}}"))
        .map_or(trimmed, str::trim);
    if unwrapped.is_empty()
        || unwrapped.eq_ignore_ascii_case("always()")
        || unwrapped.eq_ignore_ascii_case("success()")
        || unwrapped.eq_ignore_ascii_case("!cancelled()")
    {
        String::new()
    } else {
        unwrapped.to_owned()
    }
}

fn check_gitlab_ci(root: &Path, checks: &mut Vec<DoctorCheck>) {
    let Some(text) = read(root, GITLAB_CI_FILE) else {
        return;
    };
    let Ok(doc) = fallow_config::yaml::parse(&text) else {
        return;
    };
    let Some(top) = doc.root().as_mapping() else {
        return;
    };

    for (job_key, job_val) in top.iter() {
        let Some(job_name) = job_key.as_str() else {
            continue;
        };
        if job_name.starts_with('.') || GITLAB_RESERVED_KEYS.contains(&job_name) {
            continue;
        }
        let Some(script_node) = job_val.get("script") else {
            continue;
        };
        let mut scripts = Vec::new();
        collect_script_strings(script_node, &mut scripts);
        if scripts.is_empty() {
            continue;
        }
        let combined = scripts.join("\n");
        for (_, invocations) in extract_scoped_invocations(&combined, "") {
            if invocations.len() >= 2 {
                push_warning(
                    checks,
                    &format!("{GITLAB_CI_FILE} (job '{job_name}')"),
                    &invocations,
                );
            }
        }
    }
}

fn collect_script_strings<'a>(node: YamlNode<'a>, out: &mut Vec<&'a str>) {
    if let Some(text) = node.as_str() {
        out.push(text);
    } else if let Some(items) = node.as_sequence() {
        for item in items {
            collect_script_strings(item, out);
        }
    }
}

fn push_warning(checks: &mut Vec<DoctorCheck>, location: &str, invocations: &[&'static str]) {
    let summary = invocations.join(", ");
    let count = invocations.len();
    let message = format!(
        "{location}: runs {count} fallow analysis commands in sequence ({summary}). \
         Consider replacing them with one single-pass `fallow` run (or `fallow audit` for changed-scope PR checks) \
         so the codebase is parsed and indexed once."
    );
    checks.push(DoctorCheck {
        id: DoctorCheckId::SequentialInvocations,
        category: DoctorCheckCategory::Configuration,
        status: DoctorCheckStatus::Warn,
        required: false,
        message: fallow_types::display_text::display_text(&message).into_owned(),
        remediation: None,
    });
}

/// Extract core analysis invocations grouped by [`RunScope`], respecting
/// multi-line quotes, heredoc bodies, `cd` directory changes, and mutually
/// exclusive `if`/`elif`/`else`/`fi` shell branches.
fn extract_scoped_invocations(script: &str, base_working_dir: &str) -> ScopeBuckets {
    let commands = scan_shell_commands(script);
    let mut current: ScopeBuckets = Vec::new();
    let mut cd_epoch: usize = 0;
    let mut frames: Vec<BranchFrame> = Vec::new();

    for raw_command in commands {
        let trimmed = raw_command.trim();
        if trimmed.is_empty() {
            continue;
        }
        let words = shell_words(trimmed);
        let mut idx = 0;
        while let Some(&(_, word)) = words.get(idx) {
            match word {
                "if" => {
                    frames.push(BranchFrame {
                        base: current.clone(),
                        base_cd_epoch: cd_epoch,
                        branches: Vec::new(),
                    });
                    idx += 1;
                }
                "elif" | "else" => {
                    if let Some(frame) = frames.last_mut() {
                        frame
                            .branches
                            .push(std::mem::replace(&mut current, frame.base.clone()));
                        cd_epoch = frame.base_cd_epoch;
                    }
                    idx += 1;
                }
                "fi" => {
                    if let Some(mut frame) = frames.pop() {
                        frame.branches.push(current);
                        current = merge_exclusive_branches(frame.branches);
                    }
                    idx += 1;
                }
                "then" | "do" | "done" => {
                    idx += 1;
                }
                _ => break,
            }
        }
        let Some(&(start_offset, first_word)) = words.get(idx) else {
            continue;
        };
        let remaining = &trimmed[start_offset..];
        if matches!(unquote_word(first_word), "cd" | "pushd" | "popd") {
            cd_epoch += 1;
            continue;
        }
        if let Some((scope, label)) =
            classify_core_analysis_command(remaining, base_working_dir, cd_epoch)
        {
            record_invocation(&mut current, scope, label);
        }
    }

    while let Some(mut frame) = frames.pop() {
        frame.branches.push(current);
        current = merge_exclusive_branches(frame.branches);
    }

    current
}

fn record_invocation(buckets: &mut ScopeBuckets, scope: RunScope, label: &'static str) {
    if let Some((_, list)) = buckets.iter_mut().find(|(existing, _)| *existing == scope) {
        list.push(label);
    } else {
        buckets.push((scope, vec![label]));
    }
}

/// Merge mutually exclusive `if`/`elif`/`else` branches by keeping the longest
/// invocation sequence per [`RunScope`] rather than summing across branches.
fn merge_exclusive_branches(branches: Vec<ScopeBuckets>) -> ScopeBuckets {
    let mut merged: ScopeBuckets = Vec::new();
    for branch in branches {
        for (scope, list) in branch {
            if let Some((_, existing)) = merged.iter_mut().find(|(s, _)| *s == scope) {
                if list.len() > existing.len() {
                    *existing = list;
                }
            } else {
                merged.push((scope, list));
            }
        }
    }
    merged
}

/// Split a shell script into simple commands while preserving quote state across
/// newlines, joining backslash-newline continuations, skipping `#` comments, and
/// skipping heredoc bodies (`<<EOF` / `<<-EOF` / `<<'EOF'`).
fn scan_shell_commands(script: &str) -> Vec<String> {
    let bytes = script.as_bytes();
    let mut commands = Vec::new();
    let mut current = String::new();
    let mut quote = None::<u8>;
    let mut escaped = false;
    let mut at_word_start = true;
    let mut pending_heredocs: Vec<(String, bool)> = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let byte = bytes[i];

        if escaped {
            escaped = false;
            if byte == b'\n' {
                i += 1;
                continue;
            }
            if byte == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            current.push('\\');
            push_char_at(script, &mut i, &mut current);
            at_word_start = false;
            continue;
        }

        if byte == b'\\' && quote != Some(b'\'') {
            escaped = true;
            i += 1;
            continue;
        }

        if let Some(open) = quote {
            if byte == open {
                quote = None;
            }
            push_char_at(script, &mut i, &mut current);
            at_word_start = false;
            continue;
        }

        if matches!(byte, b'\'' | b'"') {
            quote = Some(byte);
            current.push(char::from(byte));
            i += 1;
            at_word_start = false;
            continue;
        }

        if byte == b'#' && at_word_start {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if byte == b'<'
            && bytes.get(i + 1) == Some(&b'<')
            && bytes.get(i + 2) != Some(&b'<')
            && let Some((delimiter, strip_tabs, next_i)) = parse_heredoc_delimiter(script, i + 2)
        {
            pending_heredocs.push((delimiter, strip_tabs));
            i = next_i;
            at_word_start = false;
            continue;
        }

        if byte == b'\n' {
            flush_command(&mut current, &mut commands);
            i += 1;
            at_word_start = true;
            if !pending_heredocs.is_empty() {
                let queued = std::mem::take(&mut pending_heredocs);
                i = skip_heredoc_bodies(script, i, &queued);
            }
            continue;
        }

        if matches!(byte, b';' | b'|' | b'&' | b'(' | b')') {
            flush_command(&mut current, &mut commands);
            i += 1;
            at_word_start = true;
            continue;
        }

        at_word_start = byte.is_ascii_whitespace();
        push_char_at(script, &mut i, &mut current);
    }

    if escaped {
        current.push('\\');
    }
    flush_command(&mut current, &mut commands);
    commands
}

fn push_char_at(source: &str, index: &mut usize, out: &mut String) {
    if let Some(ch) = source[*index..].chars().next() {
        out.push(ch);
        *index += ch.len_utf8();
    } else {
        *index = source.len();
    }
}

fn flush_command(current: &mut String, commands: &mut Vec<String>) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        commands.push(trimmed.to_owned());
    }
    current.clear();
}

/// Parse a heredoc delimiter immediately after `<<` (at byte offset `start`).
fn parse_heredoc_delimiter(script: &str, start: usize) -> Option<(String, bool, usize)> {
    let bytes = script.as_bytes();
    let mut i = start;
    let strip_tabs = bytes.get(i) == Some(&b'-');
    if strip_tabs {
        i += 1;
    }
    while matches!(bytes.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    let mut delimiter = String::new();
    let mut quote = None::<u8>;
    let mut escaped = false;
    while i < bytes.len() {
        let byte = bytes[i];
        if escaped {
            escaped = false;
            push_char_at(script, &mut i, &mut delimiter);
            continue;
        }
        if let Some(open) = quote {
            if byte == open {
                quote = None;
                i += 1;
            } else {
                push_char_at(script, &mut i, &mut delimiter);
            }
            continue;
        }
        if byte == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if matches!(byte, b'\'' | b'"') {
            quote = Some(byte);
            i += 1;
            continue;
        }
        if byte.is_ascii_whitespace() || matches!(byte, b';' | b'|' | b'&' | b'(' | b')' | b'#') {
            break;
        }
        push_char_at(script, &mut i, &mut delimiter);
    }
    (!delimiter.is_empty()).then_some((delimiter, strip_tabs, i))
}

/// Advance `start` past the body lines of every queued heredoc delimiter.
fn skip_heredoc_bodies(script: &str, mut pos: usize, heredocs: &[(String, bool)]) -> usize {
    let bytes = script.as_bytes();
    for (delimiter, strip_tabs) in heredocs {
        while pos < bytes.len() {
            let line_start = pos;
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            let line = script[line_start..pos].trim_end_matches('\r');
            if pos < bytes.len() && bytes[pos] == b'\n' {
                pos += 1;
            }
            let candidate = if *strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if candidate == delimiter {
                break;
            }
        }
    }
    pos
}

/// Return `(RunScope, label)` when `command` invokes a core fallow analysis
/// covered by bare `fallow` (`fallow`, `dead-code`/`check`, `duplication`/`dupes`,
/// `health`, or `architecture`). Returns `None` for non-fallow commands, help or
/// version probes, trace queries, `flags`, `audit`, `security`, and utility
/// subcommands.
fn classify_core_analysis_command(
    command: &str,
    base_working_dir: &str,
    cd_epoch: usize,
) -> Option<(RunScope, &'static str)> {
    let words = shell_words(command);
    let command_start = skip_shell_prefixes(&words)?;
    let launcher_index = skip_package_runner(&words, command_start);
    let &(_, launcher) = words.get(launcher_index)?;
    let unquoted = unquote_word(launcher);
    if !is_fallow_launcher(unquoted) {
        return None;
    }

    let args = &words[launcher_index + 1..];
    for &(_, raw) in args {
        let arg = unquote_word(raw);
        if is_non_analysis_flag(arg) {
            return None;
        }
    }

    let (subcommand, mut scope) = parse_subcommand_and_scope(args);
    let label = match subcommand {
        None => "fallow",
        Some("dead-code" | "check") => "dead-code",
        Some("duplication" | "dupes") => "duplication",
        Some("health") => "health",
        Some("architecture") => "architecture",
        Some(_) => return None,
    };

    scope.working_dir = if cd_epoch == 0 {
        base_working_dir.to_owned()
    } else {
        format!("{base_working_dir}#cd:{cd_epoch}")
    };
    scope.workspace.sort_unstable();
    Some((scope, label))
}

fn is_non_analysis_flag(arg: &str) -> bool {
    matches!(
        arg,
        "-h" | "--help"
            | "-v"
            | "-V"
            | "--version"
            | "--trace"
            | "--trace-file"
            | "--trace-dependency"
            | "--symbol-impact"
    ) || arg.starts_with("--trace=")
        || arg.starts_with("--trace-file=")
        || arg.starts_with("--trace-dependency=")
        || arg.starts_with("--symbol-impact=")
}

fn is_redirection_operator(token: &str) -> bool {
    matches!(
        token,
        ">" | ">>" | "<" | "1>" | "2>" | "&>" | "1>>" | "2>>" | "<>"
    )
}

fn is_attached_redirection(token: &str) -> bool {
    token.starts_with('>')
        || token.starts_with('<')
        || token.starts_with("1>")
        || token.starts_with("2>")
        || token.starts_with("&>")
}

/// Extract the first positional subcommand and the run scope from `args`.
fn parse_subcommand_and_scope<'a>(args: &[(usize, &'a str)]) -> (Option<&'a str>, RunScope) {
    let mut subcommand = None;
    let mut scope = RunScope::default();
    let mut index = 0;

    while let Some(&(_, raw)) = args.get(index) {
        let word = unquote_word(raw);
        if word == "--" {
            break;
        }
        if is_redirection_operator(word) {
            index += 2;
            continue;
        }
        if is_attached_redirection(word) {
            index += 1;
            continue;
        }
        if let Some(consumed) = record_scope_flag(word, args.get(index + 1), &mut scope) {
            index += consumed;
            continue;
        }
        if takes_value(word) {
            index += 2;
            continue;
        }
        if word.starts_with('-') {
            index += 1;
            continue;
        }
        if subcommand.is_none() {
            subcommand = Some(word);
        }
        index += 1;
    }

    (subcommand, scope)
}

fn record_scope_flag(
    word: &str,
    next: Option<&(usize, &str)>,
    scope: &mut RunScope,
) -> Option<usize> {
    if word == "--production" {
        scope.production = true;
        return Some(1);
    }
    if let Some((flag, value)) = word.split_once('=') {
        let value = unquote_word(value).to_owned();
        match flag {
            "--root" => scope.root = Some(value),
            "--config" => scope.config = Some(value),
            "--workspace" => scope.workspace.push(value),
            "--changed-workspaces" => scope.changed_workspaces = Some(value),
            "--changed-since" | "--base" => scope.changed_since = Some(value),
            _ => return None,
        }
        return Some(1);
    }
    if matches!(
        word,
        "--root"
            | "-r"
            | "--config"
            | "-c"
            | "--workspace"
            | "-w"
            | "--changed-workspaces"
            | "--changed-since"
            | "--base"
    ) {
        let value = next.map(|&(_, raw)| unquote_word(raw).to_owned());
        match word {
            "--root" | "-r" => scope.root = value,
            "--config" | "-c" => scope.config = value,
            "--workspace" | "-w" => {
                if let Some(v) = value {
                    scope.workspace.push(v);
                }
            }
            "--changed-workspaces" => scope.changed_workspaces = value,
            "--changed-since" | "--base" => scope.changed_since = value,
            _ => {}
        }
        return Some(if next.is_some() { 2 } else { 1 });
    }
    for (prefix, target) in [("-r", "root"), ("-c", "config"), ("-w", "workspace")] {
        if let Some(rest) = word.strip_prefix(prefix)
            && !rest.is_empty()
        {
            let value = unquote_word(rest).to_owned();
            match target {
                "root" => scope.root = Some(value),
                "config" => scope.config = Some(value),
                "workspace" => scope.workspace.push(value),
                _ => {}
            }
            return Some(1);
        }
    }
    None
}

/// Whether `word` is a CLI flag that consumes the next token as its value.
/// Derived from the live clap command definition so new options stay in sync.
fn takes_value(word: &str) -> bool {
    use clap::CommandFactory as _;

    static OPTIONS: OnceLock<Vec<String>> = OnceLock::new();
    if matches!(word, "--only" | "--skip" | "--for") {
        return true;
    }
    if !word.starts_with('-') || word.contains('=') {
        return false;
    }
    let options = OPTIONS.get_or_init(|| {
        let cmd = crate::cli_args::Cli::command();
        let mut collected = Vec::new();
        collect_value_flags(&cmd, &mut collected);
        for sub in cmd.get_subcommands() {
            collect_value_flags(sub, &mut collected);
        }
        collected.sort_unstable();
        collected.dedup();
        collected
    });
    if word.starts_with("--") {
        return options.iter().any(|known| known == word);
    }
    let mut shorts = word.chars().skip(1);
    while let Some(short) = shorts.next() {
        if options.iter().any(|option| {
            option
                .strip_prefix('-')
                .is_some_and(|rest| !rest.starts_with('-') && rest.starts_with(short))
        }) {
            return shorts.next().is_none();
        }
    }
    false
}

fn collect_value_flags(cmd: &clap::Command, out: &mut Vec<String>) {
    for arg in cmd
        .get_arguments()
        .filter(|arg| arg.get_action().takes_values())
    {
        if let Some(long) = arg.get_long() {
            out.push(format!("--{long}"));
        }
        if let Some(short) = arg.get_short() {
            out.push(format!("-{short}"));
        }
        for alias in arg.get_all_aliases().unwrap_or_default() {
            out.push(format!("--{alias}"));
        }
    }
}

#[cfg(test)]
#[path = "sequential_tests.rs"]
mod tests;
