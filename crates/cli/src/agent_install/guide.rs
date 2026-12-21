//! Guide step: `AGENTS.md` (every harness) plus the `@AGENTS.md` import files
//! for harnesses that do not read `AGENTS.md` directly (`CLAUDE.md` for Claude
//! Code and `GEMINI.md` for Gemini CLI).
//!
//! Files fallow creates whole carry an `authored` marker with a hash of the
//! content minus managed blocks. Uninstall deletes such a file only while the
//! content still hashes to that value; otherwise only managed blocks go.

use crate::agent_install::CtxFlags;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::{
    Ctx, Harness, MARKER_PREFIX, MARKER_VERSION, Reason, Scope, Step, StepReport, StepStatus,
};
use crate::setup_hooks::{
    AGENTS_BLOCK_START, AgentsOutcome, CLAUDE_GATE_DIR, CODEX_GATE_DIR, GROK_GATE_DIR,
    agents_block_body, agents_block_strict, find_managed_block_bounds, remove_managed_block,
    strip_managed_block, upsert_managed_block,
};
use crate::state_file::read_optional_text;

const AGENTS_FILE: &str = "AGENTS.md";
const CLAUDE_FILE: &str = "CLAUDE.md";
const GEMINI_FILE: &str = "GEMINI.md";
const IMPORT_LINE: &str = "@AGENTS.md";

#[derive(Clone, Copy)]
struct ImportSpec {
    harness: Harness,
    file: &'static str,
    block_key: &'static str,
    harness_name: &'static str,
}

const CLAUDE_IMPORT: ImportSpec = ImportSpec {
    harness: Harness::Claude,
    file: CLAUDE_FILE,
    block_key: "claude-import",
    harness_name: "Claude Code",
};

const GEMINI_IMPORT: ImportSpec = ImportSpec {
    harness: Harness::Gemini,
    file: GEMINI_FILE,
    block_key: "gemini-import",
    harness_name: "Gemini CLI",
};

const ALL_IMPORTS: [ImportSpec; 2] = [CLAUDE_IMPORT, GEMINI_IMPORT];

fn authored_marker_prefix() -> String {
    format!("<!-- {MARKER_PREFIX} {MARKER_VERSION} authored sha256=")
}

fn import_start(block_key: &str) -> String {
    format!("<!-- {MARKER_PREFIX} {MARKER_VERSION} {block_key}:start -->")
}

fn import_end(block_key: &str) -> String {
    format!("<!-- {MARKER_PREFIX} {MARKER_VERSION} {block_key}:end -->")
}

pub fn install(ctx: &Ctx, harnesses: &[Harness]) -> Vec<StepReport> {
    let mut steps: Vec<StepReport> = Vec::new();
    if ctx.flags.contains(CtxFlags::USER) {
        steps.push(
            StepReport::new(None, Step::Guide, StepStatus::Skipped, Scope::Local)
                .reason(Reason::UserScopeUnsupported)
                .detail(
                    "AGENTS.md, CLAUDE.md, and GEMINI.md are project files; rerun without --user",
                ),
        );
        return steps;
    }
    steps.push(install_agents_guide(ctx, harnesses));
    for spec in ALL_IMPORTS {
        if harnesses.contains(&spec.harness) {
            steps.push(install_import(ctx, spec));
        }
    }
    steps
}

#[cfg(test)]
pub fn uninstall(ctx: &Ctx, harnesses: &[Harness]) -> Vec<StepReport> {
    uninstall_with_remaining(ctx, harnesses, &[])
}

