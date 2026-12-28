#!/usr/bin/env python3
"""Pre-Bash guard for fallow agent sessions.

Detection works on a quote-aware token walk rather than raw-string regex, so a
command that only *mentions* `fallow` as data (a heredoc, an echo, a test
fixture) is never flagged, while chained or env-prefixed real invocations
(`cargo fmt && fallow`, `A=1 fallow`, `cat x | fallow`) still are.
"""
import functools
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path

# Shell tokens that separate one command from the next.
SEPARATORS = {";", "&&", "||", "|", "&", "|&"}
# Cargo subcommands whose `--workspace` output floods context when unredirected.
CARGO_NOISY = {"build", "test", "clippy", "doc"}
# Commands that, in the final pipeline position, bound what reaches the terminal.
BOUNDING_PAGERS = {"tail", "head", "less", "more", "wc", "grep", "rg"}
# npm-style wrappers that fetch and run a *different* fallow binary.
WRAPPERS = {"npx", "bunx"}
ENV_ASSIGN = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
# Folders where a package manager installs the released binary. The guard adds
# the folders of `PATH`.
INSTALLED_PATH = re.compile(
    r"(?:/homebrew/bin|/usr/local/bin|/\.(?:cargo|bun|volta)/bin|/shims|/mise/installs/.+)/fallow$"
)
VERSION_FLAGS = {"--version", "-V", "-v"}
CD_OPTIONS = {"--", "-L", "-P"}
# The gitignored folder for probe projects and saved builds.
SCRATCH_FOLDER = ".plans"
VARIABLE = re.compile(r"\$(?:\{(\w+)\}|(\w+))")
MKTEMP = re.compile(r"^\$\(mktemp -d(?: (?P<template>[^-\s)][^\s)]*))?\)(?P<rest>[^\s;]*)")

GATE_LOG = Path(__file__).resolve().parents[2] / "scripts" / "gate-log.sh"
SKIP_FLAG = "SKIP_FALLOW_AGENT_GUARD=1"
# Gate names in the ledger. See docs/development/quality-gates.md#gate-ledger.
INSTALLED_FALLOW = "command-guard/installed-fallow"
CARGO_OUTPUT = "command-guard/cargo-output"
HOOK_SKIP_HINT = re.compile(
    r"--no-verify|\bHK=0|HK_SKIP_HOOK|core\.hooksPath|\s-[a-z]*n", re.IGNORECASE
)
# `git commit -n`, also in a group after options that take no value.
COMMIT_NO_VERIFY = re.compile(r"^-[aeqsv]*n[A-Za-z]*$")
# Group 3 is the rest of the line that opens the heredoc.
HEREDOC = re.compile(
    r"(?<!<)<<-?\s*(['\"]?)(\w+)\b\1([^\n]*)\n.*?^[ \t]*\2[ \t]*$", re.DOTALL | re.MULTILINE
)


def main() -> int:
    try:
        payload = json.load(sys.stdin)
    except json.JSONDecodeError:
        return 0

    if payload.get("tool_name") != "Bash":
        return 0

    command = str(payload.get("tool_input", {}).get("command", "") or "")
    if not command:
        return 0

    cwd = Path(str(payload.get("cwd") or os.getcwd())).resolve()
    log_hook_skips(command, cwd)

    if SKIP_FLAG in command:
        log_guard_skip(command, cwd)
        return 0

    repo = find_repo_root(cwd)
    if repo is None:
        return 0

    commands = command_positions(command)
    if commands is None:
        return 0

    if runs_foreign_fallow(command, cwd):
        deny(
            "This command runs an installed `fallow` on this checkout. Use "
            "`cargo run --bin fallow --` (builds if needed) or `./target/debug/fallow`. "
            "To compare with another build, run a saved copy by its path, for example "
            "`.plans/<task>/fallow-base`, or `cd` to a project outside this checkout with a "
            "path that the command shows. Set `SKIP_FALLOW_AGENT_GUARD=1` only to run the "
            "installed binary on this checkout on purpose."
        )
        log_gate(repo, INSTALLED_FALLOW, "fail")
        return 0

    if uses_unbounded_workspace_cargo(command, commands):
        deny(
            "Redirect full workspace cargo output to a log and return only the tail, for example "
            "`cargo test --workspace --lib --bins --tests --examples "
            "> /tmp/fallow-test.log 2>&1; tail -80 /tmp/fallow-test.log`."
        )
        log_gate(repo, CARGO_OUTPUT, "fail")
        return 0

    for gate in applicable_gates(commands):
        log_gate(repo, gate, "pass")
    return 0


