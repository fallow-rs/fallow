//! Confine the files that `--save-baseline`, `--save-regression-baseline`,
//! `--save-snapshot`, `--output-file`, `--sarif-file`, `--json-file` and
//! `viz --out` write to the project, and keep the default cache directory
//! inside it.
//!
//! A relative path resolves against the working directory, as it always did,
//! so the matching read path (`--baseline`, `--regression-baseline`) still
//! finds the file. The resolved path must then lie inside the project root, or
//! inside the Git work tree that contains the root when the working directory
//! is inside that tree too, or inside a shared directory (`GITHUB_WORKSPACE`,
//! `CI_PROJECT_DIR` and `RUNNER_TEMP` when they are set, and the system temp
//! directory). An existing character device or named pipe is allowed too.
//! A bare `--save-snapshot` uses the same checks.
//! The work tree keeps the monorepo form working, where a job runs from the
//! repository root with `--root packages/app` and saves to a
//! repository-relative path. The CI workspace keeps the Action form working
//! where the repository is checked out into a subdirectory. The temp
//! directories keep the CI form working, where a job saves a baseline outside
//! the checkout between steps.
//!
//! The check runs before the analysis. It then records the scope in
//! [`fallow_engine::write_guard`], and each writer checks the path again right
//! before the write, without following a symlink at the final component.
//! That second check narrows the window for a swapped path component to the
//! moment of the write. It does not close it for an intermediate directory.

use std::path::{Path, PathBuf};

use fallow_engine::write_guard::{self, WriteScope, WriteTarget};

use crate::{Cli, Command};

/// Return an error message when a file that a save or report flag writes
/// resolves outside the allowed directories. When the scope can be built, it
/// is also recorded for the check that each writer runs before the write.
///
/// The save flags are checked only for the commands that write them. A
/// command that rejects the flags, such as `audit`, keeps its own error about
/// the flag. `--output-file` is checked for every command that reaches this
/// point, and `--sarif-file` for the commands that write it.
/// The check fails closed: when the working directory or the root cannot be
/// resolved, a write is rejected.
///
/// The message can hold a path, so a control character in it becomes a visible
/// escape.
pub fn write_path_error(cli: &Cli, root: &Path) -> Option<String> {
    refused_write(cli, root).map(|message| fallow_output::display_text(&message).into_owned())
}

fn refused_write(cli: &Cli, root: &Path) -> Option<String> {
    if let Some(message) = report_input_alias_error(cli) {
        return Some(message);
    }
    let targets = write_targets(cli, root);
    if let Some(message) = stdout_marker_error(&targets) {
        return Some(message);
    }
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(err) => {
            let (first_flag, _, _) = targets.first()?;
            return Some(format!(
                "{first_flag} cannot be checked, because the working directory cannot be read ({err}). Run fallow from an existing directory."
            ));
        }
    };
    let shared = write_guard::shared_dirs();
    let scopes = WriteScope::new(root, &cwd, shared.clone()).and_then(|scope| {
        // The discovered config file is the file fallow reads for this
        // project, so the Git work tree of the root counts for it wherever
        // the run starts. Its resolved path is still checked, so a config
        // symlink that points outside stays rejected.
        WriteScope::new(root, root, shared).map(|config_scope| (scope, config_scope))
    });
    let (scope, config_scope) = match scopes {
        Ok(scopes) => scopes,
        Err(message) => {
            let (first_flag, _, _) = targets.first()?;
            return Some(format!("{first_flag} cannot be checked: {message}"));
        }
    };
    let error = targets
        .iter()
        .find_map(|(flag, path, target)| match target {
            WriteTarget::DiscoveredConfig => config_scope.check(flag, path, &cwd),
            WriteTarget::Path => scope.check(flag, path, &cwd),
        })
        .or_else(|| overlapping_targets_error(&targets, &cwd));
    if error.is_none() {
        write_guard::confine(cwd, scope, config_scope);
    }
    error
}

