//! The path arguments that a command segment records: the file and config
//! arguments of a binary, of a Vite+ subcommand, and of the command that a
//! command wrapper runs.

use std::path::Path;

use super::{
    NODE_RUNNERS, PackageManagerTarget, RunLocation, ScriptCatalog, SegmentTokens,
    argument_entries, invoked_command, is_task_runner, looks_like_file_path, node_test, shell,
    tool_name, vite_plus, wrapped_command_target,
};

mod tsc_projects;
pub use tsc_projects::TscEmitOverride;
mod windows;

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
/// `npx tsx scripts/build.ts`, or `build.ts` in `bun run build.ts`. A path is
/// relative to the directory in which the script starts.
///
/// The program file is the first positional argument of the runner. A runner
/// in test mode (`node --test`, `bun test`) runs test files, not a program,
/// so it gives no file. A program file that looks like a test
/// (`tsx test/a.test.ts`, `node test/run.mjs`) gives no file either. Other
/// commands give no file: a test runner such as `vitest run test/a.test.ts`
/// names test files, not a program.
#[must_use]
pub fn script_program_files(script: &str, package_dir: &Path) -> Vec<String> {
    let program_file = |text: &str| {
        let words = shell::split_words(text);
        let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
        command_program_file(&tokens)
    };
    match super::working_dir::locate_in_package(script, package_dir) {
        Some(commands) => commands
            .iter()
            .filter_map(|command| {
                let file = program_file(command.text)?;
                Some(super::rebase_path(&command.dir, &file))
            })
            .collect(),
        None => shell::split_shell_operators(script)
            .into_iter()
            .filter_map(program_file)
            .collect(),
    }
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

/// Return `true` when a script invokes a bundler that can inline workspace
/// source files into the consumer's output: `tsdown`, `rolldown`, `tsup`,
/// `vite`, `rollup`, `webpack`, `rspack`, `rsbuild`, `rslib`, `parcel`,
/// `unbuild`, `microbundle`, `bun build`, `vp build`, `vp pack`, or
/// `esbuild --bundle`.
#[must_use]
pub fn script_bundles_workspace(script: &str) -> bool {
    shell::split_shell_operators(script)
        .into_iter()
        .any(|segment| {
            let words = shell::split_words(segment);
            let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
            command_bundles_workspace(&tokens)
        })
}

fn command_bundles_workspace(tokens: &[&str]) -> bool {
    let Some(idx) = shell::skip_initial_wrappers(tokens, 0) else {
        return false;
    };
    if bun_build_subcommand(tokens, idx).is_some() {
        return true;
    }
    let Some(binary_idx) = shell::advance_past_package_manager(tokens, idx) else {
        return false;
    };
    let tool = tool_name(tokens[binary_idx]);
    if matches!(
        tool,
        "tsdown"
            | "rolldown"
            | "tsup"
            | "vite"
            | "rollup"
            | "webpack"
            | "rspack"
            | "rsbuild"
            | "rslib"
            | "parcel"
            | "unbuild"
            | "microbundle"
    ) {
        return true;
    }
    let args = tokens.get(binary_idx + 1..).unwrap_or_default();
    if tool == "esbuild" {
        return args.contains(&"--bundle");
    }
    if tool == "vp" {
        return matches!(args.first().copied(), Some("build" | "pack"));
    }
    false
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

/// Maximum nesting depth when unwrapping literal `sh -c '...'` wrappers.
const MAX_SHELL_UNWRAP_DEPTH: u8 = 2;

/// Return `true` when a script installs or prunes production-only dependencies
/// (`--prod`, `--production`, `--omit=dev`, `--omit dev`, `--only=prod`,
/// `--only=production`, or `pnpm install -P`).
///
/// Only package-manager install/ci/prune/deploy invocations count, so unrelated
/// commands such as `vercel --prod` or `fallow --production` do not match.
#[must_use]
pub fn script_installs_production_only(script: &str) -> bool {
    script_installs_production_only_depth(script, 0)
}

fn script_installs_production_only_depth(script: &str, depth: u8) -> bool {
    if depth > MAX_SHELL_UNWRAP_DEPTH {
        return false;
    }
    shell::split_shell_operators(script)
        .into_iter()
        .any(|segment| {
            let words = shell::split_words(segment);
            let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
            command_installs_production_only(&tokens, depth)
        })
}

fn command_installs_production_only(tokens: &[&str], depth: u8) -> bool {
    let Some(mut idx) = shell::skip_initial_wrappers(tokens, 0) else {
        return false;
    };
    if let Some(inner) = shell_dash_c_command(tokens[idx], &tokens[idx + 1..]) {
        return script_installs_production_only_depth(inner, depth + 1);
    }
    if tool_name(tokens[idx]) == "corepack" {
        idx += 1;
        if idx >= tokens.len() {
            return false;
        }
    }
    let pm = tool_name(tokens[idx]);
    if !matches!(pm, "npm" | "pnpm" | "yarn" | "bun" | "vp") {
        return false;
    }
    let Some(args) = package_manager_install_args(pm, &tokens[idx + 1..]) else {
        return false;
    };
    args_omit_dev_dependencies(pm, args)
}

/// Extract the command string passed to `sh -c '<cmd>'` / `bash -lc '<cmd>'`.
pub(super) fn shell_dash_c_command<'a>(shell: &str, args: &[&'a str]) -> Option<&'a str> {
    if !matches!(tool_name(shell), "sh" | "bash" | "dash" | "ash" | "zsh") {
        return None;
    }
    let mut i = 0;
    while let Some(&token) = args.get(i) {
        if token == "--" {
            return None;
        }
        // `-o pipefail` and `-eo pipefail` take the next token.
        if token.starts_with(['-', '+']) && !token.starts_with("--") && token.ends_with('o') {
            i += 2;
            continue;
        }
        if token.starts_with("--") {
            i += 1;
            continue;
        }
        if let Some(short_flags) = token.strip_prefix('-') {
            if short_flags.contains('c') {
                return args.get(i + 1).copied();
            }
            i += 1;
            continue;
        }
        return None;
    }
    None
}

