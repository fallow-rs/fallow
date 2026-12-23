//! Apply the invocation rewrite to the project files that run Fallow:
//! `package.json` scripts, GitHub workflows and `.gitlab-ci.yml`.

#[path = "gitlab_audit.rs"]
mod gitlab_audit;
#[path = "gitlab_jobs.rs"]
mod gitlab_jobs;

use super::support;

#[path = "clone_gates.rs"]
mod clone_gates;
use clone_gates::CloneStep;

#[path = "removed_inputs.rs"]
mod removed_inputs;
#[path = "script_files.rs"]
mod script_files;
#[path = "threshold_notes.rs"]
mod threshold_notes;
#[path = "unused_inputs.rs"]
mod unused_inputs;
use rustc_hash::FxHashSet;
pub(super) use script_files::task_runner_commands;
use script_files::{command_files, other_files};

use super::files::{Edit, Plan};
use super::health_gates::{
    CiHealthAction, HealthGateOptions, MappingEntry, classify_action_step,
    classify_gitlab_variables,
};
use super::invocations::{
    Command, command_notes, private_leak_list, rewrite_command_for_migration, rule_list,
    selects_coverage, selects_private_leak,
};
use super::yaml_commands::{Found, command_spans};

fn invocation_targets(
    root: &std::path::Path,
    patterns: &[String],
) -> Vec<(std::path::PathBuf, Kind)> {
    let mut targets: Vec<(std::path::PathBuf, Kind)> = Vec::new();
    targets.push((root.join("package.json"), Kind::PackageJson));
    let mut workspaces =
        support::discover::discover_workspace_packages_with_patterns(root, patterns);
    workspaces.sort_by(|a, b| a.root.cmp(&b.root));
    targets.extend(
        workspaces
            .into_iter()
            .map(|ws| (ws.root.join("package.json"), Kind::PackageJson)),
    );
    targets.push((root.join(".gitlab-ci.yml"), Kind::GitLab));
    if let Ok(entries) = std::fs::read_dir(root.join(".github/workflows")) {
        let mut workflows: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext == "yml" || ext == "yaml")
            })
            .collect();
        workflows.sort();
        targets.extend(workflows.into_iter().map(|path| (path, Kind::Workflow)));
    }
    targets
}

