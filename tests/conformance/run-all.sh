#!/usr/bin/env bash
set -euo pipefail

# Conformance test runner for multiple real-world projects.
#
# Clones projects, runs fallow + knip on each, and produces an aggregated
# conformance report.
#
# Usage:
#   ./run-all.sh [--fallow-bin PATH] [--clone-dir DIR] [--timeout SECS]
#
# Output:
#   Aggregated JSON report to stdout
#   Human-readable per-project summaries to stderr

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

FALLOW_BIN=""
CLONE_DIR="/tmp/fallow-conformance"
TIMEOUT=300
export FALLOW_QUIET="${FALLOW_QUIET:-1}"

# Parse arguments
while [[ $# -gt 0 ]]; do
    case "$1" in
        --fallow-bin)   FALLOW_BIN="$2";  shift 2 ;;
        --fallow-bin=*) FALLOW_BIN="${1#*=}"; shift ;;
        --clone-dir)    CLONE_DIR="$2";   shift 2 ;;
        --clone-dir=*)  CLONE_DIR="${1#*=}"; shift ;;
        --timeout)      TIMEOUT="$2";     shift 2 ;;
        --timeout=*)    TIMEOUT="${1#*=}"; shift ;;
        *) echo "Unknown argument: $1" >&2; exit 1 ;;
    esac
done

# ---------------------------------------------------------------------------
# Project list
# ---------------------------------------------------------------------------
#
# Columns: name, repository, pinned ref (a tag or a full commit SHA), package
# manager. The projects with a tag are the ones in
# benchmarks/download-fixtures.mjs. The projects with a commit SHA are the v4
# framework corpus. Its split into "tuning" and "held-out" projects is in
# README.md.

PROJECTS=(
    "preact     preactjs/preact      10.25.4         npm"
    "fastify    fastify/fastify      v5.2.1          npm"
    "zod        colinhacks/zod       v3.24.2         npm"
    "vue-core   vuejs/core           v3.5.30         pnpm"
    "svelte     sveltejs/svelte      svelte@5.54.1   pnpm"
    "query      TanStack/query       v5.90.3         pnpm"
    "vite       vitejs/vite          v8.0.1          pnpm"
    "next.js    vercel/next.js       v16.2.1         pnpm"
    "shadcn-ui       shadcn-ui/ui          b37b8de86abf8da35698ac8a0249118959330ed6 pnpm"
    "formbricks      formbricks/formbricks 79c0f56b6e5b443788b0569fcf571ec08ab05036 pnpm"
    "next-forge      vercel/next-forge     f189de79ceef7c1ef69f61f12e272f99b4cdb699 bun"
    "nuxt.com        nuxt/nuxt.com         e2d5c7cbbf6cce7609017eb68552d62fbe472e71 pnpm"
    "elk             elk-zone/elk          8b6ffc779891afa4282fd50545e90719a5e575b7 pnpm"
    "nitro-starter   nitrojs/starter       a10a45f50905e37a41518cc1bba1833849b8eda9 npm"
    "tanstack.com    TanStack/tanstack.com 3e80b34c0fa5e6c40d7b8563cf55059c3e379cbe pnpm"
    "svelte.dev      sveltejs/svelte.dev   31e1cba3a1cdcdead3bda40623a172b9d84708ba pnpm"
    "shadcn-svelte   huntabyte/shadcn-svelte bca34ee5996de4a66df8be376961b09a1d95cdb2 pnpm"
    "starlight       withastro/starlight   e70987ff51b5e7f2330b51d9d09173967351ed92 pnpm"
    "novu            novuhq/novu           227500d60683af1d20cf088fa0ad6e70c470e819 pnpm"
    "primer-react    primer/react          4dca8fd23d53c4b5686ac9302d999750942f2590 npm"
    "openstatus      openstatusHQ/openstatus f85be34db187d5470517ea452233419f6024d30e pnpm"
    "hono-middleware honojs/middleware     38b5fd37d1cd6396a89a92093ff3f2081237242d pnpm"
    "elysia          elysiajs/elysia       80f63b9ec0d32f5ba85b2ec15c840347073e2dcd bun"
)

# ---------------------------------------------------------------------------
# Find fallow binary
# ---------------------------------------------------------------------------

if [[ -z "${FALLOW_BIN}" ]]; then
    if command -v fallow &>/dev/null; then
        FALLOW_BIN="fallow"
    else
        for candidate in \
            "${CARGO_TARGET_DIR:-${REPO_ROOT}/target}/release/fallow" \
            "${CARGO_TARGET_DIR:-${REPO_ROOT}/target}/debug/fallow"; do
            if [[ -x "${candidate}" ]]; then
                FALLOW_BIN="${candidate}"
                break
            fi
        done
    fi
fi

if [[ -z "${FALLOW_BIN}" ]]; then
    echo "Error: fallow binary not found. Build with 'cargo build' or pass --fallow-bin PATH" >&2
    exit 1
fi

