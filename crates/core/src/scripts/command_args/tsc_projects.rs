//! The tsconfig files that a TypeScript compiler command reads.
//!
//! `tsc -p <path>` and `tsc --project <path>` read one project. `tsc -b
//! <path>...` and `tsc --build <path>...` read one project for each
//! positional argument. `tsc --noEmit` without a project flag or file
//! arguments reads `tsconfig.json` in the current directory. A path that ends
//! in `.json` names the config file. Any other path names a directory, and the
//! compiler reads the `tsconfig.json` file in that directory.

/// Emit-mode override supplied on a TypeScript compiler command line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TscEmitOverride {
    /// No CLI override; use the tsconfig compiler options.
    #[default]
    None,
    /// CLI passed `--noEmit` (or `--noEmit true`), overriding emit flags.
    NoEmit,
    /// Bare `tsc --noEmit` without `-p`/`-b`: implies `tsconfig.json` for
    /// plugin config resolution without adding it to explicit `config_files`.
    ImplicitNoEmit,
    /// CLI passed `--noEmit false`, overriding `noEmit: true` in tsconfig.
    AllowEmit,
    /// CLI passed an emit-producing build flag (`--outDir`, `--declaration`,
    /// `--emitDeclarationOnly`, or `--composite`) without `--noEmit`.
    BuildsOutput,
}

/// The flags whose value is one project path.
const PROJECT_FLAGS: &[&str] = &["-p", "--project"];

/// The flags that start build mode. The compiler accepts them only as the
/// first argument.
const BUILD_FLAGS: &[&str] = &["-b", "--build"];

/// Flags that print information, initialize a project, or clean build output
/// instead of type-checking source files.
const NON_CHECK_FLAGS: &[&str] = &[
    "-h",
    "--help",
    "-v",
    "--version",
    "--init",
    "--showConfig",
    "--listFilesOnly",
    "--all",
    "--clean",
];

/// The config file name that the compiler reads in a project directory.
const DEFAULT_CONFIG: &str = "tsconfig.json";

/// Return the config file paths that the compiler command `binary` with
/// `args` reads, its CLI emit override, and remove each project path from
/// `file_args`. A project path names a config or a directory, not a file that
/// the compiler checks. The config paths are relative to the directory that
/// the command runs in, with `/` separators. Informational or clean commands
/// and non-compiler binaries give no path.
pub(super) fn take_project_configs(
    binary: &str,
    args: &[&str],
    file_args: &mut Vec<String>,
) -> (Vec<String>, TscEmitOverride) {
    let name = binary.rsplit('/').next().unwrap_or(binary);
    if !crate::plugins::tsc_project_entries::COMPILER_BINARIES.contains(&name) {
        return (Vec::new(), TscEmitOverride::None);
    }
    let projects = project_args(args);
    if !projects.is_empty() {
        file_args.retain(|arg| !projects.contains(&arg.as_str()));
    }
    if is_non_check_command(args) {
        return (Vec::new(), TscEmitOverride::None);
    }
    let emit = emit_override(args);
    if !projects.is_empty() {
        return (projects.into_iter().filter_map(config_path).collect(), emit);
    }
    if is_implicit_no_emit_check(args, file_args, emit) {
        return (Vec::new(), TscEmitOverride::ImplicitNoEmit);
    }
    (Vec::new(), TscEmitOverride::None)
}

/// The project paths of a TypeScript compiler command with `args`, as the
/// command wrote them.
fn project_args<'a>(args: &[&'a str]) -> Vec<&'a str> {
    if args.first().is_some_and(|arg| BUILD_FLAGS.contains(arg)) {
        args[1..]
            .iter()
            .copied()
            .filter(|arg| !arg.starts_with('-'))
            .collect()
    } else {
        flag_values(args)
    }
}

/// Whether `args` invokes an informational, init, or clean mode that does not
/// type-check project files.
fn is_non_check_command(args: &[&str]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i];
        let matched = NON_CHECK_FLAGS.iter().any(|flag| {
            arg.eq_ignore_ascii_case(flag)
                || arg
                    .strip_prefix(flag)
                    .is_some_and(|rest| rest.eq_ignore_ascii_case("=true"))
        });
        if matched {
            let explicitly_false = args
                .get(i + 1)
                .is_some_and(|next| next.eq_ignore_ascii_case("false"));
            if !explicitly_false {
                return true;
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    false
}

/// Parse CLI emit-mode overrides from `args` (last flag wins).
fn emit_override(args: &[&str]) -> TscEmitOverride {
    let mut no_emit: Option<bool> = None;
    let mut builds_output = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i];
        if let Some((val, consumed)) = parse_bool_flag(args, i, "--noEmit") {
            no_emit = Some(val);
            i += consumed;
            continue;
        }
        if let Some((val, consumed)) = parse_bool_flag(args, i, "--emitDeclarationOnly")
            .or_else(|| parse_bool_flag(args, i, "--declaration"))
            .or_else(|| parse_bool_flag(args, i, "-d"))
            .or_else(|| parse_bool_flag(args, i, "--composite"))
        {
            if val {
                builds_output = true;
            }
            i += consumed;
            continue;
        }
        if arg.eq_ignore_ascii_case("--outDir") {
            builds_output = true;
            i += 2;
            continue;
        }
        if arg
            .get(..9)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("--outdir="))
        {
            builds_output = true;
        }
        i += 1;
    }
    match no_emit {
        Some(true) => TscEmitOverride::NoEmit,
        Some(false) | None if builds_output => TscEmitOverride::BuildsOutput,
        Some(false) => TscEmitOverride::AllowEmit,
        None => TscEmitOverride::None,
    }
}