fn display_path(root: &std::path::Path, path: &std::path::Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn add_file_notes(plan: &mut Plan, display: &str, notices: Vec<Note>, notes: Vec<Note>) {
    plan.notes.extend(
        notices
            .into_iter()
            .map(|(line, notice)| format!("{display}:{line}: {notice}")),
    );
    plan.notes.extend(notes.into_iter().map(|(line, note)| {
        format!(
            "{display}:{line}: left unchanged. {}.",
            note.trim_end_matches('.')
        )
    }));
    if display == ".gitlab-ci.yml" {
        plan.notes.push(format!(
            "{display}: variables set in the GitLab project or group settings are not visible here. Use FALLOW_ONLY_RULES for FALLOW_ISSUE_TYPES, FALLOW_ONLY_ANALYSES for FALLOW_ONLY, FALLOW_SKIP_ANALYSES for FALLOW_SKIP and FALLOW_FINDINGS_GATE for FALLOW_FAIL_ON_ISSUES."
        ));
    }
}

struct Invocation {
    edit: Edit,
    kind: Kind,
    notes: Vec<Note>,
    notices: Vec<Note>,
    yaml: Option<support::yaml::YamlDocument>,
    includes: Vec<std::path::PathBuf>,
}

impl Invocation {
    fn rewrite(
        self,
        plan: &mut Plan,
        health_gates: HealthGateOptions,
        shared: &rustc_hash::FxHashMap<String, gitlab_audit::SharedArgs>,
        pipeline: &wrapper_args::Pipeline,
    ) -> Result<bool, String> {
        let Self {
            mut edit,
            kind,
            mut notes,
            notices,
            yaml,
            ..
        } = self;
        let display = edit.path.to_string_lossy().replace('\\', "/");
        let mut mode = CommandMode {
            health_gates,
            pipeline: pipeline.clone(),
            format_from_env: edit.before().contains("FALLOW_FORMAT"),
            gitlab_include: matches!(kind, Kind::GitLab) && display != ".gitlab-ci.yml",
            notices,
        };
        let after = match kind {
            Kind::PackageJson => package_json(edit.before(), &mut notes, &mut mode),
            Kind::Workflow => workflow(edit.before(), &mut notes, &mut mode),
            Kind::GitLab => yaml.map_or_else(
                || edit.before().to_owned(),
                |document| {
                    gitlab_document(
                        edit.before(),
                        document.root(),
                        shared.get(&display),
                        &mut notes,
                        &mut mode,
                    )
                },
            ),
        };
        add_file_notes(plan, &display, mode.notices, notes);
        if after == edit.before() {
            return Ok(false);
        }
        edit.after = after;
        plan.add(edit)?;
        Ok(true)
    }
}

/// GitLab merges nested includes before their parent and later entries override
/// earlier ones. Walk in reverse precedence without changing the order of the plan.
fn collect_audit_jobs(root: &std::path::Path, files: &[Invocation]) -> gitlab_audit::AuditJobs {
    let mut jobs = gitlab_audit::AuditJobs::default();
    let mut documents: rustc_hash::FxHashMap<_, _> = files
        .iter()
        .filter_map(|file| Some((root.join(&file.edit.path), (file, file.yaml.as_ref()?))))
        .collect();
    let main = root.join(".gitlab-ci.yml");
    let mut pending = vec![&main];
    while let Some(path) = pending.pop() {
        let Some((file, document)) = documents.remove(path) else {
            continue;
        };
        jobs.collect(
            file.edit.before(),
            &display_path(root, path),
            document.root(),
        );
        pending.extend(&file.includes);
    }
    jobs
}

/// Rewrite the workflows and the GitLab files after all of them are read.
fn rewrite_ci_files(
    plan: &mut Plan,
    root: &std::path::Path,
    ci_files: Vec<Invocation>,
    health_gates: HealthGateOptions,
    pipeline: &wrapper_args::Pipeline,
) -> Result<bool, String> {
    let mut changed = false;
    // A parent job can appear in a later include. Keep the original file order for the plan.
    let mut job_notes = Vec::new();
    let jobs = collect_audit_jobs(root, &ci_files);
    let mut unused = unused_inputs::gitlab_notes(jobs.jobs());
    let shared = jobs.resolve_jobs(&mut job_notes);
    for mut file in ci_files {
        if matches!(file.kind, Kind::GitLab) {
            let path = display_path(std::path::Path::new(""), &file.edit.path);
            file.notices = unused.remove(&path).unwrap_or_default();
        }
        changed |= file.rewrite(plan, health_gates, &shared, pipeline)?;
    }
    plan.notes.extend(job_notes);
    Ok(changed)
}

/// Add the rewrites of the project files to the plan.
pub(super) fn add(
    plan: &mut Plan,
    patterns: &[String],
    disabled: &Disabled,
    health_gates: HealthGateOptions,
) -> Result<(), String> {
    let root = plan.root.clone();
    let targets = invocation_targets(&root, patterns);
    let mut changed = false;
    let candidates = command_files(&root);
    let mut ci_files = Vec::new();
    let mut pipeline = wrapper_args::Pipeline::default();
    let mut pending = std::collections::VecDeque::from(targets);
    let mut handled = rustc_hash::FxHashSet::default();
    while let Some((path, kind)) = pending.pop_front() {
        if !handled.insert(path.clone()) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            let display = display_path(&root, &path);
            plan.notes.push(format!(
                "{display}: left unchanged. The file is a symbolic link. Check its target by hand."
            ));
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let Some(edit) = plan.read_optional(&path)? else {
            continue;
        };
        if disabled.needs_check() {
            disabled.check(&edit.path, selections(edit.before(), kind))?;
        }
        let mut notes = Vec::new();
        plan.shared
            .collect(&root, &path, kind, edit.before(), &mut notes);
        let mut file = Invocation {
            edit,
            kind,
            notes,
            notices: Vec::new(),
            yaml: None,
            includes: Vec::new(),
        };
        if matches!(kind, Kind::PackageJson) {
            changed |= file.rewrite(
                plan,
                health_gates,
                &rustc_hash::FxHashMap::default(),
                &pipeline,
            )?;
            continue;
        }
        if matches!(kind, Kind::GitLab) {
            let source = &file.edit.before();
            file.yaml = yaml_document(source, &mut file.notes);
            if let Some(document) = &file.yaml {
                pipeline.collect(document.root());
                file.includes = super::gitlab_includes::local_files(
                    source,
                    document.root(),
                    &root,
                    &candidates,
                    &mut file.notes,
                );
                let mut paths = file.includes.clone();
                paths.sort();
                paths.dedup();
                pending.extend(paths.into_iter().map(|path| (path, Kind::GitLab)));
            }
        }
        ci_files.push(file);
    }
    changed |= rewrite_ci_files(plan, &root, ci_files, health_gates, &pipeline)?;
    super::baseline_files::note_unconverted(plan, handled.iter(), &candidates);
    for (path, line, suggestion) in other_files(
        &root,
        candidates,
        &handled,
        disabled,
        health_gates,
        &mut plan.shared,
    )? {
        plan.notes.push(format!(
            "{}:{line}: left unchanged. {suggestion}",
            display_path(&root, &path)
        ));
    }
    if changed {
        plan.notes.push(super::baseline_files::version_note(plan));
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    PackageJson,
    Workflow,
    GitLab,
}

#[derive(Default)]
pub(super) struct Disabled {
    pub private_leak_off: bool,
    pub coverage_parent: Option<String>,
}

impl Disabled {
    fn needs_check(&self) -> bool {
        self.private_leak_off || self.coverage_parent.is_some()
    }

    fn check(&self, path: &std::path::Path, requests: Requests) -> Result<(), String> {
        let path = path.to_string_lossy().replace('\\', "/");
        if self.private_leak_off && requests.private_leak {
            return Err(format!(
                "{path} selects private-type-leak but rules.private-type-leak is off. Remove the selection or remove the off setting before migration."
            ));
        }
        if requests.coverage
            && let Some(parent) = &self.coverage_parent
        {
            return Err(format!(
                "{path} uses --coverage-gaps but rules.coverage-gaps is off in {parent}. Remove the flag or remove the inherited off setting before migration."
            ));
        }
        Ok(())
    }
}

#[derive(Default, Clone, Copy)]
struct Requests {
    private_leak: bool,
    coverage: bool,
}

impl Requests {
    fn script(&mut self, script: &str) {
        self.private_leak |= selects_private_leak(script);
        self.coverage |= selects_coverage(script);
    }

    fn scripts(&mut self, parent: support::yaml::YamlNode<'_>, keys: &[&str]) {
        for key in keys {
            if let Some(script) = parent.get(key) {
                self.yaml(script);
            }
        }
    }

    fn yaml(&mut self, node: support::yaml::YamlNode<'_>) {
        if let Some(script) = node.as_str() {
            self.script(script);
        } else if let Some(items) = node.as_sequence() {
            for item in items {
                self.yaml(item);
            }
        }
    }
}

fn selections(source: &str, kind: Kind) -> Requests {
    let mut requests = Requests::default();
    if matches!(kind, Kind::PackageJson) {
        for (start, end) in script_values(source) {
            if let Ok(script) = serde_json::from_str::<String>(&source[start..end]) {
                requests.script(&script);
            }
        }
        return requests;
    }
    let Ok(document) = support::yaml::parse_with_locations(source) else {
        return requests;
    };
    match kind {
        Kind::Workflow => {
            action_inputs(
                source,
                document.root(),
                &FxHashSet::default(),
                &mut Vec::new(),
            )
            .0
            .requests
        }
        Kind::GitLab => gitlab_variables(source, document.root(), false).requests,
        Kind::PackageJson => requests,
    }
}

/// A note on one line of a file. Line 0 means the whole file.
pub(super) type Note = (usize, String);

pub(super) fn line_of(source: &str, offset: usize) -> usize {
    source[..offset].matches('\n').count() + 1
}

/// The new command paths for the commands of a line, also inside backticks.
fn path_replacements(line: &str) -> Vec<String> {
    let mut hints = super::invocations::path_hints(line);
    for span in super::invocations::quoted_commands::code_spans(line) {
        for hint in super::invocations::path_hints(span) {
            if !hints.contains(&hint) {
                hints.push(hint);
            }
        }
    }
    hints
}

/// Supply the replacement even when a variable, an anchor or an indirect
/// shell invocation prevents an automatic edit.
fn manual_replacements(line: &str) -> String {
    let mut hints = path_replacements(line);
    // A view flag such as `list --boundaries` belongs to the command path.
    let has_path = !hints.is_empty();
    for word in line.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_') {
        let replacement = match word {
            "--only" => "--only-analyses".to_owned(),
            "--skip" => "--skip-analyses".to_owned(),
            "--fail-on-issues" | "--fail-on-warnings" => "--fail-on-findings".to_owned(),
            "--no-fail-on-warnings" => "--no-fail-on-findings".to_owned(),
            "issue-types" => "only-rules".to_owned(),
            "FALLOW_ISSUE_TYPES" => "FALLOW_ONLY_RULES".to_owned(),
            "dupes" => "duplication".to_owned(),
            _ if has_path && super::paths::section(word).is_some() => continue,
            _ if word.starts_with("FALLOW_") => {
                hints.extend(removed_inputs::variable_hint(word));
                continue;
            }
            _ => {
                let Some(flag) = word.strip_prefix("--") else {
                    continue;
                };
                let Ok(list) = rule_list(Command::DeadCode, &[flag])
                    .or_else(|_| rule_list(Command::Architecture, &[flag]))
                else {
                    continue;
                };
                format!("fallow {} --only-rules {}", list.command.name(), list.names)
            }
        };
        let hint = format!("Use `{replacement}` for `{word}`.");
        if !hints.contains(&hint) {
            hints.push(hint);
        }
    }
    hints.join(" ")
}

fn manual_note(reason: &str, command: &str) -> String {
    if reason.starts_with("Replace `fallow ") || reason.starts_with("In v4, ") {
        return reason.to_owned();
    }
    let replacement = manual_replacements(command);
    if replacement.is_empty() {
        reason.to_owned()
    } else {
        format!("{}. {replacement}", reason.trim_end_matches('.'))
            .trim_end_matches('.')
            .to_owned()
    }
}

#[derive(Default)]
struct CommandMode {
    health_gates: HealthGateOptions,
    format_from_env: bool,
    gitlab_include: bool,
    pipeline: wrapper_args::Pipeline,
    notices: Vec<Note>,
}

#[path = "wrapper_args.rs"]
mod wrapper_args;

impl CommandMode {
    /// Both CI wrappers supply the format and quiet flags before the extra arguments.
    fn audit_args(
        &mut self,
        lines: &mut [String],
        indices: &[usize],
        [command, args]: [&str; 2],
        shared: Option<&str>,
        notes: &mut Vec<Note>,
    ) {
        const PREFIX: &str = "fallow audit --quiet --format json";
        let local = indices.iter().find_map(|&i| {
            let key = key_line(&lines[i])?;
            (key.key == command).then_some(key.value == "audit")
        });
        // A GitLab job can inherit its command or its arguments from another mapping.
        let shared = match local {
            Some(true) => shared,
            None if args == "FALLOW_ARGS" => shared.or(Some("")),
            _ => return,
        };
        for &index in indices {
            let line = &lines[index];
            let Some(key) = key_line(line).filter(|key| key.key == args) else {
                continue;
            };
            if !gitlab_audit::has_audit_flags(key.value) {
                continue;
            }
            if let Some(reason) = shared {
                const GUIDANCE: &str = concat!(
                    "Check each use of `$FALLOW_ARGS` with `FALLOW_COMMAND: audit` by hand. ",
                    "Replace `--fail-on-warnings` with `--fail-on-findings` and ",
                    "`--no-fail-on-warnings` with `--no-fail-on-findings`. ",
                    "On audit, `--ci` alone fails on counted warnings only from v4. ",
                    "For the v4 verdict on both 3.59 and v4, add `--fail-on-findings` next to `--ci`. ",
                    "For the v3 verdict, remove `--fail-on-issues` and replace `--ci` with `--format sarif --quiet` ",
                    "unless the caller sets those options"
                );
                notes.push((index + 1, format!("{reason}{GUIDANCE}")));
                continue;
            }
            let result = self.rewrite(&format!("{PREFIX} {}", key.value), index + 1);
            if !result.skipped.is_empty() || dynamic_value(key.value) {
                notes.push((
                    index + 1,
                    manual_note("Check the audit flags by hand", key.value),
                ));
            } else if let Some(value) = result
                .text
                .as_deref()
                .and_then(|text| text.strip_prefix(PREFIX))
            {
                let value = value.trim_start();
                let value = if value.is_empty() && key.quote.is_empty() {
                    "\"\""
                } else {
                    value
                };
                lines[index] = render(line, &key, args, value);
            }
        }
    }

    fn rewrite(&mut self, command: &str, line: usize) -> super::invocations::Rewrite {
        let mut result = rewrite_command_for_migration(command, self.health_gates.preserve);
        self.note_threshold(command, line);
        if self.format_from_env
            && command.contains("--summary")
            && !command.contains("--format")
            && !command.contains("--output")
            && !command.contains(" -f")
        {
            result.notices.push(format!(
                "Check `FALLOW_FORMAT` for this command. {}.",
                super::invocations::SUMMARY_NOTE
            ));
        }
        if self.format_from_env
            && command.contains("--ci")
            && result.text.as_ref().is_some_and(|text| {
                text.matches("--format sarif").count() > command.matches("--format sarif").count()
            })
        {
            result.notices.push("The replacement for `--ci` sets `--format sarif`. Remove that option if `FALLOW_FORMAT` selects the output format for this command.".to_owned());
        }
        self.notices
            .extend(result.notices.drain(..).map(|notice| (line, notice)));
        result
    }
}

fn package_json(source: &str, notes: &mut Vec<Note>, mode: &mut CommandMode) -> String {
    let mut out = source.to_owned();
    for (start, end) in script_values(source).into_iter().rev() {
        let Ok(script) = serde_json::from_str::<String>(&source[start..end]) else {
            continue;
        };
        let line = line_of(source, start);
        let rewrite = mode.rewrite(&script, line);
        let changed = command_notes::script_notes(&script);
        mode.notices
            .extend(changed.into_iter().map(|note| (line, note)));
        notes.extend(
            rewrite
                .skipped
                .into_iter()
                .map(|note| (line, manual_note(&note, &script))),
        );
        if let Some(new) = rewrite
            .text
            .and_then(|new| serde_json::to_string(&new).ok())
        {
            if serde_json::to_string(&script).is_ok_and(|encoded| encoded == source[start..end]) {
                out.replace_range(start..end, &new);
            } else {
                notes.push((line, format!("Keep the JSON escapes and use {new}")));
            }
        }
    }
    out
}

/// The index after the closing quote of the JSON string that starts at
/// `start`.
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut end = start + 1;
    while end < bytes.len() && bytes[end] != b'"' {
        end += if bytes[end] == b'\\' { 2 } else { 1 };
    }
    (end + 1).min(bytes.len())
}

