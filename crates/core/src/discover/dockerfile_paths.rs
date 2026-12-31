//! The project directories behind the container paths of a Dockerfile.
//!
//! A command of an image names files by their path in the container
//! (`cd /data/apps/worker`). The `COPY` instructions tell which directory of
//! the project each container directory holds, and `WORKDIR` tells where a
//! relative path starts. The build context is the project root.
//!
//! Only literal paths count. A path with a variable, an archive, a URL and a
//! directory of another image have no known project directory, and a command then
//! keeps its container paths.

use std::ops::Range;
use std::path::Path;

use super::project_read;
use crate::scripts::shell_helpers::ROOT_ANCHOR;
use crate::scripts::{
    followed_dirs, join_dir, mentions_directory_change, relative_dir, shell_word_ranges,
    split_shell_operators,
};

/// Characters of a path that is not literal.
const DYNAMIC_PATH: &[char] = &['$', '*', '?', '[', '{', '\\', '`', ':'];

/// The most copied directories of one stage. Each stage can copy all directories
/// of an earlier stage more than once, so the number could double per stage.
const MAX_COPIED_DIRS: usize = 256;

/// The most stages of one Dockerfile whose directories count.
const MAX_STAGES: usize = 128;

/// The longest container path that counts.
const MAX_PATH_BYTES: usize = 1024;

/// How deep a quoted command can hold another quoted command.
const MAX_QUOTE_DEPTH: usize = 4;

/// A container directory that holds a directory of the project. Both paths are
/// relative, to `/` and to the project root.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CopiedDir {
    container: String,
    project: String,
}

/// The state of a build stage after its instructions so far.
#[derive(Clone, Default)]
struct Stage {
    /// Relative to `/`. `None` before the first `WORKDIR` with a known path,
    /// because the base image has a directory of its own.
    workdir: Option<String>,
    copies: Vec<CopiedDir>,
}

impl Stage {
    /// The container path `path`, relative to `/`.
    fn absolute(&self, path: &str) -> Option<String> {
        if path.contains(DYNAMIC_PATH) || path.len() > MAX_PATH_BYTES {
            return None;
        }
        if path.starts_with('/') {
            join_dir("", path)
        } else {
            join_dir(self.workdir.as_deref()?, path)
        }
    }

    /// The project path behind the container path `path`, which is relative to
    /// `/`. More than one `COPY` can write a directory. The path that exists in
    /// the project wins, then the one of the deepest and the last `COPY`. A copy
    /// to `/` leaves the files of the base image there, so only a path that exists
    /// counts.
    fn project_path(&self, root: &Path, path: &str) -> Option<String> {
        let mut candidates: Vec<(usize, String)> = self
            .copies
            .iter()
            .rev()
            .filter_map(|copy| {
                let below = path_below(path, &copy.container)?;
                Some((copy.container.len(), join_dir(&copy.project, below)?))
            })
            .collect();
        candidates.sort_by_key(|(depth, _)| std::cmp::Reverse(*depth));
        let found = candidates
            .iter()
            .position(|(_, path)| project_read::probed_exists(&root.join(path)));
        if found.is_none() {
            candidates.retain(|(depth, _)| *depth > 0);
        }
        (!candidates.is_empty()).then(|| candidates.swap_remove(found.unwrap_or(0)).1)
    }
}

/// Follows the instructions of one Dockerfile.
pub(super) struct DockerfilePaths<'a> {
    root: &'a Path,
    /// The finished stages, each with its name in lower case.
    stages: Vec<(String, Stage)>,
    name: String,
    stage: Stage,
}

impl<'a> DockerfilePaths<'a> {
    pub(super) fn new(root: &'a Path) -> Self {
        Self {
            root,
            stages: Vec::new(),
            name: String::new(),
            stage: Stage::default(),
        }
    }

    /// Start the stage of `FROM [--platform=<value>] <image> [AS <name>]`.
    pub(super) fn from(&mut self, value: &str) {
        let mut words = value.split_whitespace().filter(|word| !is_flag(word));
        let image = words.next().unwrap_or_default().to_ascii_lowercase();
        let name = words
            .next()
            .filter(|word| word.eq_ignore_ascii_case("as"))
            .and_then(|_| words.next())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let finished = std::mem::take(&mut self.stage);
        if self.stages.len() < MAX_STAGES {
            self.stages.push((std::mem::take(&mut self.name), finished));
            self.stage = self.named_stage(&image).cloned().unwrap_or_default();
        }
        self.name = name;
    }

    pub(super) fn workdir(&mut self, value: &str) {
        self.stage.workdir = self.stage.absolute(value.trim().trim_matches(['"', '\'']));
    }

