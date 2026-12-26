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
use sequential_shell::{join_lexical_path, normalize_path, scan_shell_commands};

#[path = "sequential_shell.rs"]
mod sequential_shell;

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
    positional_paths: Vec<String>,
}

type ScopeBuckets = Vec<(RunScope, Vec<&'static str>)>;

/// Tracked shell directory state across `cd` / `pushd` / `popd`.
#[derive(Debug, Clone)]
struct DirState {
    cwd: String,
    prev: Option<String>,
    stack: Vec<String>,
}

impl DirState {
    fn new(base_working_dir: &str) -> Self {
        Self {
            cwd: normalize_path(base_working_dir),
            prev: None,
            stack: Vec::new(),
        }
    }

    fn apply_cd(&mut self, args: &[(usize, &str)]) {
        let target = first_cd_target(args);
        let next = match target {
            None => "~".to_owned(),
            Some("-") => self.prev.clone().unwrap_or_else(|| "#cd-prev".to_owned()),
            Some(dir) => join_lexical_path(&self.cwd, dir),
        };
        self.prev = Some(std::mem::replace(&mut self.cwd, next));
    }

    fn apply_pushd(&mut self, args: &[(usize, &str)]) {
        let Some(target) = first_cd_target(args) else {
            return;
        };
        self.stack.push(self.cwd.clone());
        self.prev = Some(self.cwd.clone());
        self.cwd = join_lexical_path(&self.cwd, target);
    }

    fn apply_popd(&mut self) {
        self.prev = Some(self.cwd.clone());
        self.cwd = self.stack.pop().unwrap_or_else(|| "#popd".to_owned());
    }
}

fn first_cd_target<'a>(args: &[(usize, &'a str)]) -> Option<&'a str> {
    let mut after_double_dash = false;
    for &(_, raw) in args {
        let word = unquote_word(raw);
        if !after_double_dash && word == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && matches!(word, "-L" | "-P" | "-e" | "-@") {
            continue;
        }
        return Some(word);
    }
    None
}

/// Saved state for a shell `if`/`elif`/`else`/`fi` control-flow block so
/// mutually exclusive branches take the maximum branch rather than summing.
struct BranchFrame {
    base: ScopeBuckets,
    base_dir: DirState,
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
        check_github_workflow_file(root, &format!("{GITHUB_WORKFLOWS_DIR}/{name}"), checks);
    }
}

fn check_github_workflow_file(root: &Path, rel_path: &str, checks: &mut Vec<DoctorCheck>) {
    let Some(text) = read(root, rel_path) else {
        return;
    };
    let Ok(doc) = fallow_config::yaml::parse(&text) else {
        return;
    };
    let workflow_default_dir = doc
        .root()
        .get("defaults")
        .and_then(|d| d.get("run"))
        .and_then(|r| r.get("working-directory"))
        .and_then(YamlNode::as_str)
        .map_or("", str::trim);
    let Some(jobs) = doc.root().get("jobs").and_then(YamlNode::as_mapping) else {
        return;
    };
    for (job_key, job_val) in jobs.iter() {
        let Some(job_name) = job_key.as_str() else {
            continue;
        };
        let Some(steps) = job_val.get("steps").and_then(YamlNode::as_sequence) else {
            continue;
        };
        let job_default_dir = job_val
            .get("defaults")
            .and_then(|d| d.get("run"))
            .and_then(|r| r.get("working-directory"))
            .and_then(YamlNode::as_str)
            .map_or(workflow_default_dir, str::trim);
        check_github_job_steps(rel_path, job_name, job_default_dir, steps, checks);
    }
}