/// The top-level sections of `package.json` whose nested strings are commands
/// of a hook or a task runner.
const HOOK_SECTIONS: &[&str] = &[
    "\"husky\"",
    "\"lint-staged\"",
    "\"nano-staged\"",
    "\"pre-commit\"",
    "\"simple-git-hooks\"",
    "\"wireit\"",
];

/// The state of a scan for the string values of the `scripts` object and the
/// hook sections.
#[derive(Default)]
struct ScriptScan {
    depth: usize,
    key: Option<(usize, usize)>,
    after_colon: bool,
    scripts_depth: Option<usize>,
    hooks_depth: Option<usize>,
    /// Whether each open bracket is a list.
    lists: Vec<bool>,
    values: Vec<(usize, usize)>,
}

impl ScriptScan {
    fn string(&mut self, span: (usize, usize)) {
        let item = self.lists.last() == Some(&true);
        if !self.after_colon && !item {
            self.key = Some(span);
        } else if self.hooks_depth.is_some() || (!item && self.scripts_depth == Some(self.depth)) {
            self.values.push(span);
        }
        self.after_colon = false;
    }

    fn open(&mut self, source: &str, object: bool) {
        let key = self.key.map_or("", |(start, end)| &source[start..end]);
        if object && self.after_colon && self.depth == 1 {
            if key == "\"scripts\"" {
                self.scripts_depth = Some(self.depth + 1);
            } else if HOOK_SECTIONS.contains(&key) {
                self.hooks_depth = Some(self.depth + 1);
            }
        }
        self.lists.push(!object);
        self.depth += 1;
        self.after_colon = false;
    }

    fn close(&mut self) {
        if self.scripts_depth == Some(self.depth) {
            self.scripts_depth = None;
        }
        if self.hooks_depth == Some(self.depth) {
            self.hooks_depth = None;
        }
        self.lists.pop();
        self.depth = self.depth.saturating_sub(1);
    }
}

/// The byte range of each command in the top-level `scripts` object and the
/// hook sections, with its quotes.
pub(super) fn script_values(source: &str) -> Vec<(usize, usize)> {
    let bytes = source.as_bytes();
    let mut scan = ScriptScan::default();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                let end = string_end(bytes, index);
                scan.string((index, end));
                index = end;
                continue;
            }
            b':' => scan.after_colon = true,
            open @ (b'{' | b'[') => scan.open(source, open == b'{'),
            b'}' | b']' => scan.close(),
            byte if !byte.is_ascii_whitespace() => scan.after_colon = false,
            _ => {}
        }
        index += 1;
    }
    scan.values
}

/// A `key: value  # comment` line of YAML.
struct KeyLine<'a> {
    indent: &'a str,
    key: &'a str,
    separator: &'a str,
    quote: &'a str,
    value: &'a str,
    rest: &'a str,
}

fn key_line(line: &str) -> Option<KeyLine<'_>> {
    let body = line.trim_end_matches(['\n', '\r']);
    let after_indent = body.trim_start();
    let after_dash = after_indent.strip_prefix("- ").unwrap_or(after_indent);
    let indent = &body[..body.len() - after_dash.len()];
    let colon = after_dash.find(':')?;
    let key = after_dash[..colon].trim_end().trim_matches(['"', '\'']);
    if key.is_empty() || key.contains(char::is_whitespace) {
        return None;
    }
    let raw = after_dash[colon + 1..].trim_start();
    let (quote, inner, rest) = match raw.chars().next() {
        Some(q @ ('"' | '\'')) => {
            let close = raw[1..].find(q)? + 1;
            (&raw[..1], &raw[1..close], &raw[close + 1..])
        }
        _ => {
            let end = raw.find(" #").unwrap_or(raw.len());
            (
                &raw[..0],
                raw[..end].trim_end(),
                &raw[raw[..end].trim_end().len()..],
            )
        }
    };
    Some(KeyLine {
        indent,
        key,
        separator: &after_dash[colon..after_dash.len() - raw.len()],
        quote,
        value: inner,
        rest,
    })
}

fn render(line: &str, key: &KeyLine<'_>, new_key: &str, new_value: &str) -> String {
    let ending = &line[line.trim_end_matches(['\n', '\r']).len()..];
    format!(
        "{}{new_key}{}{}{new_value}{}{}{ending}",
        key.indent, key.separator, key.quote, key.quote, key.rest
    )
}

fn split_names(list: &str) -> Vec<&str> {
    list.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect()
}

/// Rewrite the commands of a YAML file under `keys`.
fn command_lines(
    lines: &mut [String],
    keys: &[&str],
    headers: &FxHashSet<usize>,
    notes: &mut Vec<Note>,
    mode: &mut CommandMode,
) {
    let mut resume = 0;
    for found in command_spans(lines, keys, |index| headers.contains(&index)) {
        match found {
            Found::Command { line, start, end } => {
                let command = &lines[line][start..end];
                if line < resume {
                    continue;
                }
                if command.trim_end().ends_with('\\') {
                    resume = line + 1;
                    while resume < lines.len() && lines[resume - 1].trim_end().ends_with('\\') {
                        resume += 1;
                    }
                    let segment = lines[line..resume].concat();
                    mode.note_threshold(&segment, line + 1);
                    if segment.contains("fallow") {
                        notes.push((
                            line + 1,
                            manual_note("Check the flags in this continued command", &segment),
                        ));
                    }
                    continue;
                }
                let rewrite = mode.rewrite(command, line + 1);
                notes.extend(
                    rewrite
                        .skipped
                        .into_iter()
                        .map(|note| (line + 1, manual_note(&note, command))),
                );
                if let Some(text) = rewrite.text {
                    lines[line].replace_range(start..end, &text);
                }
            }
            Found::Folded { line, end } => notes.push((
                line + 1,
                manual_note(
                    "Check the flags in this folded command",
                    &lines[line..end].concat(),
                ),
            )),
            Found::Escaped { line } if lines[line].contains("fallow") => notes.push((
                line + 1,
                manual_note("Check the flags in this escaped command", &lines[line]),
            )),
            Found::Escaped { .. } => {}
        }
    }
}

