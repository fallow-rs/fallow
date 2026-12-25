//! Skill step: put every released fallow skill where each harness discovers
//! it.
//!
//! When the project has `node_modules/fallow/skills/<name>`, a small stub
//! skill points there so the installed copy never drifts from the binary in
//! `node_modules`. Otherwise the tree embedded at build time is written. Each
//! skill resolves its source on its own, so an older npm package without a
//! newer skill still gets the embedded copy of that skill.

use crate::agent_install::CtxFlags;
use std::path::{Path, PathBuf};

use super::{
    Ctx, Harness, MARKER_PREFIX, MARKER_VERSION, Reason, Scope, Step, StepReport, StepRow as _,
    StepStatus,
};
use crate::state_file::read_optional_text;

pub use fallow_output::released_skills::{EMBEDDED_SKILLS, EmbeddedSkill};

const NODE_MODULES_PACKAGE: &str = "node_modules/fallow";
const NODE_MODULES_SKILLS: &str = "node_modules/fallow/skills";

/// One skill that the npm package ships and `setup agent install` writes.
#[derive(Debug)]
pub struct ReleasedSkill {
    /// Directory name, equal to the frontmatter `name`.
    pub name: &'static str,
    /// Heading of the pointer stub.
    title: &'static str,
    /// What the `references/` directory holds, for the pointer stub.
    references: &'static str,
    /// Whether the pointer stub carries the fallow task map.
    task_map: bool,
}

/// Every released skill, in install order. The build script of `fallow-output`
/// embeds the same set.
pub const RELEASED_SKILLS: &[ReleasedSkill] = &[
    ReleasedSkill {
        name: "fallow",
        title: "Fallow",
        references: "CLI reference, workflows, MCP tools, patterns, gotchas",
        task_map: true,
    },
    ReleasedSkill {
        name: "fallow-setup",
        title: "Fallow setup",
        references: "tooling detection, configuration and install, CI gate",
        task_map: false,
    },
];

impl ReleasedSkill {
    fn node_modules_dir(&self) -> String {
        format!("{NODE_MODULES_SKILLS}/{}", self.name)
    }

    fn embedded(&self) -> Option<&'static EmbeddedSkill> {
        EMBEDDED_SKILLS.iter().find(|skill| skill.name == self.name)
    }
}

/// How the installed skill was produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Stub,
    Embedded,
}

impl Flavor {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Stub => "stub",
            Self::Embedded => "embedded",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "stub" => Some(Self::Stub),
            "embedded" => Some(Self::Embedded),
            _ => None,
        }
    }
}

/// State of a skill directory on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillState {
    Absent,
    Managed {
        flavor: Flavor,
        version: String,
        owners: Vec<String>,
        /// Only SKILL.md is hashed. Embedded reference files are not checked.
        modified: bool,
    },
    Foreign,
}

/// Grok Build uses the shared root in its Agents Window and at user scope.
/// Its terminal also needs a dedicated project root.
pub fn roots(user: bool) -> impl Iterator<Item = (Option<Harness>, &'static str)> {
    [(None, ".agents"), (Some(Harness::Claude), ".claude")]
        .into_iter()
        .chain((!user).then_some((Some(Harness::Grok), ".grok")))
}

/// Where one skill goes for a set of harnesses. Codex, Grok Build, OpenCode,
/// Gemini CLI, and GitHub Copilot share the cross-harness `.agents/skills/`
/// root; Claude Code reads `.claude/skills/`.
#[derive(Clone, Debug)]
pub struct Target {
    pub skill: &'static ReleasedSkill,
    pub harness: Option<Harness>,
    pub dir: PathBuf,
    pub scope: Scope,
    pub covers: Vec<Harness>,
}

/// True when `harness` discovers skills from the cross-harness `.agents/skills/` root.
pub(super) const fn uses_neutral_skills_root(harness: Harness) -> bool {
    matches!(
        harness,
        Harness::Codex | Harness::Grok | Harness::Opencode | Harness::Gemini | Harness::Copilot
    )
}

