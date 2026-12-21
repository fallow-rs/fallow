//! The tsconfig files that a TypeScript compiler command reads.
//!
//! `tsc -p <path>` and `tsc --project <path>` read one project. `tsc -b
//! <path>...` and `tsc --build <path>...` read one project for each
//! positional argument. `tsc --noEmit` without a project flag or file
//! arguments reads `tsconfig.json` in the current directory. A path that ends
//! in `.json` names the config file. Any other path names a directory, and the
//! compiler reads the `tsconfig.json` file in that directory.

/// The flags whose value is one project path.
const PROJECT_FLAGS: &[&str] = &["-p", "--project"];

/// The flags that start build mode. The compiler accepts them only as the
/// first argument.
const BUILD_FLAGS: &[&str] = &["-b", "--build"];

/// Flags that print information or initialize a project instead of checking
/// source files.
const NON_CHECK_FLAGS: &[&str] = &["-h", "--help", "-v", "--version", "--init", "--showConfig"];

/// The config file name that the compiler reads in a project directory.
const DEFAULT_CONFIG: &str = "tsconfig.json";

/// Return the config file paths that the compiler command `binary` with
/// `args` reads, and remove each project path from `file_args`. A project
/// path names a config or a directory, not a file that the compiler checks.
/// The config paths are relative to the directory that the command runs in,
/// with `/` separators. Each other binary gives no path.
pub(super) fn take_project_configs(
    binary: &str,
    args: &[&str],
    file_args: &mut Vec<String>,
) -> Vec<String> {
    let name = binary.rsplit('/').next().unwrap_or(binary);
    if !crate::plugins::tsc_project_entries::COMPILER_BINARIES.contains(&name) {
        return Vec::new();
    }
    let projects = project_args(args);
    if !projects.is_empty() {
        file_args.retain(|arg| !projects.contains(&arg.as_str()));
        return projects.into_iter().filter_map(config_path).collect();
    }
    if is_implicit_no_emit_check(args, file_args) {
        return vec![DEFAULT_CONFIG.to_owned()];
    }
    Vec::new()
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

/// Whether `args` runs a no-emit type-check against the default `tsconfig.json`
/// in the current directory.
///
/// The compiler ignores `tsconfig.json` when positional input files are passed,
/// and `-p`/`--project` or `-b`/`--build` select projects explicitly.
fn is_implicit_no_emit_check(args: &[&str], file_args: &[String]) -> bool {
    if !file_args.is_empty() {
        return false;
    }
    let mut has_no_emit = false;
    for &arg in args {
        if BUILD_FLAGS.contains(&arg) || is_project_flag_arg(arg) {
            return false;
        }
        if NON_CHECK_FLAGS
            .iter()
            .any(|flag| arg.eq_ignore_ascii_case(flag))
        {
            return false;
        }
        if arg.eq_ignore_ascii_case("--noEmit") || arg.eq_ignore_ascii_case("--noEmit=true") {
            has_no_emit = true;
        }
    }
    has_no_emit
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
        take_project_configs(binary, &args, &mut Vec::new())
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
        assert_eq!(configs("tsc --noEmit"), vec!["tsconfig.json"]);
        assert_eq!(
            configs("tsgo --noEmit --skipLibCheck"),
            vec!["tsconfig.json"]
        );
        assert_eq!(configs("tsrs --noEmit=true"), vec!["tsconfig.json"]);
        assert!(configs("tsc --noEmit --help").is_empty());
        assert!(configs("tsc --noEmit --version").is_empty());
        assert!(configs("tsc --noEmit --showConfig").is_empty());
        let (pairs, entries) = analyzed("tsc --noEmit src/index.ts");
        assert!(
            pairs.is_empty(),
            "positional file args ignore tsconfig.json"
        );
        assert_eq!(entries, vec!["src/index.ts"]);
    }
}