def best_effort(function):
    """Keep the verdict of the guard when the gate ledger cannot be written."""

    @functools.wraps(function)
    def wrapper(*args) -> None:
        try:
            function(*args)
        except Exception:
            pass

    return wrapper


@best_effort
def log_gate(repo: Path, gate: str, result: str, reason: str = "", note: str = "") -> None:
    """Append one line to the gate ledger. The line never holds the command.

    `repo` can be another clone that the command names, so the guard runs the
    script of its own checkout. The script finds the log from its directory.
    """
    env = dict(os.environ)
    if note:
        env["GATE_SKIP_REASON"] = note
    subprocess.run(
        ["sh", str(GATE_LOG), gate, result, reason],
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=5,
        check=False,
    )


@best_effort
def log_guard_skip(command: str, cwd: Path) -> None:
    repo = find_repo_root(cwd)
    if repo is None:
        return
    segments = shell_segments(command)
    commands = [argv for argv in map(strip_env, segments) if argv]
    gates = []
    # `runs_foreign_fallow` does not split at a newline or at a glued `;`.
    if runs_foreign_fallow(" && ".join(map(shlex.join, segments)), cwd):
        gates.append(INSTALLED_FALLOW)
    if uses_unbounded_workspace_cargo(command, commands):
        gates.append(CARGO_OUTPUT)
    # No gate stops the command without the flag.
    for gate in gates or ["command-guard/*"]:
        log_gate(repo, gate, "skip", "SKIP_FALLOW_AGENT_GUARD", skip_note(command))


@best_effort
def log_hook_skips(command: str, cwd: Path) -> None:
    """Record a `git commit` or `git push` that skips a whole git hook.

    git or hk does not start the hook then, so only this guard sees the skip.
    hk itself records HK_SKIP_STEPS, because it still runs the other steps.
    """
    if "git" not in command or not HOOK_SKIP_HINT.search(command):
        return
    for hook, flag, directory in skipped_hooks(command):
        repo = find_repo_root((cwd / directory).resolve())
        if repo is not None:
            log_gate(repo, f"{hook}/*", "skip", flag, skip_note(command))


def skip_note(command: str) -> str:
    for segment in shell_segments(command):
        for token in segment:
            if token.startswith("GATE_SKIP_REASON="):
                return token.partition("=")[2]
    return ""


def shell_segments(command: str) -> list[list[str]]:
    """Split at list operators and newlines, without the heredoc bodies."""
    text = HEREDOC.sub(r"\3\n", command)
    lexer = shlex.shlex(text, posix=True, punctuation_chars=";&|\n")
    lexer.whitespace = " \t\r"
    lexer.whitespace_split = True
    lexer.commenters = ""
    segments: list[list[str]] = [[]]
    for token in lexer:
        if token and set(token) <= set(";&|\n"):
            segments.append([])
        else:
            segments[-1].append(token)
    return [segment for segment in segments if segment]


def skipped_hooks(command: str) -> list[tuple[str, str, Path]]:
    found = []
    exported: list[str] = []
    directory = Path()
    for segment in shell_segments(command):
        argv = strip_env(segment)
        env = exported + segment[: len(segment) - len(argv)]
        if not argv:
            continue
        name = Path(argv[0]).name
        if name == "export":
            exported += argv[1:]
        elif name == "cd" and len(argv) > 1:
            directory = directory / os.path.expanduser(argv[1])
        elif name == "git":
            skip = git_hook_skip(argv[1:], env, directory)
            if skip is not None:
                found.append(skip)
    return found


def git_hook_skip(args: list[str], env: list[str], directory: Path) -> tuple[str, str, Path] | None:
    config = []
    while args and args[0].startswith("-"):
        if args[0] in {"-C", "-c"} and len(args) > 1:
            if args[0] == "-C":
                directory = directory / os.path.expanduser(args[1])
            else:
                config.append(args[1].lower())
            args = args[2:]
        else:
            args = args[1:]
    hook = {"commit": "pre-commit", "push": "pre-push"}.get(args[0]) if args else None
    if hook is None:
        return None
    options = args[1 : args.index("--")] if "--" in args else args[1:]
    short = hook == "pre-commit" and any(COMMIT_NO_VERIFY.match(option) for option in options)
    if "--no-verify" in options or short:
        return hook, "--no-verify", directory
    if "HK=0" in env:
        return hook, "HK=0", directory
    for assignment in env:
        key, _, value = assignment.partition("=")
        if key in {"HK_SKIP_HOOK", "HK_SKIP_HOOKS"} and hook in value.split(","):
            return hook, key, directory
    if any(entry.startswith("core.hookspath=") for entry in config):
        return hook, "core.hooksPath", directory
    return None