fn check_github_job_steps<'a>(
    rel_path: &str,
    job_name: &str,
    default_working_dir: &str,
    steps: impl Iterator<Item = YamlNode<'a>>,
    checks: &mut Vec<DoctorCheck>,
) {
    let mut buckets: Vec<(String, RunScope, Vec<&'static str>)> = Vec::new();
    for step in steps {
        let Some(run_script) = step.get("run").and_then(YamlNode::as_str) else {
            continue;
        };
        let working_dir = step
            .get("working-directory")
            .and_then(YamlNode::as_str)
            .map_or(default_working_dir, str::trim);
        let condition = normalize_github_if(step.get("if").and_then(YamlNode::scalar_text));
        for (scope, invocations) in extract_scoped_invocations(run_script, working_dir) {
            merge_job_bucket(&mut buckets, &condition, scope, invocations);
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

fn merge_job_bucket(
    buckets: &mut Vec<(String, RunScope, Vec<&'static str>)>,
    condition: &str,
    scope: RunScope,
    invocations: Vec<&'static str>,
) {
    if let Some((_, _, list)) = buckets
        .iter_mut()
        .find(|(cond, existing_scope, _)| cond == condition && existing_scope == &scope)
    {
        list.extend(invocations);
    } else {
        buckets.push((condition.to_owned(), scope, invocations));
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
    let mut current: ScopeBuckets = Vec::new();
    let mut dir = DirState::new(base_working_dir);
    let mut frames: Vec<BranchFrame> = Vec::new();

    for raw_command in scan_shell_commands(script) {
        let trimmed = raw_command.trim();
        if trimmed.is_empty() {
            continue;
        }
        let words = shell_words(trimmed);
        let idx = consume_control_keywords(&words, &mut current, &mut dir, &mut frames);
        let Some(&(start_offset, first_word)) = words.get(idx) else {
            continue;
        };
        if apply_dir_builtin(unquote_word(first_word), &words[idx + 1..], &mut dir) {
            continue;
        }
        let remaining = &trimmed[start_offset..];
        if let Some((scope, label)) = classify_core_analysis_command(remaining, &dir.cwd) {
            record_invocation(&mut current, scope, label);
        }
    }

    while let Some(mut frame) = frames.pop() {
        frame.branches.push(current);
        current = merge_exclusive_branches(frame.branches);
    }

    current
}

fn consume_control_keywords(
    words: &[(usize, &str)],
    current: &mut ScopeBuckets,
    dir: &mut DirState,
    frames: &mut Vec<BranchFrame>,
) -> usize {
    let mut idx = 0;
    while let Some(&(_, word)) = words.get(idx) {
        match word {
            "if" => {
                frames.push(BranchFrame {
                    base: current.clone(),
                    base_dir: dir.clone(),
                    branches: Vec::new(),
                });
            }
            "elif" | "else" => {
                if let Some(frame) = frames.last_mut() {
                    frame
                        .branches
                        .push(std::mem::replace(current, frame.base.clone()));
                    *dir = frame.base_dir.clone();
                }
            }
            "fi" => {
                if let Some(mut frame) = frames.pop() {
                    frame.branches.push(std::mem::take(current));
                    *current = merge_exclusive_branches(frame.branches);
                    *dir = frame.base_dir;
                }
            }
            "then" | "do" | "done" => {}
            _ => break,
        }
        idx += 1;
    }
    idx
}

fn apply_dir_builtin(cmd: &str, args: &[(usize, &str)], dir: &mut DirState) -> bool {
    match cmd {
        "cd" => dir.apply_cd(args),
        "pushd" => dir.apply_pushd(args),
        "popd" => dir.apply_popd(),
        _ => return false,
    }
    true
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

/// Return `(RunScope, label)` when `command` invokes a core fallow analysis
/// covered by bare `fallow` (`fallow`, `dead-code`/`check`, `duplication`/`dupes`,
/// `health`, or `architecture`). Returns `None` for non-fallow commands, help or
/// version probes, trace queries, `flags`, `audit`, `security`, and utility
/// subcommands.
fn classify_core_analysis_command(command: &str, cwd: &str) -> Option<(RunScope, &'static str)> {
    let words = shell_words(command);
    let command_start = skip_shell_prefixes(&words)?;
    let launcher_index = skip_package_runner(&words, command_start);
    let &(_, launcher) = words.get(launcher_index)?;
    if !is_fallow_launcher(unquote_word(launcher)) {
        return None;
    }

    let args = &words[launcher_index + 1..];
    if args
        .iter()
        .any(|&(_, raw)| is_non_analysis_flag(unquote_word(raw)))
    {
        return None;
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

    cwd.clone_into(&mut scope.working_dir);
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
        ">" | ">>" | "<" | "1>" | "2>" | "&>" | "1>>" | "2>>" | "<>" | "<<<"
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
        if let Some(advance) = advance_non_positional(word, args.get(index + 1), &mut scope) {
            index += advance;
            continue;
        }
        if subcommand.is_none() {
            subcommand = Some(word);
        } else {
            scope.positional_paths.push(normalize_path(word));
        }
        index += 1;
    }

    (subcommand, scope)
}

fn advance_non_positional(
    word: &str,
    next: Option<&(usize, &str)>,
    scope: &mut RunScope,
) -> Option<usize> {
    if is_redirection_operator(word) {
        return Some(2);
    }
    if is_attached_redirection(word) {
        return Some(1);
    }
    if let Some(consumed) = record_scope_flag(word, next, scope) {
        return Some(consumed);
    }
    if takes_value(word) {
        return Some(2);
    }
    word.starts_with('-').then_some(1)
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
        return set_scope_field(flag, unquote_word(value), scope).then_some(1);
    }
    if is_scope_value_flag(word) {
        if let Some(&(_, raw)) = next {
            set_scope_field(word, unquote_word(raw), scope);
            return Some(2);
        }
        return Some(1);
    }
    record_attached_short_scope(word, scope).then_some(1)
}

fn is_scope_value_flag(word: &str) -> bool {
    matches!(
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
    )
}

fn set_scope_field(flag: &str, value: &str, scope: &mut RunScope) -> bool {
    match flag {
        "--root" | "-r" => scope.root = Some(normalize_path(value)),
        "--config" | "-c" => scope.config = Some(normalize_path(value)),
        "--workspace" | "-w" => scope.workspace.push(value.to_owned()),
        "--changed-workspaces" => scope.changed_workspaces = Some(value.to_owned()),
        "--changed-since" | "--base" => scope.changed_since = Some(value.to_owned()),
        _ => return false,
    }
    true
}

fn record_attached_short_scope(word: &str, scope: &mut RunScope) -> bool {
    for prefix in ["-r", "-c", "-w"] {
        if let Some(rest) = word.strip_prefix(prefix)
            && !rest.is_empty()
        {
            return set_scope_field(prefix, unquote_word(rest), scope);
        }
    }
    false
}

/// Whether `word` is a CLI flag that consumes the next token as its value.
/// Derived from the live clap command definition so new options stay in sync.
fn takes_value(word: &str) -> bool {
    if matches!(word, "--only" | "--skip" | "--for") {
        return true;
    }
    if !word.starts_with('-') || word.contains('=') {
        return false;
    }
    let options = clap_value_flags();
    if word.starts_with("--") {
        return options.iter().any(|known| known == word);
    }
    matches_short_value_flag(word, options)
}

fn clap_value_flags() -> &'static [String] {
    use clap::CommandFactory as _;

    static OPTIONS: OnceLock<Vec<String>> = OnceLock::new();
    OPTIONS.get_or_init(|| {
        let cmd = crate::cli_args::Cli::command();
        let mut collected = Vec::new();
        collect_value_flags(&cmd, &mut collected);
        for sub in cmd.get_subcommands() {
            collect_value_flags(sub, &mut collected);
        }
        collected.sort_unstable();
        collected.dedup();
        collected
    })
}

fn matches_short_value_flag(word: &str, options: &[String]) -> bool {
    let mut shorts = word.chars().skip(1);
    while let Some(short) = shorts.next() {
        let is_value_short = options.iter().any(|option| {
            option
                .strip_prefix('-')
                .is_some_and(|rest| !rest.starts_with('-') && rest.starts_with(short))
        });
        if is_value_short {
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