fn parse_bool_flag(args: &[&str], index: usize, flag: &str) -> Option<(bool, usize)> {
    let arg = args[index];
    if arg.eq_ignore_ascii_case(flag) {
        return match args.get(index + 1).copied() {
            Some(next) if next.eq_ignore_ascii_case("true") => Some((true, 2)),
            Some(next) if next.eq_ignore_ascii_case("false") => Some((false, 2)),
            _ => Some((true, 1)),
        };
    }
    let rest = arg.get(flag.len()..)?;
    if !arg[..flag.len()].eq_ignore_ascii_case(flag) {
        return None;
    }
    if rest.eq_ignore_ascii_case("=true") {
        Some((true, 1))
    } else if rest.eq_ignore_ascii_case("=false") {
        Some((false, 1))
    } else {
        None
    }
}

/// Whether `args` runs a no-emit type-check against the default `tsconfig.json`
/// in the current directory.
///
/// The compiler ignores `tsconfig.json` when positional input files are passed,
/// and `-p`/`--project` or `-b`/`--build` select projects explicitly.
fn is_implicit_no_emit_check(args: &[&str], file_args: &[String], emit: TscEmitOverride) -> bool {
    if !file_args.is_empty() || emit != TscEmitOverride::NoEmit {
        return false;
    }
    !args
        .iter()
        .any(|&arg| BUILD_FLAGS.contains(&arg) || is_project_flag_arg(arg))
}

fn is_project_flag_arg(arg: &str) -> bool {
    PROJECT_FLAGS.contains(&arg)
        || PROJECT_FLAGS.iter().any(|flag| {
            arg.strip_prefix(flag)
                .is_some_and(|rest| rest.starts_with('='))
        })
}

/// The values of the project flags in `args`, in the `-p <path>` and the
/// `--project=<path>` forms.
fn flag_values<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut values = Vec::new();
    let mut iter = args.iter().copied();
    while let Some(arg) = iter.next() {
        if PROJECT_FLAGS.contains(&arg) {
            if let Some(value) = iter.next().filter(|value| !value.starts_with('-')) {
                values.push(value);
            }
        } else if let Some(value) = PROJECT_FLAGS
            .iter()
            .find_map(|flag| arg.strip_prefix(flag)?.strip_prefix('='))
        {
            values.push(value);
        }
    }
    values
}