pub fn targets(ctx: &Ctx, harnesses: &[Harness]) -> Result<Vec<Target>, String> {
    let base = ctx.scope_base()?;
    let mut targets: Vec<Target> = Vec::new();
    let neutral: Vec<Harness> = harnesses
        .iter()
        .copied()
        .filter(|h| uses_neutral_skills_root(*h))
        .collect();
    for (harness, host) in roots(ctx.flags.contains(CtxFlags::USER)) {
        let covers = match harness {
            None if harnesses.is_empty() || !neutral.is_empty() => neutral.clone(),
            Some(h) if harnesses.contains(&h) => vec![h],
            _ => continue,
        };
        for skill in RELEASED_SKILLS {
            targets.push(Target {
                skill,
                harness,
                dir: base.join(host).join("skills").join(skill.name),
                scope: ctx.scope(),
                covers: covers.clone(),
            });
        }
    }
    Ok(targets)
}

/// The install targets: every target of `targets`, plus each `.agents` skill
/// that already carries the fallow marker. A harness that reads only
/// `.claude/skills/` does not select the `.agents` root, but `setup agent status`
/// still reports a stale fallow copy there. The install keeps that copy
/// current. It does not create an absent `.agents` skill, and it does not
/// touch one without the marker.
fn install_targets(ctx: &Ctx, harnesses: &[Harness]) -> Result<Vec<Target>, String> {
    let mut targets = targets(ctx, harnesses)?;
    let base = ctx.scope_base()?;
    for skill in RELEASED_SKILLS {
        let dir = base.join(".agents").join("skills").join(skill.name);
        if targets.iter().any(|target| target.dir == dir) {
            continue;
        }
        if matches!(inspect(&dir), SkillState::Managed { .. }) {
            targets.push(Target {
                skill,
                harness: None,
                dir,
                scope: ctx.scope(),
                covers: Vec::new(),
            });
        }
    }
    Ok(targets)
}

pub fn install(ctx: &Ctx, harnesses: &[Harness]) -> Vec<StepReport> {
    let targets = match install_targets(ctx, harnesses) {
        Ok(targets) => targets,
        Err(message) => {
            return vec![StepReport::failed(None, Step::Skill, Scope::Local, message)];
        }
    };
    targets
        .into_iter()
        .map(|target| {
            if let Some(link) = symlink_in(ctx, &target) {
                return StepReport::new(
                    target.harness,
                    Step::Skill,
                    StepStatus::Skipped,
                    target.scope,
                )
                .path(ctx, &target.dir)
                .symlinked(ctx, &link);
            }
            install_resolved(ctx, &target)
        })
        .collect()
}

fn install_resolved(ctx: &Ctx, target: &Target) -> StepReport {
    match Source::resolve(&ctx.root, target.skill) {
            Ok(source) => install_one(ctx, target, &source),
            Err(reason) => {
                StepReport::new(target.harness, Step::Skill, StepStatus::Skipped, target.scope)
                    .path(ctx, &target.dir)
                    .reason(reason)
                    .detail(
                        "install or upgrade the fallow npm package so the skill ships with the binary, or build fallow from a full checkout",
                    )
            }
    }
}

#[cfg(test)]
pub fn uninstall(ctx: &Ctx, harnesses: &[Harness]) -> Vec<StepReport> {
    uninstall_with_remaining(ctx, harnesses, &[])
}