/// Remove managed guides for `harnesses`. When `remaining_harnesses` is
/// non-empty (a selective `--harness` uninstall while another project harness
/// still uses `AGENTS.md`), leave `AGENTS.md` untouched and name the remaining
/// harnesses in `detail`.
pub fn uninstall_with_remaining(
    ctx: &Ctx,
    harnesses: &[Harness],
    remaining_harnesses: &[Harness],
) -> Vec<StepReport> {
    let mut steps: Vec<StepReport> = Vec::new();
    if ctx.flags.contains(CtxFlags::USER) {
        return steps;
    }
    for spec in ALL_IMPORTS {
        if harnesses.contains(&spec.harness) {
            steps.push(uninstall_import(ctx, spec));
        }
    }
    if remaining_harnesses.is_empty() {
        steps.push(uninstall_agents_guide(ctx));
    } else {
        let names = remaining_harnesses
            .iter()
            .map(|h| h.display_name())
            .collect::<Vec<_>>()
            .join(", ");
        let path = ctx.root.join(AGENTS_FILE);
        steps.push(
            StepReport::new(None, Step::Guide, StepStatus::Unchanged, Scope::Shared)
                .path(ctx, &path)
                .detail(format!("kept because {names} still uses AGENTS.md")),
        );
    }
    steps
}

/// The project gate directories that the hooks step writes for `harnesses`.
fn gate_dirs(harnesses: &[Harness]) -> Vec<&'static str> {
    harnesses
        .iter()
        .filter_map(|harness| match harness {
            Harness::Claude => Some(CLAUDE_GATE_DIR),
            Harness::Codex => Some(CODEX_GATE_DIR),
            Harness::Grok => Some(GROK_GATE_DIR),
            Harness::Opencode | Harness::Gemini | Harness::Copilot => None,
        })
        .collect()
}

fn install_agents_guide(ctx: &Ctx, harnesses: &[Harness]) -> StepReport {
    let path = ctx.root.join(AGENTS_FILE);
    let base =
        StepReport::new(None, Step::Guide, StepStatus::Written, Scope::Shared).path(ctx, &path);
    if let Some(link) = ctx.symlink_on([path.as_path()]) {
        return base.symlinked(ctx, &link);
    }
    let existing = match read_optional_text(&path) {
        Ok(existing) => existing,
        Err(error) => return failed(ctx, &path, error),
    };
    // The guide step runs before the hooks step: the gates that this run
    // writes take its strict choice, and other gates keep their mode.
    let body = agents_block_body(
        &ctx.root,
        agents_block_strict(&ctx.root, ctx.strict, &gate_dirs(harnesses)),
    );

    let Some(existing) = existing else {
        if ctx.flags.contains(CtxFlags::DRY_RUN) {
            return base.detail("scaffold with the fallow task map");
        }
        let guide = current_guide(&ctx.root);
        if let Err(error) = std::fs::write(&path, guide) {
            return failed(ctx, &path, error);
        }
        if let Err(error) = upsert_managed_block(&path, &body, false) {
            return failed(ctx, &path, error);
        }
        return match stamp_authored(&path) {
            Ok(()) => base.detail("scaffolded with the fallow task map"),
            Err(error) => failed(ctx, &path, error),
        };
    };

    if let Some(guide) = refreshed_guide(&ctx.root, &existing) {
        let base = base.detail("fallow task map updated to this version");
        if ctx.flags.contains(CtxFlags::DRY_RUN) {
            return base;
        }
        let written = std::fs::write(&path, guide)
            .and_then(|()| upsert_managed_block(&path, &body, false))
            .and_then(|_| stamp_authored(&path));
        return match written {
            Ok(()) => base,
            Err(error) => failed(ctx, &path, error),
        };
    }

    match upsert_managed_block(&path, &body, ctx.flags.contains(CtxFlags::DRY_RUN)) {
        Ok(AgentsOutcome::Inserted | AgentsOutcome::Replaced) => base.detail("fallow checks block"),
        Ok(AgentsOutcome::Unchanged) => base.with_status(StepStatus::Unchanged),
        Ok(AgentsOutcome::MalformedPreserved) => base
            .with_status(StepStatus::Refused)
            .reason(Reason::ManagedBlockMalformed)
            .detail("fallow markers are out of order; repair AGENTS.md by hand"),
        Ok(AgentsOutcome::Removed | AgentsOutcome::NotPresent) => {
            base.with_status(StepStatus::Unchanged)
        }
        Err(error) => failed(ctx, &path, error),
    }
}

