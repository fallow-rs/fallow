//! The path arguments that a command segment records: the file and config
//! arguments of a binary, of a Vite+ subcommand, and of the command that a
//! command wrapper runs.

use super::{
    NODE_RUNNERS, PackageManagerTarget, RunLocation, ScriptCatalog, argument_entries,
    invoked_command, is_task_runner, looks_like_file_path, node_test, shell, tool_name, vite_plus,
    wrapped_command_target,
};

mod tsc_projects;

/// Node runner flags that run code from the command line instead of a file.
const NODE_INLINE_CODE_FLAGS: &[&str] = &["-e", "--eval", "-p", "--print"];

/// Node runner flags that take the next token as their value.
const NODE_RUNNER_VALUE_FLAGS: &[&str] = &[
    "-r",
    "--require",
    "--import",
    "--loader",
    "--experimental-loader",
    "-C",
    "--conditions",
    "--env-file",
    "--env-file-if-exists",
    "--input-type",
    "--tsconfig",
];

/// Path segments that hold test files.
const TEST_DIRECTORY_SEGMENTS: &[&str] = &["test", "tests", "__tests__"];

/// Return the program files that a script runs with a node runner:
/// `build.mjs` in `node build.mjs`, `scripts/build.ts` in
/// `npx tsx scripts/build.ts`, or `build.ts` in `bun run build.ts`.
///
/// The program file is the first positional argument of the runner. A runner
/// in test mode (`node --test`, `bun test`) runs test files, not a program,
/// so it gives no file. A program file that looks like a test
/// (`tsx test/a.test.ts`, `node test/run.mjs`) gives no file either. Other
/// commands give no file: a test runner such as `vitest run test/a.test.ts`
/// names test files, not a program.
#[must_use]
pub fn script_program_files(script: &str) -> Vec<String> {
    shell::split_shell_operators(script)
        .into_iter()
        .filter_map(|segment| {
            let words = shell::split_words(segment);
            let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
            command_program_file(&tokens)
        })
        .collect()
}

/// Whether a program file looks like a test: `.test.` or `.spec.` in the file
/// name, or a `test`, `tests` or `__tests__` directory in the path. A
/// `node:test` file often runs without `--test`, as in `tsx test/a.test.ts`.
fn looks_like_test_file(path: &str) -> bool {
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    let file_name = segments.next_back().unwrap_or_default();
    file_name.contains(".test.")
        || file_name.contains(".spec.")
        || segments.any(|segment| TEST_DIRECTORY_SEGMENTS.contains(&segment))
}

fn command_program_file(tokens: &[&str]) -> Option<String> {
    let idx = shell::skip_initial_wrappers(tokens, 0)?;
    // `bun build.ts` and `bun --watch build.ts` run a file with Bun itself.
    // `bun x tsx build.ts` runs a binary, as `npx tsx build.ts` does.
    let runs_binary = tokens[idx] != "bun" || matches!(tokens.get(idx + 1), Some(&("x" | "exec")));
    let runner_idx = if runs_binary {
        shell::advance_past_package_manager(tokens, idx)?
    } else {
        idx
    };
    let runner = tool_name(tokens[runner_idx]);
    if !NODE_RUNNERS.contains(&runner) {
        return None;
    }
    let mut i = runner_idx + 1;
    while let Some(&token) = tokens.get(i) {
        if NODE_INLINE_CODE_FLAGS.contains(&token) || token.starts_with("--test") {
            return None;
        }
        if NODE_RUNNER_VALUE_FLAGS.contains(&token) {
            i += 2;
            continue;
        }
        if token.starts_with('-') || (runner == "bun" && matches!(token, "run" | "run-script")) {
            i += 1;
            continue;
        }
        return (looks_like_file_path(token) && !looks_like_test_file(token))
            .then(|| token.to_string());
    }
    None
}

/// Return `true` when a script bundles with every package left external:
/// `bun build --packages=external` or `esbuild --packages=external`, also with
/// the value as a separate argument.
///
/// Such a build does not inline the source of a workspace sibling, so the
/// sibling's own packages are not resolved from the bundling workspace.
#[must_use]
pub fn script_externalizes_packages(script: &str) -> bool {
    shell::split_shell_operators(script)
        .into_iter()
        .any(|segment| {
            let words = shell::split_words(segment);
            let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
            command_externalizes_packages(&tokens)
        })
}

