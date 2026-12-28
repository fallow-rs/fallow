#!/usr/bin/env python3
"""Pre-Bash guard for fallow agent sessions.

Detection works on a quote-aware token walk rather than raw-string regex, so a
command that only *mentions* `fallow` as data (a heredoc, an echo, a test
fixture) is never flagged, while chained or env-prefixed real invocations
(`cargo fmt && fallow`, `A=1 fallow`, `cat x | fallow`) still are.
"""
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

    if "SKIP_FALLOW_AGENT_GUARD=1" in command:
        return 0

    cwd = Path(str(payload.get("cwd") or os.getcwd())).resolve()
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
        return 0

    if uses_unbounded_workspace_cargo(command, commands):
        deny(
            "Redirect full workspace cargo output to a log and return only the tail, for example "
            "`cargo test --workspace --lib --bins --tests --examples "
            "> /tmp/fallow-test.log 2>&1; tail -80 /tmp/fallow-test.log`."
        )

    return 0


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
    cargo = next(
        (
            argv
            for argv in commands
            if Path(argv[0]).name == "cargo"
            and len(argv) >= 2
            and argv[1] in CARGO_NOISY
            and "--workspace" in argv
        ),
        None,
    )
    if cargo is None:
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
        )
    )


if __name__ == "__main__":
    raise SystemExit(main())