fn current_guide(root: &Path) -> String {
    crate::init::build_agents_guide(&crate::init::detect_project(root))
}

/// The guide of this version for a file that fallow wrote and nobody edited.
/// The managed blocks of the file stay, and the caller adds the stamp. `None`
/// when the user edited the file or when the guide is current.
fn refreshed_guide(root: &Path, existing: &str) -> Option<String> {
    if !authored_unmodified(existing) {
        return None;
    }
    let mut text = current_guide(root);
    if normalized_for_hash(existing).trim_end() == text.trim_end() {
        return None;
    }
    let blocks = find_managed_block_bounds(existing).into_iter().chain(
        ALL_IMPORTS
            .iter()
            .filter_map(|spec| import_block_bounds(existing, spec.block_key)),
    );
    for (start, end) in blocks {
        text.push('\n');
        text.push_str(existing[start..end].trim_end());
        text.push('\n');
    }
    Some(text)
}

/// The lines of the project guide with a command that v4 removed. The guide
/// has text of the user, so install does not edit these lines.
pub fn stale_lines(ctx: &Ctx) -> Vec<usize> {
    let path = ctx.root.join(AGENTS_FILE);
    if ctx.symlink_on([path.as_path()]).is_some() {
        return Vec::new();
    }
    match read_optional_text(&path) {
        Ok(Some(text)) if !authored_unmodified(&text) => {
            crate::migrate::v4::invocations::removed_command_lines(&text)
        }
        _ => Vec::new(),
    }
}

/// Whether the file is a guide of an earlier version that install replaces.
pub fn is_outdated(root: &Path, text: &str) -> bool {
    refreshed_guide(root, text).is_some()
}

fn install_import(ctx: &Ctx, spec: ImportSpec) -> StepReport {
    let path = ctx.root.join(spec.file);
    let base = StepReport::new(
        Some(spec.harness),
        Step::Guide,
        StepStatus::Written,
        Scope::Shared,
    )
    .path(ctx, &path);
    if let Some(link) = ctx.symlink_on([path.as_path()]) {
        return base.symlinked(ctx, &link);
    }
    if file_links_to_agents(&ctx.root, spec.file) {
        return base
            .with_status(StepStatus::Unchanged)
            .detail(links_to_agents_detail(spec));
    }
    let existing = match read_optional_text(&path) {
        Ok(existing) => existing,
        Err(error) => return failed_for(ctx, Some(spec.harness), &path, error),
    };

    let Some(existing) = existing else {
        if ctx.flags.contains(CtxFlags::DRY_RUN) {
            return base.detail("create with an @AGENTS.md import");
        }
        let body = import_block(spec.block_key);
        let content = format!(
            "{}\n{body}",
            authored_marker_prefix_line(&normalized_for_hash(&body))
        );
        return match std::fs::write(&path, content) {
            Ok(()) => base.detail("created with an @AGENTS.md import"),
            Err(error) => failed_for(ctx, Some(spec.harness), &path, error),
        };
    };

    if has_import_line(&existing) {
        return base.with_status(StepStatus::Unchanged);
    }
    let start = import_start(spec.block_key);
    let end = import_end(spec.block_key);
    if existing.contains(&start) || existing.contains(&end) {
        return base
            .with_status(StepStatus::Refused)
            .reason(Reason::ManagedBlockMalformed)
            .detail(format!(
                "fallow import markers exist without the import line; repair {} by hand",
                spec.file
            ));
    }
    if ctx.flags.contains(CtxFlags::DRY_RUN) {
        return base.detail("append an @AGENTS.md import block");
    }
    let mut next = existing;
    if !next.ends_with('\n') {
        next.push('\n');
    }
    next.push('\n');
    next.push_str(&import_block(spec.block_key));
    match std::fs::write(&path, next) {
        Ok(()) => base.detail("appended an @AGENTS.md import block"),
        Err(error) => failed_for(ctx, Some(spec.harness), &path, error),
    }
}

