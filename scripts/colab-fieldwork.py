#!/usr/bin/env python3
"""Run live public-repo Fallow fieldwork on a Google Colab high-mem Linux VM.

Local controller discovers public Fallow and Knip repositories via `gh search code`
(strictly filtering `isPrivate: false` and never sending GitHub tokens to Colab),
uploads a plain manifest plus this script to an ephemeral Colab VM, executes latest
Fallow (and optional baseline/candidate A/B or Knip comparisons), downloads the
structured JSONL and Markdown triage report, and terminates the VM.
"""

from __future__ import annotations

import argparse
import base64
import datetime as dt
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
from typing import Any

RUNBOOK_PATH = (Path(__file__).resolve().parent.parent / "docs" / "public-config-corpus.md").resolve()

DEFAULT_EXCLUDED_OWNERS = frozenset({"fallow-rs", "bartwaardenburg"})
DEFAULT_KNIP_VERSION = "5.88.1"

FALLOW_QUERIES: tuple[tuple[str, str], ...] = (
    ("fallow", "filename:.fallowrc.json"),
    ("fallow", "filename:.fallowrc.jsonc"),
    ("fallow", "filename:fallow.toml"),
)

KNIP_QUERIES: tuple[tuple[str, str], ...] = (
    ("knip", "filename:knip.json"),
    ("knip", "filename:knip.jsonc"),
    ("knip", "filename:knip.ts"),
    ("knip", "filename:knip.config.ts"),
)

FALLOW_CONFIGS = (".fallowrc.json", ".fallowrc.jsonc", "fallow.toml", ".fallow.toml")
KNIP_CONFIGS = ("knip.json", "knip.jsonc", "knip.ts", "knip.config.ts", "knip.config.js", "knip.config.mjs")

NON_FINDING_LIST_KEYS = frozenset(
    {
        "entry_points",
        "workspace_diagnostics",
        "next_steps",
        "gate_outcomes",
        "_meta",
        "files",
        "plugins",
        "workspaces",
    }
)

WORKAROUND_KEYS = (
    "entry",
    "dynamicallyLoaded",
    "ignorePatterns",
    "ignoreDependencies",
    "ignoreExports",
    "usedClassMembers",
    "rules",
)

REPO_NAME_RE = re.compile(r"^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$")
RELEASE_TAG_RE = re.compile(r"^v[0-9]+\.[0-9]+\.[0-9]+([.-][A-Za-z0-9._-]+)?$")
SEMVER_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+([.-][A-Za-z0-9._-]+)?$")

# 32-byte Ed25519 release signing public key (identical to EMBEDDED_PUBLIC_KEY
# in npm/fallow/scripts/verify-binary.js and BINARY_SIGNING_PUBLIC_KEY in
# editors/vscode/src/download.ts).
FALLOW_ED25519_PUBLIC_KEY = bytes(
    [
        131, 78, 111, 215, 115, 51, 230, 238, 223, 119, 147, 71, 199, 16, 172, 180,
        3, 210, 216, 35, 77, 85, 159, 94, 215, 200, 126, 85, 42, 222, 11, 209,
    ]
)
ED25519_SPKI_HEADER = bytes(
    [0x30, 0x2A, 0x30, 0x05, 0x06, 0x03, 0x2B, 0x65, 0x70, 0x03, 0x21, 0x00]
)
ED25519_SIG_BYTES = 64
MAX_FALLOW_BINARY_BYTES = 200 * 1024 * 1024


def is_runbook_target(path: Path) -> bool:
    """Return True if path resolves to or hard-links the maintained runbook."""
    resolved = path.resolve()
    if resolved == RUNBOOK_PATH:
        return True
    try:
        if path.exists() and RUNBOOK_PATH.exists() and os.path.samefile(path, RUNBOOK_PATH):
            return True
    except OSError:
        return False
    return False


def guard_not_runbook(path: Path | None, flag: str) -> None:
    if path is not None and is_runbook_target(path):
        print(
            f"error: {flag} ({path}) points to the maintained runbook {RUNBOOK_PATH}; choose another path.",
            file=sys.stderr,
        )
        raise SystemExit(2)


def validate_repo_name(name: str) -> bool:
    return bool(REPO_NAME_RE.match(name)) and ".." not in name


def validate_release_tag(tag: str) -> bool:
    return bool(RELEASE_TAG_RE.match(tag))


def strip_jsonc(text: str) -> str:
    """Remove // and /* */ comments and trailing commas outside string literals."""
    no_comments: list[str] = []
    i, n = 0, len(text)
    in_str = False
    esc = False
    while i < n:
        ch = text[i]
        if in_str:
            no_comments.append(ch)
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == '"':
                in_str = False
            i += 1
        else:
            if ch == '"':
                in_str = True
                no_comments.append(ch)
                i += 1
            elif ch == "/" and i + 1 < n and text[i + 1] == "/":
                i += 2
                while i < n and text[i] != "\n":
                    i += 1
            elif ch == "/" and i + 1 < n and text[i + 1] == "*":
                i += 2
                while i + 1 < n and not (text[i] == "*" and text[i + 1] == "/"):
                    i += 1
                i += 2
            else:
                no_comments.append(ch)
                i += 1

    # Second pass: drop trailing commas before } or ] outside strings only.
    s = "".join(no_comments)
    out: list[str] = []
    i, n = 0, len(s)
    in_str = False
    esc = False
    while i < n:
        ch = s[i]
        if in_str:
            out.append(ch)
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == '"':
                in_str = False
            i += 1
        elif ch == '"':
            in_str = True
            out.append(ch)
            i += 1
        elif ch == ",":
            j = i + 1
            while j < n and s[j] in " \t\r\n":
                j += 1
            if j < n and s[j] in "}]":
                i += 1
            else:
                out.append(ch)
                i += 1
        else:
            out.append(ch)
            i += 1
    return "".join(out)


def run_subprocess_isolated(
    cmd: list[str],
    timeout: int,
    cwd: Path | None = None,
) -> tuple[int, str, str, int]:
    """Run cmd in its own process group and kill the entire group on timeout."""
    t0 = time.monotonic()
    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        cwd=str(cwd) if cwd else None,
        start_new_session=True,
    )
    try:
        stdout, stderr = proc.communicate(timeout=timeout)
        elapsed = int((time.monotonic() - t0) * 1000)
        return proc.returncode, stdout, stderr, elapsed
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.communicate()
        elapsed = int((time.monotonic() - t0) * 1000)
        return -1, "", f"timeout after {timeout}s", elapsed


# ---------------------------------------------------------------------------
# Discovery (local only, never runs on Colab)
# ---------------------------------------------------------------------------


def gh_code_search(query: str, limit: int, timeout: int) -> list[dict[str, Any]]:
    cmd = [
        "gh",
        "search",
        "code",
        "--limit",
        str(limit),
        "--json",
        "repository,path",
        query,
    ]
    rc, stdout, stderr, _ = run_subprocess_isolated(cmd, timeout=timeout)
    if rc != 0:
        print(f"warn: gh code search for {query!r} failed: {stderr.strip()}", file=sys.stderr)
        return []
    parsed = json.loads(stdout or "[]")
    return parsed if isinstance(parsed, list) else []


def resolve_latest_release_tag(timeout: int = 30) -> str:
    cmd = [
        "gh",
        "release",
        "view",
        "--repo",
        "fallow-rs/fallow",
        "--json",
        "tagName",
    ]
    rc, stdout, stderr, _ = run_subprocess_isolated(cmd, timeout=timeout)
    if rc != 0:
        raise RuntimeError(f"Failed to resolve latest fallow release tag: {stderr.strip()}")
    tag = str(json.loads(stdout).get("tagName", "")).strip()
    if not validate_release_tag(tag):
        raise RuntimeError(f"Unexpected fallow release tag: {tag!r}")
    return tag


def load_fixture_search_items(fixture_path: Path) -> dict[str, list[dict[str, Any]]]:
    raw = json.loads(fixture_path.read_text(encoding="utf-8"))
    if isinstance(raw, dict):
        return {str(k): v for k, v in raw.items() if isinstance(v, list)}
    if isinstance(raw, list):
        return {"*": raw}
    raise ValueError(f"Unsupported fixture format in {fixture_path}")


