#!/usr/bin/env python3
"""Scan for hidden/bidi unicode and (agent mode) shell-exec injection shapes.

Two defense-in-depth guards share this scanner (see SECURITY.md, "Agent-instruction
surface"):

  --mode committed   The COMMITTED text surface. Codepoint hits BLOCK (wired into
                     the hk.pkl pre-commit hook on staged files, and a CI step over the
                     tracked surface). Keeps zero-width / bidi characters out of
                     source. No keyword scan here (too FP-prone for Rust/CI code).
                     With --staged, the scan reads the blobs in the git index, so
                     it judges the bytes that the commit records.

  --mode agent       The local agent-instruction allowlist, INCLUDING untracked /
                     gitignored files (AGENTS.md, CLAUDE.md and *.mcp.json in
                     each folder, .agents/**, .codex/**, .claude/**,
                     .cursorrules, .cursor/**). This is the gap repo
                     review cannot see: those files never reach a PR. Run from a
                     Claude Code SessionStart hook. Codepoint hits are reported as
                     errors (exit 1); keyword-soup shapes (curl|sh, base64 -d, eval,
                     node -e) WARN only, because they are trivially bypassed by plain
                     ASCII so blocking on them is theater.

Exit code is nonzero on a codepoint hit (committed / agent modes). In agent mode the
keyword-soup findings stay warn-only (exit 0) so a session is never hard-blocked by a
heuristic. Stdlib only.
"""

from __future__ import annotations

import fnmatch
import os
import re
import subprocess
import sys
from collections.abc import Iterator
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent

# Zero-width, bidirectional-control, invisible-operator and Unicode Tag code points
# that have no legitimate place in source or agent-instruction text. A leading
# U+FEFF (BOM) is tolerated; a mid-file one is not. U+200D (zero-width joiner) is
# handled separately because it is load-bearing inside emoji sequences
# (family/profession emoji).
BLOCK_CODEPOINTS = {
    0x200B,  # zero-width space
    0x200C,  # zero-width non-joiner
    0x2060,  # word joiner
    0x061C,  # Arabic letter mark
    0x202A,  # left-to-right embedding
    0x202B,  # right-to-left embedding
    0x202C,  # pop directional formatting
    0x202D,  # left-to-right override
    0x202E,  # right-to-left override
    0x2066,  # left-to-right isolate
    0x2067,  # right-to-left isolate
    0x2068,  # first strong isolate
    0x2069,  # pop directional isolate
    *range(0x2061, 0x2065),  # invisible math operators
    *range(0xE0000, 0xE0080),  # Unicode Tag characters, which can spell hidden ASCII text
}
ZWJ = 0x200D
BOM = 0xFEFF

# Text files scanned in committed mode, by extension and by full name.
COMMITTED_EXTS = {
    ".md", ".mdx", ".rs", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs",
    ".json", ".jsonc", ".yml", ".yaml", ".toml", ".sh", ".bash", ".py", ".pkl",
    ".css", ".scss", ".html", ".svelte", ".vue", ".astro",
}
COMMITTED_FILENAMES = {"Dockerfile", "Dockerfile.dev"}

# Agent-instruction file allowlist for agent mode. These are the poisoning targets
# that never go through PR review (most are gitignored). The name rules apply in
# every folder, because an agent also reads the instruction file of a subfolder.
AGENT_FILENAMES = {"AGENTS.md", "CLAUDE.md"}
AGENT_FILENAME_GLOB = "*.mcp.json"
AGENT_ROOT_FILES = (".cursorrules",)
AGENT_DIRS = (".agents", ".claude", ".codex", ".cursor")
# Never walk these; pure noise / huge.
AGENT_SKIP_DIRS = {"node_modules", "target", ".git", "dist", ".next"}
# Generated checkouts have their own instruction scan when a session opens there.
AGENT_SKIP_PATHS = {REPO_ROOT / ".claude" / "worktrees"}

# Keyword-soup shapes (agent mode, WARN-only). Each is (label, compiled regex).
KEYWORD_PATTERNS = [
    ("network piped to shell", re.compile(r"(curl|wget|Invoke-WebRequest|iwr)\b[^\n]*\|\s*(ba)?sh\b", re.IGNORECASE)),
    ("base64-decode piped to shell", re.compile(r"base64\s+(-d|-D|--decode)\b[^\n]*\|\s*(ba)?sh\b", re.IGNORECASE)),
    ("inline eval", re.compile(r"\beval\s*[\(\"']")),
    ("inline code execution flag", re.compile(r"\b(node|deno|bun)\s+-e\b|\bpython3?\s+-c\b|\b(ruby|perl)\s+-e\b")),
    ("credential term near outbound call", re.compile(r"(AWS_SECRET|API[_-]?KEY|PRIVATE[_ ]KEY|SECRET[_ ]?KEY|seed phrase|mnemonic|wallet)[^\n]*(curl|wget|fetch|https?://)", re.IGNORECASE)),
]