/// The config file that the compiler reads for one project path, or `None`
/// for an empty path and for the file system root.
fn config_path(project: &str) -> Option<String> {
    let project = project.replace('\\', "/");
    let project = project.trim_end_matches('/');
    let project = project.strip_prefix("./").unwrap_or(project);
    match project {
        "" => None,
        "." => Some(DEFAULT_CONFIG.to_owned()),
        file if std::path::Path::new(file)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json")) =>
        {
            Some(file.to_owned())
        }
        dir => Some(format!("{dir}/{DEFAULT_CONFIG}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configs(command: &str) -> Vec<String> {
        let mut words = command.split_whitespace();
        let binary = words.next().expect("command has a binary");
        let args: Vec<&str> = words.collect();
        take_project_configs(binary, &args, &mut Vec::new()).0
    }

    #[test]
    fn directory_project_reads_its_tsconfig() {
        assert_eq!(configs("tsc -p types/"), vec!["types/tsconfig.json"]);
        assert_eq!(configs("tsc -p types"), vec!["types/tsconfig.json"]);
        assert_eq!(configs("tsc -p ./types/"), vec!["types/tsconfig.json"]);
        assert_eq!(
            configs("tsc --project test/ts/"),
            vec!["test/ts/tsconfig.json"]
        );
        assert_eq!(
            configs("tsc --project=test/ts --noEmit"),
            vec!["test/ts/tsconfig.json"]
        );
        assert_eq!(configs("tsc -p=types"), vec!["types/tsconfig.json"]);
    }

    #[test]
    fn file_project_keeps_the_file() {
        assert_eq!(
            configs("tsc -p types/tsconfig.check.json"),
            vec!["types/tsconfig.check.json"]
        );
        assert_eq!(
            configs("tsgo --project ./tsconfig.test.json"),
            vec!["tsconfig.test.json"]
        );
        assert_eq!(
            configs("tsrs -p types/tsconfig.check.json"),
            vec!["types/tsconfig.check.json"]
        );
    }

    #[test]
    fn current_directory_reads_the_root_tsconfig() {
        assert_eq!(configs("tsc -p ."), vec!["tsconfig.json"]);
        assert_eq!(configs("tsc -p ./"), vec!["tsconfig.json"]);
    }

    #[test]
    fn windows_separators_become_slashes() {
        assert_eq!(configs(r"tsc -p test\ts\"), vec!["test/ts/tsconfig.json"]);
    }

    #[test]
    fn build_mode_reads_each_positional_project() {
        assert_eq!(
            configs("tsc -b packages/a packages/b/tsconfig.build.json --verbose"),
            vec!["packages/a/tsconfig.json", "packages/b/tsconfig.build.json"]
        );
        assert_eq!(configs("tsc --build types/"), vec!["types/tsconfig.json"]);
        assert!(configs("tsc -b").is_empty());
    }

    #[test]
    fn build_flag_after_the_first_argument_is_not_build_mode() {
        assert!(configs("tsc --noEmit -b types").is_empty());
    }

    #[test]
    fn a_flag_after_the_project_flag_is_no_value() {
        assert!(configs("tsc -p --noEmit").is_empty());
        assert!(configs("tsc --project=").is_empty());
    }

    #[test]
    fn binary_path_is_recognized() {
        assert_eq!(
            configs("node_modules/.bin/tsc -p types"),
            vec!["types/tsconfig.json"]
        );
    }

    /// The `(binary, config)` pairs and the entry files that the script
    /// analysis records for one script body.
    fn analyzed(body: &str) -> (Vec<(String, String)>, Vec<String>) {
        let mut result = crate::scripts::ScriptAnalysis::default();
        crate::scripts::accumulate_command(
            body,
            std::path::Path::new("/nonexistent"),
            &rustc_hash::FxHashMap::default(),
            &mut result,
        );
        let pairs = result
            .binary_config_files
            .into_iter()
            .map(|file| (file.binary, file.path))
            .collect();
        (pairs, result.entry_files)
    }

    #[test]
    fn script_analysis_records_the_project_config() {
        for body in [
            "tsc -p test/ts/",
            "npx tsc --project test/ts",
            "pnpm exec tsc -p=test/ts --noEmit",
            "cross-env CI=1 tsc -b test/ts",
            "tsc -p test\\\\ts",
        ] {
            let (pairs, entries) = analyzed(body);
            assert_eq!(
                pairs,
                vec![("tsc".to_owned(), "test/ts/tsconfig.json".to_owned())],
                "{body}"
            );
            assert!(entries.is_empty(), "{body}: {entries:?}");
        }
    }

    #[test]
    fn other_binaries_read_no_project() {
        assert!(configs("ts-node -p types").is_empty());
        assert!(configs("vitest -p types").is_empty());
    }

    #[test]
    fn implicit_no_emit_reads_default_tsconfig() {
        for command in [
            "tsc --noEmit",
            "tsgo --noEmit --skipLibCheck",
            "tsrs --noEmit=true",
        ] {
            let (pairs, entries) = analyzed(command);
            assert_eq!(pairs.len(), 1, "{command}: {pairs:?}");
            assert_eq!(pairs[0].1, "tsconfig.json", "{command}: {pairs:?}");
            assert!(entries.is_empty(), "{command}: {entries:?}");
        }
        assert!(analyzed("tsc --noEmit --help").0.is_empty());
        assert!(analyzed("tsc --noEmit --version").0.is_empty());
        assert!(analyzed("tsc --noEmit --showConfig").0.is_empty());
        let (pairs, entries) = analyzed("tsc --noEmit src/index.ts");
        assert!(
            pairs.is_empty(),
            "positional file args ignore tsconfig.json"
        );
        assert_eq!(entries, vec!["src/index.ts"]);
    }

    #[test]
    fn informational_and_clean_flags_ignore_explicit_projects() {
        for command in [
            "tsc -p tsconfig.test.json --showConfig",
            "tsc -p tsconfig.test.json --listFilesOnly",
            "tsc -p tsconfig.test.json --help",
            "tsc -p tsconfig.test.json --version",
            "tsc -p tsconfig.test.json --init",
            "tsc -p tsconfig.test.json --all",
            "tsc -b tsconfig.test.json --clean",
            "tsc --noEmit false",
        ] {
            let (pairs, entries) = analyzed(command);
            assert!(pairs.is_empty(), "{command}: {pairs:?}");
            assert!(entries.is_empty(), "{command}: {entries:?}");
        }
    }

    #[test]
    fn emit_override_parses_cli_flags() {
        assert_eq!(
            take_project_configs(
                "tsc",
                &["-p", "tsconfig.test.json", "--noEmit"],
                &mut Vec::new()
            )
            .1,
            TscEmitOverride::NoEmit
        );
        assert_eq!(
            take_project_configs(
                "tsc",
                &["-p", "tsconfig.test.json", "--noEmit", "false"],
                &mut Vec::new()
            )
            .1,
            TscEmitOverride::AllowEmit
        );
        assert_eq!(
            take_project_configs(
                "tsc",
                &["-p", "tsconfig.test.json", "--emitDeclarationOnly"],
                &mut Vec::new()
            )
            .1,
            TscEmitOverride::BuildsOutput
        );
    }
}