/// Remove skills for `harnesses`. When `remaining_neutral` is non-empty (a
/// selective `--harness` uninstall while another harness in the same scope
/// still reads `.agents/skills/`), leave `.agents/skills/` untouched.
pub fn uninstall_with_remaining(
    ctx: &Ctx,
    harnesses: &[Harness],
    remaining_neutral: &[Harness],
) -> Vec<StepReport> {
    let targets = match targets(ctx, harnesses) {
        Ok(targets) => targets,
        Err(message) => {
            return vec![StepReport::failed(None, Step::Skill, Scope::Local, message)];
        }
    };
    let names = remaining_neutral
        .iter()
        .map(|h| h.display_name())
        .collect::<Vec<_>>()
        .join(", ");
    targets
        .into_iter()
        .map(|target| {
            if !remaining_neutral.is_empty() && target.harness.is_none() {
                StepReport::new(None, Step::Skill, StepStatus::Unchanged, target.scope)
                    .path(ctx, &target.dir)
                    .detail(format!("kept because {names} still uses .agents/skills/"))
            } else {
                uninstall_one(ctx, &target)
            }
        })
        .collect()
}

/// True when every released skill is already installed on disk in the root
/// that `harness` reads (`.claude/skills/` for Claude Code, `.agents/skills/`
/// for neutral harnesses).
pub(super) fn all_installed_on_disk(base: &Path, harness: Harness) -> bool {
    let host_dir = if uses_neutral_skills_root(harness) {
        ".agents"
    } else {
        ".claude"
    };
    RELEASED_SKILLS.iter().all(|skill| {
        let dir = base.join(host_dir).join("skills").join(skill.name);
        matches!(inspect(&dir), SkillState::Managed { .. })
    })
}

enum Source {
    Stub {
        skill: &'static ReleasedSkill,
        frontmatter: String,
        openai_yaml: Option<String>,
    },
    Embedded(&'static EmbeddedSkill),
}

impl Source {
    fn resolve(root: &Path, skill: &'static ReleasedSkill) -> Result<Self, Reason> {
        if let Some(stub) = Self::shipped(root, skill) {
            return Ok(stub);
        }
        skill
            .embedded()
            .map(Self::Embedded)
            .ok_or(Reason::SkillNotEmbedded)
    }

    /// The stub source from `node_modules/fallow`, or `None` when the package
    /// has no usable `SKILL.md`. pnpm and `npm link` make the package directory
    /// a link, so the check resolves it first and then accepts only files whose
    /// real path stays inside it. A file that links out of the package could
    /// otherwise copy any readable file into the working tree. The resolved
    /// directory must also be an installed fallow package, see
    /// [`installed_package`].
    fn shipped(root: &Path, skill: &'static ReleasedSkill) -> Option<Self> {
        let package = installed_package(root)?;
        let shipped = root.join(skill.node_modules_dir());
        let PackageFile::Text(text) = read_package_file(&package, &shipped.join("SKILL.md")) else {
            return None;
        };
        let frontmatter = frontmatter_block(&text)?;
        let openai_yaml =
            match read_package_file(&package, &shipped.join("agents").join("openai.yaml")) {
                PackageFile::Missing => None,
                PackageFile::Text(yaml) => Some(yaml),
                PackageFile::Refused => return None,
            };
        Some(Self::Stub {
            skill,
            frontmatter: frontmatter.to_string(),
            openai_yaml,
        })
    }

    const fn flavor(&self) -> Flavor {
        match self {
            Self::Stub { .. } => Flavor::Stub,
            Self::Embedded(_) => Flavor::Embedded,
        }
    }