/// `-` names a stream on the input flags, such as `--diff-file -`. The output
/// flags have no stream form, and a report in a file with the name `-` is not
/// what the caller asked for. `./-` still names that file.
fn stdout_marker_error(targets: &[(&'static str, PathBuf, WriteTarget)]) -> Option<String> {
    let (flag, _, _) = targets
        .iter()
        .find(|(_, path, _)| path.as_os_str() == "-")?;
    Some(if *flag == "--output-file" {
        "Output defaults to stdout; omit `--output-file` instead of passing `-`.".to_owned()
    } else {
        format!("{flag} does not write to stdout, so `-` is not valid. Pass a file path.")
    })
}

/// Each save or report flag writes its own file. When two flags name one
/// file, the later write replaces the earlier one, so one report is lost
/// with no error. An existing device or named pipe, such as `/dev/stdout`,
/// can take more than one write, so it is not refused. The root and the
/// `health` form of `--save-snapshot` are one request, so one flag name is
/// never compared with itself. The files that the environment requests for a
/// pull request comment take part too.
fn overlapping_targets_error(
    targets: &[(&'static str, PathBuf, WriteTarget)],
    cwd: &Path,
) -> Option<String> {
    let destinations: Vec<(&str, PathBuf, PathBuf)> = targets
        .iter()
        .map(|(flag, path, _)| (*flag, path.clone()))
        .chain(crate::report::ci::pr_comment::requested_sidecars())
        .filter(|(_, path)| !is_existing_special_file(&cwd.join(path)))
        .map(|(flag, path)| {
            let resolved = resolve_step_by_step(&cwd.join(&path));
            (flag, path, resolved)
        })
        .collect();
    destinations
        .iter()
        .enumerate()
        .find_map(|(index, (flag, path, resolved))| {
            destinations[index + 1..]
                .iter()
                .filter(|(other_flag, _, _)| other_flag != flag)
                .find_map(|(other_flag, other_path, other_resolved)| {
                    let conflict = if other_resolved == resolved
                        || same_existing_file(other_resolved, resolved)
                    {
                        "name the same file"
                    } else if CASE_INSENSITIVE_FILES && differ_only_in_case(other_resolved, resolved)
                    {
                        "differ only in letter case, so they name the same file on this system"
                    } else {
                        return None;
                    };
                    Some(format!(
                        "{flag} {} and {other_flag} {} {conflict}. Write each report to its own file.",
                        path.display(),
                        other_path.display()
                    ))
                })
        })
}

/// Whether the default file system of the platform ignores letter case.
const CASE_INSENSITIVE_FILES: bool = cfg!(any(target_os = "macos", windows));

/// Whether two resolved output paths are equal without their letter case. Only
/// for paths where no file exists yet: with one file or two files on disk,
/// [`same_existing_file`] has the answer of the file system itself.
fn differ_only_in_case(left: &Path, right: &Path) -> bool {
    !left.exists()
        && !right.exists()
        && left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
}

/// Whether `path` is a device or an existing file that is not a regular
/// file, such as a named pipe. A path below `/dev` counts as a device even
/// when it resolves to a regular file: `/dev/stdout` resolves to the file
/// that the shell redirects the output to.
fn is_existing_special_file(path: &Path) -> bool {
    path.starts_with("/dev")
        || std::fs::metadata(path).is_ok_and(|metadata| !metadata.is_file() && !metadata.is_dir())
}

/// `--output-file` and `--json-file` are opened, and so truncated, before the
/// command reads its inputs. An output file that is one of those inputs would
/// erase the input before it is parsed, so refuse it up front. An output file
/// inside an input folder, such as a folder of runtime coverage captures,
/// would be read as one more input, so refuse that too.
fn report_input_alias_error(cli: &Cli) -> Option<String> {
    let inputs = read_inputs(cli);
    [
        ("--output-file", cli.output_file.as_deref()),
        ("--json-file", cli.json_file.as_deref()),
    ]
    .into_iter()
    .find_map(|(output_flag, output)| {
        let output = output?;
        inputs.iter().find_map(|(flag, input)| {
            if same_file(input, output) {
                Some(format!(
                    "{output_flag} {} is the same file as {flag} {}. Write the report to another file, so that the input stays readable.",
                    output.display(),
                    input.display()
                ))
            } else {
                inside_folder(input, output).then(|| format!(
                    "{output_flag} {} is inside the folder of {flag} {}. Write the report outside that folder, so that the command does not read the report as an input.",
                    output.display(),
                    input.display()
                ))
            }
        })
    })
}

/// Whether `output` resolves to a path below the existing folder `input`.
fn inside_folder(input: &Path, output: &Path) -> bool {
    if !input.is_dir() {
        return false;
    }
    let (Ok(folder), Ok(absolute)) = (std::fs::canonicalize(input), std::path::absolute(output))
    else {
        return false;
    };
    resolve_step_by_step(&absolute).starts_with(folder)
}

/// The `--runtime-coverage` path of the commands that read a local runtime
/// coverage capture.
fn runtime_coverage_input(cli: &Cli) -> Option<&Path> {
    match cli.command.as_ref()? {
        Command::Health(args) => args.runtime_coverage.as_deref(),
        Command::Audit(args) => args.runtime_coverage.as_deref(),
        Command::Security(args) => args.runtime_coverage.as_deref(),
        Command::Runtime(command) => command.capture_path(),
        Command::Extension(args) if args.first().is_some_and(|arg| arg == "coverage") => {
            let mut args = args.iter();
            while let Some(arg) = args.next() {
                if arg == "--runtime-coverage" {
                    return args.next().map(Path::new);
                }
                if let Some(path) =
                    clap_lex::OsStrExt::strip_prefix(arg.as_os_str(), "--runtime-coverage=")
                {
                    return Some(Path::new(path));
                }
            }
            None
        }
        _ => None,
    }
}

/// The files that the command line names for the run to read.
fn read_inputs(cli: &Cli) -> Vec<(&'static str, &Path)> {
    let mut inputs: Vec<(&'static str, &Path)> = [
        ("--config", cli.config.as_deref()),
        ("--diff-file", cli.diff_file.as_deref()),
        ("--baseline", cli.baseline.as_deref()),
        ("--regression-baseline", cli.regression_baseline.as_deref()),
        ("--runtime-coverage", runtime_coverage_input(cli)),
    ]
    .into_iter()
    .filter_map(|(flag, path)| Some((flag, path?)))
    .collect();
    if let Some(Command::Health(args)) = &cli.command
        && let Some(path) = &args.churn_file
    {
        inputs.push(("--churn-file", path));
    }
    if let Some(Command::Report {
        from,
        changed_files,
        mutation_report,
        ..
    }) = cli.command.as_ref()
    {
        inputs.push(("--from", from.as_path()));
        if let Some(path) = changed_files.as_deref() {
            inputs.push(("--changed-files", path));
        }
        if let Some(path) = mutation_report.as_deref() {
            inputs.push(("--mutation-report", path));
        }
    }
    if let Some(Command::Flags(args)) = cli.command.as_ref()
        && let Some(path) = &args.flag_state
    {
        inputs.push(("--flag-state", path.as_path()));
    }
    inputs
}

/// Whether `output` names the existing file `input`, through a symlink,
/// another spelling or a hard link. An output path through a folder that does
/// not exist yet, such as `new/../report.json`, is resolved the way the writer
/// will open it: it creates the missing folder, so a `..` after it returns to
/// the resolved folder before it.
fn same_file(input: &Path, output: &Path) -> bool {
    if same_existing_file(input, output) {
        return true;
    }
    std::fs::symlink_metadata(output).is_err()
        && std::path::absolute(output)
            .is_ok_and(|absolute| same_existing_file(input, &resolve_step_by_step(&absolute)))
}

/// Resolve `path` one component at a time. Each existing prefix is
/// canonicalized, so a `..` after a symlinked folder leaves its target, as
/// the operating system does. A missing component is kept as written.
fn resolve_step_by_step(path: &Path) -> PathBuf {
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                resolved.pop();
            }
            other => {
                resolved.push(other);
                if let Ok(canonical) = std::fs::canonicalize(&resolved) {
                    resolved = canonical;
                }
            }
        }
    }
    resolved
}

fn same_existing_file(left: &Path, right: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(left), Ok(right)) = (std::fs::metadata(left), std::fs::metadata(right)) {
            return left.dev() == right.dev() && left.ino() == right.ino();
        }
        false
    }
    #[cfg(not(unix))]
    {
        matches!(
            (std::fs::canonicalize(left), std::fs::canonicalize(right)),
            (Ok(left), Ok(right)) if left == right
        )
    }
}