def applicable_gates(commands: list[list[str]]) -> list[str]:
    """The gates that had a command to judge. Other commands add no line."""
    gates = []
    if any(runs_fallow(argv) for argv in commands):
        gates.append(INSTALLED_FALLOW)
    if any(is_workspace_cargo(argv) for argv in commands):
        gates.append(CARGO_OUTPUT)
    return gates


def runs_fallow(argv: list[str]) -> bool:
    name = Path(argv[0]).name
    if name == "cargo":
        own = argv[: argv.index("--")] if "--" in argv else argv
        return own[1:2] == ["run"] and "fallow" in own
    return name == "fallow"


def is_workspace_cargo(argv: list[str]) -> bool:
    return (
        Path(argv[0]).name == "cargo"
        and len(argv) >= 2
        and argv[1] in CARGO_NOISY
        and "--workspace" in argv
    )


def find_repo_root(cwd: Path) -> Path | None:
    try:
        out = subprocess.check_output(
            ["git", "rev-parse", "--show-toplevel"],
            cwd=cwd,
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
    except (OSError, subprocess.CalledProcessError):
        return None

    root = Path(out).resolve()
    # Gate on a file that only this repository tracks, so the guard runs in
    # every clone and in CI, and stays off in other repositories.
    if (root / "crates" / "cli" / "AGENTS.md").is_file():
        return root
    return None


def command_positions(command: str) -> list[list[str]] | None:
    """Split a command line into the argv of each pipeline/list segment.

    shlex is quote-aware, so `echo "a && fallow b"` yields a single data token
    and never a command-position `fallow`. Returns None when the line cannot be
    tokenized (an unbalanced quote means we should not guess).
    """
    try:
        tokens = shlex.split(command, posix=True)
    except ValueError:
        return None

    segments: list[list[str]] = []
    current: list[str] = []
    for token in tokens:
        if token in SEPARATORS:
            if current:
                segments.append(current)
                current = []
        else:
            current.append(token)
    if current:
        segments.append(current)

    return [argv for argv in (strip_env(seg) for seg in segments) if argv]


def strip_env(segment: list[str]) -> list[str]:
    index = 0
    while index < len(segment) and ENV_ASSIGN.match(segment[index]):
        index += 1
    return segment[index:]


def runs_foreign_fallow(command: str, cwd: Path) -> bool:
    """Whether the command runs an installed `fallow` on this checkout.

    `shlex` keeps a `;` on the word before it and drops newlines, so one
    segment can hold more than one command. After a foreign `fallow` at the
    start of a segment, each later `fallow` word in that segment counts too.
    """
    try:
        tokens = shlex.split(command, posix=True)
    except ValueError:
        return False

    shell = ShellState(cwd)
    at_start = True
    foreign_segment = False
    for index, token in enumerate(tokens):
        shell.read(tokens, index)
        if token in SEPARATORS:
            at_start, foreign_segment = True, False
            continue
        if at_start and not ENV_ASSIGN.match(token):
            at_start = False
            runs_wrapper = Path(token).name in WRAPPERS and tokens[index + 1 : index + 2] == ["fallow"]
            foreign_segment = runs_wrapper or is_foreign_fallow(token)
        if foreign_segment and is_foreign_fallow(token) and analyzes_checkout(tokens, index, shell):
            return True
    return False


def is_foreign_fallow(token: str) -> bool:
    return Path(token).name == "fallow" and not is_local_target(token)


def analyzes_checkout(tokens: list[str], index: int, shell: "ShellState") -> bool:
    arguments = arguments_of(tokens, index)
    if arguments and arguments[0].rstrip(";)") in VERSION_FLAGS:
        return False
    if names_saved_build(tokens[index], shell):
        return False
    return any(
        directory is None or is_guarded(directory)
        for directory in analyzed_directories(arguments, shell)
    )


def arguments_of(tokens: list[str], index: int) -> list[str]:
    arguments: list[str] = []
    for token in tokens[index + 1 :]:
        if token in SEPARATORS or Path(token).name == "fallow":
            break
        arguments.append(token)
        if token.endswith(";"):
            break
    return arguments


def analyzed_directories(arguments: list[str], shell: "ShellState") -> list[Path | None]:
    """The directory of `--root`, or the working directory.

    `-r` only adds a directory, because it can belong to a command on the next
    line, for example `rm -r`.
    """
    directories = [shell.directory]
    for position, argument in enumerate(arguments):
        value = arguments[position + 1] if position + 1 < len(arguments) else ""
        if argument.startswith("--root="):
            return [shell.resolve(argument.removeprefix("--root="))]
        if argument == "--root":
            return [shell.resolve(value)]
        if argument == "-r":
            directories.append(shell.resolve(value))
    return directories


def names_saved_build(executable: str, shell: "ShellState") -> bool:
    """Whether the path names one build, not the copy that a package manager installs."""
    if "/" not in executable or INSTALLED_PATH.search(executable):
        return False
    path = shell.resolve(executable)
    if path is None:
        return True
    search_path = os.environ.get("PATH", "").split(os.pathsep)
    if INSTALLED_PATH.search(str(path)) or str(path.parent) in search_path:
        return False
    return "node_modules" not in path.parts or not is_guarded(path.parent)


def is_guarded(directory: Path) -> bool:
    """Whether `directory` holds code of this repository, not a scratch project."""
    while not directory.is_dir():
        directory = directory.parent
    root = find_repo_root(directory)
    return root is not None and SCRATCH_FOLDER not in directory.resolve().relative_to(root).parts[:1]


class ShellState:
    """The working directory at each word, or None when the text does not show it."""

    def __init__(self, cwd: Path) -> None:
        self.directory: Path | None = cwd
        self.variables = {"HOME": str(Path.home()), "PWD": str(cwd)}
        self.subshells: list[Path | None] = []
        self.closing = 0

    def read(self, tokens: list[str], index: int) -> None:
        # A `)` ends its subshell after the word that carries it.
        for _ in range(self.closing):
            self.directory = self.subshells.pop() if self.subshells else None
        token = tokens[index]
        depth = token.count("(") - token.count(")")
        self.closing = max(-depth, 0)
        self.subshells.extend([self.directory] * max(depth, 0))

        word = token.lstrip("(")
        if ENV_ASSIGN.match(word):
            self.assign(tokens, index, word)
        elif word == "cd":
            self.change_directory(tokens[index + 1 :])
        elif word in {"pushd", "popd"}:
            self.directory = None

    def assign(self, tokens: list[str], index: int, word: str) -> None:
        name, value = word.split("=", 1)
        if value.startswith("$(mktemp"):
            value = " ".join(tokens[index : index + 4]).split("=", 1)[1]
        self.variables[name] = self.expand(value.rstrip(";"))

    def change_directory(self, words: list[str]) -> None:
        target = next((word for word in words if word not in CD_OPTIONS), "")
        self.directory = None if target.rstrip(";)") == "-" else self.resolve(target)

    def resolve(self, text: str) -> Path | None:
        path = self.expand(text.rstrip(";)"))
        if not path:
            return None
        if path.startswith("/"):
            return Path(path)
        return self.directory / path if self.directory is not None else None

    def expand(self, text: str) -> str | None:
        """Expand known variables, `~` and `mktemp -d`. None for all other expansions."""
        mktemp = MKTEMP.match(text)
        if mktemp:
            template = mktemp["template"] or tempfile.gettempdir() + "/fallow-guard"
            text = template + mktemp["rest"]
        if text == "~" or text.startswith("~/"):
            text = "$HOME" + text[1:]
        unknown = False

        def substitute(match: re.Match[str]) -> str:
            nonlocal unknown
            value = self.variables.get(match[1] or match[2])
            unknown = unknown or value is None
            return value or ""

        text = VARIABLE.sub(substitute, text)
        return None if unknown or re.search(r"[$`*?]", text) else text


def is_local_target(executable: str) -> bool:
    normalized = executable.replace("\\", "/")
    return (
        normalized.startswith("./target/")
        or normalized.startswith("target/")
        or "/target/" in normalized
    )


def uses_unbounded_workspace_cargo(command: str, commands: list[list[str]]) -> bool:
    if not any(is_workspace_cargo(argv) for argv in commands):
        return False
    return not output_is_bounded(command, commands)


def output_is_bounded(command: str, commands: list[list[str]]) -> bool:
    # A redirect (`> log`, `2>&1`) keeps output off the terminal entirely.
    if ">" in command:
        return True
    # A trailing pager (`| tail -80`) keeps only a slice in context. `tee` does
    # not count: it passes everything through to stdout.
    last = commands[-1]
    return Path(last[0]).name in BOUNDING_PAGERS


def deny(reason: str) -> None:
    print(
        json.dumps(
            {
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": reason,
                }
            }
        ),
        flush=True,
    )


if __name__ == "__main__":
    raise SystemExit(main())
