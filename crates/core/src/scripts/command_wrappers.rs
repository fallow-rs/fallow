//! Command wrappers that run a child command.
//!
//! - A direct wrapper takes the child command as its own arguments, such as
//!   `dotenvx run -- <command>` and `c8 --reporter=text <command>`.
//! - An inline wrapper takes the child command as one quoted argument, such as
//!   `sh -c "<command>"` and `chokidar "src/**" -c "<command>"`.

use std::path::Path;

use super::{
    CONCURRENTLY, PackageSelector, RunLocation, ScriptCatalog, command_args::shell_dash_c_command,
    concurrently_inline_commands, is_env_assignment, shell, tool_name, vite_plus,
};

/// Where a direct wrapper starts its child command.
enum ChildStart {
    /// After the first `--` separator.
    Separator,
    /// At the first argument that is not an option of the wrapper. The list
    /// holds the options whose value is the next token.
    FirstArgument {
        value_flags: &'static [&'static str],
    },
}

struct CommandWrapperSpec {
    binary: &'static str,
    prefix: &'static [&'static str],
    child: ChildStart,
}

/// Maximum number of command wrappers, such as `vpx` or `dotenvx run --`,
/// that one command segment follows. Each wrapper records the arguments after
/// it, so a long chain costs wrappers times arguments. After the limit, the
/// next wrapper counts as the command of the segment.
pub(super) const MAX_COMMAND_WRAPPER_DEPTH: usize = 8;

/// The `c8` options whose value is the next token. `-c` names a config file.
const C8_VALUE_FLAGS: &[&str] = &[
    "-c",
    "--config",
    "-r",
    "--reporter",
    "-o",
    "--reports-dir",
    "--report-dir",
    "--src",
    "-n",
    "--include",
    "-x",
    "--exclude",
    "-e",
    "--extension",
    "--branches",
    "--functions",
    "--lines",
    "--statements",
    "--temp-directory",
    "--resolve",
    "--wrapper-length",
];

/// The `nyc` options whose value is the next token. `-c` is the alias of the
/// boolean option `--cache`, so it takes no value.
const NYC_VALUE_FLAGS: &[&str] = &[
    "--cwd",
    "--nycrc-path",
    "-t",
    "--temp-dir",
    "--temp-directory",
    "-x",
    "--exclude",
    "-n",
    "--include",
    "-e",
    "--extension",
    "--ignore-class-methods",
    "--parser-plugins",
    "-i",
    "--require",
    "--branches",
    "--functions",
    "--lines",
    "--statements",
    "-r",
    "--reporter",
    "--report-dir",
    "--cache-dir",
];

/// The `c8` and `nyc` subcommands that read a coverage result and run no
/// command.
const COVERAGE_SUBCOMMANDS: &[&str] = &["report", "check-coverage", "instrument", "merge"];

const ENV_CMD: &str = "env-cmd";

/// Known wrappers; `--` alone does not imply that a CLI executes another command.
const COMMAND_WRAPPERS: &[CommandWrapperSpec] = &[
    CommandWrapperSpec {
        // `varlock run [options] -- <command>`: https://varlock.dev/reference/cli/load-and-run/
        binary: "varlock",
        prefix: &["run"],
        child: ChildStart::Separator,
    },
    CommandWrapperSpec {
        // `dotenvx run [options] -- <command>`: https://dotenvx.com/docs/quickstart
        binary: "dotenvx",
        prefix: &["run"],
        child: ChildStart::Separator,
    },
    CommandWrapperSpec {
        binary: "doppler",
        prefix: &["run"],
        child: ChildStart::Separator,
    },
    CommandWrapperSpec {
        binary: "infisical",
        prefix: &["run"],
        child: ChildStart::Separator,
    },
    CommandWrapperSpec {
        binary: "op",
        prefix: &["run"],
        child: ChildStart::Separator,
    },
    CommandWrapperSpec {
        binary: "percy",
        prefix: &["exec"],
        child: ChildStart::Separator,
    },
    CommandWrapperSpec {
        binary: LERNA,
        prefix: &["exec"],
        child: ChildStart::Separator,
    },
    CommandWrapperSpec {
        binary: "onchange",
        prefix: &[],
        child: ChildStart::Separator,
    },
    CommandWrapperSpec {
        binary: "c8",
        prefix: &[],
        child: ChildStart::FirstArgument {
            value_flags: C8_VALUE_FLAGS,
        },
    },
    CommandWrapperSpec {
        binary: "nyc",
        prefix: &[],
        child: ChildStart::FirstArgument {
            value_flags: NYC_VALUE_FLAGS,
        },
    },
    CommandWrapperSpec {
        binary: ENV_CMD,
        prefix: &[],
        child: ChildStart::FirstArgument {
            value_flags: &["-e", "--environments", "-f", "--file", "-r", "--rc-file"],
        },
    },
    CommandWrapperSpec {
        binary: "xvfb-run",
        prefix: &[],
        child: ChildStart::FirstArgument {
            value_flags: &[
                "-e",
                "--error-file",
                "-f",
                "--auth-file",
                "-n",
                "--server-num",
                "-p",
                "--xauth-protocol",
                "-s",
                "--server-args",
            ],
        },
    },
    CommandWrapperSpec {
        binary: "time",
        prefix: &[],
        child: ChildStart::FirstArgument {
            value_flags: &["-f", "--format", "-o", "--output"],
        },
    },
    CommandWrapperSpec {
        binary: "nice",
        prefix: &[],
        child: ChildStart::FirstArgument {
            value_flags: &["-n", "--adjustment"],
        },
    },
];

