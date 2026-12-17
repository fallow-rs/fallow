//! The flags of package managers that select workspace packages the way
//! pnpm does: `-r`, `--filter <selector>`, `-w`, and a directory flag. These
//! are pnpm and nub (`nub exec`, `nub run`, and the `nubx` binary runner).

use super::{PackageSelector, RunLocation};

/// pnpm flags that select other workspace packages and take a value
/// (`pnpm --filter web lint`).
const PNPM_FILTER_FLAGS: &[&str] = &["--filter", "-F", "--filter-prod"];

/// Boolean pnpm flags that select workspace packages or set how a command
/// runs. They can appear before and after `exec`
/// (`pnpm -r exec prettier --check src`).
const PNPM_EXEC_BOOLEAN_FLAGS: &[&str] = &[
    "--silent",
    "-s",
    "-r",
    "--recursive",
    "--parallel",
    "--stream",
    "-w",
    "--workspace-root",
    "--include-workspace-root",
    "--no-bail",
    "--sequential",
    "--reverse",
    "--report-summary",
];

/// pnpm flags that select workspace packages or a directory and take a value
/// (`pnpm --filter web exec eslint src`).
const PNPM_EXEC_VALUE_FLAGS: &[&str] = &[
    "--filter",
    "-F",
    "--filter-prod",
    "-C",
    "--dir",
    "--workspace-concurrency",
    "--resume-from",
    "-p",
    "--package",
];

/// The selection and output flags of a package manager that selects
/// workspace packages the way pnpm does: `-r`, `--filter <selector>`,
/// `-w`, and a directory flag.
struct PnpmStyleFlags {
    /// Flags without a value.
    boolean: &'static [&'static str],
    /// Flags that take the next token, or the text after `=`, as a value.
    value: &'static [&'static str],
    /// Value flags whose value is a pnpm filter selector.
    filter: &'static [&'static str],
    /// Value flags whose value is the directory where the command runs.
    directory: &'static [&'static str],
    /// Boolean flags that select every workspace package.
    all_packages: &'static [&'static str],
    /// Flags that take a value only in the `--flag=value` form.
    equals_value: &'static [&'static str],
}

const PNPM_FLAGS: PnpmStyleFlags = PnpmStyleFlags {
    boolean: PNPM_EXEC_BOOLEAN_FLAGS,
    value: PNPM_EXEC_VALUE_FLAGS,
    filter: PNPM_FILTER_FLAGS,
    directory: &["-C", "--dir"],
    all_packages: &["-r", "--recursive"],
    equals_value: &[],
};

/// The global, `exec`, `run`, and `nubx` flags of nub 0.8. The global flags
/// can come before the subcommand. `--workspace
/// <name>` selects a package by name, as `--filter <name>` does.
const NUB_FLAGS: PnpmStyleFlags = PnpmStyleFlags {
    boolean: &[
        "-s",
        "--silent",
        "--verbose",
        "--show-warnings",
        "--watch",
        "--no-env-file",
        "--color",
        "--no-color",
        "--node",
        "-r",
        "--recursive",
        "--workspaces",
        "-w",
        "--workspace-root",
        "--include-workspace-root",
        "--fail-if-no-match",
        "--ignore-scripts",
        "--aggregate-output",
        "--parallel",
        "--bail",
        "--no-bail",
        "--reverse",
        "--no-sort",
        "--sequential",
        "--stream",
        "--reporter-hide-prefix",
        "--if-present",
        "--no-check",
        "--no-install",
        "--no",
        "-q",
        "--quiet",
        "-y",
        "--yes",
        "--ignore-existing",
    ],
    value: &[
        "--cwd",
        "--env-file",
        "--env-file-if-exists",
        "--loglevel",
        "-F",
        "--filter",
        "--workspace",
        "--workspace-concurrency",
        "--resume-from",
        "--script-shell",
        "--reporter",
        "-p",
        "--package",
        "--os",
        "--cpu",
        "--libc",
        "--minimum-release-age",
        "--minimum-release-age-exclude",
    ],
    filter: &["-F", "--filter", "--workspace"],
    directory: &["--cwd"],
    all_packages: &["-r", "--recursive", "--workspaces"],
    equals_value: &["--color"],
};

/// Return the index of the first token from `idx` that is not a selection
/// or output flag of `manager` (or the value of such a flag), and record in
/// `location` the packages or the directory that the flags select. `nubx`
/// takes the flags of `nub exec`.
pub(super) fn skip_pnpm_flags(
    manager: &str,
    tokens: &[&str],
    idx: usize,
    location: &mut RunLocation,
) -> usize {
    let flags = if matches!(manager, "nub" | "nubx") {
        &NUB_FLAGS
    } else {
        &PNPM_FLAGS
    };
    skip_pnpm_style_flags(tokens, idx, flags, location)
}

/// Return the index of the first token from `idx` that is not one of
/// `flags` (or the value of such a flag), and record in `location` the
/// packages or the directory that the flags select.
fn skip_pnpm_style_flags(
    tokens: &[&str],
    mut idx: usize,
    flags: &PnpmStyleFlags,
    location: &mut RunLocation,
) -> usize {
    let mut include_root = false;
    while let Some(&token) = tokens.get(idx) {
        let equals_value = token
            .split_once('=')
            .is_some_and(|(flag, _)| flags.equals_value.contains(&flag));
        if flags.boolean.contains(&token) || equals_value {
            if flags.all_packages.contains(&token) {
                location.select_all_packages();
            }
            match token {
                "-w" | "--workspace-root" => location.select_package(PackageSelector::root()),
                "--include-workspace-root" => include_root = true,
                _ => {}
            }
            idx += 1;
            continue;
        }
        let (flag, value, width) = if flags.value.contains(&token) {
            (token, tokens.get(idx + 1).copied(), 2)
        } else if let Some((flag, value)) = token.split_once('=')
            && flags.value.contains(&flag)
        {
            (flag, Some(value), 1)
        } else {
            break;
        };
        if flags.filter.contains(&flag) {
            location.select_package(value.map_or_else(
                || PackageSelector::pnpm_filter(""),
                PackageSelector::pnpm_filter,
            ));
        } else if flags.directory.contains(&flag)
            && let Some(dir) = value
        {
            location.select_directory(dir);
        }
        idx += width;
    }
    // `--include-workspace-root` adds the root package to a selection of
    // every package: `-r`, or a filter that only excludes packages. An
    // including filter keeps the root out (`--filter web`), and
    // `WorkspacePackages::select` applies that rule.
    if include_root && matches!(location, RunLocation::Packages(_)) {
        location.select_package(PackageSelector::include_root());
    }
    idx.min(tokens.len())
}