fn command_externalizes_packages(tokens: &[&str]) -> bool {
    let Some(idx) = shell::skip_initial_wrappers(tokens, 0) else {
        return false;
    };
    let args_start = if let Some(build_idx) = bun_build_subcommand(tokens, idx) {
        build_idx + 1
    } else {
        let Some(binary_idx) = shell::advance_past_package_manager(tokens, idx) else {
            return false;
        };
        if tool_name(tokens[binary_idx]) != "esbuild" {
            return false;
        }
        binary_idx + 1
    };
    let args = tokens.get(args_start..).unwrap_or_default();
    args.iter().enumerate().any(|(i, arg)| {
        *arg == "--packages=external"
            || (*arg == "--packages" && args.get(i + 1) == Some(&"external"))
    })
}

/// The index of `build` in `bun [runtime flags] build`, or `None` when the
/// command at `idx` is not a `bun build` call.
fn bun_build_subcommand(tokens: &[&str], idx: usize) -> Option<usize> {
    if tokens.get(idx) != Some(&"bun") {
        return None;
    }
    let mut next = idx + 1;
    while tokens
        .get(next)
        .is_some_and(|token| shell::BUN_RUNTIME_FLAGS.contains(token))
    {
        next += 1;
    }
    (tokens.get(next) == Some(&"build")).then_some(next)
}

/// Command names from the `ignoreCommandEntries` config key: the file
/// arguments of these commands never become entry points. `*` matches every
/// command. A name matches the command that receives the arguments, after
/// environment, package-manager, and wrapper prefixes, by its file name.
#[derive(Debug, Clone, Copy, Default)]
pub struct IgnoredCommandEntries<'a> {
    names: &'a [String],
}

impl<'a> IgnoredCommandEntries<'a> {
    /// No command is ignored.
    pub const NONE: Self = Self { names: &[] };

    /// Wrap the configured command names.
    #[must_use]
    pub const fn new(names: &'a [String]) -> Self {
        Self { names }
    }

    /// Whether the file arguments of `command` are ignored.
    #[must_use]
    pub fn contains(&self, command: &str) -> bool {
        let name = tool_name(command);
        self.names
            .iter()
            .any(|ignored| ignored == "*" || ignored == name)
    }
}

/// Return the command that receives the path arguments of `binary` at `idx`
/// in `tokens` (`vitest` for `vp test`), its file and config arguments, and
/// whether it runs the file arguments as modules.
pub(super) fn command_path_args(
    binary: &str,
    tokens: &[&str],
    idx: usize,
) -> (String, (Vec<String>, Vec<String>), bool) {
    let (command, (args, runs_modules)) = match vite_plus::subcommand_tool(tokens, idx) {
        Some((Some(tool), sub_idx)) => (tool, binary_path_args(tool, tokens, sub_idx)),
        Some((None, _)) => (
            binary,
            (
                (Vec::new(), Vec::new()),
                argument_entries::runs_modules(binary, &tokens[idx + 1..]),
            ),
        ),
        None => (binary, binary_path_args(binary, tokens, idx)),
    };
    (command.to_string(), args, runs_modules)
}

/// Return the file and config arguments of `binary` at `idx` in `tokens`,
/// and whether `binary` runs the file arguments as modules.
fn binary_path_args(
    binary: &str,
    tokens: &[&str],
    idx: usize,
) -> ((Vec<String>, Vec<String>), bool) {
    let args = &tokens[idx + 1..];
    let (mut file_args, mut config_args) =
        extract_args_for_binary(tokens, idx + 1, NODE_RUNNERS.contains(&binary));
    config_args.extend(tsc_projects::take_project_configs(
        binary,
        args,
        &mut file_args,
    ));
    let (mut file_args, runs_modules) = argument_entries::entry_file_args(binary, args, file_args);
    if is_task_runner(binary) {
        file_args.clear();
        config_args.clear();
    }
    let file_args = node_test::with_default_test_patterns(binary, args, file_args);
    ((file_args, config_args), runs_modules)
}

/// The file and config arguments that a command wrapper records for the
/// command it runs.
pub(super) struct WrappedCommandArgs<'a> {
    pub(super) file_args: Vec<String>,
    pub(super) config_args: Vec<String>,
    /// The name of the command that the wrapper runs.
    pub(super) command: &'a str,
    /// The subset of `file_args` that the command runs as tests.
    pub(super) test_file_args: Vec<String>,
    /// Whether the command runs `file_args` as modules.
    pub(super) runs_modules: bool,
}