def collect_cohort(
    queries: tuple[tuple[str, str], ...],
    target_count: int,
    excluded_owners: set[str],
    search_limit: int,
    search_timeout: int,
    fixture_map: dict[str, list[dict[str, Any]]] | None,
) -> tuple[dict[str, dict[str, Any]], int]:
    repos: dict[str, dict[str, Any]] = {}
    skipped_non_public = 0
    if target_count <= 0:
        return repos, 0

    for cohort, query in queries:
        if fixture_map is not None:
            items = fixture_map.get(query, fixture_map.get("*", []))
        else:
            items = gh_code_search(query, limit=search_limit, timeout=search_timeout)

        for item in items:
            repo_obj = item.get("repository") or {}
            # Privacy boundary: strictly keep only confirmed public repositories.
            if repo_obj.get("isPrivate") is not False:
                skipped_non_public += 1
                continue
            full_name = str(repo_obj.get("nameWithOwner", "")).strip()
            if not validate_repo_name(full_name):
                continue
            owner = full_name.split("/", 1)[0].lower()
            if owner in excluded_owners:
                continue
            path = str(item.get("path", "")).strip()
            if "/" in path:
                continue
            valid_names = FALLOW_CONFIGS if cohort == "fallow" else KNIP_CONFIGS
            if path not in valid_names:
                continue
            if full_name not in repos:
                repos[full_name] = {
                    "repo": full_name,
                    "url": f"https://github.com/{full_name}.git",
                    "cohort": cohort,
                    "config_paths": [path],
                }
            elif path not in repos[full_name]["config_paths"]:
                repos[full_name]["config_paths"].append(path)
            if len(repos) >= target_count:
                break
        if len(repos) >= target_count:
            break

    return repos, skipped_non_public


def discover_manifest(
    fallow_count: int,
    knip_count: int,
    excluded_owners: set[str],
    search_limit: int,
    search_timeout: int,
    target_tag: str,
    baseline_tag: str | None = None,
    fixture_path: Path | None = None,
    discovered_at: str | None = None,
) -> dict[str, Any]:
    fixture_map = load_fixture_search_items(fixture_path) if fixture_path else None
    fallow_repos, skipped_f = collect_cohort(
        FALLOW_QUERIES,
        fallow_count,
        excluded_owners,
        search_limit,
        search_timeout,
        fixture_map,
    )
    knip_repos, skipped_k = collect_cohort(
        KNIP_QUERIES,
        knip_count,
        excluded_owners,
        search_limit,
        search_timeout,
        fixture_map,
    )

    merged: dict[str, dict[str, Any]] = {}
    for name, entry in fallow_repos.items():
        merged[name] = entry
    for name, entry in knip_repos.items():
        if name in merged:
            merged[name]["cohort"] = "both"
            for p in entry["config_paths"]:
                if p not in merged[name]["config_paths"]:
                    merged[name]["config_paths"].append(p)
        else:
            merged[name] = entry

    ts = discovered_at or dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    return {
        "schema_version": 1,
        "discovered_at": ts,
        "fallow_target": target_tag,
        "fallow_baseline": baseline_tag,
        "skipped_non_public": skipped_f + skipped_k,
        "repos": list(merged.values()),
    }


# ---------------------------------------------------------------------------
# Worker (runs on Colab VM or locally against fixture directories)
# ---------------------------------------------------------------------------


def _assert_https_url(url: str) -> str:
    parsed = urllib.parse.urlparse(url)
    if parsed.scheme != "https" or not parsed.netloc:
        raise ValueError(f"URL must use HTTPS: {url!r}")
    if parsed.username or parsed.password:
        raise ValueError(f"URL must not embed credentials: {url!r}")
    return url