fn uninstall_agents_guide(ctx: &Ctx) -> StepReport {
    let path = ctx.root.join(AGENTS_FILE);
    let base =
        StepReport::new(None, Step::Guide, StepStatus::Removed, Scope::Shared).path(ctx, &path);
    if let Some(link) = ctx.symlink_on([path.as_path()]) {
        return base.symlinked(ctx, &link);
    }
    let existing = match read_optional_text(&path) {
        Ok(Some(existing)) => existing,
        Ok(None) => {
            return base
                .with_status(StepStatus::Unchanged)
                .detail("not present");
        }
        Err(error) => return failed(ctx, &path, error),
    };
    if authored_unmodified(&existing) {
        if ctx.flags.contains(CtxFlags::DRY_RUN) {
            return base.detail("delete the file fallow authored");
        }
        return match std::fs::remove_file(&path) {
            Ok(()) => base.detail("deleted the file fallow authored"),
            Err(error) => failed(ctx, &path, error),
        };
    }
    match remove_managed_block(&path, ctx.flags.contains(CtxFlags::DRY_RUN)) {
        Ok(AgentsOutcome::Removed) => base.detail("fallow checks block removed; file kept"),
        Ok(AgentsOutcome::MalformedPreserved) => base
            .with_status(StepStatus::Refused)
            .reason(Reason::ManagedBlockMalformed)
            .detail("fallow markers are out of order; repair AGENTS.md by hand"),
        Ok(_) => base.with_status(StepStatus::Unchanged),
        Err(error) => failed(ctx, &path, error),
    }
}

fn uninstall_import(ctx: &Ctx, spec: ImportSpec) -> StepReport {
    let path = ctx.root.join(spec.file);
    let base = StepReport::new(
        Some(spec.harness),
        Step::Guide,
        StepStatus::Removed,
        Scope::Shared,
    )
    .path(ctx, &path);
    if let Some(link) = ctx.symlink_on([path.as_path()]) {
        return base.symlinked(ctx, &link);
    }
    if file_links_to_agents(&ctx.root, spec.file) {
        return base
            .with_status(StepStatus::Unchanged)
            .detail(links_to_agents_detail(spec));
    }
    let existing = match read_optional_text(&path) {
        Ok(Some(existing)) => existing,
        Ok(None) => {
            return base
                .with_status(StepStatus::Unchanged)
                .detail("not present");
        }
        Err(error) => return failed_for(ctx, Some(spec.harness), &path, error),
    };
    if authored_unmodified(&existing) {
        if ctx.flags.contains(CtxFlags::DRY_RUN) {
            return base.detail("delete the file fallow authored");
        }
        return match std::fs::remove_file(&path) {
            Ok(()) => base.detail("deleted the file fallow authored"),
            Err(error) => failed_for(ctx, Some(spec.harness), &path, error),
        };
    }
    let Some((start, end)) = import_block_bounds(&existing, spec.block_key) else {
        return base.with_status(StepStatus::Unchanged);
    };
    if ctx.flags.contains(CtxFlags::DRY_RUN) {
        return base.detail("remove the @AGENTS.md import block; file kept");
    }
    let mut next = String::with_capacity(existing.len());
    let prefix = existing[..start].trim_end_matches('\n');
    next.push_str(prefix);
    if !prefix.is_empty() {
        next.push('\n');
    }
    let tail = existing[end..].trim_start_matches('\n');
    next.push_str(tail);
    match std::fs::write(&path, next) {
        Ok(()) => base.detail("@AGENTS.md import block removed; file kept"),
        Err(error) => failed_for(ctx, Some(spec.harness), &path, error),
    }
}

fn links_to_agents_detail(spec: ImportSpec) -> String {
    format!(
        "{} links to AGENTS.md; {} reads the guide through the link",
        spec.file, spec.harness_name
    )
}

