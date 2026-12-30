//! The directories of a CircleCI job, relative to the project root.
//!
//! A CircleCI path is a path of the machine that runs the job. The `checkout`
//! step decides which directory holds the project: its `path`, or else the
//! `working_directory` of the job. So `~/repo` and `~/project/app` can both be
//! the project root.

use fallow_config::yaml::YamlNode;

/// The `working_directory` of a job without this key.
const DEFAULT_DIRECTORY: &str = "~/project";

/// The spellings of the home directory, on Linux and on macOS.
const HOME_FORMS: &[&str] = &["$HOME", "${HOME}", "/home/circleci", "/Users/distiller"];

/// Characters of a variable or a parameter in a path.
const DYNAMIC_PATH: &[char] = &['$', '<', '`'];

/// A job with a known directory. Both paths are absolute.
pub(super) struct JobDirectory {
    /// The directory that holds the project.
    checkout: String,
    /// The directory in which a step without its own directory runs.
    working: String,
}

impl JobDirectory {
    /// The possible directories of `job`. Empty for a mapping that is not a job
    /// with a `working_directory` or a checkout path, and for a job with an
    /// unknown directory.
    ///
    /// A directory below `~/project` in a job that does not tell where the
    /// project is gives two results. A step then counts in both directories,
    /// because one wrong directory reports a used file as unused.
    pub(super) fn of_job(job: YamlNode<'_>) -> Vec<Self> {
        let checkout = checkout_path(job);
        let Some(working) = job
            .get("steps")
            .and_then(|_| job.get("working_directory"))
            .and_then(YamlNode::as_str)
            .or_else(|| checkout.map(|_| DEFAULT_DIRECTORY))
            .and_then(|dir| absolute_path(dir, "~"))
        else {
            return Vec::new();
        };
        let checkouts = match checkout {
            Some(path) => absolute_path(path, &working).into_iter().collect(),
            None if path_below(&working, DEFAULT_DIRECTORY).is_some_and(|dir| !dir.is_empty()) => {
                vec![DEFAULT_DIRECTORY.to_string(), working.clone()]
            }
            None => vec![working.clone()],
        };
        checkouts
            .into_iter()
            .map(|checkout| Self {
                checkout,
                working: working.clone(),
            })
            .collect()
    }

    /// The directory of the steps without their own directory, relative to the
    /// project root. The project root for a job that starts outside the project.
    pub(super) fn path(&self) -> &str {
        path_below(&self.working, &self.checkout).unwrap_or_default()
    }

    /// The directory `dir` of a step, relative to the project root. `None` when
    /// it is unknown or outside the project.
    pub(super) fn step_path(&self, dir: &str) -> Option<String> {
        let dir = absolute_path(dir, &self.working)?;
        path_below(&dir, &self.checkout).map(str::to_string)
    }
}

/// The `path` of the first `checkout` step of `job`.
fn checkout_path(job: YamlNode<'_>) -> Option<&str> {
    job.get("steps")?
        .as_sequence()?
        .find_map(|step| step.get("checkout")?.get("path")?.as_str())
}

/// `path` without `.` and `..` segments, as a path from `/`, `~` or a drive. A
/// relative path starts at `base`. `None` for a path that is not literal, and for one
/// above its start.
fn absolute_path(path: &str, base: &str) -> Option<String> {
    let path = &*path.trim().replace('\\', "/");
    let is_in_home = |rest: &&str| rest.is_empty() || rest.starts_with('/');
    let home = HOME_FORMS
        .iter()
        .find_map(|form| path.strip_prefix(form).filter(is_in_home));
    let has_drive = matches!(path.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic());
    let path = match home {
        Some(rest) => format!("~{rest}"),
        None if has_drive || path.starts_with(['/', '~']) => path.to_string(),
        None => format!("{base}/{path}"),
    };
    if path.contains(DYNAMIC_PATH) {
        return None;
    }
    let mut segments: Vec<&str> = Vec::new();
    let (start, rest) = path.split_once('/').unwrap_or((&path, ""));
    for segment in rest.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            name => segments.push(name),
        }
    }
    segments.insert(0, start);
    Some(segments.join("/"))
}

/// The part of `path` below `parent`. Empty when both are the same.
fn path_below<'a>(path: &'a str, parent: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(parent)?;
    if rest.is_empty() {
        Some(rest)
    } else {
        rest.strip_prefix('/')
    }
}
