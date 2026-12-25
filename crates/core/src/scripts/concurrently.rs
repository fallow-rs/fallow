//! The commands that the `concurrently` multiplexer runs.

/// The multiplexer that runs a positional argument as a shell command,
/// unless the argument is a package-manager shortcut such as `npm:dev`.
pub(super) const CONCURRENTLY: &str = "concurrently";

/// `concurrently` argument prefixes that name a package.json script.
const CONCURRENTLY_SCRIPT_SHORTCUTS: &[&str] =
    &["npm:", "pnpm:", "yarn:", "bun:", "node:", "deno:"];

/// `concurrently` options whose value is the next token.
const CONCURRENTLY_VALUE_FLAGS: &[&str] = &[
    "-m",
    "--max-processes",
    "-n",
    "--names",
    "--name-separator",
    "-s",
    "--success",
    "--hide",
    "-p",
    "--prefix",
    "-c",
    "--prefix-colors",
    "-l",
    "--prefix-length",
    "-t",
    "--timestamp-format",
    "--kill-signal",
    "--ks",
    "--kill-timeout",
    "--restart-tries",
    "--restart-after",
    "--default-input-target",
];

/// The `concurrently` option whose value is a command that runs after the others.
const CONCURRENTLY_TEARDOWN_FLAG: &str = "--teardown";

/// The `concurrently` options that make the arguments after `--` placeholder
/// values instead of commands.
const CONCURRENTLY_PASSTHROUGH_FLAGS: &[&str] = &["-P", "--passthrough-arguments"];

/// Return the shell commands that `concurrently` runs, from the arguments
/// after the binary. A package-manager shortcut such as `npm:dev` is a script
/// name and not a command, and an option value is not a command, except the
/// value of `--teardown`.
pub(super) fn concurrently_inline_commands<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let passthrough = args
        .iter()
        .any(|arg| CONCURRENTLY_PASSTHROUGH_FLAGS.contains(arg));
    let mut commands = Vec::new();
    let mut options_done = false;
    let mut iter = args.iter().copied();
    while let Some(arg) = iter.next() {
        if !options_done && arg == "--" {
            if passthrough {
                break;
            }
            options_done = true;
            continue;
        }
        if !options_done && arg.starts_with('-') {
            if arg == CONCURRENTLY_TEARDOWN_FLAG {
                commands.extend(iter.next());
            } else if let Some(value) = arg.strip_prefix("--teardown=") {
                commands.push(value);
            } else if CONCURRENTLY_VALUE_FLAGS.contains(&arg) {
                iter.next();
            }
            continue;
        }
        let is_script_shortcut = CONCURRENTLY_SCRIPT_SHORTCUTS
            .iter()
            .any(|prefix| arg.starts_with(prefix));
        if !is_script_shortcut && !arg.trim().is_empty() {
            commands.push(arg);
        }
    }
    commands
}