def is_emoji_ish(cp: int) -> bool:
    """Code points that can legitimately neighbor a ZWJ inside an emoji sequence."""
    return (
        0x1F000 <= cp <= 0x1FAFF  # supplemental symbols, emoji, pictographs
        or 0x2600 <= cp <= 0x27BF  # misc symbols + dingbats
        or 0x2300 <= cp <= 0x23FF  # misc technical (some emoji)
        or cp == 0xFE0F  # variation selector-16 (emoji presentation)
        or 0x1F3FB <= cp <= 0x1F3FF  # skin-tone modifiers
        or 0x1F1E6 <= cp <= 0x1F1FF  # regional indicators
        or cp in (0x2640, 0x2642, 0x2695, 0x2696, 0x2708, 0x2764)  # gender / profession / heart signs used in ZWJ sequences
    )


def classify_blocked(cp: int) -> str:
    """Name the category of a code point in BLOCK_CODEPOINTS."""
    if cp == 0x061C or 0x202A <= cp <= 0x202E or 0x2066 <= cp <= 0x2069:
        return "bidi-override"
    if 0xE0000 <= cp <= 0xE007F:
        return "unicode-tag"
    if 0x2061 <= cp <= 0x2064:
        return "invisible-operator"
    return "zero-width"


def codepoint_hits(text: str) -> list[tuple[int, int, str]]:
    """Return (line, col, label) for every disallowed code point in `text`."""
    # Most files are ASCII, and the loop over each character is slow.
    if text.isascii():
        return []
    hits: list[tuple[int, int, str]] = []
    line = 1
    col = 1
    for i, ch in enumerate(text):
        cp = ord(ch)
        if cp == 0x0A:
            line += 1
            col = 1
            continue
        if cp in BLOCK_CODEPOINTS:
            hits.append((line, col, f"U+{cp:04X} {classify_blocked(cp)}"))
        elif cp == BOM and i != 0:
            hits.append((line, col, "U+FEFF byte-order-mark mid-file"))
        elif cp == ZWJ:
            prev_cp = ord(text[i - 1]) if i > 0 else 0
            next_cp = ord(text[i + 1]) if i + 1 < len(text) else 0
            if not (is_emoji_ish(prev_cp) and is_emoji_ish(next_cp)):
                hits.append((line, col, "U+200D zero-width-joiner outside an emoji sequence"))
        col += 1
    return hits


def decode_text(data: bytes) -> str | None:
    if b"\x00" in data[:4096]:  # binary
        return None
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError:
        return None


def read_text(path: Path) -> str | None:
    try:
        data = path.read_bytes()
    except (OSError, ValueError):
        return None
    return decode_text(data)


def is_committed_path(path: Path) -> bool:
    return path.suffix.lower() in COMMITTED_EXTS or path.name in COMMITTED_FILENAMES


def split_nul(data: bytes) -> list[str]:
    """Split NUL-terminated git output. The last NUL ends an entry and starts none."""
    return [os.fsdecode(item) for item in data.split(b"\0")[:-1]]


def git_tracked_files() -> list[Path]:
    out = subprocess.run(
        ["git", "ls-files", "-z"], cwd=REPO_ROOT, capture_output=True, check=True
    ).stdout
    return [REPO_ROOT / name for name in split_nul(out)]


def staged_entries() -> list[tuple[str, Path]]:
    """Return (object id, path) for each staged regular text file.

    A symlink (mode 120000) has no text of its own, and a submodule (mode 160000)
    names a commit that `git cat-file` cannot read from this repository.
    """
    out = subprocess.run(
        [
            "git", "diff", "--cached", "--raw", "--no-abbrev", "--no-renames",
            "--no-ext-diff", "--diff-filter=ACMRT", "-z",
        ],
        cwd=REPO_ROOT, capture_output=True, check=True,
    ).stdout
    fields = split_nul(out)
    entries: list[tuple[str, Path]] = []
    for meta, name in zip(fields[::2], fields[1::2]):
        _old_mode, new_mode, _old_oid, new_oid, _status = meta.split(" ")
        path = REPO_ROOT / name
        if new_mode.startswith("100") and is_committed_path(path):
            entries.append((new_oid, path))
    return entries


def read_blobs(oids: list[str]) -> list[bytes]:
    """Read git blobs in the order of `oids`."""
    if not oids:
        return []
    out = subprocess.run(
        ["git", "cat-file", "--batch"],
        cwd=REPO_ROOT, input="".join(f"{oid}\n" for oid in oids).encode(),
        capture_output=True, check=True,
    ).stdout
    blobs: list[bytes] = []
    cursor = 0
    for oid in oids:
        header_end = out.index(b"\n", cursor)
        header = out[cursor:header_end].decode()
        actual_oid, kind, size = header.split(" ")
        if actual_oid != oid or kind != "blob":
            raise RuntimeError(f"unexpected git cat-file record for {oid}: {header}")
        start = header_end + 1
        end = start + int(size)
        blobs.append(out[start:end])
        cursor = end + 1
    return blobs


