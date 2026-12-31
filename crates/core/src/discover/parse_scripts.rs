use crate::scripts::{
    ArgumentEntries, DeclaredScriptCall, IgnoredCommandEntries, InvokedCommand,
    MAX_SCRIPT_EXPANSIONS, MAX_SCRIPT_INDIRECTION_DEPTH, MAX_SUBSTITUTION_DEPTH,
    PackageScriptCommand, ScriptCatalog,
};

/// Shells whose `-c` value is a command.
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash"];

/// The file references of a script, without the module marks.
#[cfg(test)]
fn extract_script_file_refs(script: &str, context: CommandRefContext<'_>) -> Vec<String> {
    extract_script_file_refs_with_modules(script, context).paths
}

/// Extract file path references from a package.json script value.
///
/// Recognises patterns like:
/// - `node path/to/script.js`
/// - `ts-node path/to/script.ts`
/// - `tsx path/to/script.ts`
/// - `npx ts-node path/to/script.ts`
/// - Bare file paths ending in `.js`, `.ts`, `.mjs`, `.cjs`, `.mts`, `.cts`
///
/// Script values are split on `&&`, `||`, `;`, `|` and `&` to handle chained
/// commands. An operator in quotes does not split the script.
/// A segment that invokes a formatter or linter (`eslint src/a.ts`) yields no
/// references for its targets, because the tool reads them but does not
/// execute them. A module that such a tool loads through a flag, such as
/// `eslint -f ./tools/fmt.js`, is still a reference. A segment whose command
/// `ignored` lists yields no references.
///
/// A segment that calls a script that `context.scripts` declares
/// (`npm run lint -- src/a.ts`) resolves to the script body with the
/// forwarded arguments appended, as the package manager runs it. The rules
/// above then apply to that command.
///
/// A reference is relative to the directory of the package, also after a `cd`
/// to a literal directory (`cd app && node build.js` gives `app/build.js`).
///
/// The body of a `$(...)` or backtick command substitution is scanned as a
/// script of its own, because the shell runs it.
///
/// Script calls are expanded within the bounds of the script parser. The
/// expanded text counts against the expansion budget of `context.scripts`,
/// which all calls with that catalog share.
///
/// The result marks the references that a script runtime runs as modules
/// (`node scripts/build`). Only such a reference can name a directory with
/// an index file.
pub fn extract_script_file_refs_with_modules(
    script: &str,
    context: CommandRefContext<'_>,
) -> ScriptFileRefs {
    let mut refs = ScriptFileRefs::default();
    let mut expansions = 0;
    collect_script_file_refs(
        script,
        context,
        Depth::default(),
        &mut expansions,
        &mut refs,
    );
    refs
}

/// The file references of a script.
#[derive(Debug, Default)]
pub struct ScriptFileRefs {
    /// Every file reference.
    pub paths: Vec<String>,
    /// The subset of `paths` that a script runtime runs as modules
    /// (`node scripts/build`). Such a reference can name a directory with an
    /// index file.
    pub modules: Vec<String>,
}

impl ScriptFileRefs {
    /// Add `paths`, as modules when `modules` is `true`.
    pub(super) fn extend(&mut self, paths: impl IntoIterator<Item = String>, modules: bool) {
        let first_new = self.paths.len();
        self.paths.extend(paths);
        if modules {
            self.modules.extend_from_slice(&self.paths[first_new..]);
        }
    }

    /// Add every reference of `other`.
    pub(super) fn append(&mut self, other: Self) {
        self.paths.extend(other.paths);
        self.modules.extend(other.modules);
    }

    /// Add the references of a command that runs in `dir`, each rebased to the
    /// calling package.
    fn extend_rebased(&mut self, dir: &str, other: Self) {
        let rebase = |path: String| crate::scripts::rebase_path(dir, &path);
        self.paths.extend(other.paths.into_iter().map(rebase));
        self.modules.extend(other.modules.into_iter().map(rebase));
    }
}

/// How deep the scan is in script calls and in command substitutions.
#[derive(Debug, Clone, Copy, Default)]
struct Depth {
    scripts: usize,
    substitutions: usize,
}

/// The inputs that decide which file arguments of a command become file
/// references.
#[derive(Debug, Clone, Copy)]
pub struct CommandRefContext<'a> {
    /// Commands whose file arguments are never references
    /// (`ignoreCommandEntries`).
    pub ignored: IgnoredCommandEntries<'a>,
    /// Declared package.json scripts, so a call such as
    /// `npm run lint -- src/a.ts` resolves to the command it runs.
    pub scripts: &'a ScriptCatalog,
}

#[cfg(test)]
impl CommandRefContext<'static> {
    /// No ignored command and no declared script.
    pub const NONE: Self = Self {
        ignored: IgnoredCommandEntries::NONE,
        scripts: ScriptCatalog::EMPTY,
    };
}