    /// Follow `COPY [options] <source>... <target>`. An `ADD` of a directory
    /// does the same.
    pub(super) fn copy(&mut self, value: &str) {
        let value = value.trim();
        let options_end = value
            .split_inclusive(char::is_whitespace)
            .take_while(|word| is_flag(word) || word.trim().is_empty())
            .map(str::len)
            .sum();
        let (options, paths) = value.split_at(options_end);
        let paths: Vec<String> = if paths.starts_with('[') {
            serde_json::from_str(paths).unwrap_or_default()
        } else {
            paths.split_whitespace().map(str::to_string).collect()
        };
        let Some((target, sources)) = paths.split_last() else {
            return;
        };
        let Some(target) = self.stage.absolute(target) else {
            return;
        };
        let options: Vec<&str> = options.split_whitespace().collect();
        let from = options.iter().find_map(|word| word.strip_prefix("--from="));
        let keeps_parents = options.contains(&"--parents");
        for source in sources {
            if self.stage.copies.len() >= MAX_COPIED_DIRS {
                return;
            }
            // `./` marks the parents that `--parents` drops.
            let parents = source
                .rsplit_once("/./")
                .map_or(&**source, |(_, path)| path);
            let target = if keeps_parents {
                join_dir(&target, parents)
            } else {
                Some(target.clone())
            };
            if let Some(target) = target {
                let copies = self.copied_dirs(from, source, &target);
                let free = MAX_COPIED_DIRS.saturating_sub(self.stage.copies.len());
                self.stage.copies.extend(copies.into_iter().take(free));
            }
        }
    }

    /// The project directories that `target` holds after a copy of `source`
    /// from the stage `from`, or from the build context.
    fn copied_dirs(&self, from: Option<&str>, source: &str, target: &str) -> Vec<CopiedDir> {
        if source.contains(DYNAMIC_PATH) {
            return Vec::new();
        }
        let Some(source) = join_dir("", source) else {
            return Vec::new();
        };
        let Some(from) = from else {
            return self.project_dir(source, target).into_iter().collect();
        };
        let Some(stage) = self.named_stage(&from.to_ascii_lowercase()) else {
            return Vec::new();
        };
        let own = stage
            .project_path(self.root, &source)
            .and_then(|project| self.project_dir(project, target));
        let below = stage.copies.iter().filter_map(|copy| {
            let below = path_below(&copy.container, &source).filter(|path| !path.is_empty())?;
            Some(CopiedDir {
                container: join_dir(target, below).filter(|path| path.len() <= MAX_PATH_BYTES)?,
                project: copy.project.clone(),
            })
        });
        own.into_iter().chain(below).collect()
    }

    /// A copy of a file gives no directory.
    fn project_dir(&self, project: String, container: &str) -> Option<CopiedDir> {
        let is_dir = project.is_empty() || project_read::is_probed_dir(&self.root.join(&project));
        is_dir.then(|| CopiedDir {
            container: container.to_string(),
            project,
        })
    }

    /// The finished stage with this name or this index.
    fn named_stage(&self, name: &str) -> Option<&Stage> {
        // The first `FROM` finishes the empty stage before it.
        let by_index = || self.stages.get(name.parse::<usize>().ok()?.checked_add(1)?);
        self.stages
            .iter()
            .rev()
            .find(|(stage, _)| !stage.is_empty() && stage == name)
            .or_else(by_index)
            .map(|(_, stage)| stage)
    }

    /// The project directory in which the commands of the stage start. Empty
    /// for the project root and for an unknown directory.
    pub(super) fn start_dir(&self) -> String {
        self.stage
            .workdir
            .as_deref()
            .and_then(|dir| self.stage.project_path(self.root, dir))
            .filter(|dir| project_read::is_probed_dir(&self.root.join(dir)))
            .unwrap_or_default()
    }

    /// `script` with a project path for each container path. The script starts
    /// in the project directory `dir`, and each path is relative to the
    /// directory of its command.
    pub(super) fn localize(&self, script: &str, dir: &str) -> String {
        self.localize_quoted(script, Base::Directory(dir), 0)
    }

    /// [`Self::localize`] for a shell script with more than one line. Its reader
    /// follows each `cd`, so the paths then start with the project root.
    pub(super) fn localize_lines(&self, script: &str, dir: &str) -> String {
        let base = if mentions_directory_change(script) {
            Base::ProjectRoot
        } else {
            Base::Directory(dir)
        };
        self.localize_quoted(script, base, 0)
    }