/// Lines of YAML mapping keys in one block. Parse the keys before editing
/// the text so a script or multi-line string cannot supply an input.
fn mapping_lines(source: &str, node: support::yaml::YamlNode<'_>) -> Vec<usize> {
    node.as_mapping()
        .into_iter()
        .flat_map(|map| map.iter())
        .filter_map(|(key, _)| key.byte_range())
        .map(|span| line_of(source, span.start) - 1)
        .collect()
}

/// YAML aliases can share an input or a command with unrelated jobs. Keep
/// anchored values intact and point to each replacement in the preview.
fn anchored_lines(lines: &[String], notes: &mut Vec<Note>) -> FxHashSet<usize> {
    let mut shared = FxHashSet::default();
    let mut parent = None;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - trimmed.len();
        if parent.is_some_and(|depth| indent <= depth) {
            parent = None;
        }
        if parent.is_none()
            && (trimmed.starts_with("- &")
                || key_line(line)
                    .is_some_and(|key| key.quote.is_empty() && key.value.starts_with('&')))
        {
            parent = Some(indent);
        }
        if parent.is_some() {
            shared.insert(index);
            let hints = manual_replacements(line);
            if !hints.is_empty() {
                notes.push((index + 1, format!("Check this YAML anchor. {hints}")));
            }
        }
    }
    shared
}