fn collect_script_file_refs(
    script: &str,
    context: CommandRefContext<'_>,
    depth: Depth,
    expansions: &mut usize,
    refs: &mut ScriptFileRefs,
) {
    let is_plain_list = context.scripts.read_plain_list(script, |command, scripts| {
        let context = CommandRefContext {
            ignored: context.ignored,
            scripts,
        };
        collect_rebased(&command.dir, refs, |refs| {
            collect_segment_file_refs(command.text, context, depth, expansions, refs);
        });
    });
    if is_plain_list {
        return;
    }
    let context = CommandRefContext {
        ignored: context.ignored,
        scripts: &context.scripts.within(script),
    };
    if depth.substitutions < MAX_SUBSTITUTION_DEPTH {
        let inner = Depth {
            substitutions: depth.substitutions + 1,
            ..depth
        };
        for body in crate::scripts::command_substitutions(script) {
            collect_script_file_refs(body, context, inner, expansions, refs);
        }
    }
    for segment in crate::scripts::split_shell_operators(script) {
        collect_segment_file_refs(segment, context, depth, expansions, refs);
    }
}

/// Collect references with `collect`, and rebase them from `dir`.
pub(super) fn collect_rebased(
    dir: &str,
    refs: &mut ScriptFileRefs,
    collect: impl FnOnce(&mut ScriptFileRefs),
) {
    if dir.is_empty() {
        collect(refs);
        return;
    }
    let mut dir_refs = ScriptFileRefs::default();
    collect(&mut dir_refs);
    refs.extend_rebased(dir, dir_refs);
}

fn collect_segment_file_refs(
    segment: &str,
    context: CommandRefContext<'_>,
    depth: Depth,
    expansions: &mut usize,
    refs: &mut ScriptFileRefs,
) {
    let called = Depth {
        scripts: depth.scripts + 1,
        ..depth
    };
    let segment = segment.trim();
    if segment.is_empty() {
        return;
    }

    let tokens = crate::scripts::split_unquoted_tokens(segment);
    if tokens.is_empty() {
        return;
    }
    let mut unknown_body = false;
    match crate::scripts::declared_script_call(&tokens, context.scripts) {
        Some(DeclaredScriptCall::NoFileRefs) => return,
        Some(DeclaredScriptCall::Command(command)) => {
            if depth.scripts < MAX_SCRIPT_INDIRECTION_DEPTH
                && *expansions < MAX_SCRIPT_EXPANSIONS
                && context.scripts.take_expansion(command.len())
            {
                *expansions += 1;
                let home = CommandRefContext {
                    ignored: context.ignored,
                    scripts: &context.scripts.at_scripts(),
                };
                collect_rebased(context.scripts.scripts_dir(), refs, |refs| {
                    collect_script_file_refs(&command, home, called, expansions, refs);
                });
            }
            return;
        }
        Some(DeclaredScriptCall::InPackages(commands)) => {
            collect_package_script_refs(&commands, context, called, expansions, refs);
            return;
        }
        Some(DeclaredScriptCall::UnknownBody) => unknown_body = true,
        None => {}
    }
    // A call of a script with an unknown body, such as
    // `npm run gen -- scripts/a.ts` with no `gen` body, has no binary;
    // scan the whole segment for script files. This includes
    // `yarn eslint src/a.ts` when `eslint` is a declared script: the
    // package manager runs the script, not the `eslint` binary.
    let invoked = crate::scripts::invoked_command(&tokens, 0, context.scripts);
    if invoked
        .as_ref()
        .is_some_and(InvokedCommand::runs_in_other_packages)
    {
        return;
    }
    let start = invoked.as_ref().map_or(0, |invoked| invoked.index);
    let resolve = |path: &str| {
        invoked
            .as_ref()
            .map_or_else(|| vec![path.to_string()], |invoked| invoked.file_refs(path))
    };

    let cmd = tokens[start];
    if context.ignored.contains(cmd) || crate::scripts::is_task_runner(cmd) {
        return;
    }
    let Some((cmd, start)) = crate::scripts::vite_plus::scan_command(&tokens, start) else {
        return;
    };
    if let Some(body) = shell_command_body(cmd, &tokens, start, segment)
        && depth.substitutions < MAX_SUBSTITUTION_DEPTH
    {
        let inner = Depth {
            substitutions: depth.substitutions + 1,
            ..depth
        };
        // After a `cd` in the body, its files can also be relative to the
        // directory of the calling package.
        let run_dirs = invoked
            .as_ref()
            .filter(|_| !crate::scripts::mentions_directory_change(body))
            .map_or_else(|| vec![String::new()], InvokedCommand::run_dirs);
        for dir in run_dirs.iter().take(MAX_SCRIPT_EXPANSIONS) {
            let context = CommandRefContext {
                ignored: context.ignored,
                scripts: &context.scripts.in_dir(dir),
            };
            collect_rebased(dir, refs, |refs| {
                collect_script_file_refs(body, context, inner, expansions, refs);
            });
        }
        return;
    }
    let (files, modules) = script_file_args(cmd, &tokens, start, unknown_body);
    // The package manager runs the script in the directory of its package.
    let script_dir = if unknown_body {
        context.scripts.scripts_dir()
    } else {
        ""
    };
    collect_rebased(script_dir, refs, |refs| {
        refs.extend(files.iter().flat_map(|path| resolve(path)), modules);
    });
}