# Resolve to absolute path
if [[ "${FALLOW_BIN}" != /* ]] && [[ "${FALLOW_BIN}" == */* ]]; then
    FALLOW_BIN="$(cd "$(dirname "${FALLOW_BIN}")" && pwd)/$(basename "${FALLOW_BIN}")"
fi

if ! "${FALLOW_BIN}" --version &>/dev/null; then
    echo "Error: fallow binary at '${FALLOW_BIN}' does not work" >&2
    exit 1
fi

if ! command -v npx &>/dev/null; then
    echo "Error: npx not found. Install Node.js to run knip" >&2
    exit 1
fi

# ---------------------------------------------------------------------------
# Timeout helper
# ---------------------------------------------------------------------------

timeout_cmd() {
    local secs="$1"; shift
    if command -v timeout &>/dev/null; then
        timeout "${secs}" "$@"
    elif command -v gtimeout &>/dev/null; then
        gtimeout "${secs}" "$@"
    else
        "$@"
    fi
}

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

is_commit_sha() {
    [[ "$1" =~ ^[0-9a-f]{40}$ ]]
}

clone_project() {
    local repo="$1" tag="$2" dest="$3"

    # A reused checkout must be at the pinned ref, or the run measures another
    # revision than the one it reports.
    if [[ -d "${dest}/.git" ]]; then
        local head pinned
        head="$(git -C "${dest}" rev-parse -q --verify HEAD 2>/dev/null || true)"
        if is_commit_sha "${tag}"; then
            pinned="${tag}"
        else
            pinned="$(git -C "${dest}" rev-parse -q --verify "refs/tags/${tag}^{commit}" 2>/dev/null || true)"
        fi
        if [[ -z "${head}" || "${head}" != "${pinned}" ]]; then
            echo "    Cached checkout ${dest} is not at ${tag}; remove it to clone again" >&2
            return 1
        fi
        echo "    Already cloned at ${tag}" >&2
        return 0
    fi

    # The cleanup below removes ${dest}, so ${dest} must not exist before the
    # clone. An existing path can hold files that this script did not write.
    if [[ -e "${dest}" || -L "${dest}" ]]; then
        echo "    ${dest} exists and is not a git clone; remove it to clone again" >&2
        return 1
    fi

    # `git clone --branch` does not accept a commit SHA.
    if is_commit_sha "${tag}"; then
        if git clone --depth 1 --filter=blob:none --no-checkout --single-branch \
            "https://github.com/${repo}.git" "${dest}" 2>/dev/null &&
            git -C "${dest}" fetch --depth 1 origin "${tag}" 2>/dev/null &&
            git -C "${dest}" checkout -q --detach "${tag}" 2>/dev/null; then
            return 0
        fi
        # A partial checkout would block the next run.
        rm -rf "${dest}"
        return 1
    fi

    git clone --depth 1 --branch "${tag}" --single-branch \
        "https://github.com/${repo}.git" "${dest}" 2>/dev/null
}

install_deps() {
    local dir="$1" pm="$2"

    if [[ -d "${dir}/node_modules" ]]; then
        return 0
    fi

    echo "    Installing dependencies (${pm})..." >&2
    local status=0
    if [[ "${pm}" == "pnpm" ]]; then
        (cd "${dir}" && pnpm install --no-frozen-lockfile --ignore-scripts >/dev/null 2>&1) || status=$?
    elif [[ "${pm}" == "bun" ]]; then
        (cd "${dir}" && bun install --ignore-scripts >/dev/null 2>&1) || status=$?
    else
        (cd "${dir}" && npm install --ignore-scripts --no-audit --no-fund >/dev/null 2>&1) || status=$?
    fi
    # A partial tree would pass the node_modules check of the next run.
    if [[ ${status} -ne 0 ]]; then
        rm -rf "${dir}/node_modules"
        return "${status}"
    fi
}

# Knip loads the config files of the project, and some of them print to stdout.
# Its JSON report is one line with an `issues` array, so keep the last such line.
# Other JSON lines are log output. An output of only `{}` is an empty report.
keep_json_report() {
    python3 - "$1" <<'PY'
import json
import sys

path = sys.argv[1]
with open(path) as f:
    output = f.read()
if output.strip() == "{}":
    sys.exit(0)
for line in reversed(output.splitlines()):
    for start in (0, line.find('{"issues"')):
        try:
            report = json.loads(line[start:]) if start >= 0 else None
        except ValueError:
            continue
        if isinstance(report, dict) and isinstance(report.get("issues"), list):
            with open(path, "w") as f:
                json.dump(report, f)
            sys.exit(0)
sys.exit(1)
PY
}