/// Whether `flag` consumes the following token as its value for package
/// manager `pm` before its subcommand.
fn pm_leading_flag_takes_value(pm: &str, flag: &str) -> bool {
    match pm {
        "npm" => matches!(flag, "--prefix" | "-C" | "--workspace" | "-w"),
        // In pnpm, `-w` is `--workspace-root` (boolean) and takes no value.
        "pnpm" | "vp" => matches!(flag, "-C" | "--dir" | "--filter" | "-F"),
        "yarn" | "bun" => matches!(flag, "--cwd"),
        _ => false,
    }
}

/// The argument slice of a package-manager install/ci/prune/deploy invocation,
/// or `None` when the command runs a script or another subcommand.
fn package_manager_install_args<'a>(pm: &str, rest: &'a [&'a str]) -> Option<&'a [&'a str]> {
    let mut i = 0;
    while let Some(&token) = rest.get(i) {
        if token == "--" {
            break;
        }
        if token.starts_with('-') {
            if pm_leading_flag_takes_value(pm, token) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if matches!(token, "install" | "i" | "ci" | "prune" | "deploy") {
            return Some(rest);
        }
        if pm == "yarn" && token == "workspaces" && rest.get(i + 1) == Some(&"focus") {
            return Some(rest);
        }
        return None;
    }
    // Bare `yarn --production` installs dependencies without naming `install`.
    (pm == "yarn").then_some(rest)
}

fn args_omit_dev_dependencies(pm: &str, args: &[&str]) -> bool {
    let before_sep = args
        .iter()
        .position(|arg| *arg == "--")
        .map_or(args, |pos| &args[..pos]);
    before_sep.iter().enumerate().any(|(i, arg)| {
        let next = before_sep.get(i + 1).copied();
        matches!(
            *arg,
            "--prod" | "--production" | "--only=prod" | "--only=production"
        ) || (pm == "pnpm" && *arg == "-P")
            || arg
                .strip_prefix("--omit=")
                .is_some_and(|val| val.split(',').any(|part| part == "dev"))
            || (*arg == "--omit"
                && next.is_some_and(|val| val.split(',').any(|part| part == "dev")))
            || (*arg == "--only" && matches!(next, Some("prod" | "production")))
    })
}

/// Advance past `corepack` and package-manager binary runners, including direct
/// `pnpm [flags] <bin>` and `yarn [flags] <bin>` invocations.
pub fn invoked_binary_index(tokens: &[&str], start: usize) -> Option<usize> {
    let mut idx = shell::skip_initial_wrappers(tokens, start)?;
    if tool_name(tokens[idx]) == "corepack" {
        idx += 1;
        if idx >= tokens.len() {
            return None;
        }
    }
    if let Some(bin_idx) = shell::advance_past_package_manager(tokens, idx) {
        return Some(bin_idx);
    }
    let pm = tool_name(tokens[idx]);
    if matches!(pm, "pnpm" | "yarn") {
        let mut i = idx + 1;
        while let Some(&token) = tokens.get(i) {
            if token == "--" {
                return None;
            }
            if token.starts_with('-') {
                i += if pm_leading_flag_takes_value(pm, token) {
                    2
                } else {
                    1
                };
                continue;
            }
            return Some(i);
        }
    }
    None
}

/// Return `true` when any script in `pkg` runs a Vite SSR build
/// (`vite build --ssr`, `pnpm vite build --ssr`, `rolldown-vite build --ssr`,
/// or `vp build --ssr`).
#[must_use]
pub fn package_scripts_run_vite_ssr(pkg: &fallow_config::PackageJson) -> bool {
    pkg.scripts.as_ref().is_some_and(|scripts| {
        scripts.values().any(|script| {
            shell::split_shell_operators(script)
                .into_iter()
                .any(|segment| {
                    let words = shell::split_words(segment);
                    let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
                    command_runs_vite_ssr(&tokens)
                })
        })
    })
}

fn command_runs_vite_ssr(tokens: &[&str]) -> bool {
    let Some(binary_idx) = invoked_binary_index(tokens, 0) else {
        return false;
    };
    let binary = tool_name(tokens[binary_idx]);
    if !matches!(binary, "vite" | "rolldown-vite" | "vp") {
        return false;
    }
    let args = tokens.get(binary_idx + 1..).unwrap_or_default();
    let has_build = args.contains(&"build");
    let has_ssr = args
        .iter()
        .any(|arg| *arg == "--ssr" || arg.starts_with("--ssr="));
    has_build && has_ssr
}

/// Return `true` when any script in `pkg` passes an explicit `--config` or `-c`
/// file to one of `binaries`.
#[must_use]
pub fn package_scripts_pass_explicit_config(
    pkg: &fallow_config::PackageJson,
    binaries: &[&str],
) -> bool {
    pkg.scripts.as_ref().is_some_and(|scripts| {
        scripts.values().any(|script| {
            shell::split_shell_operators(script)
                .into_iter()
                .any(|segment| {
                    let words = shell::split_words(segment);
                    let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
                    let Some(binary_idx) = invoked_binary_index(&tokens, 0) else {
                        return false;
                    };
                    if !binaries.contains(&tool_name(tokens[binary_idx])) {
                        return false;
                    }
                    let args = tokens.get(binary_idx + 1..).unwrap_or_default();
                    args.iter()
                        .enumerate()
                        .any(|(i, arg)| extract_config_arg(arg, args.get(i + 1).copied()).is_some())
                })
        })
    })
}

/// Return `true` when a `start` or `serve` script (or a script it chains to)
/// invokes a server runtime (`node`, `tsx`, `ts-node`, `babel-node`, `bun`,
/// `deno`, `pm2`, `nodemon`, `nitro start`, `nitro serve`).
///
/// Static preview commands such as `vite preview` or `http-server` return
/// `false`. When `allow_framework_output_entry` is `true`, running compiled
/// self-contained framework output (`build`, `build/index.js`, `.output/...`)
/// is allowed while independent source files (such as `src/server.ts`) still
/// return `true`.
#[must_use]
pub fn package_has_server_start_script(
    pkg: &fallow_config::PackageJson,
    allow_framework_output_entry: bool,
) -> bool {
    let Some(scripts) = &pkg.scripts else {
        return false;
    };
    let catalog = ScriptCatalog::from_scripts(scripts);
    let mut queue: Vec<String> = scripts
        .keys()
        .filter(|name| {
            matches!(
                name.as_str(),
                "start" | "prestart" | "poststart" | "serve" | "start:prod" | "serve:prod"
            )
        })
        .cloned()
        .collect();
    let mut visited = rustc_hash::FxHashSet::default();
    while let Some(name) = queue.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        let Some(script) = scripts.get(&name) else {
            continue;
        };
        if script_invokes_server_runtime(script, allow_framework_output_entry) {
            return true;
        }
        queue.extend(super::referenced_package_scripts(script, &catalog));
    }
    false
}

fn script_invokes_server_runtime(script: &str, allow_framework_output_entry: bool) -> bool {
    shell::split_shell_operators(script)
        .into_iter()
        .any(|segment| {
            let words = shell::split_words(segment);
            let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
            command_invokes_server_runtime(&tokens, allow_framework_output_entry)
        })
}

fn command_invokes_server_runtime(tokens: &[&str], allow_framework_output_entry: bool) -> bool {
    let Some(idx) = shell::skip_initial_wrappers(tokens, 0) else {
        return false;
    };
    let Some(runner_idx) = server_runtime_index(tokens, idx) else {
        return false;
    };
    if !allow_framework_output_entry {
        return true;
    }
    // For SvelteKit (`node build`, `node build/index.js`) and Nuxt/Nitro
    // (`node .output/server/index.mjs`, `bun run .output/server/index.mjs`),
    // starting the framework's compiled output does not indicate an independent
    // Node server.
    let runner = tool_name(tokens[runner_idx]);
    if matches!(runner, "tsx" | "ts-node" | "babel-node" | "nodemon") {
        return true;
    }
    let target = first_runner_target(runner, &tokens[runner_idx + 1..]);
    !target.is_some_and(is_self_contained_framework_output_entry)
}

fn server_runtime_index(tokens: &[&str], idx: usize) -> Option<usize> {
    let runner = tool_name(tokens[idx]);
    if matches!(
        runner,
        "node" | "tsx" | "ts-node" | "babel-node" | "deno" | "pm2" | "pm2-runtime" | "nodemon"
    ) {
        return Some(idx);
    }
    if runner == "bun" {
        let sub = tokens.get(idx + 1).copied();
        let runs_file = match sub {
            Some("run") => tokens
                .get(idx + 2)
                .is_some_and(|arg| looks_like_file_path(arg)),
            Some(arg) => looks_like_file_path(arg),
            None => false,
        };
        return runs_file.then_some(idx);
    }
    let bin_idx = invoked_binary_index(tokens, idx)?;
    let bin = tool_name(tokens[bin_idx]);
    // Nitro v3 runs these commands from source. `nitro preview` uses the build.
    if bin == "nitro" && matches!(tokens.get(bin_idx + 1), Some(&("start" | "serve"))) {
        return Some(bin_idx);
    }
    matches!(
        bin,
        "node" | "tsx" | "ts-node" | "babel-node" | "deno" | "pm2" | "pm2-runtime" | "nodemon"
    )
    .then_some(bin_idx)
}

fn first_runner_target<'a>(runner: &str, args: &'a [&'a str]) -> Option<&'a str> {
    let mut i = 0;
    while let Some(&token) = args.get(i) {
        if NODE_RUNNER_VALUE_FLAGS.contains(&token) {
            i += 2;
            continue;
        }
        if token.starts_with('-') || (runner == "bun" && matches!(token, "run" | "run-script")) {
            i += 1;
            continue;
        }
        return Some(token);
    }
    None
}

fn is_self_contained_framework_output_entry(target: &str) -> bool {
    let normalized = target.trim_start_matches("./");
    normalized == "build" || normalized.starts_with("build/") || normalized.starts_with(".output/")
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

/// The path arguments and compiler flags extracted for one command.
pub(super) struct CommandPathArgs {
    pub(super) command: String,
    pub(super) file_args: Vec<String>,
    pub(super) config_args: Vec<String>,
    pub(super) runs_modules: bool,
    pub(super) tsc_emit_override: TscEmitOverride,
}

/// Return the command that receives the path arguments of `binary` at `idx`
/// in `seg` (`vitest` for `vp test`), its file and config arguments, and
/// whether it runs the file arguments as modules.
pub(super) fn command_path_args(
    binary: &str,
    seg: &SegmentTokens<'_>,
    idx: usize,
) -> CommandPathArgs {
    match vite_plus::subcommand_tool(seg.tokens, idx) {
        Some((Some(tool), sub_idx)) => binary_path_args(tool, seg, sub_idx),
        Some((None, _)) => CommandPathArgs {
            command: binary.to_string(),
            file_args: Vec::new(),
            config_args: Vec::new(),
            runs_modules: argument_entries::runs_modules(binary, &seg.tokens[idx + 1..]),
            tsc_emit_override: TscEmitOverride::None,
        },
        None => binary_path_args(binary, seg, idx),
    }
}

/// Return the file and config arguments of `binary` at `idx` in `seg`,
/// and whether `binary` runs the file arguments as modules.
fn binary_path_args(binary: &str, seg: &SegmentTokens<'_>, idx: usize) -> CommandPathArgs {
    let args = &seg.tokens[idx + 1..];
    let (mut file_args, mut config_args) =
        extract_args_for_binary(seg, idx + 1, idx, NODE_RUNNERS.contains(&binary));
    let (tsc_configs, mut tsc_emit_override) =
        tsc_projects::take_project_configs(binary, args, &mut file_args);
    config_args.extend(tsc_configs);
    let (mut file_args, runs_modules) = argument_entries::entry_file_args(binary, args, file_args);
    if is_task_runner(binary) {
        file_args.clear();
        config_args.clear();
        tsc_emit_override = TscEmitOverride::None;
    }
    let file_args = node_test::with_default_test_patterns(binary, args, file_args);
    CommandPathArgs {
        command: binary.to_string(),
        file_args,
        config_args,
        runs_modules,
        tsc_emit_override,
    }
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
    /// Compiler emit override when the wrapped command is `tsc`/`tsgo`/`tsrs`.
    pub(super) tsc_emit_override: TscEmitOverride,
}

impl<'a> WrappedCommandArgs<'a> {
    const fn without_args(command: &'a str) -> Self {
        Self {
            file_args: Vec::new(),
            config_args: Vec::new(),
            command,
            test_file_args: Vec::new(),
            runs_modules: false,
            tsc_emit_override: TscEmitOverride::None,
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
    seg: &SegmentTokens<'a>,
    command_start: usize,
    advance_package_manager: &impl Fn(&[&str], usize, &ScriptCatalog) -> Option<PackageManagerTarget>,
    catalog: &ScriptCatalog,
) -> WrappedCommandArgs<'a> {
    let tokens = seg.tokens;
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
    let (mut file_args, mut config_args) =
        extract_args_for_binary(seg, command_start, child_idx, false);
    let (tsc_configs, mut tsc_emit_override) =
        tsc_projects::take_project_configs(child, &tokens[child_idx + 1..], &mut file_args);
    config_args.extend(tsc_configs);
    let (mut file_args, runs_modules) =
        argument_entries::entry_file_args(child, &tokens[child_idx + 1..], file_args);
    if is_task_runner(child) {
        file_args.clear();
        config_args.clear();
        tsc_emit_override = TscEmitOverride::None;
    }
    let file_args =
        node_test::with_default_test_patterns(child, &tokens[child_idx + 1..], file_args);
    WrappedCommandArgs {
        test_file_args: node_test::test_file_args(child, &tokens[child_idx + 1..], &file_args),
        runs_modules,
        file_args,
        config_args,
        command: child,
        tsc_emit_override,
    }
}

/// Extract file path arguments and `--config`/`-c` arguments from the remaining tokens.
/// When `is_node_runner` is true, flags like `-e`/`--eval`/`-r`/`--require` that consume
/// the next argument are skipped.
fn extract_args_for_binary(
    seg: &SegmentTokens<'_>,
    mut idx: usize,
    binary_idx: usize,
    is_node_runner: bool,
) -> (Vec<String>, Vec<String>) {
    let mut file_args = Vec::new();
    let mut config_args = Vec::new();
    let tokens = seg.tokens;
    let mut windows = windows::WindowsCommand::from_binary(tokens[binary_idx]);

    while idx < tokens.len() {
        let token = tokens[idx];

        if idx > binary_idx && windows.take_switch(seg, idx) {
            idx += 1;
            continue;
        }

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

#[cfg(test)]
mod production_output_guard_tests {
    use super::*;
    use fallow_config::PackageJson;

    fn pkg_with_scripts(scripts: &[(&str, &str)]) -> PackageJson {
        let map = scripts
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        PackageJson {
            scripts: Some(map),
            ..PackageJson::default()
        }
    }

    #[test]
    fn detects_production_only_install_across_wrappers_and_pm_flags() {
        for cmd in [
            "npm ci --omit=dev",
            "pnpm -w install --prod",
            "pnpm -w install -P",
            "corepack pnpm install --prod",
            "sh -c 'npm ci --omit=dev'",
            "bash -lc \"corepack pnpm -w install --frozen-lockfile --prod\"",
            "bun install --production",
            "yarn --production",
        ] {
            assert!(
                script_installs_production_only(cmd),
                "expected production-only install detection for `{cmd}`"
            );
        }

        for cmd in [
            "vercel --prod",
            "fallow --production",
            "pnpm install",
            "npm run build -- --prod",
        ] {
            assert!(
                !script_installs_production_only(cmd),
                "unexpected production-only install detection for `{cmd}`"
            );
        }
    }

    #[test]
    fn detects_vite_ssr_and_explicit_config_through_package_managers() {
        let ssr_pkg = pkg_with_scripts(&[("build:ssr", "pnpm vite build --ssr src/main.ts")]);
        assert!(package_scripts_run_vite_ssr(&ssr_pkg));

        let cfg_pkg = pkg_with_scripts(&[("build", "pnpm vite build -c config/server.ts")]);
        assert!(package_scripts_pass_explicit_config(&cfg_pkg, &["vite"]));

        let plain_pkg = pkg_with_scripts(&[("build", "pnpm vite build")]);
        assert!(!package_scripts_run_vite_ssr(&plain_pkg));
        assert!(!package_scripts_pass_explicit_config(&plain_pkg, &["vite"]));
    }

    #[test]
    fn resolves_indirect_server_start_scripts_with_cycle_protection() {
        let chained = pkg_with_scripts(&[("start", "npm run api"), ("api", "node src/server.js")]);
        assert!(package_has_server_start_script(&chained, false));
        assert!(package_has_server_start_script(&chained, true));

        let cyclic = pkg_with_scripts(&[("start", "npm run a"), ("a", "npm run start")]);
        assert!(!package_has_server_start_script(&cyclic, false));

        let framework_out = pkg_with_scripts(&[("start", "node build/index.js")]);
        assert!(package_has_server_start_script(&framework_out, false));
        assert!(!package_has_server_start_script(&framework_out, true));
    }
}

#[cfg(test)]
mod tests;