/// Collect the references of `commands`, the scripts that one call runs in
/// other packages. `depth` is the depth of those scripts.
fn collect_package_script_refs(
    commands: &[PackageScriptCommand],
    context: CommandRefContext<'_>,
    depth: Depth,
    expansions: &mut usize,
    refs: &mut ScriptFileRefs,
) {
    for command in commands {
        if depth.scripts > MAX_SCRIPT_INDIRECTION_DEPTH
            || *expansions >= MAX_SCRIPT_EXPANSIONS
            || !context.scripts.take_expansion(command.command.len())
        {
            break;
        }
        *expansions += 1;
        let scripts = context.scripts.for_package_command(command);
        let mut package_refs = ScriptFileRefs::default();
        collect_script_file_refs(
            &command.command,
            CommandRefContext {
                ignored: context.ignored,
                scripts: &scripts,
            },
            depth,
            expansions,
            &mut package_refs,
        );
        refs.extend_rebased(&command.dir, package_refs);
    }
}

/// Return the quoted command of `sh -c "watchee app/a.js"`. The shell runs
/// it, so it is read as a command list of its own and the same rules apply.
/// The command can chain more commands, as in `sh -c "cd app && node a.js"`.
fn shell_command_body<'a>(
    cmd: &str,
    tokens: &[&str],
    start: usize,
    segment: &'a str,
) -> Option<&'a str> {
    if !SHELLS.contains(&cmd) {
        return None;
    }
    // Shell flags such as `-e`, `-eu` or `-o pipefail` can come before `-c`.
    // The `c` can also be part of a flag cluster, as in `-ec` or `-lc`.
    let mut idx = start + 1;
    let c_flag = loop {
        match *tokens.get(idx)? {
            "-o" | "+o" => idx += 2,
            flag if is_c_flag(flag) => break flag,
            flag if flag.starts_with(['-', '+']) => idx += 1,
            _ => return None,
        }
    };
    let (_, body) = segment.split_once(&format!(" {c_flag} "))?;
    Some(command_string(body.trim()))
}

/// Whether the shell flag `flag` is `-c` or a short flag cluster with a `c`,
/// such as `-ec`. A long flag such as `--rcfile` is not a `-c` flag.
fn is_c_flag(flag: &str) -> bool {
    flag.strip_prefix('-').is_some_and(|letters| {
        !letters.is_empty()
            && letters.bytes().all(|b| b.is_ascii_alphabetic())
            && letters.contains('c')
    })
}

/// Return the text of the `-c` value `value` without its quotes. A quoted
/// value ends at its closing quote, and later words are the arguments of the
/// command. An unquoted value is returned as it is.
fn command_string(value: &str) -> &str {
    let Some(quote) = value.bytes().next().filter(|b| matches!(b, b'"' | b'\'')) else {
        return value;
    };
    let inner = &value[1..];
    let bytes = inner.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if quote == b'"' => i += 2,
            byte if byte == quote => return &inner[..i],
            _ => i += 1,
        }
    }
    inner
}

/// The arguments of the command `cmd` at `start` that name script files. A
/// runner such as `node` takes any file path, another command a script file.
///
/// The program of the command decides which arguments count (issue #3967):
/// a runtime such as `node` gives only its script and the modules that its
/// flags load, and a program that fallow does not know gives no glob. A
/// call of a script with an unknown body (`unknown_body`) can run any
/// program, so every argument can name a file.
///
/// The `bool` is `true` when a script runtime runs the arguments as modules.
fn script_file_args(
    cmd: &str,
    tokens: &[&str],
    start: usize,
    unknown_body: bool,
) -> (Vec<String>, bool) {
    const RUNNERS: &[&str] = &["node", "bun", "ts-node", "tsx", "babel-node"];
    // A package manager that stays the command runs a script that the
    // catalog does not declare.
    const PACKAGE_MANAGERS: &[&str] = &["npm", "pnpm", "yarn"];
    if crate::scripts::is_file_target_tool(cmd) {
        return (
            crate::scripts::file_target_tool_loaded_files(cmd, &tokens[start + 1..]),
            false,
        );
    }
    let entries = if unknown_body || PACKAGE_MANAGERS.contains(&cmd) {
        ArgumentEntries::All
    } else {
        crate::scripts::argument_entries(cmd, &tokens[start + 1..])
    };
    let modules = matches!(entries, ArgumentEntries::Listed(_))
        && crate::scripts::listed_runs_modules(cmd, &tokens[start + 1..]);
    let (args, is_ref): (Vec<&str>, fn(&str) -> bool) = match entries {
        ArgumentEntries::All if RUNNERS.contains(&cmd) => {
            (tokens[start + 1..].to_vec(), looks_like_file_path)
        }
        ArgumentEntries::All => (tokens[start..].to_vec(), looks_like_script_file),
        ArgumentEntries::Literal => (
            tokens[start..]
                .iter()
                .copied()
                .filter(|token| !crate::scripts::is_glob(token))
                .collect(),
            looks_like_script_file,
        ),
        // An executable script file (`bun --smol app/tool.js`) is the
        // command itself, so it stays a reference.
        ArgumentEntries::Listed(listed) => (
            std::iter::once(tokens[start])
                .filter(|cmd| looks_like_script_file(cmd))
                .chain(listed)
                .collect(),
            looks_like_file_path,
        ),
        ArgumentEntries::Loaded(loaded) => return (loaded, false),
    };
    let files = args
        .into_iter()
        .filter(|token| !token.starts_with('-') && is_ref(token))
        .map(str::to_string)
        .collect();
    (files, modules)
}