    fn localize_quoted(&self, script: &str, base: Base<'_>, depth: usize) -> String {
        if self.stage.copies.is_empty() || !script.contains('/') || depth > MAX_QUOTE_DEPTH {
            return script.to_string();
        }
        let segments = split_shell_operators(script);
        let dirs = match base {
            Base::Directory(dir) => self.command_dirs(script, &segments, dir),
            Base::ProjectRoot => None,
        };
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        for (index, segment) in segments.iter().enumerate() {
            let base = match &dirs {
                Some(dirs) => Base::Directory(&dirs[index]),
                None => base,
            };
            let start = segment.as_ptr().addr() - script.as_ptr().addr();
            for (word, range) in shell_word_ranges(segment) {
                if let Some(word) = self.localize_word(&word, base, depth) {
                    let word = quote_word(&word);
                    edits.push((start + range.start..start + range.end, word));
                }
            }
        }
        let mut localized = script.to_string();
        for (range, word) in edits.into_iter().rev() {
            localized.replace_range(range, &word);
        }
        localized
    }

    /// `word` with project paths. `None` when it holds no container path.
    fn localize_word(&self, word: &str, base: Base<'_>, depth: usize) -> Option<String> {
        if word.contains(char::is_whitespace) && !self.is_project_path(word) {
            let script = self.localize_quoted(word, base, depth + 1);
            return (script != word).then_some(script);
        }
        let (name, path) = match word.split_once('=') {
            Some((name, path)) if !name.contains('/') => (&word[..=name.len()], path),
            _ => ("", word),
        };
        let path = base.path_to(&self.project_path(path)?);
        Some(format!("{name}{path}"))
    }

    /// Whether `word` is one container path and not a command with arguments.
    fn is_project_path(&self, word: &str) -> bool {
        self.project_path(word)
            .is_some_and(|path| project_read::probed_exists(&self.root.join(path)))
    }

    /// The project path behind an absolute container path.
    fn project_path(&self, path: &str) -> Option<String> {
        if !path.starts_with('/') {
            return None;
        }
        self.stage
            .project_path(self.root, &self.stage.absolute(path)?)
    }

    /// The project directory of each command of `script`, when its readers
    /// follow each `cd`.
    fn command_dirs(&self, script: &str, segments: &[&str], start: &str) -> Option<Vec<String>> {
        if segments.join("&&") != script || !mentions_directory_change(script) {
            return None;
        }
        let mut dir = start.to_string();
        let mut commands = Vec::with_capacity(segments.len());
        for segment in segments {
            let words = shell_word_ranges(segment);
            let (Some((command, _)), Some((target, range))) = (words.first(), words.get(1)) else {
                commands.push((*segment).to_string());
                continue;
            };
            let mut segment = (*segment).to_string();
            if command == "cd" {
                let entered = match self.project_path(target) {
                    Some(entered) => {
                        let path = Base::Directory(&dir).path_to(&entered);
                        segment.replace_range(range.clone(), &quote_word(&path));
                        entered
                    }
                    None => join_dir(&dir, target)?,
                };
                dir = entered;
            }
            commands.push(segment);
        }
        followed_dirs(&commands.join("&&"), self.root, start)
    }
}

/// Where the project paths of a localized script start.
#[derive(Clone, Copy)]
enum Base<'a> {
    /// In a project directory.
    Directory(&'a str),
    /// At [`ROOT_ANCHOR`].
    ProjectRoot,
}

impl Base<'_> {
    fn path_to(self, path: &str) -> String {
        match self {
            Base::ProjectRoot => format!("{ROOT_ANCHOR}/{path}"),
            Base::Directory(dir) => {
                let path = relative_dir(dir, path);
                if path.starts_with('.') {
                    path
                } else {
                    // A plain name (`worker.ts`) can also be a command.
                    format!("./{path}")
                }
            }
        }
    }
}

/// [`crate::scripts::quote_word`], but the root anchor stays a variable.
fn quote_word(word: &str) -> String {
    if word.contains(ROOT_ANCHOR) && !word.contains(char::is_whitespace) {
        word.to_string()
    } else {
        crate::scripts::quote_word(word)
    }
}

fn is_flag(word: &str) -> bool {
    word.starts_with("--")
}

/// The part of `path` below `parent`, both relative to the same directory.
fn path_below<'a>(path: &'a str, parent: &str) -> Option<&'a str> {
    if parent.is_empty() {
        return Some(path);
    }
    let rest = path.strip_prefix(parent)?;
    if rest.is_empty() {
        Some(rest)
    } else {
        rest.strip_prefix('/')
    }
}