/// When the default cache directory `<root>/.fallow` resolves outside the
/// project, or through a symlink into a `.git` or `node_modules` directory,
/// return a note that names the reason, and do not use it for the cache.
/// The note names the link only. The link target is text from the
/// repository and can hold any bytes, so the note does not print it.
/// `FALLOW_CACHE_DIR` and `--no-cache` skip the check, because the default
/// directory is then not used for the cache.
pub fn default_cache_dir_note(
    cli: &Cli,
    root: &Path,
    env: &fallow_config::EnvSnapshot,
) -> Option<String> {
    if cli.no_cache || env.cache_dir().is_some() {
        return None;
    }
    let cache_dir = root.join(".fallow");
    cache_dir.symlink_metadata().ok()?;
    let cwd = std::env::current_dir().ok()?;
    let reason = match WriteScope::new(root, &cwd, write_guard::shared_dirs()) {
        Ok(scope) => scope.refusal_reason(&cwd.join(&cache_dir))?,
        Err(_) => "outside the project",
    };
    Some(format!(
        "note: {} resolves {reason}, so it is not used for the cache in this run. Remove the link, or set FALLOW_CACHE_DIR or cache.dir to relocate the cache.",
        cache_dir.display()
    ))
}

/// Every file on the command line that a save or report flag writes, with
/// the flag that asked for it.
fn write_targets(cli: &Cli, root: &Path) -> Vec<(&'static str, PathBuf, WriteTarget)> {
    let mut targets = if matches!(
        cli.command,
        None | Some(
            Command::Check(_)
                | Command::Architecture(_)
                | Command::Duplication(_)
                | Command::Health(_)
        )
    ) {
        save_targets(cli, root)
    } else if matches!(
        cli.command,
        Some(Command::Flags(ref args)) if args.retirement
    ) {
        // `flags --retirement` writes `--save-regression-baseline <PATH>` to a
        // standalone file only; an empty path fails in `flags` with its own
        // message because the config file holds no flags baseline.
        cli.save_regression_baseline
            .as_ref()
            .and_then(|value| value.as_deref())
            .filter(|path| !path.is_empty())
            .map(|path| {
                vec![(
                    "--save-regression-baseline",
                    PathBuf::from(path),
                    WriteTarget::Path,
                )]
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    // `--output-file` and `--json-file` are opened before any command runs,
    // and the option table rejects `--json-file` on the commands without a
    // JSON report. `--sarif-file` is written only by the commands below;
    // another command either ignores it or rejects it with its own error,
    // which stays the error the user sees.
    let writes_sarif = match &cli.command {
        None | Some(Command::Check(_) | Command::Architecture(_)) => true,
        Some(Command::Security(args)) => args.subcommand.is_none(),
        _ => false,
    };
    for (flag, path) in [
        ("--output-file", cli.output_file.as_deref()),
        (
            "--sarif-file",
            cli.sarif_file.as_deref().filter(|_| writes_sarif),
        ),
        ("--json-file", cli.json_file.as_deref()),
    ] {
        if let Some(path) = path.filter(|path| !path.as_os_str().is_empty()) {
            targets.push((flag, path.to_path_buf(), WriteTarget::Path));
        }
    }
    if let Some(Command::Viz(args)) = cli.command.as_ref()
        && let Some(path) = &args.output
        && !path.as_os_str().is_empty()
    {
        targets.push(("--out", path.clone(), WriteTarget::Path));
    }
    targets
}

/// Every file that a save flag writes.
///
/// A bare `--save-snapshot` writes into `<root>/.fallow/snapshots`.
/// Check this path to keep writes through symlinks inside the project.
fn save_targets(cli: &Cli, root: &Path) -> Vec<(&'static str, PathBuf, WriteTarget)> {
    let mut targets = Vec::new();
    if let Some(path) = cli.save_baseline.as_deref() {
        targets.push(("--save-baseline", path.to_path_buf(), WriteTarget::Path));
    }
    if let Some(Some(path)) = &cli.save_regression_baseline
        && !path.is_empty()
    {
        targets.push((
            "--save-regression-baseline",
            PathBuf::from(path),
            WriteTarget::Path,
        ));
    }
    let health_snapshot = match cli.command.as_ref() {
        Some(Command::Health(args)) => args.save_snapshot.as_ref(),
        _ => None,
    };
    if let Some(snapshot) = health_snapshot {
        match snapshot.as_deref().filter(|path| !path.is_empty()) {
            Some(path) => targets.push(("--save-snapshot", PathBuf::from(path), WriteTarget::Path)),
            None => targets.push((
                "--save-snapshot",
                root.join(".fallow").join("snapshots").join("snapshot.json"),
                WriteTarget::Path,
            )),
        }
    }
    targets.retain(|(_, path, _)| !path.as_os_str().is_empty());
    targets
}