impl<'a> WrappedCommandArgs<'a> {
    const fn without_args(command: &'a str) -> Self {
        Self {
            file_args: Vec::new(),
            config_args: Vec::new(),
            command,
            test_file_args: Vec::new(),
            runs_modules: false,
        }
    }
}

/// Return the file and config arguments that a command wrapper records for
/// the command it runs from `command_start`, plus the name of that command.
///
/// The arguments stay with the wrapper only when the command runs in the
/// same package as a binary. Then an executable path or a package-manager
/// form that does not resolve to a dependency keeps its entry references.
/// A declared script call and a command in another location record their
/// arguments when the segment parses the command itself.
pub(super) fn wrapped_command_args<'a>(
    tokens: &[&'a str],
    command_start: usize,
    advance_package_manager: &impl Fn(&[&str], usize, &ScriptCatalog) -> Option<PackageManagerTarget>,
    catalog: &ScriptCatalog,
) -> WrappedCommandArgs<'a> {
    let (child_idx, runs_here) =
        match wrapped_command_target(tokens, command_start, advance_package_manager, catalog) {
            Some(PackageManagerTarget::Binary(child_idx, location)) => {
                (child_idx, location == RunLocation::Here)
            }
            Some(PackageManagerTarget::Script { .. }) => {
                return WrappedCommandArgs::without_args(tokens[command_start]);
            }
            None => invoked_command(tokens, command_start, &ScriptCatalog::default())
                .map_or((command_start, true), |invoked| {
                    (invoked.index, invoked.base_dirs.is_none())
                }),
        };
    let child = tokens[child_idx];
    if !runs_here {
        return WrappedCommandArgs::without_args(child);
    }
    let (mut file_args, mut config_args) = extract_args_for_binary(tokens, command_start, false);
    config_args.extend(tsc_projects::take_project_configs(
        child,
        &tokens[child_idx + 1..],
        &mut file_args,
    ));
    let (mut file_args, runs_modules) =
        argument_entries::entry_file_args(child, &tokens[child_idx + 1..], file_args);
    if is_task_runner(child) {
        file_args.clear();
        config_args.clear();
    }
    let file_args =
        node_test::with_default_test_patterns(child, &tokens[child_idx + 1..], file_args);
    WrappedCommandArgs {
        test_file_args: node_test::test_file_args(child, &tokens[child_idx + 1..], &file_args),
        runs_modules,
        file_args,
        config_args,
        command: child,
    }
}

/// Extract file path arguments and `--config`/`-c` arguments from the remaining tokens.
/// When `is_node_runner` is true, flags like `-e`/`--eval`/`-r`/`--require` that consume
/// the next argument are skipped.
fn extract_args_for_binary(
    tokens: &[&str],
    mut idx: usize,
    is_node_runner: bool,
) -> (Vec<String>, Vec<String>) {
    let mut file_args = Vec::new();
    let mut config_args = Vec::new();

    while idx < tokens.len() {
        let token = tokens[idx];

        if is_node_runner
            && matches!(
                token,
                "-e" | "--eval" | "-p" | "--print" | "-r" | "--require"
            )
        {
            idx += 2;
            continue;
        }

        if is_node_runner && node_test::takes_non_module_value(token) {
            idx += 2;
            continue;
        }

        if let Some(config) = extract_config_arg(token, tokens.get(idx + 1).copied()) {
            config_args.push(config);
            if token.contains('=') || token.starts_with("--config=") || token.starts_with("-c=") {
                idx += 1;
            } else {
                idx += 2;
            }
            continue;
        }

        if token.starts_with('-') {
            idx += 1;
            continue;
        }

        if looks_like_file_path(token) {
            file_args.push(token.to_string());
        }
        idx += 1;
    }

    (file_args, config_args)
}

/// Extract a config file path from a `--config` or `-c` flag.
pub(super) fn extract_config_arg(token: &str, next: Option<&str>) -> Option<String> {
    if let Some(value) = token.strip_prefix("--config=")
        && !value.is_empty()
    {
        return Some(value.to_string());
    }
    if let Some(value) = token.strip_prefix("-c=")
        && !value.is_empty()
    {
        return Some(value.to_string());
    }
    if matches!(token, "--config" | "-c")
        && let Some(next_token) = next
        && !next_token.starts_with('-')
    {
        return Some(next_token.to_string());
    }
    None
}