/// Whether `file` (for example `CLAUDE.md` or `GEMINI.md`) and `AGENTS.md`
/// resolve to one file. An import block would then land in `AGENTS.md` and
/// make it import itself.
pub(super) fn file_links_to_agents(root: &Path, file: &str) -> bool {
    let resolve = |name: &str| dunce::canonicalize(root.join(name)).ok();
    resolve(file).is_some_and(|target| resolve(AGENTS_FILE) == Some(target))
}

/// True when `text` contains a standalone `@AGENTS.md` import line.
pub(super) fn has_import_line(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        trimmed == IMPORT_LINE || trimmed.starts_with("@AGENTS.md ")
    })
}

fn import_block(block_key: &str) -> String {
    format!(
        "{}\n{IMPORT_LINE}\n{}\n",
        import_start(block_key),
        import_end(block_key)
    )
}

/// Byte range of the named import block including its trailing newline.
fn import_block_bounds(text: &str, block_key: &str) -> Option<(usize, usize)> {
    let start_marker = import_start(block_key);
    let end_marker = import_end(block_key);
    let start = text.find(&start_marker)?;
    let end = start + text[start..].find(&end_marker)? + end_marker.len();
    let end = text[end..]
        .find('\n')
        .map_or(text.len(), |offset| end + offset + 1);
    Some((start, end))
}

/// Content that participates in the authored hash: everything except the
/// marker line, the hooks managed block, and any fallow import block.
fn normalized_for_hash(text: &str) -> String {
    let mut body = text.to_string();
    if body.starts_with(&authored_marker_prefix()) {
        body = body
            .find('\n')
            .map_or(String::new(), |nl| body[nl + 1..].to_string());
    }
    if let Some(stripped) = strip_managed_block(&body) {
        body = stripped;
    }
    for spec in ALL_IMPORTS {
        if let Some((start, end)) = import_block_bounds(&body, spec.block_key) {
            body.replace_range(start..end, "");
        }
    }
    debug_assert!(!body.contains(AGENTS_BLOCK_START));
    body
}

pub(super) fn content_hash(normalized: &str) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(normalized.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn authored_marker_prefix_line(normalized: &str) -> String {
    format!(
        "{}{} -->",
        authored_marker_prefix(),
        content_hash(normalized)
    )
}

/// Prepend the authored marker to a file fallow just wrote whole.
fn stamp_authored(path: &Path) -> std::io::Result<()> {
    let text = std::fs::read_to_string(path)?;
    let normalized = normalized_for_hash(&text);
    let stamped = format!("{}\n{text}", authored_marker_prefix_line(&normalized));
    std::fs::write(path, stamped)
}

/// True when the file carries an authored marker and its content, minus
/// managed blocks, still hashes to the recorded value.
pub fn authored_unmodified(text: &str) -> bool {
    recorded_hash(text).is_some_and(|recorded| recorded == content_hash(&normalized_for_hash(text)))
}

/// True when the file starts with an authored marker, whatever its hash.
pub fn is_authored(text: &str) -> bool {
    recorded_hash(text).is_some()
}

fn recorded_hash(text: &str) -> Option<&str> {
    let rest = text.strip_prefix(&authored_marker_prefix())?;
    let end = rest.find(" -->")?;
    Some(&rest[..end])
}

impl StepReport {
    pub fn with_status(mut self, status: StepStatus) -> Self {
        self.status = status;
        self
    }
}

fn failed(ctx: &Ctx, path: &Path, error: impl std::fmt::Display) -> StepReport {
    failed_for(ctx, None, path, error)
}

fn failed_for(
    ctx: &Ctx,
    harness: Option<Harness>,
    path: &Path,
    error: impl std::fmt::Display,
) -> StepReport {
    StepReport::failed(harness, Step::Guide, Scope::Shared, error.to_string()).path(ctx, path)
}

#[cfg(test)]
#[path = "guide_upgrade_tests.rs"]
mod upgrade_tests;
