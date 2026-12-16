//! Package-runner `-p` / `--package` flag extraction.
//!
//! Runners such as `npx`, `bunx`, `bun x`, `pnpx`, `pnpm dlx`, `npm exec`,
//! `yarn dlx`, `vp exec`, `vpx`, and `nubx` accept `-p <pkg>` or
//! `--package <pkg>` to install or expose a package for the invoked command.

use super::{strip_surrounding_quotes, tool_name};

/// Extract package names passed to package-runner `-p` / `--package` flags.
///
/// Only scans tokens after the standalone runner (`npx`, `pnpx`, `bunx`, `vpx`,
/// `nubx`) or after the exec/dlx subcommand (`exec`, `dlx`, `x`) so earlier
/// manager flags such as `npm -p` are not mistaken for package names.
pub(super) fn collect_runner_package_flags(prefix_tokens: &[&str], out: &mut Vec<String>) {
    let Some(&head) = prefix_tokens.first() else {
        return;
    };
    let head = tool_name(head);
    let mut i = match head {
        "npx" | "pnpx" | "bunx" | "vpx" | "nubx" => 1,
        "npm" | "pnpm" | "yarn" | "bun" | "vp" | "nub" => {
            let Some(sub_pos) = prefix_tokens[1..]
                .iter()
                .position(|token| matches!(*token, "exec" | "dlx" | "x"))
            else {
                return;
            };
            sub_pos + 2
        }
        _ => return,
    };
    while i < prefix_tokens.len() {
        let token = prefix_tokens[i];
        if token == "--" {
            break;
        }
        let raw_value = if matches!(token, "-p" | "--package") {
            i += 2;
            prefix_tokens.get(i - 1).copied()
        } else if let Some(val) = token
            .strip_prefix("--package=")
            .or_else(|| token.strip_prefix("-p="))
        {
            i += 1;
            Some(val)
        } else {
            i += 1;
            None
        };
        if let Some(raw) = raw_value
            && let Some(pkg) = runner_package_spec_name(raw)
            && !out.contains(&pkg)
        {
            out.push(pkg);
        }
    }
}

/// Normalize a `-p` / `--package` value to its npm package name, stripping
/// quotes and any trailing version tag (`pkg@1.2.3` -> `pkg`,
/// `@scope/pkg@latest` -> `@scope/pkg`).
fn runner_package_spec_name(raw: &str) -> Option<String> {
    let trimmed = strip_surrounding_quotes(raw).trim();
    if trimmed.is_empty() || trimmed.starts_with(['-', '.', '/', '\\']) || trimmed.contains(':') {
        return None;
    }
    let without_version = if let Some(scoped) = trimmed.strip_prefix('@') {
        let (scope, rest) = scoped.split_once('/')?;
        let name = rest.split_once('@').map_or(rest, |(name, _)| name);
        if scope.is_empty() || name.is_empty() || name.contains('/') {
            return None;
        }
        format!("@{scope}/{name}")
    } else {
        let name = trimmed.split_once('@').map_or(trimmed, |(name, _)| name);
        if name.is_empty() || name.contains('/') {
            return None;
        }
        name.to_string()
    };
    Some(without_version)
}

#[cfg(test)]
mod tests {
    use super::super::parse_script;

    #[test]
    fn package_runners_credit_package_flags() {
        let cases = [
            (
                "npx --yes --package @scope/tool eslint src",
                "eslint",
                vec!["@scope/tool"],
            ),
            (
                "bunx -p typescript@5.8.0 tsc --noEmit",
                "tsc",
                vec!["typescript"],
            ),
            (
                "bun x -p @scope/tool@1.2.3 -p other-pkg tool-bin",
                "tool-bin",
                vec!["@scope/tool", "other-pkg"],
            ),
            (
                "pnpx --package=biome-pkg biome check",
                "biome",
                vec!["biome-pkg"],
            ),
            (
                "pnpm dlx --package @scope/cli@latest my-cli",
                "my-cli",
                vec!["@scope/cli"],
            ),
            (
                "npm exec -p tsx@4 -- tsx scripts/run.ts",
                "tsx",
                vec!["tsx"],
            ),
            (
                "yarn dlx -p @scope/gen gen-tool",
                "gen-tool",
                vec!["@scope/gen"],
            ),
            (
                "vpx -p custom-pkg@1.0.0 custom-bin",
                "custom-bin",
                vec!["custom-pkg"],
            ),
            (
                "vp exec --package @scope/vp-tool vp-bin",
                "vp-bin",
                vec!["@scope/vp-tool"],
            ),
        ];
        for (script, expected_bin, expected_pkgs) in cases {
            let cmds = parse_script(script);
            let leaf = cmds
                .iter()
                .find(|cmd| cmd.binary == expected_bin)
                .unwrap_or_else(|| {
                    panic!("expected binary {expected_bin} for `{script}`, got {cmds:?}")
                });
            let all_flag_pkgs: Vec<&str> = cmds
                .iter()
                .flat_map(|cmd| cmd.flag_packages.iter().map(String::as_str))
                .collect();
            for pkg in expected_pkgs {
                assert!(
                    all_flag_pkgs.contains(&pkg),
                    "expected `{pkg}` in flag_packages for `{script}`, got {all_flag_pkgs:?} (leaf={leaf:?})"
                );
            }
        }
    }

    #[test]
    fn pre_subcommand_npm_parseable_flag_is_not_credited() {
        let cmds = parse_script("npm -p exec eslint src");
        assert!(
            cmds.iter().all(|cmd| cmd.flag_packages.is_empty()),
            "pre-subcommand -p must not be credited as a package: {cmds:?}"
        );
    }
}