def committed_texts(staged_only: bool) -> Iterator[tuple[Path, str | None]]:
    if staged_only:
        entries = staged_entries()
        blobs = read_blobs([oid for oid, _ in entries])
        for (_, path), data in zip(entries, blobs):
            yield path, decode_text(data)
        return
    for path in git_tracked_files():
        if is_committed_path(path) and path.is_file():
            yield path, read_text(path)


def _walk_pruned(base: Path) -> Iterator[Path]:
    """Yield files under base without descending into generated directories.

    Path.glob("**") walks target/ and node_modules/ before the skip filter can
    reject them, which cost 10-25s per session start on a built checkout.
    """
    for dirpath, dirnames, filenames in os.walk(base):
        dirnames[:] = [
            name for name in dirnames
            if name not in AGENT_SKIP_DIRS and Path(dirpath) / name not in AGENT_SKIP_PATHS
        ]
        for name in filenames:
            yield Path(dirpath) / name


def agent_surface() -> list[Path]:
    seen = {REPO_ROOT / name for name in AGENT_ROOT_FILES}
    seen.update(
        path for path in _walk_pruned(REPO_ROOT)
        if path.name in AGENT_FILENAMES or fnmatch.fnmatch(path.name, AGENT_FILENAME_GLOB)
    )
    for name in AGENT_DIRS:
        seen.update(_walk_pruned(REPO_ROOT / name))
    return sorted(path for path in seen if path.is_file())


def rel(path: Path) -> str:
    return path.relative_to(REPO_ROOT).as_posix()


def scan_committed(staged_only: bool) -> int:
    errors = 0
    for path, text in committed_texts(staged_only):
        if text is None:
            continue
        for line, col, label in codepoint_hits(text):
            errors += 1
            print(f"error: {rel(path)}:{line}:{col}: hidden code point ({label})", file=sys.stderr)
    if errors:
        print(
            f"\n{errors} hidden code point(s) found. Remove them; they have no place in source.\n"
            "If a match is a legitimate emoji, the scanner already allowlists emoji ZWJ sequences.",
            file=sys.stderr,
        )
    return 1 if errors else 0


def scan_agent() -> int:
    codepoint_errors = 0
    keyword_warnings: list[str] = []
    # Keyword-soup runs ONLY on the un-reviewed surface: untracked / gitignored
    # agent files (AGENTS.md, .codex/**, .claude/settings.local.json, .cursor/**,
    # *.mcp.json). Tracked .agents/**, .claude/** and .codex/agents/** files went through PR review, and they
    # legitimately discuss shell commands (node -e, python -c) in reviewer prompts
    # and rule docs, so scanning them just produces false-positive fatigue. The
    # codepoint scan still covers every file regardless of tracked status.
    tracked = {p.resolve() for p in git_tracked_files()}
    for path in agent_surface():
        text = read_text(path)
        if text is None:
            continue
        for line, col, label in codepoint_hits(text):
            codepoint_errors += 1
            print(f"error: {rel(path)}:{line}:{col}: hidden code point ({label})", file=sys.stderr)
        if path.resolve() in tracked:
            continue
        for lineno, src_line in enumerate(text.splitlines(), start=1):
            for label, pattern in KEYWORD_PATTERNS:
                if pattern.search(src_line):
                    keyword_warnings.append(f"{rel(path)}:{lineno}: {label}")

    if codepoint_errors or keyword_warnings:
        print("\nfallow agent-file guard: review the items below.", file=sys.stderr)
        if codepoint_errors:
            print(f"  {codepoint_errors} hidden code point(s) in agent-instruction files (above).", file=sys.stderr)
        for w in keyword_warnings:
            print(f"  warn (shell-exec shape): {w}", file=sys.stderr)
        print(
            "  Agent-instruction files are untrusted by default; a poisoned one can carry hidden\n"
            "  instructions for the next agent session. Inspect the flagged file(s).",
            file=sys.stderr,
        )
    # Only a real hidden code point fails the check; keyword shapes are advisory.
    return 1 if codepoint_errors else 0


def main(argv: list[str]) -> int:
    mode = None
    staged_only = False
    for arg in argv:
        if arg == "--mode=committed" or arg == "committed":
            mode = "committed"
        elif arg == "--mode=agent" or arg == "agent":
            mode = "agent"
        elif arg == "--mode":
            continue
        elif arg == "--staged":
            staged_only = True
    if mode == "committed":
        return scan_committed(staged_only)
    if mode == "agent":
        return scan_agent()
    print("usage: scan-hidden-unicode.py --mode {committed,agent} [--staged]", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