/// `lerna exec` runs its command in each workspace package.
const LERNA: &str = "lerna";

/// The `lerna` filter options that add packages outside `--scope`.
const LERNA_WIDENING_FLAGS: &[&str] = &["--include-dependents", "--include-dependencies"];

/// `cross-env-shell A=1 "<command>"` runs the text after the assignments in a
/// shell.
const CROSS_ENV_SHELL: &str = "cross-env-shell";

/// The wrapper options whose value names a file that the wrapper loads.
const WRAPPER_CONFIG_FLAGS: &[(&str, &[&str])] = &[
    ("c8", &["-c", "--config"]),
    ("nyc", &["--nycrc-path"]),
    (ENV_CMD, &["-f", "--file", "-r", "--rc-file"]),
];

/// The extensions of a wrapper config file that can be a project source file.
const CONFIG_MODULE_EXTENSIONS: &[&str] = &[".js", ".cjs", ".mjs", ".ts", ".json"];

/// The name of the package binary that `token` runs: a bare name, or a path
/// into `node_modules/.bin`. Another path is a script of the project.
fn wrapper_name(token: &str) -> &str {
    if token.contains("node_modules/.bin/") {
        tool_name(token)
    } else {
        token
    }
}

/// Return the first token of the child command for a known command wrapper.
pub(super) fn command_wrapper_child_index(tokens: &[&str], idx: usize) -> Option<usize> {
    let name = wrapper_name(tokens.get(idx)?);
    if name == CROSS_ENV_SHELL {
        let child_idx = cross_env_shell_command(tokens, idx + 1)?;
        // One quoted argument is an inline command, not a binary name.
        let quoted = tokens[child_idx]
            .contains(|ch: char| ch.is_whitespace() || matches!(ch, ';' | '&' | '|'));
        return (!quoted).then_some(child_idx);
    }
    let Some(wrapper) = COMMAND_WRAPPERS.iter().find(|wrapper| {
        wrapper.binary == name
            && tokens.get(idx + 1..idx + 1 + wrapper.prefix.len()) == Some(wrapper.prefix)
    }) else {
        return vite_plus::exec_child_index(tokens, idx);
    };
    let args_start = idx + 1 + wrapper.prefix.len();
    let child_idx = match wrapper.child {
        ChildStart::Separator => {
            args_start
                + tokens[args_start..]
                    .iter()
                    .position(|token| *token == "--")?
                + 1
        }
        ChildStart::FirstArgument { value_flags } => {
            let first = skip_options(tokens, args_start, value_flags);
            let token = *tokens.get(first)?;
            if matches!(name, "c8" | "nyc") && COVERAGE_SUBCOMMANDS.contains(&token) {
                return None;
            }
            // `env-cmd ./.env <command>` is the form of `env-cmd` 8 and older.
            if name == ENV_CMD && is_env_file(token) {
                skip_options(tokens, first + 1, value_flags)
            } else {
                first
            }
        }
    };

    (child_idx < tokens.len()).then_some(child_idx)
}

/// Return the index of the first token from `idx` that is not an option.
fn skip_options(tokens: &[&str], mut idx: usize, value_flags: &[&str]) -> usize {
    while let Some(&token) = tokens.get(idx) {
        if token == "--" {
            return idx + 1;
        }
        if !token.starts_with('-') {
            break;
        }
        idx += if value_flags.contains(&token) { 2 } else { 1 };
    }
    idx
}