    /// Files to write, relative to the skill directory.
    fn files(&self, owners: &[String]) -> Result<Vec<(String, Vec<u8>)>, String> {
        match self {
            Self::Stub {
                skill,
                frontmatter,
                openai_yaml,
            } => {
                let mut files = vec![(
                    "SKILL.md".to_string(),
                    with_marker(&stub_skill(skill, frontmatter), Flavor::Stub, owners).into_bytes(),
                )];
                if let Some(yaml) = openai_yaml {
                    files.push(("agents/openai.yaml".to_string(), yaml.clone().into_bytes()));
                }
                Ok(files)
            }
            Self::Embedded(embedded) => embedded
                .files
                .iter()
                .map(|file| {
                    let mut bytes = file.bytes().map_err(|e| {
                        format!("decompress embedded skill file {}: {e}", file.path)
                    })?;
                    if file.path == "SKILL.md" {
                        let text = String::from_utf8(bytes)
                            .map_err(|e| format!("embedded SKILL.md is not UTF-8: {e}"))?;
                        bytes = with_marker(&text, Flavor::Embedded, owners).into_bytes();
                    }
                    Ok((file.path.to_string(), bytes))
                })
                .collect(),
        }
    }
}

/// The canonical `node_modules/fallow` of `root`, when it is an installed
/// fallow package: a directory named `fallow` in a `node_modules` directory,
/// with a `package.json` whose name is `fallow`. Inside the project or its
/// git work tree, only a package below the `node_modules` of the project or
/// of the work tree top counts (for example the pnpm store), not a directory
/// elsewhere. Git must not track the `node_modules/fallow` entry or the
/// package files: a package manager writes them, a commit does not. When git
/// cannot answer, or a nested repository or submodule below the work tree top
/// holds the package, the package does not count.
fn installed_package(root: &Path) -> Option<PathBuf> {
    let package = dunce::canonicalize(root.join(NODE_MODULES_PACKAGE)).ok()?;
    let project = dunce::canonicalize(root).ok()?;
    let top = match super::mcp::git_top(&project) {
        super::mcp::GitTop::Outside => None,
        super::mcp::GitTop::Top(top) => Some(top),
        super::mcp::GitTop::Unknown => return None,
    };
    let trees: Vec<&Path> = std::iter::once(project.as_path())
        .chain(top.as_deref())
        .collect();
    let inside_tree = trees.iter().any(|tree| package.starts_with(tree));
    let in_node_modules = trees
        .iter()
        .any(|tree| package.starts_with(tree.join("node_modules")));
    if project.starts_with(&package)
        || package.file_name()? != "fallow"
        || package.parent()?.file_name()? != "node_modules"
        || (inside_tree && !in_node_modules)
    {
        return None;
    }
    if let Some(top) = &top {
        // Git lists no path inside a nested repository or submodule.
        if package
            .ancestors()
            .take_while(|dir| dir != top)
            .any(|dir| dir.join(".git").symlink_metadata().is_ok())
        {
            return None;
        }
        let mut tracked = vec![project.strip_prefix(top).ok()?.join(NODE_MODULES_PACKAGE)];
        if let Ok(inside) = package.strip_prefix(top) {
            tracked.push(inside.to_path_buf());
        }
        if super::mcp::git_tracks_any(top, &tracked)? {
            return None;
        }
    }
    let PackageFile::Text(manifest) = read_package_file(&package, &package.join("package.json"))
    else {
        return None;
    };
    let manifest: serde_json::Value = serde_json::from_str(&manifest).ok()?;
    (manifest.get("name")?.as_str()? == "fallow").then_some(package)
}

enum PackageFile {
    Missing,
    Text(String),
    /// The file resolves outside the package, dangles, or cannot be read.
    Refused,
}

fn read_package_file(package: &Path, path: &Path) -> PackageFile {
    if path.symlink_metadata().is_err() {
        return PackageFile::Missing;
    }
    let Ok(real) = dunce::canonicalize(path) else {
        return PackageFile::Refused;
    };
    if !real.starts_with(package) {
        return PackageFile::Refused;
    }
    match read_optional_text(&real) {
        Ok(Some(text)) => PackageFile::Text(text),
        Ok(None) => PackageFile::Missing,
        Err(_) => PackageFile::Refused,
    }
}

/// The YAML frontmatter block including both `---` fences and the trailing
/// newline, or `None` when the text does not start with one.
fn frontmatter_block(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("---\n")?;
    let close = rest.find("\n---\n")?;
    Some(&text[..4 + close + 5])
}

/// Insert the marker line right after the frontmatter (or at the top when
/// there is none) so the frontmatter parser of every harness stays happy.
fn with_marker(text: &str, flavor: Flavor, owners: &[String]) -> String {
    let readers = if owners.is_empty() {
        String::new()
    } else {
        format!(" owners={}", owners.join(","))
    };
    let marker = format!(
        "<!-- {MARKER_PREFIX} {MARKER_VERSION} skill={} version={}{readers} sha256={} -->",
        flavor.as_str(),
        env!("CARGO_PKG_VERSION"),
        super::guide::content_hash(&text.replace("\r\n", "\n")),
    );
    match frontmatter_block(text) {
        Some(front) => format!("{front}{marker}\n{}", &text[front.len()..]),
        None => format!("{marker}\n{text}"),
    }
}

fn stub_skill(skill: &ReleasedSkill, frontmatter: &str) -> String {
    let shipped = skill.node_modules_dir();
    let mut text = format!(
        "{frontmatter}\n# {}\n\n\
This pointer skill was written by `fallow setup agent install`. The complete, version-matched skill ships inside the installed npm package:\n\n\
- `{shipped}/SKILL.md` (start here)\n\
- `{shipped}/references/` ({})\n\n\
Read that `SKILL.md` before running fallow. Resolve current flags from `fallow --help` and `fallow <command> --help`, never from memory.\n",
        skill.title, skill.references,
    );
    if skill.task_map {
        text.push_str("\n## Fallow task map\n\n");
        text.push_str(&crate::task_matrix::render_task_matrix_markdown());
    }
    text
}

/// Inspect a skill directory without touching it.
pub fn inspect(dir: &Path) -> SkillState {
    let Ok(Some(text)) = read_optional_text(&dir.join("SKILL.md")) else {
        return SkillState::Absent;
    };
    parse_marker(&text).unwrap_or(SkillState::Foreign)
}

fn parse_marker(text: &str) -> Option<SkillState> {
    let prefix = format!("<!-- {MARKER_PREFIX} {MARKER_VERSION} skill=");
    let line = text
        .lines()
        .take(40)
        .find(|line| line.starts_with(&prefix))?;
    let rest = line.strip_prefix(&prefix)?.strip_suffix(" -->")?;
    let (flavor, rest) = rest.split_once(" version=")?;
    let (metadata, modified) = if let Some((metadata, digest)) = rest.split_once(" sha256=") {
        let body = text
            .replace("\r\n", "\n")
            .replacen(&format!("{line}\n"), "", 1);
        (metadata, super::guide::content_hash(&body) != digest)
    } else {
        (rest, false)
    };
    let (version, owners) = metadata
        .split_once(" owners=")
        .map_or((metadata, Vec::new()), |(version, names)| {
            (version, names.split(',').map(str::to_owned).collect())
        });
    Some(SkillState::Managed {
        flavor: Flavor::parse(flavor)?,
        version: version.to_owned(),
        owners,
        modified,
    })
}

/// A harness can link its skill directory to the shared root. Compare the
/// nearest existing ancestors when the skill has not been installed yet.
fn uses_shared_root(ctx: &Ctx, target: &Target) -> bool {
    if target.harness.is_none() {
        return true;
    }
    let Ok(base) = ctx.scope_base() else {
        return false;
    };
    let shared = base
        .join(".agents/skills")
        .join(target.skill.name)
        .join("SKILL.md");
    if ctx.symlink_on([shared.as_path()]).is_some() {
        return false;
    }
    let file = target.dir.join("SKILL.md");
    for (a, b) in shared.ancestors().zip(file.ancestors()) {
        if a == base {
            break;
        }
        if let (Ok(left), Ok(right)) = (dunce::canonicalize(a), dunce::canonicalize(b)) {
            return left == right;
        }
    }
    false
}

/// Skills can be installed without MCP or hooks. Keep their owners on the
/// shared copy so separate installs and partial uninstalls compose.
fn shared_owners(ctx: &Ctx, state: &SkillState) -> Vec<String> {
    let SkillState::Managed { owners, .. } = state else {
        return Vec::new();
    };
    if !owners.is_empty() {
        return owners.clone();
    }
    // Older markers have no owners. Only registrations in this scope count.
    [Harness::Codex, Harness::Grok]
        .into_iter()
        .filter_map(|harness| {
            let path = super::mcp::target_file(ctx, harness).ok()?;
            if ctx.symlink_on([path.as_path()]).is_some() {
                return None;
            }
            let crate::state_file::Existing::Loaded(Some(command)) =
                super::mcp::registered_command(&path, harness)
            else {
                return None;
            };
            super::mcp::registered_is_managed(&command).then(|| harness.as_str().to_owned())
        })
        .collect()
}

fn install_owners(ctx: &Ctx, target: &Target, state: &SkillState) -> Vec<String> {
    if !uses_shared_root(ctx, target) {
        return Vec::new();
    }
    let mut owners = shared_owners(ctx, state);
    owners.extend(target.covers.iter().map(|h| h.as_str().to_owned()));
    owners.sort_unstable();
    owners.dedup();
    owners
}

fn edited_skill(base: StepReport) -> StepReport {
    base.with_status(StepStatus::Refused)
        .reason(Reason::UserEdited)
        .detail("SKILL.md has local edits. Review them before using --force to replace or remove the skill.")
}

fn install_one(ctx: &Ctx, target: &Target, source: &Source) -> StepReport {
    let base = StepReport::new(
        target.harness,
        Step::Skill,
        StepStatus::Written,
        target.scope,
    )
    .path(ctx, &target.dir);
    let base = match target.harness {
        Some(_) => base,
        None if target.covers.is_empty() => base,
        None => base.detail(format!(
            "read by {}",
            target
                .covers
                .iter()
                .map(|h| h.display_name())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    };

    let state = inspect(&target.dir);
    match state {
        SkillState::Managed { modified: true, .. } if !ctx.flags.contains(CtxFlags::FORCE) => {
            return edited_skill(base);
        }
        SkillState::Foreign if !ctx.flags.contains(CtxFlags::FORCE) => {
            return base
                .with_status(StepStatus::Refused)
                .reason(Reason::SkillNameTaken)
                .detail(format!(
                    "a skill named `{}` already exists here without a fallow marker; pass --force to replace it",
                    target.skill.name
                ));
        }
        SkillState::Absent | SkillState::Managed { .. } | SkillState::Foreign => {}
    }

    let owners = install_owners(ctx, target, &state);
    let files = match source.files(&owners) {
        Ok(files) => files,
        Err(message) => {
            return StepReport::failed(target.harness, Step::Skill, target.scope, message)
                .path(ctx, &target.dir);
        }
    };

    let mut changed = false;
    for (relative, bytes) in &files {
        let path = target.dir.join(relative);
        let current = std::fs::read(&path).ok();
        if current.as_deref() == Some(bytes.as_slice()) {
            continue;
        }
        changed = true;
        if ctx.flags.contains(CtxFlags::DRY_RUN) {
            continue;
        }
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            return StepReport::failed(
                target.harness,
                Step::Skill,
                target.scope,
                error.to_string(),
            )
            .path(ctx, &path);
        }
        if let Err(error) = std::fs::write(&path, bytes) {
            return StepReport::failed(
                target.harness,
                Step::Skill,
                target.scope,
                error.to_string(),
            )
            .path(ctx, &path);
        }
    }

    changed |= remove_unwritten_managed_files(ctx, target, &files, &state);

    let flavor = source.flavor();
    let detail = match flavor {
        Flavor::Stub => format!("pointer to {}", target.skill.node_modules_dir()),
        Flavor::Embedded => format!("embedded copy, {} files", files.len()),
    };
    let mut report = if changed {
        base
    } else {
        base.with_status(StepStatus::Unchanged)
    };
    report.detail = Some(match report.detail.take() {
        Some(existing) => format!("{detail}; {existing}"),
        None => detail,
    });
    report
}

/// A switch from the embedded copy to the pointer stub writes fewer files.
/// Remove the managed files that the new source no longer writes, so the old
/// references do not stay next to the pointer. Returns whether a file was (or,
/// in a dry run, would be) removed. `state` is the state before this install.
fn remove_unwritten_managed_files(
    ctx: &Ctx,
    target: &Target,
    files: &[(String, Vec<u8>)],
    state: &SkillState,
) -> bool {
    let mut removed = false;
    for relative in removable_files(target.skill, state) {
        if files.iter().any(|(path, _)| *path == relative) {
            continue;
        }
        let path = target.dir.join(&relative);
        if !path.is_file() {
            continue;
        }
        removed = true;
        if !ctx.flags.contains(CtxFlags::DRY_RUN) {
            let _ = std::fs::remove_file(&path);
        }
    }
    if removed && !ctx.flags.contains(CtxFlags::DRY_RUN) {
        for sub in managed_dirs(target.skill) {
            let _ = std::fs::remove_dir(target.dir.join(sub));
        }
    }
    removed
}

/// Every relative path a managed skill directory may contain.
fn managed_files(skill: &ReleasedSkill) -> Vec<String> {
    let mut files: Vec<String> = skill
        .embedded()
        .map(|embedded| embedded.files.iter().map(|f| f.path.to_string()).collect())
        .unwrap_or_default();
    for known in ["SKILL.md", "agents/openai.yaml"] {
        if !files.iter().any(|f| f == known) {
            files.push(known.to_string());
        }
    }
    files.extend(
        RETIRED_FILES
            .iter()
            .filter(|(name, _)| *name == skill.name)
            .map(|(_, file)| (*file).to_string()),
    );
    files
}

/// The managed files that install and uninstall can delete. A retired file has
/// no marker of its own. Without a managed `SKILL.md` it can be the user's, so
/// it stays.
fn removable_files(skill: &ReleasedSkill, state: &SkillState) -> Vec<String> {
    let mut files = managed_files(skill);
    if !matches!(state, SkillState::Managed { .. }) {
        files.retain(|file| !RETIRED_FILES.contains(&(skill.name, file.as_str())));
    }
    files
}

/// Files that an earlier version wrote into a skill directory. Install and
/// uninstall remove them from a managed skill, because their commands no
/// longer exist.
const RETIRED_FILES: &[(&str, &str)] = &[
    ("fallow", "references/cli/config-schema.md"),
    ("fallow", "references/cli/dupes.md"),
    ("fallow", "references/cli/plugin-schema.md"),
    ("fallow", "references/cli/rule-pack-schema.md"),
];

/// Whether `path` is in an unmodified skill directory that install wrote.
pub fn is_managed_path(root: &Path, path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .take_while(|dir| *dir != root)
        .find(|dir| {
            RELEASED_SKILLS
                .iter()
                .any(|skill| dir.file_name().is_some_and(|name| name == skill.name))
        })
        .is_some_and(|dir| {
            matches!(
                inspect(dir),
                SkillState::Managed {
                    modified: false,
                    ..
                }
            )
        })
}

/// Every subdirectory a managed skill directory may contain, deepest first,
/// so that a removal in this order empties each child before its parent.
/// `references` and `agents` stay in the set without an embedded copy too.
fn managed_dirs(skill: &ReleasedSkill) -> Vec<String> {
    let mut dirs: Vec<String> = vec!["references".to_string(), "agents".to_string()];
    for file in managed_files(skill) {
        let mut rest = file.as_str();
        while let Some((parent, _)) = rest.rsplit_once('/') {
            if !dirs.iter().any(|dir| dir == parent) {
                dirs.push(parent.to_string());
            }
            rest = parent;
        }
    }
    dirs.sort_by(|a, b| {
        b.matches('/')
            .count()
            .cmp(&a.matches('/').count())
            .then(a.cmp(b))
    });
    dirs
}

/// The first symlink on the way to the skill directory or a file in it.
/// Install and uninstall write or delete only paths from this set.
fn symlink_in(ctx: &Ctx, target: &Target) -> Option<PathBuf> {
    let files: Vec<PathBuf> = managed_files(target.skill)
        .iter()
        .map(|relative| target.dir.join(relative))
        .chain(
            managed_dirs(target.skill)
                .iter()
                .map(|sub| target.dir.join(sub)),
        )
        .collect();
    ctx.symlink_on(std::iter::once(target.dir.as_path()).chain(files.iter().map(PathBuf::as_path)))
}

fn keep_shared(
    ctx: &Ctx,
    target: &Target,
    base: StepReport,
    state: &SkillState,
    remaining: &str,
) -> StepReport {
    let kept = base.detail(format!("still used by {remaining}"));
    let SkillState::Managed { owners, .. } = state else {
        return kept.with_status(StepStatus::Unchanged);
    };
    let recorded = owners.join(",");
    if recorded.is_empty() || recorded == remaining {
        return kept.with_status(StepStatus::Unchanged);
    }
    let path = target.dir.join("SKILL.md");
    let update = std::fs::read_to_string(&path).and_then(|text| {
        let updated = text.replacen(
            &format!(" owners={recorded} sha256="),
            &format!(" owners={remaining} sha256="),
            1,
        );
        if updated == text {
            return Ok(StepStatus::Unchanged);
        }
        if !ctx.flags.contains(CtxFlags::DRY_RUN) {
            std::fs::write(&path, updated)?;
        }
        Ok(StepStatus::Written)
    });
    match update {
        Ok(status) => kept.with_status(status),
        Err(error) => {
            StepReport::failed(target.harness, Step::Skill, target.scope, error.to_string())
                .path(ctx, &path)
        }
    }
}

fn uninstall_one(ctx: &Ctx, target: &Target) -> StepReport {
    let base = StepReport::new(
        target.harness,
        Step::Skill,
        StepStatus::Removed,
        target.scope,
    )
    .path(ctx, &target.dir);
    if let Some(link) = symlink_in(ctx, target) {
        return base.symlinked(ctx, &link);
    }
    let state = inspect(&target.dir);
    match state {
        SkillState::Absent => {
            return base
                .with_status(StepStatus::Unchanged)
                .detail("not present");
        }
        SkillState::Foreign if !ctx.flags.contains(CtxFlags::FORCE) => {
            return base
                .with_status(StepStatus::Skipped)
                .reason(Reason::SkillNameTaken)
                .detail("not written by fallow; left untouched (pass --force to remove)");
        }
        SkillState::Managed { .. } | SkillState::Foreign => {}
    }
    if uses_shared_root(ctx, target) {
        // With no detected harness, remove known owners only. Newer versions
        // can register other readers of the same skill.
        let covers = if target.covers.is_empty() {
            &Harness::ALL[..]
        } else {
            &target.covers
        };
        let owners = shared_owners(ctx, &state);
        let remaining: Vec<_> = owners
            .iter()
            .filter(|name| !covers.iter().any(|h| h.as_str() == *name))
            .map(String::as_str)
            .collect();
        if !remaining.is_empty() {
            return keep_shared(ctx, target, base, &state, &remaining.join(","));
        }
    }
    if matches!(state, SkillState::Managed { modified: true, .. })
        && !ctx.flags.contains(CtxFlags::FORCE)
    {
        return edited_skill(base);
    }
    if ctx.flags.contains(CtxFlags::DRY_RUN) {
        return base;
    }
    for relative in removable_files(target.skill, &state) {
        let path = target.dir.join(&relative);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return StepReport::failed(
                    target.harness,
                    Step::Skill,
                    target.scope,
                    error.to_string(),
                )
                .path(ctx, &path);
            }
        }
    }
    for sub in managed_dirs(target.skill) {
        let _ = std::fs::remove_dir(target.dir.join(sub));
    }
    let _ = std::fs::remove_dir(&target.dir);
    if let Some(parent) = target.dir.parent() {
        let _ = std::fs::remove_dir(parent);
    }
    base
}