/// Check if a token looks like a file path argument (has a directory separator
/// or a script-like source file extension).
pub fn looks_like_file_path(token: &str) -> bool {
    if !crate::scripts::could_be_file_path(token) {
        return false;
    }
    let extensions = [
        ".js", ".ts", ".mjs", ".cjs", ".mts", ".cts", ".jsx", ".tsx", ".gts", ".gjs",
    ];
    if extensions.iter().any(|ext| token.ends_with(ext)) {
        return true;
    }
    token.starts_with("./")
        || token.starts_with("../")
        || (token.contains('/') && !token.starts_with('@') && !token.contains("://"))
}

pub use crate::scripts::looks_like_script_file;

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(script: &str) -> Vec<String> {
        extract_script_file_refs(script, CommandRefContext::NONE)
    }

    fn with_scripts(scripts: &ScriptCatalog) -> CommandRefContext<'_> {
        CommandRefContext {
            ignored: IgnoredCommandEntries::NONE,
            scripts,
        }
    }

    #[expect(
        clippy::disallowed_types,
        reason = "ScriptCatalog takes the serde-deserialized std HashMap"
    )]
    fn catalog(scripts: &[(&str, &str)]) -> ScriptCatalog {
        let scripts: std::collections::HashMap<String, String> = scripts
            .iter()
            .map(|(name, body)| ((*name).to_string(), (*body).to_string()))
            .collect();
        ScriptCatalog::from_scripts(&scripts)
    }

    #[test]
    fn parameter_expansion_message_yields_no_file_refs() {
        assert_eq!(
            refs("repo=${REPO:?must be src/a.ts } node scripts/run.js"),
            vec!["scripts/run.js"]
        );
        assert_eq!(
            refs("out=${OUT:-see src/a.ts} tsx scripts/gen.ts"),
            vec!["scripts/gen.ts"]
        );
    }

    #[test]
    fn script_call_of_a_linter_script_yields_no_target_refs() {
        let scripts = catalog(&[("lint", "eslint"), ("fmt", "prettier --check")]);
        for script in [
            "npm run lint -- src/a.ts",
            "yarn lint src/b.ts",
            "pnpm fmt src/c.ts",
            "pnpm run lint src/d.ts",
            "CI=1 npm run lint -- src/e.ts",
            "npm run lint src/f.ts",
            "npm run -s fmt --cache src/g.ts",
        ] {
            assert!(
                extract_script_file_refs(script, with_scripts(&scripts)).is_empty(),
                "`{script}` must not yield file refs"
            );
        }
    }

    #[test]
    fn script_call_resolves_to_the_body_with_forwarded_arguments() {
        let scripts = catalog(&[
            ("gen", "mocha"),
            ("codegen", "my-codegen"),
            ("run-tool", "node scripts/tool.ts"),
        ]);
        assert_eq!(
            extract_script_file_refs("npm run gen -- src/gen-input.ts", with_scripts(&scripts)),
            vec!["src/gen-input.ts"]
        );
        // A program that fallow does not know expands no glob, and `node`
        // gives the arguments after its script to that script (issue #3967).
        assert!(
            extract_script_file_refs("npm run codegen -- src/**/*.ts", with_scripts(&scripts))
                .is_empty()
        );
        assert_eq!(
            extract_script_file_refs(
                "npm run run-tool -- src/gen-input.ts",
                with_scripts(&scripts)
            ),
            vec!["scripts/tool.ts"]
        );
        let ignored = vec!["mocha".to_string()];
        assert!(
            extract_script_file_refs(
                "npm run gen -- src/gen-input.ts",
                CommandRefContext {
                    ignored: IgnoredCommandEntries::new(&ignored),
                    scripts: &scripts,
                }
            )
            .is_empty()
        );
        assert_eq!(
            extract_script_file_refs("npm run run-tool -- --out dist", with_scripts(&scripts)),
            vec!["scripts/tool.ts"]
        );
        assert_eq!(
            extract_script_file_refs("npm run gen src/gen-input.ts", with_scripts(&scripts)),
            vec!["src/gen-input.ts"]
        );
        assert!(extract_script_file_refs("npm run gen", with_scripts(&scripts)).is_empty());
    }

    #[test]
    fn script_call_of_an_unknown_script_scans_the_segment() {
        assert_eq!(
            refs("npm run gen -- src/gen-input.ts"),
            vec!["src/gen-input.ts"]
        );
    }

    #[test]
    fn script_arguments_after_the_runtime_script_are_data() {
        assert_eq!(refs("node tool.js src/**/*.js"), vec!["tool.js"]);
        assert_eq!(refs("node tool.js --input src/lib/b.js"), vec!["tool.js"]);
        assert_eq!(
            refs("node api-docs/build-openapi.js --definition a.json src/*.js src/**/*.js"),
            vec!["api-docs/build-openapi.js"]
        );
        assert!(refs("watchee -f './src/**/*' -c 'echo hi'").is_empty());
        assert!(refs("pnpm watchee -f ./src/**/*.js -c 'echo hi'").is_empty());
        assert_eq!(
            refs("jscodeshift -t codemods/transform.js"),
            vec!["codemods/transform.js"]
        );
        assert_eq!(refs("time node app/x.js data/a.js"), vec!["app/x.js"]);
        assert_eq!(
            refs("node --import=./app/instrument.mjs app/server.js"),
            vec!["./app/instrument.mjs", "app/server.js"]
        );
        assert_eq!(
            refs("bun build ./app/x.ts --outdir dist"),
            vec!["./app/x.ts"]
        );
        assert_eq!(refs("deno serve app/x.ts"), vec!["app/x.ts"]);
        assert_eq!(refs("sh -c \"watchee app/data.js\""), vec!["app/data.js"]);
        assert_eq!(refs("sh -c 'node app/x.js data/a.js'"), vec!["app/x.js"]);
        assert!(refs("sh -c \"watchee -f 'src/**/*'\"").is_empty());
    }

    #[test]
    fn wrapped_program_needs_a_bare_name_before_any_literal_file() {
        assert_eq!(
            refs("foo --target node app/x.js app/y.js"),
            vec!["app/x.js", "app/y.js"]
        );
        assert_eq!(refs("my-cli app/a.js --engine node"), vec!["app/a.js"]);
        assert_eq!(
            refs("launch scripts/deno app/a.ts app/b.ts"),
            vec!["app/a.ts", "app/b.ts"]
        );
        assert_eq!(
            refs("mocha test/a.spec.js test/b.spec.js"),
            vec!["test/a.spec.js", "test/b.spec.js"]
        );
    }

    #[test]
    fn package_binary_path_and_shell_e_flag_keep_their_files() {
        let mut failures = Vec::new();
        for (script, expected) in [
            (
                "./node_modules/.bin/jscodeshift -t codemods/transform.js src",
                &["codemods/transform.js"][..],
            ),
            (
                "node_modules/.bin/some-tool app/a.js app/b.js",
                &["app/a.js", "app/b.js"],
            ),
            ("bash -e scripts/gen.sh out", &["scripts/gen.sh"]),
            ("sh -e scripts/gen.sh app/a.js", &["scripts/gen.sh"]),
            (
                "bash -o pipefail -c \"node app/x.js data/a.js\"",
                &["app/x.js"],
            ),
            (
                "bash -o pipefail -c \"watchee app/data.js\"",
                &["app/data.js"],
            ),
        ] {
            let found = refs(script);
            if found != expected {
                failures.push(format!("{script}: {found:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn shell_command_body_keeps_every_chained_command() {
        let cases: &[(&str, &[&str])] = &[
            ("sh -c \"echo start && node tool.js\"", &["tool.js"]),
            ("sh -c \"echo start; node tool.js\"", &["tool.js"]),
            ("sh -c 'echo start || node tool.js'", &["tool.js"]),
            ("bash -c \"cd . && node tool.js\"", &["tool.js"]),
            ("bash -e -c \"cd . && node tool.js\"", &["tool.js"]),
            ("sh -c \"node tool.js; echo done\"", &["tool.js"]),
            ("sh -c \"node tool.js && echo done\"", &["tool.js"]),
            ("sh -c 'cat data.txt | node tool.js'", &["tool.js"]),
            ("sh -c \"node a.js && node b.js\"", &["a.js", "b.js"]),
            (
                "sh -c 'node a.js; node b.js' && node c.js",
                &["a.js", "b.js", "c.js"],
            ),
            ("sh -c 'node a.js' extra && node b.js", &["a.js", "b.js"]),
        ];
        let failures: Vec<String> = cases
            .iter()
            .filter(|(script, expected)| refs(script) != *expected)
            .map(|(script, expected)| {
                format!("{script}: expected {expected:?}, got {:?}", refs(script))
            })
            .collect();
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn shell_command_body_after_clustered_c_flag() {
        let cases: &[(&str, &[&str])] = &[
            ("sh -ec \"echo x && node a.js\"", &["a.js"]),
            ("bash -lc 'node a.js'", &["a.js"]),
            ("bash -euc \"cd . && node a.js\"", &["a.js"]),
            ("bash --norc -lc \"node a.js\"", &["a.js"]),
        ];
        let failures: Vec<String> = cases
            .iter()
            .filter(|(script, expected)| refs(script) != *expected)
            .map(|(script, expected)| {
                format!("{script}: expected {expected:?}, got {:?}", refs(script))
            })
            .collect();
        assert!(failures.is_empty(), "{failures:#?}");
        assert!(!is_c_flag("--rcfile"));
        assert!(!is_c_flag("-e"));
    }

    #[test]
    fn quoted_operator_does_not_split_the_command() {
        assert_eq!(refs("node a.js \"x; node b.js\""), vec!["a.js"]);
        assert_eq!(refs("node a.js 'x && node b.js | node c.js'"), vec!["a.js"]);
    }

    #[test]
    fn bun_script_arguments_are_data() {
        let failures: Vec<String> = [
            "bun --smol app/tool.js app/data.js",
            "bun --bun app/tool.js app/data.js",
            "bun run app/tool.js app/data.js",
        ]
        .into_iter()
        .map(|script| (script, refs(script)))
        .filter(|(_, found)| {
            found.contains(&"app/data.js".to_string())
                || !found.contains(&"app/tool.js".to_string())
        })
        .map(|(script, found)| format!("{script}: {found:?}"))
        .collect();
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn bun_preload_after_runtime_flags_stays_a_ref() {
        let refs = refs(
            "CA=./c.pem bun --bun --smol --preload ./test/preload.js \
             ./node_modules/jest-cli/bin/jest.js --logHeapUsage",
        );
        assert!(refs.contains(&"./test/preload.js".to_string()), "{refs:?}");
    }

    #[test]
    fn script_call_cycles_terminate() {
        let scripts = catalog(&[("a", "npm run b -- x/a.ts"), ("b", "npm run a -- x/b.ts")]);
        let refs = extract_script_file_refs("npm run a -- x/c.ts", with_scripts(&scripts));
        assert!(refs.len() <= MAX_SCRIPT_EXPANSIONS * 3, "{refs:?}");
    }

    #[test]
    fn scripts_of_one_catalog_share_one_expansion_budget() {
        // Each call expands `fan` and its 50 calls of `leaf`: 2,500 refs.
        // Without a shared budget, 200 calls give 500,000.
        let leaf = "node scripts/s.js;".repeat(50);
        let fan = vec!["npm run leaf -- y"; 50].join(";");
        let scripts = catalog(&[("leaf", &leaf), ("fan", &fan)]);
        let refs: usize = (0..200)
            .map(|index| {
                extract_script_file_refs(
                    &format!("npm run fan -- x{index}"),
                    with_scripts(&scripts),
                )
                .len()
            })
            .sum();
        assert!(refs < 100_000, "{refs} refs");
        let fresh = catalog(&[("leaf", &leaf)]);
        let first = extract_script_file_refs("npm run leaf -- y", with_scripts(&fresh));
        assert_eq!(first.len(), 50);
    }

    #[test]
    fn workspace_and_env_wrapper_forms_of_a_linter_yield_no_target_refs() {
        for script in [
            "pnpm --filter web exec eslint src/a.ts",
            "pnpm --filter=web exec eslint src/a.ts",
            "pnpm -F web exec eslint src/a.ts",
            "pnpm -r exec prettier --check src/b.ts",
            "pnpm --recursive --parallel exec eslint src/b.ts",
            "pnpm exec -r eslint src/b.ts",
            "dotenv -e .env.ci -- eslint src/g.ts",
            "dotenv -e .env.ci eslint src/g.ts",
            "dotenv -c production -- eslint src/g.ts",
            "dotenv -c -- eslint src/g.ts",
            "dotenv -v CI=1 -o -- eslint src/g.ts",
            "env -u HOME eslint src/g.ts",
            "env -i CI=1 eslint src/g.ts",
        ] {
            assert!(
                refs(script).is_empty(),
                "`{script}` must not yield file refs: {:?}",
                refs(script)
            );
        }
        assert_eq!(
            refs("dotenv -e .env.ci -- node scripts/run.ts"),
            vec!["scripts/run.ts"]
        );
        assert!(
            refs("pnpm --filter web exec tsx scripts/run.ts").is_empty(),
            "a runner in another workspace package resolves its file there"
        );
        assert_eq!(
            refs("pnpm -C packages/web exec sh -c 'tsx scripts/run.ts'"),
            vec!["packages/web/scripts/run.ts"]
        );
        assert_eq!(
            refs("pnpm -C packages/web exec tsx scripts/run.ts"),
            vec!["packages/web/scripts/run.ts"]
        );
    }

    #[test]
    fn commands_in_other_workspace_packages_yield_no_refs() {
        for script in [
            "yarn workspace web eslint src/a.ts",
            "yarn workspace web tsx scripts/run.ts",
            "yarn workspace web lint src/a.ts",
            "yarn workspaces foreach -A run lint src/a.ts",
            "yarn workspaces run lint src/a.ts",
            "pnpm --filter web eslint src/a.ts",
            "pnpm --filter web run lint src/a.ts",
            "pnpm -r run lint -- src/a.ts",
            "pnpm -r exec tsx scripts/run.ts",
            "npm -w web run lint -- src/a.ts",
            "npm run lint --workspaces -- src/a.ts",
            "turbo run lint -- src/a.ts",
            "npx turbo lint -- src/a.ts",
            "nx run-many -t lint -- src/a.ts",
            "lerna run lint -- src/a.ts",
        ] {
            assert!(
                refs(script).is_empty(),
                "`{script}` must not yield file refs: {:?}",
                refs(script)
            );
        }
    }

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "ScriptCatalog takes the serde-deserialized std HashMap"
    )]
    fn a_declared_script_named_after_a_linter_keeps_its_target_refs() {
        let scripts = catalog(&[("eslint", "mocha tools/check.js")]);
        assert_eq!(
            extract_script_file_refs(
                "varlock run -- yarn eslint src/a.ts",
                with_scripts(&scripts)
            ),
            vec!["tools/check.js", "src/a.ts"]
        );

        let mut ambiguous = catalog(&[("eslint", "node tools/check.js")]);
        ambiguous.merge_workspace_scripts(&std::collections::HashMap::from([(
            "eslint".to_string(),
            "eslint .".to_string(),
        )]));
        assert_eq!(
            extract_script_file_refs("yarn eslint src/a.ts", with_scripts(&ambiguous)),
            vec!["src/a.ts"],
            "an unknown body keeps the target, as for `npm run eslint -- src/a.ts`"
        );
    }

    #[test]
    fn a_wrapped_call_of_a_linter_script_yields_no_target_refs() {
        let scripts = catalog(&[("lint", "eslint")]);
        assert!(
            extract_script_file_refs("varlock run -- yarn lint src/a.ts", with_scripts(&scripts))
                .is_empty()
        );
    }

    #[test]
    fn script_formatter_and_linter_targets_are_not_refs() {
        for script in [
            "oxfmt --check src/dead.ts",
            "eslint src/dead.ts",
            "npx prettier --write src/dead.ts",
            "pnpm exec oxlint src/dead.ts",
            "pnpm eslint src/dead.ts",
            "CI=1 eslint src/dead.ts",
        ] {
            assert!(
                refs(script).is_empty(),
                "`{script}` must not yield file refs"
            );
        }
        assert_eq!(
            refs("eslint src/dead.ts && node scripts/build.js"),
            vec!["scripts/build.js"]
        );
    }

    #[test]
    fn script_formatter_and_linter_keep_loaded_module_refs() {
        assert_eq!(refs("eslint -f ./tools/fmt.js src"), vec!["./tools/fmt.js"]);
        assert_eq!(
            refs("prettier --plugin=./p.mjs --check src/a.ts"),
            vec!["./p.mjs"]
        );
        assert_eq!(
            refs("npx stylelint --custom-formatter ./tools/fmt.js \"**/*.css\""),
            vec!["./tools/fmt.js"]
        );
    }

    #[test]
    fn script_npx_prefix() {
        let refs = refs("npx ts-node scripts/generate.ts");
        assert_eq!(refs, vec!["scripts/generate.ts"]);
    }

    #[test]
    fn script_chained_commands() {
        let refs = refs("node scripts/build.js && node scripts/post-build.js");
        assert_eq!(refs, vec!["scripts/build.js", "scripts/post-build.js"]);
    }

    #[test]
    fn script_with_flags() {
        let refs = refs("node --experimental-specifier-resolution=node scripts/run.mjs");
        assert_eq!(refs, vec!["scripts/run.mjs"]);
    }

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "WorkspacePackages takes the serde-deserialized std HashMap"
    )]
    fn a_command_in_a_named_workspace_package_resolves_there() {
        let web_scripts: std::collections::HashMap<String, String> = [
            ("gen".to_string(), "tsx".to_string()),
            ("lint".to_string(), "eslint".to_string()),
        ]
        .into_iter()
        .collect();
        let mut packages = crate::scripts::WorkspacePackages::default();
        packages.add("web", "packages/web", Some(&web_scripts));
        let scripts = catalog(&[]).with_workspaces(std::sync::Arc::new(packages), "");
        for command in [
            "yarn workspace web node scripts/a.ts",
            "pnpm --filter web exec tsx scripts/a.ts",
            "npm run -w web gen -- scripts/a.ts",
            "yarn workspace web gen scripts/a.ts",
        ] {
            assert_eq!(
                extract_script_file_refs(command, with_scripts(&scripts)),
                vec!["packages/web/scripts/a.ts"],
                "`{command}`"
            );
        }
        for command in [
            "yarn workspace web eslint src/a.ts",
            "npm run -w web lint -- src/a.ts",
            "yarn workspace docs node scripts/a.ts",
        ] {
            assert!(
                extract_script_file_refs(command, with_scripts(&scripts)).is_empty(),
                "`{command}`"
            );
        }
    }

    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "WorkspacePackages takes the serde-deserialized std HashMap"
    )]
    fn a_command_in_every_package_or_a_package_directory_resolves_there() {
        let package_scripts: std::collections::HashMap<String, String> = [
            ("gen".to_string(), "tsx".to_string()),
            ("lint".to_string(), "eslint".to_string()),
        ]
        .into_iter()
        .collect();
        let mut packages = crate::scripts::WorkspacePackages::default();
        packages.add("web", "packages/web", Some(&package_scripts));
        packages.add("api", "packages/api", Some(&package_scripts));
        let scripts = catalog(&[]).with_workspaces(std::sync::Arc::new(packages), "");
        for command in [
            "pnpm -r exec tsx scripts/a.ts",
            "pnpm -r run gen -- scripts/a.ts",
            "npm --workspaces run gen -- scripts/a.ts",
            "yarn workspaces foreach -A run gen scripts/a.ts",
            "yarn workspaces run gen scripts/a.ts",
        ] {
            let mut refs = extract_script_file_refs(command, with_scripts(&scripts));
            refs.sort();
            assert_eq!(
                refs,
                vec!["packages/api/scripts/a.ts", "packages/web/scripts/a.ts"],
                "`{command}`"
            );
        }
        for command in [
            "pnpm -C packages/web run gen scripts/a.ts",
            "npm --prefix packages/web run gen -- scripts/a.ts",
            "yarn --cwd packages/web gen scripts/a.ts",
        ] {
            assert_eq!(
                extract_script_file_refs(command, with_scripts(&scripts)),
                vec!["packages/web/scripts/a.ts"],
                "`{command}`"
            );
        }
        for command in [
            "pnpm -r exec eslint src/a.ts",
            "pnpm -r run lint -- src/a.ts",
            "yarn --cwd packages/web lint src/a.ts",
        ] {
            assert!(
                extract_script_file_refs(command, with_scripts(&scripts)).is_empty(),
                "`{command}`"
            );
        }
    }

    #[test]
    fn script_no_file_ref() {
        let refs = refs("next build");
        assert!(refs.is_empty());
    }

    #[test]
    fn script_command_substitution_bodies() {
        assert_eq!(
            refs(r#"STAMP="$(node scripts/a.ts)" LABEL=`tsx scripts/b.ts`"#),
            vec!["scripts/a.ts", "scripts/b.ts"]
        );
        assert_eq!(
            refs(r#"X="$(echo "$(node scripts/inner.ts)")""#),
            vec!["scripts/inner.ts"]
        );
        assert!(refs("echo '$(node scripts/none.ts)'").is_empty());
    }

    #[test]
    fn file_path_with_extension() {
        assert!(looks_like_file_path("scripts/build.js"));
        assert!(looks_like_file_path("scripts/build.ts"));
        assert!(looks_like_file_path("scripts/build.mjs"));
    }

    #[test]
    fn file_path_with_slash() {
        assert!(looks_like_file_path("scripts/build"));
    }

    #[test]
    fn not_file_path() {
        assert!(!looks_like_file_path("--watch"));
        assert!(!looks_like_file_path("build"));
    }

    #[test]
    fn script_file_with_path() {
        assert!(looks_like_script_file("scripts/build.js"));
        assert!(looks_like_script_file("./scripts/build.ts"));
        assert!(looks_like_script_file("../scripts/build.mjs"));
    }

    #[test]
    fn not_script_file_bare_name() {
        assert!(!looks_like_script_file("webpack.js"));
        assert!(!looks_like_script_file("build"));
    }

    #[test]
    fn looks_like_file_path_rejects_gha_fragments() {
        assert!(!looks_like_file_path("${{ env.URL }}/api.ts"));
        assert!(!looks_like_file_path("}}/api/health.ts"));
    }

    #[test]
    fn looks_like_file_path_rejects_backslash_and_bracket_class() {
        assert!(!looks_like_file_path(r"path\to\file.ts"));
        assert!(!looks_like_file_path(".[]"));
        assert!(!looks_like_file_path("prefix/[^unclosed.ts"));
    }

    #[test]
    fn looks_like_file_path_passes_nextjs_dynamic_route() {
        assert!(looks_like_file_path("app/[id]/page.tsx"));
        assert!(looks_like_file_path("pages/[...slug].ts"));
    }

    #[test]
    fn looks_like_script_file_rejects_gha_and_regex_fragments() {
        assert!(!looks_like_script_file("${{ env.X }}/path.ts"));
        assert!(!looks_like_script_file(r"path\file.ts"));
    }

    /// Two readers find the files of a script, and a third one finds the
    /// scripts that it calls. They must read a `cd` in the same way
    /// (issue #7304).
    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the scripts of a workspace package are a std HashMap"
    )]
    fn the_script_readers_follow_a_cd_into_a_workspace_package() {
        use crate::scripts::{parse_script_with_catalog, referenced_workspace_scripts};

        let normalized = |path: &str| {
            let path = crate::plugins::config_parser::lexical_normalize(std::path::Path::new(path));
            path.to_string_lossy().replace('\\', "/")
        };
        let scripts = std::collections::HashMap::from([("gen".to_string(), "mocha".to_string())]);
        let mut packages = crate::scripts::WorkspacePackages::default();
        packages.add("web", "packages/web", Some(&scripts));
        let project = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(project.path().join("packages/web/lib")).expect("directories");
        let packages = packages.with_project_root(project.path());
        let catalog = ScriptCatalog::default().with_workspaces(std::sync::Arc::new(packages), "");
        for script in [
            "cd packages/web && npm run gen -- src/a.ts",
            "cd packages && cd web/lib && npm run gen -- src/a.ts",
            "cd packages && pnpm -C web run gen src/a.ts",
        ] {
            let parsed: Vec<String> = parse_script_with_catalog(script, &catalog)
                .into_iter()
                .flat_map(|command| command.file_args)
                .filter(|file| file.contains("src/a.ts"))
                .map(|file| normalized(&file))
                .collect();
            assert_eq!(parsed, ["packages/web/src/a.ts"], "{script}");
            let refs = extract_script_file_refs(script, with_scripts(&catalog));
            assert_eq!(
                refs.iter().map(|file| normalized(file)).collect::<Vec<_>>(),
                ["packages/web/src/a.ts"],
                "{script}"
            );
            assert_eq!(
                referenced_workspace_scripts(script, &catalog),
                [("packages/web".to_string(), "gen".to_string())],
                "{script}"
            );
        }
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {

            /// extract_script_file_refs should never panic on arbitrary input.
            /// Keeps the whitespace and `&`/`|`/`;` segment separators and adds
            /// the `could_be_file_path` metacharacters, so tokenisation and the
            /// per-token guards are fuzzed together.
            #[test]
            fn extract_script_file_refs_no_panic(s in r"[a-zA-Z0-9 _./@&|;$\[\]{}\\-]{1,200}") {
                let _ = refs(&s);
            }
        }
    }
}