/// Whether `token` names an env file: `.env`, `./config/.env.ci`, `ci.env`.
fn is_env_file(token: &str) -> bool {
    let name = tool_name(token);
    name.starts_with(".env") || Path::new(name).extension().is_some_and(|ext| ext == "env")
}

fn cross_env_shell_command(tokens: &[&str], args_start: usize) -> Option<usize> {
    let assignments = tokens
        .get(args_start..)?
        .iter()
        .take_while(|token| is_env_assignment(token))
        .count();
    let child_idx = args_start + assignments;
    (child_idx < tokens.len()).then_some(child_idx)
}

/// Return where the wrapper at `idx` runs its child command.
pub(super) fn command_wrapper_location(tokens: &[&str], idx: usize) -> RunLocation {
    let mut location = RunLocation::Here;
    if wrapper_name(tokens[idx]) == LERNA {
        let args = &tokens[idx + 1..];
        let end = args.iter().position(|arg| *arg == "--");
        select_lerna_packages(&args[..end.unwrap_or(args.len())], &mut location);
    }
    location
}

/// Record the packages that the filter options of `lerna exec` select.
///
/// `--include-dependents` and `--include-dependencies` add packages that the
/// workspace map does not know, so the command can then run in every package.
/// `--since` and `--no-private` only make a selection smaller, and the packages
/// that they keep change over time, so they do not change the location.
fn select_lerna_packages(args: &[&str], location: &mut RunLocation) {
    location.select_all_packages();
    if args.iter().any(|arg| LERNA_WIDENING_FLAGS.contains(arg)) {
        return;
    }
    for (flag, exclude) in [("--scope", false), ("--ignore", true)] {
        for glob in flag_values(args, &[flag]) {
            location.select_package(PackageSelector::lerna_glob(glob, exclude));
        }
    }
}

/// Return the files that the options of the wrapper at `idx` load, for the
/// child command at `child_idx`.
pub(super) fn command_wrapper_config_args(
    tokens: &[&str],
    idx: usize,
    child_idx: usize,
) -> Vec<String> {
    let name = wrapper_name(tokens[idx]);
    let Some((_, flags)) = WRAPPER_CONFIG_FLAGS
        .iter()
        .find(|(binary, _)| *binary == name)
    else {
        return Vec::new();
    };
    flag_values(&tokens[idx + 1..child_idx], flags)
        .into_iter()
        .filter(|value| {
            CONFIG_MODULE_EXTENSIONS
                .iter()
                .any(|extension| value.ends_with(extension))
        })
        .map(str::to_string)
        .collect()
}

/// Return the values of `flags` in `args`, as the next token or after `=`.
fn flag_values<'a>(args: &[&'a str], flags: &[&str]) -> Vec<&'a str> {
    let mut values = Vec::new();
    let mut idx = 0;
    while let Some(&arg) = args.get(idx) {
        idx += 1;
        if flags.contains(&arg) {
            values.extend(args.get(idx).copied());
            idx += 1;
        } else if let Some((flag, value)) = arg.split_once('=')
            && flags.contains(&flag)
        {
            values.push(value);
        }
    }
    values
}

/// Return the index of the command behind every wrapper at the start of
/// `tokens`. A wrapper that runs its command in other workspace packages
/// gives `None`, because the command calls no script of the calling package.
pub(super) fn skip_command_wrappers(tokens: &[&str]) -> Option<usize> {
    let mut idx = shell::skip_initial_wrappers(tokens, 0)?;
    while let Some(child_idx) = command_wrapper_child_index(tokens, idx) {
        if command_wrapper_location(tokens, idx) != RunLocation::Here {
            return None;
        }
        idx = shell::skip_initial_wrappers(tokens, child_idx)?;
    }
    Some(idx)
}

/// How an inline wrapper receives its commands.
enum InlineSource {
    /// As the value of each of these options.
    Flags(&'static [&'static str]),
    /// As the first argument after this subcommand and its options. The list
    /// holds the options whose value is the next token.
    Subcommand(&'static str, &'static [&'static str]),
    /// As the arguments that are not a URL, in the order start command, URL,
    /// and test command. A script name can replace each command.
    ServerTest,
}

struct InlineWrapperSpec {
    binaries: &'static [&'static str],
    source: InlineSource,
    /// Whether the wrapper also reads file arguments of its own, such as the
    /// script of `nodemon`.
    own_files: bool,
}