#[derive(Default)]
struct CiLines {
    requests: Requests,
    headers: FxHashSet<usize>,
    inputs: Vec<Vec<usize>>,
    clone_steps: Vec<CloneStep>,
    shared_health_command: Option<(usize, &'static str)>,
}

impl CiLines {
    fn exclude_anchors(
        &mut self,
        shared: &FxHashSet<usize>,
        lines: &[String],
        notes: &mut Vec<Note>,
    ) {
        wrapper_args::note_anchored_mode(lines, &self.inputs, shared, notes);
        self.headers.retain(|line| !shared.contains(line));
        for group in &mut self.inputs {
            group.retain(|line| !shared.contains(line));
        }
    }
}

fn selects_private_leak_in_inputs(inputs: support::yaml::YamlNode<'_>, keys: [&str; 2]) -> bool {
    keys.into_iter().any(|key| {
        inputs
            .get(key)
            .and_then(|value| value.as_str())
            .is_some_and(private_leak_list)
    })
}

fn action_inputs(
    source: &str,
    root: support::yaml::YamlNode<'_>,
    shared: &FxHashSet<usize>,
    notes: &mut Vec<Note>,
) -> (CiLines, String) {
    let mut groups = CiLines::default();
    let mut edits = Vec::new();
    for job in root
        .get("jobs")
        .and_then(|jobs| jobs.as_mapping())
        .into_iter()
        .flat_map(|jobs| jobs.values())
    {
        let mut ids = Vec::new();
        for step in job
            .get("steps")
            .and_then(|steps| steps.as_sequence())
            .into_iter()
            .flatten()
        {
            groups.headers.extend(mapping_lines(source, step));
            groups.requests.scripts(step, &["run"]);
            let Some(uses) = step.get("uses") else {
                continue;
            };
            let Some(pin) = uses
                .as_str()
                .and_then(|name| name.strip_prefix("fallow-rs/fallow@"))
            else {
                continue;
            };
            let line = uses
                .byte_range()
                .map_or(1, |span| line_of(source, span.start));
            if shared.contains(&(line - 1)) {
                // Keep only the anchored inputs. They get notes and no edits.
                let mut inputs = step
                    .get("with")
                    .map_or_else(Vec::new, |inputs| mapping_lines(source, inputs));
                inputs.retain(|line| shared.contains(line));
                groups.inputs.push(inputs);
                continue;
            }
            groups.requests.private_leak |= step.get("with").is_some_and(|inputs| {
                selects_private_leak_in_inputs(inputs, ["issue-types", "only-rules"])
            });
            if super::action_outputs::old_pin(pin) {
                notes.push((line,format!("The Action is pinned to `{pin}`. Use `fallow-rs/fallow@v3` or version 3.59 or newer, then repeat the migration")));
                continue;
            }
            groups
                .clone_steps
                .extend(CloneStep::action(source, step.get("with"), line, pin));
            if let Some(inputs) = step.get("with") {
                groups.inputs.push(mapping_lines(source, inputs));
            }
            if let Some(id) = step.get("id").and_then(|id| id.as_str()) {
                ids.push(id);
            }
        }
        super::action_outputs::collect(source, job, &ids, &mut edits);
    }
    let mut after = source.to_owned();
    edits.sort_unstable();
    edits.dedup();
    for at in edits.into_iter().rev() {
        if !shared.contains(&(line_of(source, at) - 1)) {
            after.replace_range(at..at + "issues".len(), "findings");
        }
    }
    (groups, after)
}

/// A block list starts below the key. Add job variables next to the key
/// so the new mapping stays outside the list.
fn fallow_template_key(parent: support::yaml::YamlNode<'_>) -> Option<support::yaml::YamlNode<'_>> {
    let value = parent.get("extends")?;
    if value.as_str() != Some(".fallow")
        && !value
            .as_sequence()
            .is_some_and(|mut items| items.any(|name| name.as_str() == Some(".fallow")))
    {
        return None;
    }
    parent
        .as_mapping()?
        .iter()
        .find_map(|(key, _)| (key.as_str() == Some("extends")).then_some(key))
}

/// A global health gate also applies to jobs that replace the command.
fn shared_health_command(
    source: &str,
    root: support::yaml::YamlNode<'_>,
    cross_file: bool,
) -> Option<(usize, &'static str)> {
    let command = root.get("variables")?.get("FALLOW_COMMAND")?;
    if command.as_str()? != "health" {
        return None;
    }
    let reason = if cross_file {
        "Check health jobs in `.gitlab-ci.yml` and its included files."
    } else if root.as_mapping()?.values().any(|job| {
        job.get("variables")
            .and_then(|vars| vars.get("FALLOW_COMMAND"))
            .is_some_and(|value| value.as_str() != Some("health"))
    }) {
        "Other jobs override `FALLOW_COMMAND`."
    } else {
        return None;
    };
    Some((line_of(source, command.byte_range()?.start) - 1, reason))
}

fn gitlab_variables(source: &str, root: support::yaml::YamlNode<'_>, included: bool) -> CiLines {
    let cross_file = included || root.get("include").is_some();
    let mut groups = CiLines {
        shared_health_command: shared_health_command(source, root, cross_file),
        ..CiLines::default()
    };
    let jobs = root.as_mapping().into_iter().flat_map(|map| map.values());
    let defaults = root.get("variables");
    let mut has_job = false;
    for (global, parent) in jobs.map(|job| (false, job)).chain([(true, root)]) {
        groups.headers.extend(mapping_lines(source, parent));
        groups
            .requests
            .scripts(parent, &["script", "before_script", "after_script"]);
        let vars = parent.get("variables");
        let selection = vars.and_then(|v| {
            [
                "FALLOW_COMMAND",
                "FALLOW_FAIL_ON_ISSUES",
                "FALLOW_ONLY",
                "FALLOW_SKIP",
            ]
            .into_iter()
            .find_map(|key| v.get(key))
        });
        // Global variables are defaults for all jobs. A promotion there
        // would also change jobs that override the command or disable the gate.
        let anchor = selection.or_else(|| fallow_template_key(parent));
        if !global && anchor.is_some() {
            has_job = true;
        }
        if !(global && has_job)
            && let Some(span) = anchor.and_then(|node| node.byte_range())
            && let Some(candidate) = CloneStep::new(
                source,
                vars,
                defaults,
                line_of(source, span.start),
                Kind::GitLab,
            )
        {
            groups.clone_steps.push(if global && cross_file {
                candidate.shared_defaults()
            } else {
                candidate
            });
        }
        if let Some(variables) = vars {
            groups.requests.private_leak |= selects_private_leak_in_inputs(
                variables,
                ["FALLOW_ONLY_RULES", "FALLOW_ISSUE_TYPES"],
            );
            groups.inputs.push(mapping_lines(source, variables));
        }
    }
    groups
}

fn yaml_document(source: &str, notes: &mut Vec<Note>) -> Option<support::yaml::YamlDocument> {
    match support::yaml::parse_with_locations(source) {
        Ok(document) => Some(document),
        Err(_) => {
            let before = notes.len();
            for (index, line) in source.lines().enumerate() {
                let replacements = manual_replacements(line);
                if !replacements.is_empty() {
                    notes.push((index + 1, format!("Cannot parse the YAML. {replacements}")));
                }
            }
            if notes.len() == before && (source.contains("fallow") || source.contains("FALLOW_")) {
                notes.push((
                    1,
                    "Cannot parse the YAML. Check its Fallow commands and inputs by hand".into(),
                ));
            }
            None
        }
    }
}

fn workflow(source: &str, notes: &mut Vec<Note>, mode: &mut CommandMode) -> String {
    let Some(document) = yaml_document(source, notes) else {
        return source.to_owned();
    };
    mode.notices
        .extend(command_notes::workflow_notes(source, document.root()));
    mode.notices
        .extend(unused_inputs::action_notes(source, document.root()));
    mode.notices.extend(super::action_outputs::version_notes(
        source,
        document.root(),
    ));
    let removed = removed_inputs::find(source, document.root(), removed_inputs::Wrapper::Action);
    let mut lines: Vec<String> = source.split_inclusive('\n').map(str::to_owned).collect();
    let shared = anchored_lines(&lines, notes);
    let (mut groups, after) = action_inputs(source, document.root(), &shared, notes);
    if after != source {
        lines = after.split_inclusive('\n').map(str::to_owned).collect();
    }
    groups.exclude_anchors(&shared, &lines, notes);
    command_lines(&mut lines, &["run"], &groups.headers, notes, mode);
    for step in groups.inputs {
        mode.note_wrapper_threshold(&lines, &step, ["command", "args", "threshold"]);
        mode.wrapper_args(&mut lines, &step, ["command", "args"], false, notes);
        mode.audit_args(&mut lines, &step, ["command", "args"], None, notes);
        rewrite_step(&mut lines, &step, notes, mode);
    }
    mode.apply_clone_gates(&mut lines, groups.clone_steps);
    removed_inputs::note_remaining(removed, source, &lines, notes);
    lines.concat()
}

/// Append a new YAML mapping entry after `after_index` without shifting line
/// indices of subsequent mapping blocks.
fn append_mapping_line(lines: &mut [String], after_index: usize, line_body: &str) {
    let indent = key_line(&lines[after_index])
        .map(|key| key.indent.to_owned())
        .unwrap_or_default();
    let crlf = lines.iter().any(|line| line.ends_with("\r\n"));
    let target = &mut lines[after_index];
    if target.ends_with("\r\n") {
        target.push_str(&indent);
        target.push_str(line_body);
        target.push_str("\r\n");
    } else if target.ends_with('\n') {
        target.push_str(&indent);
        target.push_str(line_body);
        target.push('\n');
    } else {
        target.push_str(if crlf { "\r\n" } else { "\n" });
        target.push_str(&indent);
        target.push_str(line_body);
    }
}

/// Rewrite the inputs of one Fallow Action step.
fn rewrite_step(
    lines: &mut [String],
    step: &[usize],
    notes: &mut Vec<Note>,
    mode: &mut CommandMode,
) {
    let command_line = step
        .iter()
        .copied()
        .find(|index| key_line(&lines[*index]).is_some_and(|key| key.key == "command"));
    let selected = command_line.and_then(|i| key_line(&lines[i]).map(|key| key.value.to_owned()));
    let command = command_line
        .and_then(|index| key_line(&lines[index]).and_then(|key| Command::parse(key.value)));
    let expand = wrapper_args::expand_structured(selected.as_deref(), lines, step);
    let mut new_command = None;
    for &index in step {
        let line = lines[index].clone();
        let Some(key) = key_line(&line) else { continue };
        let new_key = match key.key {
            "issue-types" => "only-rules",
            "only" | "only-analyses" => "only-analyses",
            "skip" | "skip-analyses" => "skip-analyses",
            "fail-on-issues" => "findings-gate",
            "command" => "command",
            _ => continue,
        };
        if key.key != new_key && wrapper_args::conflicting_input(lines, step, new_key) {
            notes.push((
                index + 1,
                format!(
                    "Combine `{}` and the existing selection under `{new_key}`",
                    key.key
                ),
            ));
            continue;
        }
        if matches!(new_key, "only-analyses" | "skip-analyses")
            && (dynamic_value(key.value) || selected.as_deref().is_some_and(dynamic_value))
            && !matches!(selected.as_deref(), Some("audit"))
        {
            notes.push((index+1,format!("Check the expression in `{}` and use `{new_key}`. On a bare run include architecture wherever the list names dead-code",key.key)));
            continue;
        }
        if dynamic_value(key.value) {
            notes.push((
                index + 1,
                format!("Check the expression in `{}` and use `{new_key}`", key.key),
            ));
            continue;
        }
        let replacement = if key.key == "issue-types" {
            issue_types_input(&line, &key, command).map_err(|note| notes.push((index + 1, note)))
        } else {
            Ok(renamed_input(&line, &key, expand, index, mode).map(|text| (text, None)))
        };
        if let Ok(Some((text, moved))) = replacement {
            lines[index] = text;
            new_command = moved.or(new_command);
        }
    }
    if let (Some(command), Some(index)) = (new_command, command_line) {
        let line = lines[index].clone();
        if let Some(key) = key_line(&line) {
            lines[index] = render(&line, &key, "command", command.name());
        }
    }
    let entries: Vec<MappingEntry<'_>> = step
        .iter()
        .filter_map(|&index| {
            key_line(&lines[index]).map(|key| MappingEntry {
                index,
                key: key.key,
                value: key.value,
            })
        })
        .collect();
    match classify_action_step(&entries, mode.health_gates) {
        Some(CiHealthAction::InsertLine {
            after_index,
            line_body,
        }) => append_mapping_line(lines, after_index, line_body),
        Some(CiHealthAction::Note(line, note)) => notes.push((line, note.to_owned())),
        None => {}
    }
}

/// The v4 form of an Action input that keeps its value or maps an analysis
/// list.
fn renamed_input(
    line: &str,
    key: &KeyLine<'_>,
    expand: bool,
    index: usize,
    mode: &mut CommandMode,
) -> Option<String> {
    match key.key {
        "command" if key.value == "dupes" => Some(render(line, key, "command", "duplication")),
        "command" if key.value == "check" => Some(render(line, key, "command", "dead-code")),
        "fail-on-issues" => Some(render(line, key, "findings-gate", key.value)),
        "only" | "only-analyses" | "skip" | "skip-analyses" => {
            let new_key = if key.key.starts_with("only") {
                "only-analyses"
            } else {
                "skip-analyses"
            };
            let value = mode.analysis_input(expand, key.value, index);
            Some(render(line, key, new_key, &value))
        }
        _ => None,
    }
}

/// The `only-rules` form of an `issue-types` input, and the new command when
/// the list moves to `architecture`.
fn issue_types_input(
    line: &str,
    key: &KeyLine<'_>,
    command: Option<Command>,
) -> Result<Option<(String, Option<Command>)>, String> {
    let Some(command) = command else {
        return Err(
            "Choose command dead-code or architecture and replace issue-types with only-rules"
                .into(),
        );
    };
    let list = rule_list(command, &split_names(key.value)).map_err(|reason| {
        format!(
            "Use only-rules for issue-types `{}`. Check the list because {reason}",
            key.value
        )
    })?;
    let moved = (list.command != command).then_some(list.command);
    Ok(Some((render(line, key, "only-rules", &list.names), moved)))
}

fn dynamic_value(value: &str) -> bool {
    value.contains('$') || value.starts_with(['&', '*', '|', '>', '[', '{'])
}

/// Whether the file reads the variable, as `$NAME` or `${NAME}`.
fn referenced(source: &str, name: &str) -> bool {
    source.contains(&format!("${{{name}}}"))
        || source
            .match_indices(&format!("${name}"))
            .any(|(at, found)| {
                !source[at + found.len()..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            })
}

fn gitlab_document(
    source: &str,
    root: support::yaml::YamlNode<'_>,
    shared_args: Option<&gitlab_audit::SharedArgs>,
    notes: &mut Vec<Note>,
    mode: &mut CommandMode,
) -> String {
    mode.notices
        .extend(command_notes::gitlab_notes(source, root));
    let mut lines: Vec<String> = source.split_inclusive('\n').map(str::to_owned).collect();
    let removed = removed_inputs::find(source, root, removed_inputs::Wrapper::GitLab);
    let mut groups = gitlab_variables(source, root, mode.gitlab_include);
    let anchored = anchored_lines(&lines, notes);
    // Merged keys can point into an anchor outside the job. Check their
    // locations before excluding lines that must never be edited.
    let selections =
        mode.pipeline
            .shared_selection(source, root, &lines, &groups.inputs, &anchored);
    groups.exclude_anchors(&anchored, &lines, notes);
    mode.pipeline
        .note_conditional_type_aware(source, root, notes);
    command_lines(
        &mut lines,
        &["script", "before_script", "after_script"],
        &groups.headers,
        notes,
        mode,
    );
    let shared = referenced(source, "FALLOW_ARGS");
    for (indices, shared_selection) in groups.inputs.into_iter().zip(selections) {
        let usage = shared_args.and_then(|args| {
            indices
                .iter()
                .find_map(|i| args.get(i).map(|usage| (*i, usage)))
        });
        mode.note_wrapper_threshold(
            &lines,
            &indices,
            ["FALLOW_COMMAND", "FALLOW_ARGS", "FALLOW_THRESHOLD"],
        );
        mode.wrapper_args(
            &mut lines,
            &indices,
            ["FALLOW_COMMAND", "FALLOW_ARGS"],
            shared || usage.is_some() || shared_selection,
            notes,
        );
        if let Some((index, gitlab_audit::ArgumentUse::Local(note))) = usage {
            notes.push((index + 1, note.clone()));
        } else {
            let reason = match usage {
                Some((_, gitlab_audit::ArgumentUse::Shared(reason))) => Some(*reason),
                _ => shared.then_some(""),
            };
            mode.audit_args(
                &mut lines,
                &indices,
                ["FALLOW_COMMAND", "FALLOW_ARGS"],
                reason,
                notes,
            );
        }
        rewrite_variables(
            source,
            &mut lines,
            &indices,
            notes,
            mode,
            groups.shared_health_command,
        );
    }
    mode.apply_clone_gates(&mut lines, groups.clone_steps);
    removed_inputs::note_remaining(removed, source, &lines, notes);
    lines.concat()
}

fn unresolved_selector(key: &str, value: &str, command: Option<&str>) -> bool {
    matches!(key, "FALLOW_ONLY_ANALYSES" | "FALLOW_SKIP_ANALYSES")
        && command != Some("audit")
        && (dynamic_value(value)
            || command.is_some_and(dynamic_value)
            || (command.is_none()
                && super::unread::architecture_change(&["--only", value]).is_some()))
}

fn rewrite_variables(
    source: &str,
    lines: &mut [String],
    indices: &[usize],
    notes: &mut Vec<Note>,
    mode: &mut CommandMode,
    shared_health_command: Option<(usize, &'static str)>,
) {
    let command_name = indices.iter().find_map(|&at| {
        key_line(&lines[at])
            .filter(|key| key.key == "FALLOW_COMMAND")
            .map(|key| key.value.to_owned())
    });
    let expand = wrapper_args::expand_structured(command_name.as_deref(), lines, indices);
    for &index in indices {
        let line = lines[index].clone();
        let Some(key) = key_line(&line) else { continue };
        let new_key = match key.key {
            "FALLOW_COMMAND" => "FALLOW_COMMAND",
            "FALLOW_ONLY" | "FALLOW_ONLY_ANALYSES" => "FALLOW_ONLY_ANALYSES",
            "FALLOW_SKIP" | "FALLOW_SKIP_ANALYSES" => "FALLOW_SKIP_ANALYSES",
            "FALLOW_ISSUE_TYPES" => "FALLOW_ONLY_RULES",
            "FALLOW_FAIL_ON_ISSUES" => "FALLOW_FINDINGS_GATE",
            _ => continue,
        };
        if unresolved_selector(new_key, key.value, command_name.as_deref()) {
            notes.push((
                index + 1,
                format!(
                    "Check the value of {} and use {new_key}. On a bare run include architecture wherever the list names dead-code",
                    key.key
                ),
            ));
            continue;
        }
        if dynamic_value(key.value)
            || (key.key != new_key && wrapper_args::conflicting_input(lines, indices, new_key))
        {
            notes.push((
                index + 1,
                format!("Check the value of {} and use {new_key}", key.key),
            ));
            continue;
        }
        let value = match key.key {
            "FALLOW_COMMAND" => match key.value {
                "dupes" => "duplication".to_owned(),
                "check" => "dead-code".to_owned(),
                _ => continue,
            },
            "FALLOW_ONLY" | "FALLOW_SKIP" | "FALLOW_ONLY_ANALYSES" | "FALLOW_SKIP_ANALYSES" => {
                if referenced(source, key.key) {
                    notes.push((
                        index + 1,
                        format!(
                            "This file reads `${}`. Check the analysis list and its references",
                            key.key
                        ),
                    ));
                    continue;
                }
                mode.analysis_input(expand, key.value, index)
            }
            "FALLOW_ISSUE_TYPES" => match gitlab_rules(command_name.as_deref(), key.value) {
                Ok(names) => names,
                Err(note) => {
                    notes.push((index + 1, note));
                    continue;
                }
            },
            _ => key.value.to_owned(),
        };
        if referenced(source, key.key) {
            notes.push((
                index + 1,
                format!(
                    "This file reads `${}`. Update the references and use `{new_key}: {value}`",
                    key.key
                ),
            ));
        } else {
            lines[index] = render(&line, &key, new_key, &value);
        }
    }
    rewrite_gitlab_gate(
        lines,
        indices,
        notes,
        mode.health_gates,
        shared_health_command,
    );
}

fn rewrite_gitlab_gate(
    lines: &mut [String],
    indices: &[usize],
    notes: &mut Vec<Note>,
    mut health_gates: HealthGateOptions,
    shared_health_command: Option<(usize, &'static str)>,
) {
    let entries: Vec<MappingEntry<'_>> = indices
        .iter()
        .filter_map(|&index| {
            key_line(&lines[index]).map(|key| MappingEntry {
                index,
                key: key.key,
                value: key.value,
            })
        })
        .collect();
    // For shared defaults, show the proposed edit as a job-level note in
    // both modes. A global opt-out conflicts with promotion in other jobs.
    let shared = shared_health_command.filter(|(index, _)| indices.contains(index));
    health_gates.preserve |= shared.is_some();
    match classify_gitlab_variables(&entries, health_gates) {
        Some(CiHealthAction::InsertLine {
            after_index,
            line_body,
        }) => {
            if let Some((_, reason)) = shared {
                notes.push((
                    after_index + 1,
                    format!("In v4, `FALLOW_COMMAND: health` gates on blocking findings. {reason} Set `{line_body}` only in the health jobs that should keep the v3 behavior"),
                ));
            } else {
                append_mapping_line(lines, after_index, line_body);
            }
        }
        Some(CiHealthAction::Note(line, note)) => notes.push((line, note.to_owned())),
        None => {}
    }
}

fn gitlab_rules(command_name: Option<&str>, value: &str) -> Result<String, String> {
    let Some(command) = Command::parse(command_name.unwrap_or("dead-code")) else {
        return Err(
            "Check FALLOW_COMMAND before replacing FALLOW_ISSUE_TYPES with FALLOW_ONLY_RULES"
                .into(),
        );
    };
    let list = rule_list(command, &split_names(value)).map_err(|reason| {
        format!("Change FALLOW_ISSUE_TYPES to FALLOW_ONLY_RULES. Check `{value}` because {reason}")
    })?;
    if command != list.command {
        return Err(format!(
            "FALLOW_ISSUE_TYPES `{value}` needs FALLOW_COMMAND: {} with FALLOW_ONLY_RULES: {}",
            list.command.name(),
            list.names
        ));
    }
    Ok(list.names)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn gitlab(source: &str, notes: &mut Vec<Note>, mode: &mut CommandMode) -> String {
        let Some(document) = yaml_document(source, notes) else {
            return source.to_owned();
        };
        let mut jobs = gitlab_audit::AuditJobs::default();
        mode.pipeline.collect(document.root());
        jobs.collect(source, ".gitlab-ci.yml", document.root());
        let shared = jobs.resolve_jobs(&mut Vec::new());
        gitlab_document(
            source,
            document.root(),
            shared.get(".gitlab-ci.yml"),
            notes,
            mode,
        )
    }

    #[test]
    fn private_leak_conflicts_require_a_selection_in_an_invocation() {
        for (source, kind) in [
            (
                r#"{"scripts":{"check":"npx fallow dead-code --only-rules=unused-file,private-type-leak"}}"#,
                Kind::PackageJson,
            ),
            (
                "jobs:\n  lint:\n    steps:\n      - run: fallow dead-code --private-type-leaks\n",
                Kind::Workflow,
            ),
            (
                "jobs:\n  lint:\n    steps:\n      - uses: fallow-rs/fallow@v3\n        with:\n          only-rules: |\n            private-type-leak\n",
                Kind::Workflow,
            ),
            (
                "variables:\n  FALLOW_ISSUE_TYPES: private-type-leaks\n",
                Kind::GitLab,
            ),
        ] {
            assert!(selections(source, kind).private_leak, "{source}");
        }
        for script in [
            "fallow dead-code --skip-rules private-type-leak",
            "fallow dead-code -- --private-type-leaks",
            "echo fallow dead-code --private-type-leaks",
            "fallow dead-code # --private-type-leaks",
        ] {
            assert!(!selects_private_leak(script), "{script}");
        }
    }

    #[test]
    fn package_json_scripts_keep_their_formatting() {
        let source = "{\n  \"scripts\": {\n    \"lint\": \"eslint .\",\n    \"dead\": \"fallow dead-code --unused-exports\"\n  }\n}\n";
        let mut notes = Vec::new();
        assert_eq!(
            package_json(source, &mut notes, &mut CommandMode::default()),
            "{\n  \"scripts\": {\n    \"lint\": \"eslint .\",\n    \"dead\": \"fallow dead-code --only-rules unused-export\"\n  }\n}\n"
        );
        assert!(notes.is_empty());
    }

    fn explains_shared_audit_args(note: &str) -> bool {
        note.contains("$FALLOW_ARGS")
            && note.contains("`--ci` alone fails on counted warnings only from v4")
            && note.contains("both 3.59 and v4, add `--fail-on-findings` next to `--ci`")
            && note.contains(
                "remove `--fail-on-issues` and replace `--ci` with `--format sarif --quiet`",
            )
    }

    #[test]
    fn audit_migration_reports_shared_arguments_and_format_overrides() {
        let dir = tempfile::tempdir().unwrap();
        // The CLI root is canonical. A temporary directory can be below a link.
        let root = dunce::canonicalize(dir.path()).unwrap();
        let source = "variables:\n  FALLOW_COMMAND: audit\n  FALLOW_ARGS: --ci\n  FALLOW_FORMAT: json\ntest:\n  script:\n    - fallow $FALLOW_COMMAND $FALLOW_ARGS\n    - fallow audit --ci\n";
        std::fs::write(root.join(".gitlab-ci.yml"), source).unwrap();
        for preserve in [false, true] {
            let mut plan = Plan::new(&root);
            add(
                &mut plan,
                &[],
                &Disabled::default(),
                HealthGateOptions::from_config(preserve, &serde_json::Value::Null),
            )
            .unwrap();
            assert!(
                plan.notes
                    .iter()
                    .any(|note| explains_shared_audit_args(note))
            );
            assert_eq!(
                plan.notes.iter().any(|note| note.contains("FALLOW_FORMAT")),
                preserve
            );
            assert!(
                plan.changes()
                    .iter()
                    .all(|change| !change.diff.contains("-  FALLOW_ARGS:"))
            );
        }
    }

    #[test]
    fn gitlab_keeps_summary_when_security_inherits_the_arguments() {
        let source = "variables:\n  FALLOW_COMMAND: duplication\n  FALLOW_ARGS: --summary\nscan:\n  variables:\n    FALLOW_COMMAND: security\n";
        let mut notes = Vec::new();
        assert_eq!(
            gitlab(source, &mut notes, &mut CommandMode::default()),
            source
        );
        assert!(notes.iter().any(|(line, note)| {
            *line == 3 && note.contains("--summary") && note.contains("security")
        }));
    }

    #[test]
    fn gitlab_audit_args_in_another_mapping_need_a_manual_check() {
        for source in [
            "variables:\n  FALLOW_COMMAND: audit\nlint:\n  variables:\n    FALLOW_ARGS: --ci\n",
            "variables:\n  FALLOW_ARGS: --fail-on-warnings\nlint:\n  variables:\n    FALLOW_COMMAND: audit\n",
        ] {
            let mut notes = Vec::new();
            assert_eq!(
                gitlab(source, &mut notes, &mut CommandMode::default()),
                source
            );
            if source.starts_with("variables:\n  FALLOW_COMMAND") {
                assert_eq!(notes.len(), 1);
                assert_eq!(notes[0].0, 5);
                assert!(notes[0].1.contains(
                    "Check job `lint` with `FALLOW_COMMAND: audit` from global variables"
                ));
            } else {
                assert!(
                    notes
                        .iter()
                        .any(|(_, note)| explains_shared_audit_args(note))
                );
            }
        }
    }

    #[test]
    fn audit_wrapper_args_keep_the_json_format_and_yaml_quotes() {
        let workflow_source = "jobs:\n  lint:\n    steps:\n      - uses: fallow-rs/fallow@v3\n        with:\n          command: audit\n          args: '--fail-on-warnings --ci'\n";
        let variables = "variables:\n  FALLOW_COMMAND: audit\n  FALLOW_ARGS: --fail-on-issues\n";
        let mut mode = CommandMode {
            health_gates: HealthGateOptions::from_config(true, &serde_json::Value::Null),
            ..Default::default()
        };
        let mut notes = Vec::new();
        assert_eq!(
            workflow(workflow_source, &mut notes, &mut mode),
            workflow_source.replace("--fail-on-warnings --ci", "--fail-on-findings")
        );
        assert_eq!(
            gitlab(variables, &mut notes, &mut mode),
            variables.replace("--fail-on-issues", "\"\"")
        );
        assert!(notes.is_empty());
    }

    #[test]
    fn workflow_inputs_and_run_lines_take_the_v4_names() {
        let source = "\
jobs:
  fallow:
    steps:
      - uses: actions/checkout@v4
      - run: npx fallow dead-code --unused-files
      - uses: fallow-rs/fallow@v3
        with:
          command: dead-code
          issue-types: 'circular-deps, package-cycles'  # cycles only
          fail-on-issues: false
      - uses: fallow-rs/fallow@v3
        with:
          only: dupes,health
      - uses: other/action@v1
        with:
          only: dupes
";
        let mut notes = Vec::new();
        let after = workflow(source, &mut notes, &mut CommandMode::default());
        assert_eq!(
            after,
            "\
jobs:
  fallow:
    steps:
      - uses: actions/checkout@v4
      - run: npx fallow dead-code --only-rules unused-file
      - uses: fallow-rs/fallow@v3
        with:
          command: architecture
          only-rules: 'circular-dependency,package-cycle'  # cycles only
          findings-gate: false
      - uses: fallow-rs/fallow@v3
        with:
          only-analyses: duplication,health
      - uses: other/action@v1
        with:
          only: dupes
"
        );
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn only_step_commands_outside_anchors_are_rewritten() {
        let source = "jobs:
  lint:
    name: |
      run: fallow dead-code --unused-files
    steps:
      - run: &anchor fallow dead-code --unused-files
      - run: *anchor
      - run: |
          fallow dead-code \\
            --unused-files
      - run: >
          fallow dead-code
          --unused-types
      - run: fallow dead-code --unused-exports
      - uses: fallow-rs/fallow@v3
        with: &common
          command: dead-code
          issue-types: unused-exports
      - uses: someone/else@v1
        with: *common
      - uses: other/action@v1
        with:
          run: fallow dead-code --unused-files
";
        let mut notes = Vec::new();
        assert_eq!(
            workflow(source, &mut notes, &mut CommandMode::default()),
            source.replace(" --unused-exports", " --only-rules unused-export")
        );
        for (line, replacement) in [
            (6, "unused-file"),
            (9, "unused-file"),
            (12, "unused-type"),
            (18, "only-rules"),
        ] {
            assert!(
                notes
                    .iter()
                    .any(|(at, hint)| *at == line && hint.contains(replacement)),
                "{notes:?}"
            );
        }
    }

    #[test]
    fn pinned_steps_keep_their_inputs_and_outputs() {
        for pin in ["v3.58.0", "0123456789abcdef"] {
            let source = format!(
                "jobs:\n  lint:\n    steps:\n      - uses: fallow-rs/fallow@{pin}\n        id: report\n        with:\n          command: dupes\n      - if: steps.report.outputs.issues == '1'\n        run: exit 1\n"
            );
            let mut notes = Vec::new();
            assert_eq!(
                workflow(&source, &mut notes, &mut CommandMode::default()),
                source
            );
            assert_eq!(notes.len(), 1);
            assert_eq!(notes[0].0, 4);
            assert!(notes[0].1.contains(pin));
        }
    }

    #[test]
    fn outputs_stay_in_their_job_and_in_expressions() {
        let source = "\
jobs:
  a:
    steps:
      - uses: fallow-rs/fallow@v3
        id: report
        env:
          command: dupes
      - run: echo 'steps.report.outputs.issues' ${{ steps.report.outputs.issues }}
      - run: echo ${{ contains('steps.report.outputs.issues', steps.report.outputs.issues) }}
      - if: steps.report.outputs.issues != '0' # steps.report.outputs.issues
        run: exit 1
  b:
    steps:
      - id: report
        run: echo 'issues=1' >> \"$GITHUB_OUTPUT\"
      - if: steps.report.outputs.issues == '1'
        run: echo one
";
        let mut notes = Vec::new();
        let after = workflow(source, &mut notes, &mut CommandMode::default());
        assert!(
            after.contains(
                "echo 'steps.report.outputs.issues' ${{ steps.report.outputs.findings }}"
            ),
            "{after}"
        );
        assert!(
            after.contains("- if: steps.report.outputs.findings != '0'"),
            "{after}"
        );
        assert!(
            after.contains("- if: steps.report.outputs.issues == '1'"),
            "{after}"
        );
        assert!(after.contains("command: dupes"), "{after}");
        assert!(
            after
                .contains("contains('steps.report.outputs.issues', steps.report.outputs.findings)"),
            "{after}"
        );
        assert!(after.contains("# steps.report.outputs.issues"), "{after}");
    }

    #[test]
    fn a_gitlab_variable_read_in_rules_stays() {
        let source = "\
fallow:
  variables:
    FALLOW_COMMAND: dupes
  rules:
    - if: '$FALLOW_COMMAND == \"dupes\"'
";
        let mut notes = Vec::new();
        assert_eq!(
            gitlab(source, &mut notes, &mut CommandMode::default()),
            source
        );
        assert_eq!(notes.len(), 1);
        assert!(referenced("${FALLOW_ONLY}", "FALLOW_ONLY"));
        assert!(!referenced("$FALLOW_ONLY_RULES", "FALLOW_ONLY"));
    }

    #[test]
    fn gitlab_variables_take_the_v4_names() {
        let source = "\
variables:
  FALLOW_COMMAND: \"check\"
  FALLOW_ISSUE_TYPES: \"unused-files,unused-deps\"
  FALLOW_FAIL_ON_ISSUES: \"false\"
  FALLOW_SKIP_LOCAL: \"true\"
  FALLOW_SKIP: dupes
";
        let mut notes = Vec::new();
        assert_eq!(
            gitlab(source, &mut notes, &mut CommandMode::default()),
            "\
variables:
  FALLOW_COMMAND: \"dead-code\"
  FALLOW_ONLY_RULES: \"unused-file,unused-deps,misplaced-deps\"
  FALLOW_FINDINGS_GATE: \"false\"
  FALLOW_SKIP_LOCAL: \"true\"
  FALLOW_SKIP_ANALYSES: duplication
"
        );
        let source = "variables:\n  FALLOW_ISSUE_TYPES: circular-deps\n";
        assert_eq!(
            gitlab(source, &mut notes, &mut CommandMode::default()),
            source
        );
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert_eq!(notes[0].0, 5);
        assert!(notes[0].1.contains("duplication.skipLocal"));
        assert_eq!(notes[1].0, 2);
    }

    #[test]
    fn other_command_files_are_listed_with_their_line() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".husky")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::write(
            root.join("Makefile"),
            "lint:\n\tfallow dead-code --unused-files\n",
        )
        .unwrap();
        std::fs::write(root.join(".husky/pre-commit"), "npx fallow dead-code\n").unwrap();
        std::fs::write(
            root.join("node_modules/x/run.sh"),
            "fallow dead-code --unused-files\n",
        )
        .unwrap();
        std::fs::write(
            root.join("package.json"),
            "{\"scripts\":{\"a\":\"fallow dead-code --unused-files\"}}",
        )
        .unwrap();
        std::fs::write(root.join("verify"), "fallow dupes --fail-on-issues\n").unwrap();
        let handled = FxHashSet::from_iter([root.join("package.json")]);
        let found = other_files(
            root,
            command_files(root),
            &handled,
            &Disabled::default(),
            HealthGateOptions::from_config(
                false,
                &serde_json::json!({"duplication": {"ignoreDefaults": false}}),
            ),
            &mut super::super::config_paths::SharedConfigs::default(),
        )
        .unwrap();
        assert_eq!(
            found,
            vec![
                (
                    root.join(".husky/pre-commit"),
                    1,
                    command_notes::script_notes("npx fallow dead-code").remove(0)
                ),
                (
                    root.join("Makefile"),
                    2,
                    "Use `fallow dead-code --only-rules unused-file`.".into()
                ),
                (
                    root.join("verify"),
                    1,
                    "Use `fallow duplication --fail-on-findings`.".into()
                )
            ]
        );
    }

    #[test]
    fn preserve_health_view_rewrites_are_idempotent_and_keep_multiline_siblings_intact() {
        let mut mode = CommandMode {
            health_gates: HealthGateOptions::from_config(true, &serde_json::Value::Null),
            ..Default::default()
        };
        let pkg = "{\n  \"scripts\": {\n    \"score\": \"fallow health --score\"\n  }\n}\n";
        let mut notes = Vec::new();
        let pkg_once = package_json(pkg, &mut notes, &mut mode);
        assert!(notes.is_empty(), "{notes:?}");
        assert!(pkg_once.contains("\"fallow health --score --no-findings-gate\""));
        let pkg_twice = package_json(&pkg_once, &mut notes, &mut mode);
        assert_eq!(pkg_twice, pkg_once);
        assert!(notes.is_empty(), "{notes:?}");

        let wf = "\
jobs:
  health:
    steps:
      - uses: fallow-rs/fallow@v3
        with:
          command: health
          score: true
          workspace: |
            apps/web
            apps/api
";
        let wf_once = workflow(wf, &mut notes, &mut mode);
        assert!(notes.is_empty(), "{notes:?}");
        assert!(
            support::yaml::parse_with_locations(&wf_once).is_ok(),
            "multiline sibling must stay valid YAML:\n{wf_once}"
        );
        assert!(wf_once.contains("command: health\n          findings-gate: false\n"));
        let wf_twice = workflow(&wf_once, &mut notes, &mut mode);
        assert_eq!(wf_twice, wf_once);
        assert!(notes.is_empty(), "{notes:?}");

        let gl = "\
health:
  variables:
    FALLOW_COMMAND: health
    FALLOW_SCORE: \"true\"
";
        let gl_once = gitlab(gl, &mut notes, &mut mode);
        assert!(notes.is_empty(), "{notes:?}");
        assert!(gl_once.contains("FALLOW_COMMAND: health\n    FALLOW_FINDINGS_GATE: \"false\"\n"));
        let gl_twice = gitlab(&gl_once, &mut notes, &mut mode);
        assert_eq!(gl_twice, gl_once);
        assert!(notes.is_empty(), "{notes:?}");
    }
}