run_single_project() {
    local name="$1" dir="$2" out_dir="$3"
    local fallow_out="${out_dir}/${name}-fallow.json"
    local knip_out="${out_dir}/${name}-knip.json"
    local report_out="${out_dir}/${name}-report.json"

    # Run fallow
    echo "    Running fallow..." >&2
    local fallow_exit=0
    timeout_cmd "${TIMEOUT}" "${FALLOW_BIN}" dead-code --format json --root "${dir}" \
        > "${fallow_out}" 2>/dev/null || fallow_exit=$?

    if [[ ${fallow_exit} -eq 124 ]]; then
        echo "    fallow TIMEOUT" >&2
        return 1
    fi
    if [[ ${fallow_exit} -ge 2 ]]; then
        echo "    fallow ERROR (exit ${fallow_exit})" >&2
        return 1
    fi
    echo "    fallow done (exit ${fallow_exit})" >&2

    # Validate fallow output
    if ! python3 -c "import json; json.load(open('${fallow_out}'))" 2>/dev/null; then
        echo "    fallow output is not valid JSON" >&2
        return 1
    fi

    # Run knip
    echo "    Running knip..." >&2
    local knip_exit=0
    # npx refuses to start in a project whose `devEngines` names another package
    # manager. So npx starts in the output directory, and knip starts in the
    # project, where the config files of the project can resolve their imports.
    # shellcheck disable=SC2016 # The shell that npx starts expands KNIP_PROJECT.
    (KNIP_PROJECT="$(cd "${dir}" && pwd -P)" && export KNIP_PROJECT && cd "${out_dir}" &&
        timeout_cmd "${TIMEOUT}" npx --yes --package "knip@${KNIP_VERSION:-6.32.0}" \
        --call 'cd "${KNIP_PROJECT}" && knip --reporter json' \
        > "${knip_out}" 2>/dev/null) || knip_exit=$?

    if [[ ${knip_exit} -eq 124 ]]; then
        echo "    knip TIMEOUT" >&2
        return 1
    fi
    if [[ ${knip_exit} -ge 2 ]]; then
        echo "    knip ERROR (exit ${knip_exit})" >&2
        return 1
    fi
    echo "    knip done (exit ${knip_exit})" >&2

    # Validate knip output
    if ! keep_json_report "${knip_out}"; then
        echo "    knip output is not valid JSON" >&2
        return 1
    fi

    # Compare
    if ! python3 "${SCRIPT_DIR}/compare.py" "${fallow_out}" "${knip_out}" "${dir}" > "${report_out}"; then
        echo "    compare.py failed" >&2
        return 1
    fi
    return 0
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

echo "=== Conformance Test Suite ===" >&2
echo "Fallow:     ${FALLOW_BIN}" >&2
echo "Projects:   ${#PROJECTS[@]}" >&2
echo "Timeout:    ${TIMEOUT}s per tool" >&2
echo "" >&2

mkdir -p "${CLONE_DIR}"

TMPDIR_CONFORM="$(mktemp -d)"
trap 'rm -rf "${TMPDIR_CONFORM}"' EXIT

succeeded=0
failed=0
skipped_names=()

for entry in "${PROJECTS[@]}"; do
    name=$(echo "${entry}" | awk '{print $1}')
    repo=$(echo "${entry}" | awk '{print $2}')
    tag=$(echo "${entry}"  | awk '{print $3}')
    pm=$(echo "${entry}"   | awk '{print $4}')

    dest="${CLONE_DIR}/${name}"

    echo "--- [${name}] (${repo} @ ${tag}) ---" >&2

    # Clone
    if ! clone_project "${repo}" "${tag}" "${dest}"; then
        echo "    SKIP: clone failed" >&2
        skipped_names+=("${name}")
        failed=$((failed + 1))
        continue
    fi

    # Both tools must analyze the same complete dependency tree.
    if ! install_deps "${dest}" "${pm}"; then
        echo "    SKIP: dependency install failed" >&2
        skipped_names+=("${name}")
        failed=$((failed + 1))
        continue
    fi

    # Run conformance
    if run_single_project "${name}" "${dest}" "${TMPDIR_CONFORM}"; then
        succeeded=$((succeeded + 1))

        # Print per-project summary to stderr
        python3 -c "
import json, sys
with open('${TMPDIR_CONFORM}/${name}-report.json') as f:
    r = json.load(f)
s = r['summary']
print(f\"    Agreement: {s['agreement_pct']}% ({s['agreed']}/{s['agreed']+s['fallow_only']+s['knip_only']})\", file=sys.stderr)
" 2>/dev/null || true
    else
        echo "    SKIP: tool error" >&2
        skipped_names+=("${name}")
        failed=$((failed + 1))
    fi

    echo "" >&2
done

# ---------------------------------------------------------------------------
# Aggregate
# ---------------------------------------------------------------------------

echo "=== Summary ===" >&2
echo "Succeeded: ${succeeded}/${#PROJECTS[@]}" >&2
if [[ ${#skipped_names[@]} -gt 0 ]]; then
    echo "Skipped:   ${skipped_names[*]}" >&2
fi
echo "" >&2

if [[ ${succeeded} -eq 0 ]]; then
    echo "Error: no projects completed successfully" >&2
    exit 1
fi

# Aggregate per-project reports
python3 "${SCRIPT_DIR}/aggregate.py" "${TMPDIR_CONFORM}"