const INLINE_WRAPPERS: &[InlineWrapperSpec] = &[
    InlineWrapperSpec {
        binaries: &["nodemon"],
        source: InlineSource::Flags(&["-x", "--exec"]),
        own_files: true,
    },
    InlineWrapperSpec {
        binaries: &["tsc-watch"],
        source: InlineSource::Flags(&[
            "--onSuccess",
            "--onFirstSuccess",
            "--onEmit",
            "--onFailure",
            "--onCompilationStarted",
            "--onCompilationComplete",
        ]),
        own_files: true,
    },
    InlineWrapperSpec {
        binaries: &["chokidar"],
        source: InlineSource::Flags(&["-c", "--command"]),
        own_files: false,
    },
    InlineWrapperSpec {
        binaries: &["doppler", "infisical"],
        source: InlineSource::Flags(&["--command"]),
        own_files: false,
    },
    InlineWrapperSpec {
        binaries: &["firebase"],
        source: InlineSource::Subcommand(
            "emulators:exec",
            &[
                "--only",
                "-P",
                "--project",
                "-c",
                "--config",
                "--import",
                "--export-on-exit",
                "--inspect-functions",
                "--account",
                "--log-verbosity",
            ],
        ),
        own_files: false,
    },
    InlineWrapperSpec {
        binaries: &["start-server-and-test", "server-test", "start-test"],
        source: InlineSource::ServerTest,
        own_files: false,
    },
];

/// The options of `start-server-and-test` whose value is the next token.
const SERVER_TEST_VALUE_FLAGS: &[&str] = &["--expect"];

/// The commands that an inline wrapper receives as quoted arguments.
#[derive(Default)]
pub(super) struct InlineCommands<'a> {
    pub(super) commands: Vec<&'a str>,
    /// The arguments that call a declared script by its name.
    pub(super) script_names: Vec<&'a str>,
    /// Whether the other arguments of the wrapper can name files.
    pub(super) own_files: bool,
}

/// Return the commands that `binary` runs from its quoted arguments, or
/// `None` when it runs none.
pub(super) fn inline_commands<'a>(
    binary: &str,
    args: &[&'a str],
    catalog: &ScriptCatalog,
) -> Option<InlineCommands<'a>> {
    let name = wrapper_name(binary);
    let mut inline = InlineCommands::default();
    if name == CONCURRENTLY {
        inline.commands = concurrently_inline_commands(args);
    } else if name == CROSS_ENV_SHELL {
        inline.commands = cross_env_shell_command(args, 0)
            .map(|idx| args[idx])
            .into_iter()
            .collect();
    } else if let Some(command) = shell_dash_c_command(name, args) {
        inline.commands.push(command);
    } else {
        let wrapper = INLINE_WRAPPERS
            .iter()
            .find(|wrapper| wrapper.binaries.contains(&name))?;
        inline.own_files = wrapper.own_files;
        match wrapper.source {
            InlineSource::Flags(flags) => inline.commands = flag_values(args, flags),
            InlineSource::Subcommand(subcommand, value_flags) => {
                let start = args.iter().position(|arg| *arg == subcommand)? + 1;
                inline
                    .commands
                    .extend(args.get(skip_options(args, start, value_flags)).copied());
            }
            InlineSource::ServerTest => {
                (inline.script_names, inline.commands) = server_test_commands(args)
                    .into_iter()
                    .partition(|command| catalog.contains(command));
            }
        }
    }
    inline.commands.retain(|command| !command.trim().is_empty());
    (!inline.commands.is_empty() || !inline.script_names.is_empty()).then_some(inline)
}

/// The commands of `start-server-and-test`, whose arguments are `<url> <test>`,
/// `<start> <url>`, `<start> <url> <test>` or
/// `<start> <url> <start> <url> <test>`.
fn server_test_commands<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut positionals = Vec::new();
    let mut iter = args.iter().copied();
    while let Some(arg) = iter.next() {
        if SERVER_TEST_VALUE_FLAGS.contains(&arg) {
            iter.next();
        } else if !arg.starts_with('-') {
            positionals.push(arg);
        }
    }
    match positionals[..] {
        [start, url] if is_url_or_port(url) => vec![start],
        [_, test] => vec![test],
        [start, _, test] => vec![start, test],
        [first, _, second, _, test] => vec![first, second, test],
        _ => Vec::new(),
    }
}

