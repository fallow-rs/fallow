//! The package manager at the start of a command, the flags before its
//! subcommand, and the binary of an explicit exec form (`pnpm exec`,
//! `npm exec`, `yarn exec`).

use super::pnpm_flags::skip_pnpm_flags;
use super::{
    RunLocation, apply_npm_flag, npm_include_workspace_root, skip_npm_flags, skip_yarn_selection,
    vite_plus, yarn_run,
};

/// A package manager, the index of its subcommand after the flags and the
/// workspace selection that precede it, and where the subcommand runs.
pub(super) struct ManagerPrefix<'a> {
    pub(super) manager: &'a str,
    pub(super) subcmd_idx: usize,
    pub(super) location: RunLocation,
}

/// Parse the package manager at `idx` and the flags before its subcommand:
/// `pnpm -r --filter web`, `npm -w web`, `yarn workspace web`,
/// `yarn workspaces foreach -A`, `yarn --cwd docs`, or `nub --cwd docs`.
/// For `nubx`, the subcommand index is the index of the binary.
pub(super) fn package_manager_prefix<'a>(
    tokens: &[&'a str],
    idx: usize,
) -> Option<ManagerPrefix<'a>> {
    let mut location = RunLocation::Here;
    if yarn_run::is_shell_run(tokens, idx) {
        return Some(ManagerPrefix {
            manager: "yarn",
            subcmd_idx: idx,
            location,
        });
    }
    let manager = *tokens.get(idx)?;
    let subcmd_idx = match manager {
        "pnpm" | "nub" | "nubx" => skip_pnpm_flags(manager, tokens, idx + 1, &mut location),
        "npm" => skip_npm_flags(tokens, idx + 1, &mut location),
        "yarn" => skip_yarn_selection(tokens, idx + 1, &mut location),
        "bun" | "vp" | vite_plus::VPR => idx + 1,
        _ => return None,
    };
    Some(ManagerPrefix {
        manager,
        subcmd_idx,
        location,
    })
}

/// Return the binary index of an explicit package-manager exec form, and
/// where the binary runs: `pnpm [flags] exec|dlx [flags] [--] <binary>`,
/// `npm [flags] exec|x [flags] [--] <binary>`, and
/// `yarn [selection] exec|dlx <binary>`, `nub [flags] exec [flags] <binary>`,
/// and `nubx [flags] <binary>`. The flags include the workspace selection,
/// such as `pnpm -r`, `npm -w web`, and `yarn workspaces foreach -A`.
pub(super) fn package_manager_exec_binary(
    tokens: &[&str],
    idx: usize,
) -> Option<(usize, RunLocation)> {
    let ManagerPrefix {
        manager,
        subcmd_idx,
        mut location,
    } = package_manager_prefix(tokens, idx)?;
    let subcmd = *tokens.get(subcmd_idx)?;
    let mut next = match (manager, subcmd) {
        ("pnpm", "exec" | "dlx") | ("nub", "exec") => {
            skip_pnpm_flags(manager, tokens, subcmd_idx + 1, &mut location)
        }
        // `nubx` has no subcommand: the binary follows its flags.
        ("nubx", _) => subcmd_idx,
        ("npm", "exec" | "x") => {
            let mut next = subcmd_idx + 1;
            while let Some(&token) = tokens.get(next) {
                if token == "--" || !token.starts_with('-') {
                    break;
                }
                next += if token == "-p" {
                    2
                } else {
                    apply_npm_flag(tokens, next, &mut location)
                };
            }
            next = next.min(tokens.len());
            npm_include_workspace_root(&tokens[idx + 1..next], &mut location);
            next
        }
        ("yarn", "exec") => subcmd_idx + 1,
        ("yarn", "dlx") => {
            let mut next = subcmd_idx + 1;
            while let Some(&flag) = tokens.get(next) {
                if flag == "--" || !flag.starts_with('-') {
                    break;
                }
                next += if matches!(flag, "-p" | "--package") {
                    2
                } else {
                    1
                };
            }
            next.min(tokens.len())
        }
        // `yarn node <file>` runs Node.js with the yarn environment.
        ("yarn", "node") => return Some((subcmd_idx, location)),
        _ => return None,
    };
    if tokens.get(next) == Some(&"--") {
        next += 1;
    }
    (next < tokens.len()).then_some((next, location))
}