class _HttpsOnlyRedirectHandler(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):  # type: ignore[override]
        _assert_https_url(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def download_https_bounded(url: str, dest: Path, max_bytes: int, timeout: int = 60) -> None:
    """Download an HTTPS resource into `dest` with a strict size limit and timeout."""
    _assert_https_url(url)
    opener = urllib.request.build_opener(_HttpsOnlyRedirectHandler())
    req = urllib.request.Request(url, headers={"User-Agent": "fallow-colab-fieldwork"})
    written = 0
    try:
        with opener.open(req, timeout=timeout) as resp, dest.open("wb") as out:
            _assert_https_url(resp.geturl())
            content_length = resp.headers.get("Content-Length")
            if content_length and content_length.strip().isdigit() and int(content_length) > max_bytes:
                raise RuntimeError(f"Download from {url} exceeds {max_bytes} bytes")
            while True:
                chunk = resp.read(65536)
                if not chunk:
                    break
                written += len(chunk)
                if written > max_bytes:
                    raise RuntimeError(f"Download from {url} exceeds {max_bytes} bytes")
                out.write(chunk)
    except Exception:
        dest.unlink(missing_ok=True)
        raise


def verify_ed25519_signature(
    binary_path: Path,
    sig_path: Path,
    raw_public_key: bytes = FALLOW_ED25519_PUBLIC_KEY,
) -> None:
    """Verify a raw 64-byte Ed25519 signature for `binary_path`, failing closed."""
    if len(raw_public_key) != 32:
        raise ValueError(f"Expected 32-byte Ed25519 public key, got {len(raw_public_key)}")
    sig_bytes = sig_path.read_bytes()
    if len(sig_bytes) != ED25519_SIG_BYTES:
        raise RuntimeError(
            f"Expected {ED25519_SIG_BYTES}-byte Ed25519 signature at {sig_path}, got {len(sig_bytes)} bytes"
        )
    spki_b64 = base64.b64encode(ED25519_SPKI_HEADER + raw_public_key).decode("ascii")

    if shutil.which("node"):
        verify_script = (
            'const fs = require("node:fs"), crypto = require("node:crypto");'
            'const key = crypto.createPublicKey({ key: Buffer.from(process.argv[1], "base64"), format: "der", type: "spki" });'
            "const data = fs.readFileSync(process.argv[2]);"
            "const sig = fs.readFileSync(process.argv[3]);"
            "if (sig.length !== 64 || !crypto.verify(null, data, key, sig)) process.exit(1);"
        )
        res = subprocess.run(
            ["node", "-e", verify_script, spki_b64, str(binary_path), str(sig_path)],
            capture_output=True,
            text=True,
            timeout=30,
        )
        if res.returncode != 0:
            detail = (res.stderr or res.stdout).strip()[:300]
            raise RuntimeError(f"Ed25519 signature verification failed for {binary_path}: {detail}")
        return

    if shutil.which("openssl"):
        with tempfile.TemporaryDirectory(prefix="fallow-ed25519-") as tmp_dir:
            pub_pem = Path(tmp_dir) / "release-pub.pem"
            pub_pem.write_text(
                f"-----BEGIN PUBLIC KEY-----\n{spki_b64}\n-----END PUBLIC KEY-----\n",
                encoding="ascii",
            )
            res = subprocess.run(
                [
                    "openssl",
                    "pkeyutl",
                    "-verify",
                    "-pubin",
                    "-inkey",
                    str(pub_pem),
                    "-rawin",
                    "-in",
                    str(binary_path),
                    "-sigfile",
                    str(sig_path),
                ],
                capture_output=True,
                text=True,
                timeout=30,
            )
            if res.returncode != 0:
                detail = (res.stderr or res.stdout).strip()[:300]
                raise RuntimeError(f"Ed25519 signature verification failed for {binary_path}: {detail}")
        return

    raise RuntimeError("Cannot verify Ed25519 signature: neither openssl nor node is available")


def install_fallow_binary(spec: str, bin_dir: Path, label: str) -> Path:
    """Install a fallow binary from a local path or verified GitHub release tag."""
    local_candidate = Path(spec)
    if local_candidate.is_file():
        local_candidate.chmod(0o755)
        return local_candidate

    if not validate_release_tag(spec):
        raise ValueError(f"Invalid fallow release tag or missing binary path: {spec!r}")

    bin_dir.mkdir(parents=True, exist_ok=True)
    binary = bin_dir / f"fallow-{label}-{spec}"
    if binary.is_file():
        return binary

    base_url = f"https://github.com/fallow-rs/fallow/releases/download/{spec}"
    bin_url = f"{base_url}/fallow-linux-x64-gnu"
    sig_url = f"{base_url}/fallow-linux-x64-gnu.sig"
    tmp_bin = bin_dir / f".fallow-{label}-{spec}.tmp"
    tmp_sig = bin_dir / f".fallow-{label}-{spec}.sig"
    print(f"[setup] Downloading {bin_url} and signature", flush=True)
    try:
        download_https_bounded(bin_url, tmp_bin, max_bytes=MAX_FALLOW_BINARY_BYTES, timeout=60)
        download_https_bounded(sig_url, tmp_sig, max_bytes=ED25519_SIG_BYTES, timeout=60)
        verify_ed25519_signature(tmp_bin, tmp_sig)
        tmp_bin.chmod(0o755)
        tmp_bin.replace(binary)
    finally:
        tmp_sig.unlink(missing_ok=True)
        tmp_bin.unlink(missing_ok=True)

    ver = subprocess.run([str(binary), "--version"], capture_output=True, text=True, check=True)
    print(f"[setup] Installed {label}: {ver.stdout.strip()}", flush=True)
    return binary


def install_pinned_knip(tool_dir: Path, version: str) -> tuple[Path, str]:
    """Install a pinned Knip CLI once before scanning so parallel workers never race."""
    if not SEMVER_RE.match(version):
        raise ValueError(f"Invalid Knip version: {version!r}")
    tool_dir.mkdir(parents=True, exist_ok=True)
    knip_bin = tool_dir / "node_modules" / ".bin" / "knip"
    if not knip_bin.is_file():
        print(f"[setup] Installing knip@{version} into {tool_dir}", flush=True)
        rc, _, stderr, _ = run_subprocess_isolated(
            ["npm", "install", "--prefix", str(tool_dir), "--no-save", "--ignore-scripts", f"knip@{version}"],
            timeout=120,
        )
        if rc != 0 or not knip_bin.is_file():
            raise RuntimeError(f"Failed to install knip@{version}: {stderr.strip()[:300]}")
    rc, stdout, _, _ = run_subprocess_isolated([str(knip_bin), "--version"], timeout=30)
    installed_ver = stdout.strip() if rc == 0 else version
    print(f"[setup] Installed knip {installed_ver}", flush=True)
    return knip_bin, installed_ver


def run_json_cmd(cmd: list[str], timeout: int = 120) -> tuple[int, dict[str, Any] | None, str, int]:
    rc, raw_stdout, raw_stderr, elapsed = run_subprocess_isolated(cmd, timeout=timeout)
    data: dict[str, Any] | None = None
    stdout = raw_stdout.strip()
    if stdout:
        try:
            parsed = json.loads(stdout)
            if isinstance(parsed, dict):
                data = parsed
        except json.JSONDecodeError:
            idx = stdout.find("{")
            if idx != -1:
                try:
                    parsed = json.loads(stdout[idx:])
                    if isinstance(parsed, dict):
                        data = parsed
                except json.JSONDecodeError:
                    data = None
    return rc, data, raw_stderr.strip()[:600], elapsed


# v3 report keys whose v4 rule ID is not the plain singular.
IRREGULAR_V3_KEYS = {
    "boundary_coverage_violations": "boundary-coverage",
    "deprecated_exports_in_use": "deprecated-export-in-use",
    "dev_dependencies_in_production": "dev-dependency-in-production",
}


def rule_from_v3_key(key: str) -> str:
    """Return the v4 rule ID for a v3 report key, for example `unused_dependencies`."""
    if key in IRREGULAR_V3_KEYS:
        return IRREGULAR_V3_KEYS[key]
    rule = key.replace("_", "-")
    if rule.endswith("ies"):
        return f"{rule[:-3]}y"
    if rule.endswith("ases"):
        return rule[:-2]
    return rule.removesuffix("s")


def v3_findings(data: dict[str, Any]) -> dict[str, list[Any]]:
    """Group the per-rule arrays of a v3 report by v4 rule ID."""
    findings = {
        rule_from_v3_key(key): value
        for key, value in data.items()
        if isinstance(value, list)
        and value
        and key not in NON_FINDING_LIST_KEYS
        and not key.startswith("_")
    }
    listed = sum(len(items) for items in findings.values())
    if listed != data["total_issues"]:
        raise ValueError(f"the v3 report lists {listed} findings, but its total is {data['total_issues']}")
    return findings


def v4_findings(data: Any, kind: str) -> dict[str, list[Any]]:
    """Group the rows of a v4 report by rule."""
    rows = data.get("findings") if isinstance(data, dict) else None
    if not isinstance(rows, list) or data.get("kind") != kind or data.get("protocol_version") != 1:
        raise ValueError(f"the {kind} report has an unknown shape")
    findings: dict[str, list[Any]] = {}
    for row in rows:
        findings.setdefault(row["rule"], []).append(row["details"])
    summary = data.get("summary") or {}
    counts = {rule: len(items) for rule, items in findings.items()}
    if summary.get("total_findings") != len(rows) or summary.get("by_rule") != counts:
        raise ValueError(f"the {kind} report has findings that differ from its summary")
    return findings


def dead_code_findings(data: dict[str, Any] | None) -> dict[str, list[Any]] | None:
    """Group the findings of a `run_dead_code` report by rule.

    A baseline binary can be a v3 release, so this reads both report shapes.
    Returns None without a report or for a fallow error. Raises ValueError for
    another shape, because it must not count as a report without findings.
    """
    if not data or data.get("error"):
        return None
    if "protocol_version" not in data and isinstance(data.get("total_issues"), int):
        return v3_findings(data)
    return v4_findings(data, "dead-code") | v4_findings(data.get("architecture"), "architecture")


def run_dead_code(
    binary: Path, repo_dir: Path, threads: int, *extra: str
) -> tuple[int, dict[str, Any] | None, str, int]:
    """Run dead-code, and for a v4 binary also architecture.

    A v3 dead-code report includes cycles and boundaries. v4 reports them with
    `fallow architecture`, so its report goes into `architecture` of the result.
    """

    def run(command: str) -> tuple[int, dict[str, Any] | None, str, int]:
        options = ["--format", "json", "--quiet", "--no-cache", "--threads", str(threads)]
        return run_json_cmd([str(binary), command, "--root", str(repo_dir), *extra, *options], timeout=120)

    rc, data, err, ms = run("dead-code")
    if not data or data.get("error") or "protocol_version" not in data:
        return rc, data, err, ms
    arch_rc, arch_data, arch_err, arch_ms = run("architecture")
    if not arch_data or arch_data.get("error"):
        return arch_rc, arch_data, arch_err, ms + arch_ms
    return max(rc, arch_rc), {**data, "architecture": arch_data}, err or arch_err, ms + arch_ms


def item_label(rule: str, item: Any) -> str:
    if isinstance(item, str):
        return item
    if not isinstance(item, dict):
        return str(item)[:120]
    if rule in ("circular-dependency", "re-export-cycle", "package-cycle"):
        files = item.get("files") or item.get("packages")
        if isinstance(files, list) and files:
            return " -> ".join(str(f) for f in files[:4])
    path = item.get("path") or item.get("file") or item.get("package") or ""
    sym = (
        item.get("export_name")
        or item.get("name")
        or item.get("package_name")
        or item.get("specifier")
        or item.get("binary")
        or item.get("member_name")
        or item.get("rule")
        or ""
    )
    if path and sym:
        return f"{path}:{sym}"
    return str(path or sym or item)[:120]


def summarize_dead_code(data: dict[str, Any] | None) -> dict[str, Any]:
    findings = dead_code_findings(data)
    if data is None or findings is None:
        return {"parsed": False}
    counts = {rule: len(items) for rule, items in sorted(findings.items())}
    samples = {
        rule: [item_label(rule, x) for x in items[:12]] for rule, items in sorted(findings.items())
    }
    diags = data.get("workspace_diagnostics") or []
    degraded_codes: list[str] = []
    if isinstance(diags, list):
        for d in diags:
            if isinstance(d, dict) and d.get("degrades_analysis"):
                code = str(d.get("code") or d.get("kind") or "degraded")
                if code not in degraded_codes:
                    degraded_codes.append(code)
    return {
        "parsed": True,
        "total_findings": sum(counts.values()),
        "elapsed_ms": data.get("elapsed_ms"),
        "counts": counts,
        "samples": samples,
        "workspace_diagnostics_count": len(diags) if isinstance(diags, list) else 0,
        "degraded": bool(degraded_codes),
        "degraded_codes": degraded_codes,
    }


def diff_dead_code(
    left: dict[str, Any] | None,
    right: dict[str, Any] | None,
) -> dict[str, Any] | None:
    """Compute items present in right but absent from left, and vice versa."""
    left_findings = dead_code_findings(left)
    right_findings = dead_code_findings(right)
    if left_findings is None or right_findings is None:
        return None
    added_counts: dict[str, int] = {}
    added_samples: dict[str, list[str]] = {}
    removed_counts: dict[str, int] = {}
    removed_samples: dict[str, list[str]] = {}

    all_cats = sorted(left_findings.keys() | right_findings.keys())
    for cat in all_cats:
        left_items = [item_label(cat, x) for x in left_findings.get(cat, [])]
        right_items = [item_label(cat, x) for x in right_findings.get(cat, [])]
        left_set = set(left_items)
        right_set = set(right_items)
        only_right = [x for x in right_items if x not in left_set]
        only_left = [x for x in left_items if x not in right_set]
        if only_right:
            added_counts[cat] = len(only_right)
            added_samples[cat] = only_right[:10]
        if only_left:
            removed_counts[cat] = len(only_left)
            removed_samples[cat] = only_left[:10]

    return {
        "added_total": sum(added_counts.values()),
        "removed_total": sum(removed_counts.values()),
        "added_counts": added_counts,
        "removed_counts": removed_counts,
        "added_samples": added_samples,
        "removed_samples": removed_samples,
    }


def extract_fallow_config_info(repo_dir: Path) -> dict[str, Any]:
    for name in FALLOW_CONFIGS:
        p = repo_dir / name
        if not p.is_file():
            continue
        raw = p.read_text(encoding="utf-8", errors="replace")
        info: dict[str, Any] = {"file": name, "bytes": len(raw)}
        if name.endswith((".json", ".jsonc")):
            try:
                parsed = json.loads(strip_jsonc(raw))
                if isinstance(parsed, dict):
                    info["workaround_keys"] = [k for k in WORKAROUND_KEYS if k in parsed]
                    info["top_keys"] = sorted(parsed.keys())
            except Exception as exc:
                info["parse_error"] = str(exc)[:200]
        else:
            info["workaround_keys"] = [k for k in WORKAROUND_KEYS if re.search(rf"\b{re.escape(k)}\b", raw)]
        return info
    return {}


def extract_knip_config_info(repo_dir: Path) -> dict[str, Any]:
    for name in KNIP_CONFIGS:
        p = repo_dir / name
        if not p.is_file():
            continue
        raw = p.read_text(encoding="utf-8", errors="replace")
        info: dict[str, Any] = {"file": name, "bytes": len(raw)}
        if name.endswith((".json", ".jsonc")):
            try:
                parsed = json.loads(strip_jsonc(raw))
                if isinstance(parsed, dict):
                    info["top_keys"] = sorted(parsed.keys())
                    for k in ("ignore", "ignoreDependencies", "ignoreBinaries", "entry", "project"):
                        val = parsed.get(k)
                        if isinstance(val, list):
                            info[f"{k}_count"] = len(val)
            except Exception as exc:
                info["parse_error"] = str(exc)[:200]
        return info
    return {}


def run_knip_probe(knip_bin: Path, repo_dir: Path, timeout: int = 90) -> dict[str, Any]:
    """Run pinned knip --reporter json against a cloned repo directory."""
    rc, data, err, ms = run_json_cmd(
        [str(knip_bin), "--no-progress", "--reporter", "json", "--directory", str(repo_dir)],
        timeout=timeout,
    )
    if not data:
        return {"ok": False, "rc": rc, "wall_ms": ms, "stderr": err}
    files = data.get("files") if isinstance(data.get("files"), list) else []
    issues = data.get("issues") if isinstance(data.get("issues"), list) else []
    counts: Counter[str] = Counter()
    if files:
        counts["unused_files"] = len(files)
    for row in issues:
        if not isinstance(row, dict):
            continue
        for k in (
            "dependencies",
            "devDependencies",
            "optionalPeerDependencies",
            "unlisted",
            "binaries",
            "unresolved",
            "exports",
            "types",
            "enumMembers",
            "classMembers",
            "duplicates",
        ):
            v = row.get(k)
            if isinstance(v, list) and v:
                counts[k] += len(v)
    return {
        "ok": True,
        "rc": rc,
        "wall_ms": ms,
        "total_findings": sum(counts.values()),
        "counts": dict(counts),
    }


def _is_strictly_inside(path: Path, root: Path) -> bool:
    resolved_root = root.resolve()
    resolved_path = path.resolve()
    return resolved_path != resolved_root and resolved_path.is_relative_to(resolved_root)


def clone_repo(entry: dict[str, Any], repo_dir: Path, work_root: Path | None = None) -> tuple[bool, int, str]:
    repo = str(entry.get("repo", ""))
    if not validate_repo_name(repo):
        return False, 0, f"invalid repo name: {repo!r}"
    expected_url = f"https://github.com/{repo}.git"
    if str(entry.get("url", "")) != expected_url:
        return False, 0, f"unexpected clone URL for {repo}"
    if work_root is not None and not _is_strictly_inside(repo_dir, work_root):
        return False, 0, f"clone destination escapes work root: {repo_dir}"
    if repo_dir.exists():
        shutil.rmtree(repo_dir, ignore_errors=True)
    rc, _, stderr, ms = run_subprocess_isolated(
        [
            "git",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.symlinks=false",
            "-c",
            "protocol.file.allow=never",
            "clone",
            "--depth",
            "1",
            "--single-branch",
            "--no-tags",
            "--quiet",
            "--",
            expected_url,
            str(repo_dir),
        ],
        timeout=90,
    )
    return rc == 0, ms, stderr.strip()[:300]


def scan_repo_fallow(
    candidate_bin: Path,
    baseline_bin: Path | None,
    empty_cfg: Path,
    work_root: Path,
    entry: dict[str, Any],
    threads: int,
    keep_for_knip: bool,
) -> tuple[dict[str, Any], Path | None]:
    repo = str(entry["repo"])
    local_path = entry.get("local_path")
    cleanup_dir = False
    record: dict[str, Any] = {
        "repo": repo,
        "cohort": entry["cohort"],
        "config_paths_discovered": entry.get("config_paths", []),
    }

    if local_path:
        repo_dir = Path(local_path)
    else:
        if not validate_repo_name(repo):
            record["status"] = "clone_error"
            record["error"] = f"invalid repo name: {repo!r}"
            return record, None
        slug = repo.replace("/", "__")
        repo_dir = work_root / slug
        if not _is_strictly_inside(repo_dir, work_root):
            record["status"] = "clone_error"
            record["error"] = f"clone destination escapes work root: {repo_dir}"
            return record, None
        cleanup_dir = True

    retained_dir: Path | None = None
    try:
        if not local_path:
            ok_clone, clone_ms, clone_err = clone_repo(entry, repo_dir, work_root=work_root)
            record["clone_ms"] = clone_ms
            if not ok_clone:
                record["status"] = "clone_error"
                record["error"] = clone_err
                return record, None

        if (repo_dir / ".git").exists():
            _, sha_out, _, _ = run_subprocess_isolated(
                ["git", "-C", str(repo_dir), "rev-parse", "--short", "HEAD"],
                timeout=15,
            )
            record["head_sha"] = sha_out.strip()

        record["fallow_config"] = extract_fallow_config_info(repo_dir)
        record["knip_config"] = extract_knip_config_info(repo_dir)

        # 1. Project metadata via fallow project info
        list_rc, list_data, list_err, _ = run_json_cmd(
            [str(candidate_bin), "project", "info", "--root", str(repo_dir), "--format", "json", "--quiet", "--no-cache"],
            timeout=60,
        )
        if list_data and list_data.get("kind") == "project-info":
            plugins = list_data.get("plugins") or []
            plugin_names = [
                p.get("name", str(p)) if isinstance(p, dict) else str(p)
                for p in plugins
            ]
            record["project"] = {
                "files": list_data.get("file_count"),
                "entry_points": list_data.get("entry_point_count"),
                "workspaces": list_data.get("workspace_count"),
                "plugins": plugin_names,
            }
        else:
            record["list_error"] = {"rc": list_rc, "stderr": list_err}

        # 2. Primary candidate dead-code run (as-is)
        rc, data, err, ms = run_dead_code(candidate_bin, repo_dir, threads)
        record["as_is"] = {
            "rc": rc,
            "wall_ms": ms,
            "stderr": err if (rc not in (0, 1) or not data) else "",
            **summarize_dead_code(data),
        }

        # 3. Optional baseline A/B comparison
        if baseline_bin is not None:
            b_rc, b_data, b_err, b_ms = run_dead_code(baseline_bin, repo_dir, threads)
            record["baseline"] = {
                "rc": b_rc,
                "wall_ms": b_ms,
                "stderr": b_err if (b_rc not in (0, 1) or not b_data) else "",
                **summarize_dead_code(b_data),
            }
            ab = diff_dead_code(b_data, data)
            if ab is not None:
                record["ab_diff"] = ab

        # 4. Workaround and suppression audit for repos with a root Fallow config
        if record["fallow_config"]:
            _, sup_data, _, _ = run_json_cmd(
                [
                    str(candidate_bin),
                    "project",
                    "suppressions",
                    "--root",
                    str(repo_dir),
                    "--format",
                    "json",
                    "--quiet",
                    "--no-cache",
                ],
                timeout=60,
            )
            if sup_data and sup_data.get("kind") == "suppression-inventory":
                record["suppressions"] = sup_data.get("summary") or {}

            z_rc, z_data, z_err, z_ms = run_dead_code(candidate_bin, repo_dir, threads, "--config", str(empty_cfg))
            record["zero_config"] = {
                "rc": z_rc,
                "wall_ms": z_ms,
                "stderr": z_err if (z_rc not in (0, 1) or not z_data) else "",
                **summarize_dead_code(z_data),
            }
            delta = diff_dead_code(data, z_data)
            if delta is not None:
                record["workaround_effect"] = {
                    "extra_findings_without_config": delta["added_total"],
                    "delta_counts": delta["added_counts"],
                    "samples": delta["added_samples"],
                }

        record["status"] = "ok" if (data is not None and rc in (0, 1)) else "fallow_error"
        if keep_for_knip and record["knip_config"] and record["status"] == "ok":
            retained_dir = repo_dir
        return record, retained_dir
    except Exception as exc:
        record["status"] = "exception"
        record["error"] = str(exc)[:300]
        return record, None
    finally:
        if cleanup_dir and retained_dir is None and _is_strictly_inside(repo_dir, work_root):
            shutil.rmtree(repo_dir, ignore_errors=True)


# ---------------------------------------------------------------------------
# Report rendering
# ---------------------------------------------------------------------------


def normalize_pattern(path_or_label: str) -> str:
    """Collapse a concrete file path into a bucketable pattern for clustering."""
    base = path_or_label.split(":", 1)[0]
    parts = Path(base).parts
    if not parts:
        return base
    name = parts[-1]
    if len(parts) == 1:
        return name
    suffix = "".join(Path(name).suffixes[-2:]) if Path(name).suffixes else name
    if name.startswith(("index.", "page.", "layout.", "route.", "error.", "loading.", "middleware.")):
        return f"{parts[0]}/.../{name}"
    if any(tok in name for tok in (".config.", ".stories.", ".test.", ".spec.", ".gen.")):
        return f"*{suffix}"
    return f"{parts[0]}/*{suffix}"


def extract_symbol_tail(label: str) -> str:
    """Return the package or specifier portion of a `path:symbol` label."""
    if ":" in label:
        return label.split(":", 1)[1]
    return label


def build_report(
    results: list[dict[str, Any]],
    candidate_ver: str,
    baseline_ver: str | None = None,
    knip_ver: str | None = None,
    skipped_non_public: int = 0,
    elapsed_sec: float | None = None,
) -> str:
    lines: list[str] = [
        f"# Fallow Colab Fieldwork Report ({candidate_ver})",
        "",
    ]

    ok = [r for r in results if r.get("status") == "ok"]
    errs = [r for r in results if r.get("status") != "ok"]
    fallow_cohort = [r for r in ok if r.get("cohort") in ("fallow", "both")]
    knip_cohort = [r for r in ok if r.get("cohort") == "knip"]
    degraded_count = sum(1 for r in ok if (r.get("as_is") or {}).get("degraded"))

    lines += [
        "## 1. Summary",
        "",
        f"- Candidate: `{candidate_ver}`",
    ]
    if baseline_ver:
        lines.append(f"- Baseline: `{baseline_ver}`")
    if knip_ver:
        lines.append(f"- Knip: `{knip_ver}`")
    if elapsed_sec is not None:
        lines.append(f"- Wall time: {elapsed_sec:.1f}s")
    lines += [
        f"- Scanned: {len(results)} (`ok`: {len(ok)}, `errors/skips`: {len(errs)})",
        f"- Cohorts (`ok`): `fallow`={len(fallow_cohort)}, `knip`={len(knip_cohort)}",
        f"- Degraded analysis (for example `node-modules-missing`, scanned without `npm install`): {degraded_count} / {len(ok)}",
        f"- Skipped results without public visibility: {skipped_non_public}",
        "",
    ]

    if errs:
        lines += ["## 2. Errors, Config Failures, and Skips", ""]
        for r in errs:
            err_msg = r.get("error") or (r.get("as_is") or {}).get("stderr") or "unknown"
            rc = (r.get("as_is") or {}).get("rc")
            lines.append(f"- `{r['repo']}` ({r['cohort']}, status={r['status']}, rc={rc}): `{err_msg[:180]}`")
        lines.append("")

    ab_rows = [r for r in ok if r.get("ab_diff")]
    if ab_rows:
        changed = [
            r for r in ab_rows
            if r["ab_diff"]["added_total"] > 0 or r["ab_diff"]["removed_total"] > 0
        ]
        total_removed = sum(r["ab_diff"]["removed_total"] for r in ab_rows)
        total_added = sum(r["ab_diff"]["added_total"] for r in ab_rows)
        lines += [
            f"## 3. Baseline vs Candidate Diff (`{baseline_ver}` -> `{candidate_ver}`)",
            "",
            f"- Repos with changes: {len(changed)} / {len(ab_rows)} (removed findings: `-{total_removed}`, new findings: `+{total_added}`)",
            "",
        ]
        if changed:
            lines += [
                "| Repo | Baseline | Candidate | Removed | Added | Category deltas |",
                "| --- | ---: | ---: | ---: | ---: | --- |",
            ]
            for r in sorted(changed, key=lambda x: -(x["ab_diff"]["added_total"] + x["ab_diff"]["removed_total"])):
                ab = r["ab_diff"]
                b_tot = (r.get("baseline") or {}).get("total_findings", "-")
                c_tot = (r.get("as_is") or {}).get("total_findings", "-")
                deltas = [f"-{k}:{v}" for k, v in ab["removed_counts"].items()] + [
                    f"+{k}:{v}" for k, v in ab["added_counts"].items()
                ]
                lines.append(
                    f"| `{r['repo']}` | {b_tot} | {c_tot} | -{ab['removed_total']} | +{ab['added_total']} | {', '.join(deltas[:6])} |"
                )
            lines.append("")

    if fallow_cohort:
        lines += [
            "## Existing Fallow Users (Upgrade and Workaround Audit)",
            "",
            "| Repo | Files | Config | Degraded | Workaround keys | As-is | Zero-config | Suppressed by config | Suppressions |",
            "| --- | ---: | --- | --- | --- | ---: | ---: | ---: | ---: |",
        ]
        for r in sorted(
            fallow_cohort,
            key=lambda x: (x.get("workaround_effect") or {}).get("extra_findings_without_config", -1),
            reverse=True,
        ):
            fc = r.get("fallow_config") or {}
            proj = r.get("project") or {}
            as_is = r.get("as_is") or {}
            as_tot = as_is.get("total_findings", "-")
            deg = "yes" if as_is.get("degraded") else "no"
            z_tot = (r.get("zero_config") or {}).get("total_findings", "-")
            extra = (r.get("workaround_effect") or {}).get("extra_findings_without_config", "-")
            wk = ", ".join(fc.get("workaround_keys") or []) or "-"
            sup = r.get("suppressions") or {}
            sup_cnt = sup.get("total", sup.get("count", 0)) if isinstance(sup, dict) else 0
            lines.append(
                f"| `{r['repo']}` | {proj.get('files', '-')} | `{fc.get('file', 'none')}` | {deg} | {wk} | {as_tot} | {z_tot} | {extra} | {sup_cnt} |"
            )
        lines.append("")

        active_wa = [
            r for r in fallow_cohort
            if (r.get("workaround_effect") or {}).get("extra_findings_without_config", 0) > 0
        ]
        if active_wa:
            lines += ["### Active Workarounds Still Triggered on Candidate", ""]
            for r in sorted(active_wa, key=lambda x: -x["workaround_effect"]["extra_findings_without_config"]):
                we = r["workaround_effect"]
                lines.append(f"- **`{r['repo']}`** (+{we['extra_findings_without_config']} without config; `{we['delta_counts']}`)")
                for cat, samps in (we.get("samples") or {}).items():
                    lines.append(f"  - `{cat}`: {', '.join(f'`{s}`' for s in samps[:5])}")
            lines.append("")

        obsolete = [
            r for r in fallow_cohort
            if (r.get("fallow_config") or {}).get("workaround_keys")
            and (r.get("workaround_effect") or {}).get("extra_findings_without_config") == 0
        ]
        if obsolete:
            lines += ["### Repos Whose Config Workarounds Suppressed 0 Findings", ""]
            for r in obsolete:
                wk = ", ".join((r.get("fallow_config") or {}).get("workaround_keys") or [])
                lines.append(f"- `{r['repo']}` (keys: `{wk}`)")
            lines.append("")

    if knip_cohort:
        has_knip_runs = any(r.get("knip_run") for r in knip_cohort)
        lines += ["## Knip Users (Zero-Config Candidate Audit)", ""]
        if has_knip_runs:
            lines += [
                "| Repo | Files | Degraded | Plugins | Knip config | Fallow | Knip | Top Fallow categories |",
                "| --- | ---: | --- | --- | --- | ---: | ---: | --- |",
            ]
        else:
            lines += [
                "| Repo | Files | Degraded | Plugins | Knip config | Fallow | Top Fallow categories |",
                "| --- | ---: | --- | --- | --- | ---: | --- |",
            ]
        for r in sorted(knip_cohort, key=lambda x: (x.get("as_is") or {}).get("total_findings", 0), reverse=True):
            proj = r.get("project") or {}
            kc = r.get("knip_config") or {}
            as_is = r.get("as_is") or {}
            deg = "yes" if as_is.get("degraded") else "no"
            counts = as_is.get("counts") or {}
            top_cats = ", ".join(f"{k}:{v}" for k, v in sorted(counts.items(), key=lambda kv: -kv[1])[:4]) or "clean"
            plugins = ", ".join((proj.get("plugins") or [])[:5]) or "-"
            if has_knip_runs:
                kr = r.get("knip_run") or {}
                k_val = kr.get("total_findings", "err") if kr else "-"
                lines.append(
                    f"| `{r['repo']}` | {proj.get('files', '-')} | {deg} | {plugins} | `{kc.get('file', '-')}` | {as_is.get('total_findings', '-')} | {k_val} | {top_cats} |"
                )
            else:
                lines.append(
                    f"| `{r['repo']}` | {proj.get('files', '-')} | {deg} | {plugins} | `{kc.get('file', '-')}` | {as_is.get('total_findings', '-')} | {top_cats} |"
                )
        lines.append("")

    # Cross-repo clustering deduplicated strictly once per repository per package/specifier/pattern.
    dep_counter: Counter[str] = Counter()
    unlisted_counter: Counter[str] = Counter()
    unresolved_counter: Counter[str] = Counter()
    file_pat_counter: Counter[str] = Counter()
    plugin_totals: dict[str, list[int]] = defaultdict(list)

    for r in ok:
        if r.get("cohort") == "knip":
            samples = (r.get("as_is") or {}).get("samples") or {}
            tot = (r.get("as_is") or {}).get("total_findings")
        else:
            samples = (r.get("workaround_effect") or {}).get("samples") or {}
            tot = (r.get("workaround_effect") or {}).get("extra_findings_without_config")

        repo_deps = {
            extract_symbol_tail(d)
            for d in (
                samples.get("unused-dependency", [])
                + samples.get("unused-dev-dependency", [])
                + samples.get("unused-optional-dependency", [])
            )
        }
        for dep in repo_deps:
            dep_counter[dep] += 1

        repo_unlisted = {
            extract_symbol_tail(d)
            for d in (samples.get("unlisted-dependency", []) + samples.get("unlisted-binary", []))
        }
        for dep in repo_unlisted:
            unlisted_counter[dep] += 1

        repo_unresolved = {extract_symbol_tail(u) for u in samples.get("unresolved-import", [])}
        for spec in repo_unresolved:
            unresolved_counter[spec] += 1

        repo_file_pats = {normalize_pattern(x) for x in samples.get("unused-file", [])}
        for pat in repo_file_pats:
            file_pat_counter[pat] += 1

        if isinstance(tot, int):
            for pl in (r.get("project") or {}).get("plugins") or []:
                plugin_totals[pl].append(tot)

    lines += [
        "## Cross-Repo Recurring Signals (Candidate False-Positive Queue)",
        "",
        "Counts below are deduplicated per repository (at most +1 per repo). Note that repos scanned without `node_modules` can inflate `unresolved-import` and dependency counts.",
        "",
    ]
    if file_pat_counter:
        lines.append(
            "- **Recurring `unused-file` patterns (repo count):** "
            + ", ".join(f"`{k}` ({v})" for k, v in file_pat_counter.most_common(12))
        )
    if dep_counter:
        lines.append(
            "- **Recurring `unused-*dependency` (repo count):** "
            + ", ".join(f"`{k}` ({v})" for k, v in dep_counter.most_common(15))
        )
    if unresolved_counter:
        lines.append(
            "- **Recurring `unresolved-import` specifiers (repo count):** "
            + ", ".join(f"`{k}` ({v})" for k, v in unresolved_counter.most_common(12))
        )
    if unlisted_counter:
        lines.append(
            "- **Recurring `unlisted-dependency` and `unlisted-binary` (repo count):** "
            + ", ".join(f"`{k}` ({v})" for k, v in unlisted_counter.most_common(12))
        )
    if plugin_totals:
        ranked_plugins = sorted(
            ((pl, len(vals), sorted(vals)[len(vals) // 2]) for pl, vals in plugin_totals.items() if len(vals) >= 2),
            key=lambda x: (-x[2], -x[1]),
        )
        if ranked_plugins:
            lines.append(
                "- **Plugins by median zero-config / stripped findings (min 2 repos):** "
                + ", ".join(f"`{pl}` (n={n}, median={med})" for pl, n, med in ranked_plugins[:10])
            )
    lines.append("")
    return "\n".join(lines)


def write_outputs(
    out_dir: Path,
    results: list[dict[str, Any]],
    candidate_ver: str,
    baseline_ver: str | None,
    knip_ver: str | None,
    skipped_non_public: int,
    elapsed: float,
) -> Path:
    results_path = out_dir / "results.jsonl"
    with results_path.open("w", encoding="utf-8") as jf:
        for r in results:
            jf.write(json.dumps(r) + "\n")
    report = build_report(
        results,
        candidate_ver=candidate_ver,
        baseline_ver=baseline_ver,
        knip_ver=knip_ver,
        skipped_non_public=skipped_non_public,
        elapsed_sec=elapsed,
    )
    report_path = out_dir / "report.md"
    report_path.write_text(report, encoding="utf-8")
    meta = {
        "candidate_version": candidate_ver,
        "baseline_version": baseline_ver,
        "knip_version": knip_ver,
        "elapsed_sec": round(elapsed, 2),
        "skipped_non_public": skipped_non_public,
        "repo_count": len(results),
    }
    (out_dir / "meta.json").write_text(json.dumps(meta, indent=2) + "\n", encoding="utf-8")
    return report_path


def run_worker(args: argparse.Namespace) -> int:
    manifest_path = Path(args.manifest)
    out_dir = Path(args.out_dir)
    work_root = Path(args.work_root)
    bin_dir = Path(args.bin_dir)

    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    out_dir.mkdir(parents=True, exist_ok=True)
    work_root.mkdir(parents=True, exist_ok=True)
    empty_cfg = out_dir / "empty-fallow.json"
    empty_cfg.write_text("{}\n", encoding="utf-8")

    candidate_spec = args.candidate or manifest.get("fallow_target")
    if not candidate_spec:
        raise RuntimeError("No candidate fallow tag or binary path provided.")
    candidate_bin = install_fallow_binary(str(candidate_spec), bin_dir, "candidate")
    candidate_ver = subprocess.run([str(candidate_bin), "--version"], capture_output=True, text=True, check=True).stdout.strip()

    baseline_spec = args.baseline or manifest.get("fallow_baseline")
    baseline_bin: Path | None = None
    baseline_ver: str | None = None
    if baseline_spec:
        baseline_bin = install_fallow_binary(str(baseline_spec), bin_dir, "baseline")
        baseline_ver = subprocess.run([str(baseline_bin), "--version"], capture_output=True, text=True, check=True).stdout.strip()

    repos = manifest.get("repos") or []
    results: list[dict[str, Any]] = []
    knip_queue: list[tuple[dict[str, Any], Path, bool]] = []
    results_path = out_dir / "results.jsonl"
    t0 = time.monotonic()

    # Phase 1: run all Fallow analyses first (never executes untrusted repository code).
    with results_path.open("w", encoding="utf-8") as jf, ThreadPoolExecutor(max_workers=args.workers) as pool:
        futs = {
            pool.submit(
                scan_repo_fallow,
                candidate_bin,
                baseline_bin,
                empty_cfg,
                work_root,
                entry,
                args.threads,
                args.with_knip,
            ): entry
            for entry in repos
        }
        for i, fut in enumerate(as_completed(futs), 1):
            entry = futs[fut]
            res, retained_dir = fut.result()
            results.append(res)
            if retained_dir is not None:
                knip_queue.append((res, retained_dir, not bool(entry.get("local_path"))))
            jf.write(json.dumps(res) + "\n")
            jf.flush()
            tot = (res.get("as_is") or {}).get("total_findings", "-")
            extra = (res.get("workaround_effect") or {}).get("extra_findings_without_config")
            extra_s = f" (+{extra} stripped)" if extra is not None else ""
            print(f"[{i}/{len(repos)}] {res['cohort']:6s} {res['repo']} -> {res['status']} issues={tot}{extra_s}", flush=True)

    # Write Fallow outputs before any optional Knip phase, and lock bin_dir read-only.
    knip_ver: str | None = None
    skipped_non_public = int(manifest.get("skipped_non_public", 0))
    report_path = write_outputs(
        out_dir,
        results,
        candidate_ver=candidate_ver,
        baseline_ver=baseline_ver,
        knip_ver=None,
        skipped_non_public=skipped_non_public,
        elapsed=time.monotonic() - t0,
    )

    # Phase 2 (opt-in): run pinned Knip after all Fallow runs complete.
    if args.with_knip and knip_queue:
        try:
            for p in bin_dir.glob("*"):
                if p.is_file():
                    p.chmod(0o555)
            if bin_dir.is_dir():
                bin_dir.chmod(0o555)
        except OSError:
            pass

        knip_bin, knip_ver = install_pinned_knip(Path(args.knip_dir), args.knip_version)
        for idx, (rec, repo_dir, should_cleanup) in enumerate(knip_queue, 1):
            try:
                rec["knip_run"] = run_knip_probe(knip_bin, repo_dir)
                print(
                    f"[knip {idx}/{len(knip_queue)}] {rec['repo']} -> ok={rec['knip_run'].get('ok')} "
                    f"issues={rec['knip_run'].get('total_findings', '-')}",
                    flush=True,
                )
            finally:
                if should_cleanup:
                    shutil.rmtree(repo_dir, ignore_errors=True)

        report_path = write_outputs(
            out_dir,
            results,
            candidate_ver=candidate_ver,
            baseline_ver=baseline_ver,
            knip_ver=knip_ver,
            skipped_non_public=skipped_non_public,
            elapsed=time.monotonic() - t0,
        )

    print(f"[done] Scanned {len(results)} repos in {time.monotonic() - t0:.1f}s -> {report_path}", flush=True)
    return 0


# ---------------------------------------------------------------------------
# Local controller orchestrating Colab CLI
# ---------------------------------------------------------------------------


def run_colab_cmd(
    colab_config: Path,
    colab_args: list[str],
    check: bool = True,
    input_text: str | None = None,
) -> subprocess.CompletedProcess[str]:
    cmd = ["colab", "--config", str(colab_config), *colab_args]
    return subprocess.run(cmd, input=input_text, text=True, check=check)


def build_streaming_launcher(worker_cmd: list[str], heartbeat_sec: int = 30) -> str:
    """Return kernel Python code that streams worker output and emits heartbeats."""
    return (
        "import queue, subprocess, sys, threading, time\n"
        f"cmd = {worker_cmd!r}\n"
        "proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1)\n"
        "q = queue.Queue()\n"
        "def _reader():\n"
        "    assert proc.stdout is not None\n"
        "    for line in proc.stdout:\n"
        "        q.put(line)\n"
        "    q.put(None)\n"
        "t = threading.Thread(target=_reader, daemon=True)\n"
        "t.start()\n"
        "t0 = time.monotonic()\n"
        "while True:\n"
        "    try:\n"
        f"        item = q.get(timeout={heartbeat_sec})\n"
        "    except queue.Empty:\n"
        "        print(f'[heartbeat] worker running ({int(time.monotonic() - t0)}s elapsed)...', flush=True)\n"
        "        continue\n"
        "    if item is None:\n"
        "        break\n"
        "    sys.stdout.write(item)\n"
        "    sys.stdout.flush()\n"
        "rc = proc.wait()\n"
        "if rc != 0:\n"
        "    raise RuntimeError(f'worker exited with code {rc}')\n"
    )


def run_on_colab(
    manifest_path: Path,
    out_dir: Path,
    output_report: Path,
    candidate: str | None,
    baseline: str | None,
    workers: int,
    threads: int,
    with_knip: bool,
    knip_version: str,
    exec_timeout: int,
    session_name: str,
) -> int:
    if not shutil.which("colab"):
        print("error: `colab` CLI not found. Install with: uv tool install google-colab-cli", file=sys.stderr)
        return 2

    colab_config = out_dir / "colab-sessions.json"
    script_path = Path(__file__).resolve()

    remote_candidate = candidate
    remote_baseline = baseline

    created = False
    exec_started = False
    try:
        run_colab_cmd(colab_config, ["new", "-s", session_name, "--high-mem"])
        created = True
        run_colab_cmd(colab_config, ["upload", "-s", session_name, str(manifest_path), "/content/manifest.json"])
        run_colab_cmd(colab_config, ["upload", "-s", session_name, str(script_path), "/content/colab-fieldwork.py"])

        if candidate and Path(candidate).is_file():
            run_colab_cmd(colab_config, ["upload", "-s", session_name, candidate, "/content/fallow-candidate"])
            remote_candidate = "/content/fallow-candidate"
        if baseline and Path(baseline).is_file():
            run_colab_cmd(colab_config, ["upload", "-s", session_name, baseline, "/content/fallow-baseline"])
            remote_baseline = "/content/fallow-baseline"

        worker_cmd = [
            "python3",
            "/content/colab-fieldwork.py",
            "--worker",
            "--manifest",
            "/content/manifest.json",
            "--out-dir",
            "/content/out",
            "--work-root",
            "/content/work",
            "--bin-dir",
            "/content/bin",
            "--knip-dir",
            "/content/knip-tool",
            "--knip-version",
            knip_version,
            "--workers",
            str(workers),
            "--threads",
            str(threads),
        ]
        if remote_candidate:
            worker_cmd += ["--candidate", remote_candidate]
        if remote_baseline:
            worker_cmd += ["--baseline", remote_baseline]
        if with_knip:
            worker_cmd.append("--with-knip")

        launcher = build_streaming_launcher(worker_cmd, heartbeat_sec=30)
        exec_started = True
        run_colab_cmd(
            colab_config,
            ["exec", "-s", session_name, "--timeout", str(exec_timeout)],
            input_text=launcher,
        )
        return 0
    finally:
        if created:
            if exec_started:
                # Download complete or partial outputs before stopping the VM.
                run_colab_cmd(
                    colab_config,
                    ["download", "-s", session_name, "/content/out/results.jsonl", str(out_dir / "results.jsonl")],
                    check=False,
                )
                run_colab_cmd(
                    colab_config,
                    ["download", "-s", session_name, "/content/out/report.md", str(output_report)],
                    check=False,
                )
                run_colab_cmd(
                    colab_config,
                    ["download", "-s", session_name, "/content/out/meta.json", str(out_dir / "meta.json")],
                    check=False,
                )
            run_colab_cmd(colab_config, ["stop", "-s", session_name], check=False)
        colab_config.unlink(missing_ok=True)


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Run live public Fallow and Knip fieldwork on a Google Colab high-mem Linux VM."
    )
    parser.add_argument("--fallow-limit", type=int, default=30, help="Target public Fallow repo count (default: 30)")
    parser.add_argument("--knip-limit", type=int, default=30, help="Target public Knip repo count (default: 30)")
    parser.add_argument("--search-limit", type=int, default=60, help="Max gh code search items per query (default: 60)")
    parser.add_argument("--search-timeout", type=int, default=45, help="gh code search timeout in seconds")
    parser.add_argument("--exclude-owner", action="append", default=[], help="Extra GitHub owner to exclude (repeatable)")
    parser.add_argument("--tag", help="Target fallow release tag (default: latest release from fallow-rs/fallow)")
    parser.add_argument("--candidate", help="Candidate release tag or path to a Linux x86_64 fallow binary")
    parser.add_argument("--baseline", help="Optional baseline release tag or path to a Linux x86_64 fallow binary for A/B diff")
    parser.add_argument("--with-knip", action="store_true", help="Also run pinned knip --reporter json on Knip repos (executes repo config files on the VM)")
    parser.add_argument("--knip-version", default=DEFAULT_KNIP_VERSION, help=f"Pinned Knip version for --with-knip (default: {DEFAULT_KNIP_VERSION})")
    parser.add_argument("--from-manifest", type=Path, help="Reuse an existing manifest.json instead of querying GitHub")
    parser.add_argument("--from-search-fixture", type=Path, help="Read fake gh search JSON for offline tests")
    parser.add_argument("--from-results", type=Path, help="Re-render report.md locally from an existing results.jsonl")
    parser.add_argument("--discover-only", action="store_true", help="Write manifest.json locally and exit without starting Colab")
    parser.add_argument("--out-dir", type=Path, help="Output directory (default: .fallow/colab-fieldwork/<timestamp>)")
    parser.add_argument("--manifest", type=Path, help="Manifest path (default: <out-dir>/manifest.json)")
    parser.add_argument("--output", type=Path, help="Report path (default: <out-dir>/report.md)")
    parser.add_argument("--workers", type=int, default=4, help="Concurrent repo workers on VM (default: 4)")
    parser.add_argument("--threads", type=int, default=2, help="fallow --threads per worker (default: 2)")
    parser.add_argument("--exec-timeout", type=int, default=300, help="colab exec silence timeout in seconds (default: 300)")
    parser.add_argument("--session", help="Explicit Colab session name (default: fieldwork-<timestamp>)")
    parser.add_argument("--discovered-at", help="Override discovery timestamp for deterministic fixture tests")

    # Internal worker arguments
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--work-root", default="/content/work", help=argparse.SUPPRESS)
    parser.add_argument("--bin-dir", default="/content/bin", help=argparse.SUPPRESS)
    parser.add_argument("--knip-dir", default="/content/knip-tool", help=argparse.SUPPRESS)
    return parser.parse_args(argv)


def validate_numeric_args(args: argparse.Namespace) -> None:
    checks = [
        ("--fallow-limit", args.fallow_limit, 0),
        ("--knip-limit", args.knip_limit, 0),
        ("--search-limit", args.search_limit, 1),
        ("--search-timeout", args.search_timeout, 1),
        ("--workers", args.workers, 1),
        ("--threads", args.threads, 1),
        ("--exec-timeout", args.exec_timeout, 10),
    ]
    for flag, val, minimum in checks:
        if val < minimum:
            print(f"error: {flag} must be >= {minimum} (got {val}).", file=sys.stderr)
            raise SystemExit(2)
    if args.with_knip and not SEMVER_RE.match(args.knip_version):
        print(f"error: --knip-version must be a pinned semver like {DEFAULT_KNIP_VERSION} (got {args.knip_version!r}).", file=sys.stderr)
        raise SystemExit(2)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    validate_numeric_args(args)

    if args.worker:
        return run_worker(args)

    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%d-%H%M%S")
    out_dir = args.out_dir or Path(".fallow") / "colab-fieldwork" / stamp
    manifest_path = args.manifest or (out_dir / "manifest.json")
    output_report = args.output or (out_dir / "report.md")

    guard_not_runbook(output_report, "--output")
    guard_not_runbook(manifest_path, "--manifest")
    guard_not_runbook(out_dir, "--out-dir")

    if args.from_results:
        out_dir.mkdir(parents=True, exist_ok=True)
        rows = [
            json.loads(line)
            for line in args.from_results.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]
        meta_path = args.from_results.parent / "meta.json"
        meta = json.loads(meta_path.read_text(encoding="utf-8")) if meta_path.is_file() else {}
        report = build_report(
            rows,
            candidate_ver=str(meta.get("candidate_version", args.candidate or args.tag or "unknown")),
            baseline_ver=meta.get("baseline_version") or args.baseline,
            knip_ver=meta.get("knip_version"),
            skipped_non_public=int(meta.get("skipped_non_public", 0)),
            elapsed_sec=meta.get("elapsed_sec"),
        )
        output_report.parent.mkdir(parents=True, exist_ok=True)
        output_report.write_text(report, encoding="utf-8")
        print(f"Wrote report to {output_report}")
        return 0

    out_dir.mkdir(parents=True, exist_ok=True)

    candidate_spec = args.candidate or args.tag
    if not candidate_spec:
        if args.from_search_fixture:
            candidate_spec = "v0.0.0-fixture"
        elif args.from_manifest:
            existing = json.loads(args.from_manifest.read_text(encoding="utf-8"))
            candidate_spec = existing.get("fallow_target") or resolve_latest_release_tag()
        else:
            candidate_spec = resolve_latest_release_tag()

    if candidate_spec == "local-binary":
        print(
            "error: manifest recorded a local binary; pass --candidate <path-to-linux-binary-or-tag>.",
            file=sys.stderr,
        )
        return 2

    if args.from_manifest:
        if args.from_manifest.resolve() != manifest_path.resolve():
            manifest_path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(args.from_manifest, manifest_path)
    else:
        excluded = set(DEFAULT_EXCLUDED_OWNERS) | {o.lower() for o in args.exclude_owner}
        manifest = discover_manifest(
            fallow_count=args.fallow_limit,
            knip_count=args.knip_limit,
            excluded_owners=excluded,
            search_limit=args.search_limit,
            search_timeout=args.search_timeout,
            target_tag=candidate_spec if not Path(candidate_spec).is_file() else "local-binary",
            baseline_tag=args.baseline if (args.baseline and not Path(args.baseline).is_file()) else None,
            fixture_path=args.from_search_fixture,
            discovered_at=args.discovered_at,
        )
        manifest_path.parent.mkdir(parents=True, exist_ok=True)
        manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        print(
            f"Discovered {len(manifest['repos'])} public repos -> {manifest_path} "
            f"(skipped_non_public={manifest['skipped_non_public']})"
        )

    if args.discover_only:
        return 0

    session_name = args.session or f"fieldwork-{stamp}"
    rc = run_on_colab(
        manifest_path=manifest_path,
        out_dir=out_dir,
        output_report=output_report,
        candidate=candidate_spec,
        baseline=args.baseline,
        workers=args.workers,
        threads=args.threads,
        with_knip=args.with_knip,
        knip_version=args.knip_version,
        exec_timeout=args.exec_timeout,
        session_name=session_name,
    )
    if rc == 0:
        print(f"Fieldwork complete -> {output_report}")
    return rc


if __name__ == "__main__":
    raise SystemExit(main())