/// Whether `start-server-and-test` waits for `arg`: `3000`, `:3000`,
/// `localhost:3000/health`, `http-get:3000`. A quoted command that holds a URL
/// is not one.
fn is_url_or_port(arg: &str) -> bool {
    const METHODS: [&str; 3] = ["get", "head", "options"];
    let method = arg
        .strip_prefix("http-")
        .or_else(|| arg.strip_prefix("https-"));
    let port = arg.strip_prefix(':').unwrap_or(arg);
    !arg.contains(char::is_whitespace)
        && (arg.contains("://")
            || arg.starts_with("localhost")
            || method.is_some_and(|rest| METHODS.iter().any(|name| rest.starts_with(name)))
            || port.starts_with(|ch: char| ch.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_types,
        reason = "ScriptCatalog takes the serde-deserialized std HashMap"
    )]

    use std::collections::HashMap;
    use std::path::Path;

    use rustc_hash::{FxHashMap, FxHashSet};

    use super::super::command_forms_tests::scripts_map;
    use super::super::{
        IgnoredCommandEntries, ScriptCatalog, analyze_scripts_with_dependency_context,
    };

    fn package_set(packages: &[&str]) -> FxHashSet<String> {
        packages
            .iter()
            .map(|package| (*package).to_string())
            .collect()
    }

    #[test]
    fn analyze_scripts_with_dependencies_credits_dotenvx_run_binary() {
        for command in [
            "dotenvx run -- is-ci",
            "dotenvx run -f .env.production -- is-ci",
            "dotenvx run --env-file=.env.ci -- pnpm is-ci",
            "pnpm exec dotenvx run -- is-ci",
        ] {
            let scripts = HashMap::from([("ci".to_string(), command.to_string())]);
            let result = analyze_scripts_with_dependency_context(
                &scripts,
                Path::new("/nonexistent"),
                &FxHashMap::default(),
                &package_set(&["@dotenvx/dotenvx", "is-ci"]),
                &ScriptCatalog::from_scripts(&scripts),
                IgnoredCommandEntries::NONE,
            );
            assert_eq!(
                result.used_packages,
                package_set(&["@dotenvx/dotenvx", "is-ci"]),
                "{command}"
            );
        }
    }

    fn analyze(command: &str) -> super::super::ScriptAnalysis {
        let scripts = scripts_map(&[("dev", "vite"), ("ci", command)]);
        analyze_scripts_with_dependency_context(
            &scripts,
            Path::new("/nonexistent"),
            &FxHashMap::default(),
            &package_set(&["mocha", "eslint", "tsx"]),
            &ScriptCatalog::from_scripts(&scripts),
            IgnoredCommandEntries::NONE,
        )
    }

    #[test]
    fn wrapped_command_credits_its_package_and_no_entry() {
        for command in [
            "c8 mocha",
            "c8 -r lcov --lines 90 mocha",
            "c8 npx mocha",
            "nyc mocha",
            "nyc -c mocha",
            "nyc --cache-dir .cache mocha",
            "nyc --reporter=text mocha",
            "nyc --reporter text -- mocha",
            "./node_modules/.bin/nyc mocha",
            "env-cmd mocha",
            "env-cmd -f .env mocha",
            "env-cmd -f ./config/.env.ci -- mocha",
            "env-cmd ./config/.env mocha",
            "nodemon --exec mocha",
            "nodemon --watch src --ext ts --exec \"mocha --exit\"",
            "start-server-and-test dev 3000 \"mocha --exit\"",
            "start-server-and-test dev localhost:3000/health mocha",
            "start-server-and-test 3000 \"mocha --exit\"",
            "start-server-and-test 3000 \"mocha http://localhost\"",
            "server-test \"mocha --exit\" 3000",
            "cross-env-shell \"mocha --exit\"",
            "cross-env-shell A=1 mocha",
            "cross-env-shell A=1 \"tsc && mocha\"",
            "lerna exec -- mocha",
            "lerna exec --scope web -- mocha",
            "percy exec -- mocha",
            "onchange \"src/a.js\" -- mocha",
            "chokidar \"src/a.js\" -c \"mocha --exit\"",
            "tsc-watch --onSuccess \"mocha --exit\"",
            "doppler run -- mocha",
            "doppler run --command=\"mocha --exit\"",
            "op run --env-file=./op.env -- mocha",
            "infisical run --env=dev -- mocha",
            "firebase emulators:exec \"mocha --exit\"",
            "firebase emulators:exec --only firestore \"mocha --exit\"",
            "xvfb-run mocha",
            "xvfb-run -a mocha",
            "xvfb-run -a -s \"-screen 0 1280x1024x24\" mocha",
            "time mocha",
            "time -p mocha",
            "nice mocha",
            "nice -n 10 mocha",
            "sh -c \"mocha --exit\"",
            "sh -c 'mocha'",
            "bash -eo pipefail -c \"mocha --exit\"",
            "bash -lc \"tsc -b && mocha\"",
            "sh -c \"c8 mocha\"",
            "time c8 nyc mocha",
        ] {
            let result = analyze(command);
            assert!(
                result.used_packages.contains("mocha"),
                "`{command}` did not credit mocha: {:?}",
                result.used_packages
            );
            assert!(
                result.entry_files.is_empty() && result.config_files.is_empty(),
                "`{command}` produced entries {:?} and configs {:?}",
                result.entry_files,
                result.config_files
            );
        }
    }

    #[test]
    fn wrapped_command_keeps_its_own_file_arguments() {
        for command in [
            "c8 --reporter lcov tsx scripts/gen.ts",
            "env-cmd -f ./.env.js.local tsx scripts/gen.ts out.ts",
            "nodemon --exec tsx scripts/gen.ts",
            "nodemon --watch src/lib --exec \"tsx scripts/gen.ts\"",
            "chokidar \"src/a.ts\" -c \"tsx scripts/gen.ts\"",
            "tsc-watch --onSuccess \"tsx scripts/gen.ts\"",
            "sh -c \"tsx scripts/gen.ts\"",
            "xvfb-run -a tsx scripts/gen.ts",
        ] {
            let result = analyze(command);
            assert_eq!(result.entry_files, ["scripts/gen.ts"], "{command}");
            assert!(result.used_packages.contains("tsx"), "{command}");
        }
    }

    #[test]
    fn coverage_report_subcommand_is_not_a_command() {
        for command in ["c8 report", "nyc report --reporter=text"] {
            let result = analyze(command);
            assert!(!result.used_packages.contains("report"), "{command}");
        }
    }

    #[test]
    fn wrapper_module_config_stays_with_the_wrapper() {
        let result = analyze("env-cmd -r ./config/envs.js mocha");
        assert_eq!(result.config_files, ["./config/envs.js"]);
        assert_eq!(result.binary_config_files.len(), 1);
        assert_eq!(result.binary_config_files[0].binary, "env-cmd");
    }

    #[test]
    fn wrappers_keep_the_script_references() {
        let scripts = scripts_map(&[("dev", "vite"), ("e2e", "mocha")]);
        let catalog = ScriptCatalog::from_scripts(&scripts);
        for command in [
            "start-server-and-test dev 3000 e2e",
            "sh -c \"npm run dev && npm run e2e\"",
        ] {
            assert_eq!(
                super::super::referenced_package_scripts(command, &catalog),
                package_set(&["dev", "e2e"]),
                "{command}"
            );
        }
        // Each workspace package runs its own `dev` script.
        assert!(
            super::super::referenced_package_scripts("lerna exec -- npm run dev", &catalog)
                .is_empty()
        );
    }

    /// Each wrapper in a chain records the arguments after it, so the work
    /// is wrappers times arguments. OSS-Fuzz issue 579712535 used about
    /// 2.5 GB on a 300 KB script.
    #[test]
    fn long_command_wrapper_chain_is_bounded() {
        const WRAPPERS: usize = 2_000;
        const DIRECTORIES: usize = 2_000;
        let script = format!(
            "{}node --test {}",
            "vpx ".repeat(WRAPPERS),
            "d/ ".repeat(DIRECTORIES)
        );
        let commands = super::super::parse_script(&script);
        let recorded: usize = commands
            .iter()
            .map(|command| command.file_args.len() + command.test_file_args.len())
            .sum();
        assert!(commands.len() <= super::MAX_COMMAND_WRAPPER_DEPTH + 1);
        assert!(
            recorded <= (super::MAX_COMMAND_WRAPPER_DEPTH + 1) * DIRECTORIES * 16,
            "recorded {recorded} arguments"
        );
    }

    #[test]
    fn short_command_wrapper_chain_reaches_the_command() {
        let commands = super::super::parse_script("vpx vpx vpx tsx scripts/gen.ts");
        assert!(
            commands
                .iter()
                .any(|command| command.binary == "tsx" && command.file_args == ["scripts/gen.ts"]),
            "{commands:?}"
        );
    }
}
