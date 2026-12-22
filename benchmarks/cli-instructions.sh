#!/usr/bin/env bash
#
# Whole-binary instruction counts on pinned public projects.
#
# The CodSpeed exec harness runs the release binary under CPU simulation, so
# each (project, command, cache state) gets an instruction-based value that
# does not change with the machine load. The simulation rejects a measured
# process that starts a child process, so each benchmark must start none:
#   - `CI` is set (GitHub Actions sets it), so no impact identity probe runs.
#   - `FALLOW_SUGGESTIONS=off`, so no git probe runs for the next steps.
# `audit` is not in the list, because it reads the changeset with git. This script owns the corpus and the
# benchmark list. The `cli-instructions` and `walltime-cli` jobs of
# `.github/workflows/bench.yml` call it.
#
# Subcommands:
#   prepare   Clone the corpus at pinned commits, write the bench config and
#             fill the warm caches. Fails when a benchmark command does not
#             exit 0, because the exec harness rejects a non-zero exit.
#   config    Print the CodSpeed config (codspeed.yml) for the benchmarks.
#   commands  Print one benchmark per line: name, then the command.
#   check-reports
#             Check the reports that the walltime benchmarks wrote. Fails when
#             a report is missing, empty or not a fallow JSON report. Run it
#             after the measurement, with --walltime.
#
# Usage:
#   benchmarks/cli-instructions.sh prepare  --fallow-bin target/release/fallow
#   benchmarks/cli-instructions.sh config   --fallow-bin target/release/fallow > codspeed.yml
#
# Options:
#   --fallow-bin PATH   The fallow binary (required).
#   --work-dir DIR      Corpus and config directory (default: target/cli-instructions).
#   --walltime          Add the walltime-only benchmarks, and send the report
#                       of each benchmark to a file in WORK_DIR/reports. The
#                       `walltime-cli` job passes it to each subcommand.
#   --suite NAME        `ci` (default) or `challenge`. The challenge suite is
#                       cold `dead-code` on four projects of different sizes,
#                       with the default thread count of the CLI. It always
#                       measures walltime. No CI job runs it.
#   --base-bin PATH     For check-reports: run this fallow binary on each
#                       project too. Fails when a measured report differs from
#                       its report in more than the run time and the run ID.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

# name, GitHub repository, pinned commit. Public projects only. The commits
# are release tags. Change a commit only on purpose, because every value of
# that project moves with it.
PROJECTS=(
    "preact   preactjs/preact  055cc5b8c62326fbb0fcaccb9816504e82f121b8"
    "zod      colinhacks/zod   e30870369d5b8f31ff4d0130d4439fd997deb523"
    "vue-core vuejs/core       fdd863f617f98c3d41cb8b2401d8e550d8a44d34"
)

# The challenge suite, from about 500 to about 20,000 source files. The commits
# are the release tags of benchmarks/download-fixtures.mjs, except vue-core,
# which keeps the commit of the ci suite.
CHALLENGE_PROJECTS=(
    "vue-core vuejs/core       fdd863f617f98c3d41cb8b2401d8e550d8a44d34"
    "query    TanStack/query   4d8da1e29e97ad5b0c151822d4962849515b4478"
    "astro    withastro/astro  868892ba788369128a09ba7640f0364678190431"
    "next.js  vercel/next.js   ed7d2cef246dcb3e2955c018fd8b2027e0ff8eed"
)

# Commands per project.
COMMANDS=("dead-code")
# Commands that start a child process, so only the walltime job runs them.
# "bare" is the bare `fallow` run with no subcommand: dead code, duplication
# and health in one process. Health reads the git history for churn and the
# commit of its vital signs.
WALLTIME_COMMANDS=("bare")
CACHE_STATES=("cold" "warm")
# One thread keeps the instruction count stable: rayon splits work on steals.
# The CLI does not read RAYON_NUM_THREADS, so the flag is explicit.
THREAD_ARGS=(--threads 1)
# Shell code that runs before a walltime command.
WALLTIME_SETUP=""

# The measured run must start no child process. See the header.
export FALLOW_SUGGESTIONS=off

# "simulation" or "walltime".
MEASURE="simulation"
SUITE="ci"
FALLOW_BIN=""
BASE_BIN=""
WORK_DIR="${REPO_ROOT}/target/cli-instructions"

subcommand="${1:-}"
if [[ -z "${subcommand}" ]]; then
    echo "Usage: $0 prepare|config|commands|check-reports --fallow-bin PATH [--work-dir DIR] [--walltime] [--suite ci|challenge] [--base-bin PATH]" >&2
    exit 2
fi
shift

while [[ $# -gt 0 ]]; do
    case "$1" in
        --fallow-bin)   FALLOW_BIN="$2"; shift 2 ;;
        --fallow-bin=*) FALLOW_BIN="${1#*=}"; shift ;;
        --base-bin)     BASE_BIN="$2"; shift 2 ;;
        --base-bin=*)   BASE_BIN="${1#*=}"; shift ;;
        --work-dir)     WORK_DIR="$2"; shift 2 ;;
        --work-dir=*)   WORK_DIR="${1#*=}"; shift ;;
        --walltime)     MEASURE="walltime"; shift ;;
        --suite)        SUITE="$2"; shift 2 ;;
        --suite=*)      SUITE="${1#*=}"; shift ;;
        *) echo "Unknown argument: $1" >&2; exit 2 ;;
    esac
done

case "${SUITE}" in
    ci)
        if [[ "${MEASURE}" == "walltime" ]]; then
            COMMANDS+=("${WALLTIME_COMMANDS[@]}")
        fi
        ;;
    challenge)
        MEASURE="walltime"
        PROJECTS=("${CHALLENGE_PROJECTS[@]}")
        CACHE_STATES=("cold")
        THREAD_ARGS=()
        # The command sets the environment itself, because another harness can
        # start it. Without it, fallow starts git to find the next steps and
        # the project identity. See the header.
        WALLTIME_SETUP="export CI=true FALLOW_SUGGESTIONS=off; "
        ;;
    *) echo "Unknown suite: ${SUITE}" >&2; exit 2 ;;
esac

if [[ -z "${FALLOW_BIN}" ]]; then
    echo "Error: --fallow-bin is required" >&2
    exit 2
fi

absolute_path() {
    local path="$1"
    if [[ "${path}" != /* ]]; then
        path="$(pwd)/${path}"
    fi
    printf '%s\n' "${path}"
}

FALLOW_BIN="$(absolute_path "${FALLOW_BIN}")"
if [[ -n "${BASE_BIN}" ]]; then
    BASE_BIN="$(absolute_path "${BASE_BIN}")"
fi
WORK_DIR="$(absolute_path "${WORK_DIR}")"
CONFIG_FILE="${WORK_DIR}/fallow-bench.json"
REPORT_DIR="${WORK_DIR}/reports"

# Print the report file of one walltime benchmark.
report_file() {
    local project_dir="$1" command="$2" state="$3"
    printf '%s/%s-%s-%s.json\n' "${REPORT_DIR}" "$(basename "${project_dir}")" "${command}" "${state}"
}

# Set BENCH_ARGS to the argument list for one benchmark.
BENCH_ARGS=()
benchmark_args() {
    local project_dir="$1" command="$2" state="$3"
    BENCH_ARGS=("${FALLOW_BIN}")
    if [[ "${command}" != "bare" ]]; then
        BENCH_ARGS+=("${command}")
    fi
    # The "+" form keeps an empty array valid under `set -u` in bash 3.2.
    BENCH_ARGS+=(--quiet --format json ${THREAD_ARGS[@]+"${THREAD_ARGS[@]}"}
        --config "${CONFIG_FILE}" --root "${project_dir}")
    if [[ "${state}" == "cold" ]]; then
        BENCH_ARGS+=(--no-cache)
    fi
    # The CodSpeed runner reads the stdout of a benchmark in blocks of 1 KB and
    # scans the unfinished line again after each block. A JSON report is one
    # line, so a report of some MB fills the pipe, and the walltime then holds
    # the wait of fallow for that reader. A file has no reader to wait for.
    # `exec` replaces the shell, so the measured process is fallow. The
    # simulation does not count a wait, so its command stays without the shell.
    if [[ "${MEASURE}" == "walltime" ]]; then
        BENCH_ARGS=(sh -c "${WALLTIME_SETUP}"'report=$1; shift; exec "$@" > "$report"' sh
            "$(report_file "${project_dir}" "${command}" "${state}")" "${BENCH_ARGS[@]}")
    fi
}

# Print BENCH_ARGS as one shell-quoted line.
quoted_bench_args() {
    python3 -c 'import shlex, sys; print(shlex.join(sys.argv[1:]))' "${BENCH_ARGS[@]}"
}

# Call "$1 name project_dir command state" for each benchmark.
for_each_benchmark() {
    local callback="$1" entry name repo sha command state
    for entry in "${PROJECTS[@]}"; do
        read -r name repo sha <<< "${entry}"
        for command in "${COMMANDS[@]}"; do
            for state in "${CACHE_STATES[@]}"; do
                "${callback}" "cli ${name} ${command} (${state})" "${WORK_DIR}/${name}" "${command}" "${state}"
            done
        done
    done
}

clone_project() {
    local name="$1" repo="$2" sha="$3"
    local dest="${WORK_DIR}/${name}"
    if [[ "$(git -C "${dest}" rev-parse HEAD 2>/dev/null || true)" != "${sha}" ]]; then
        rm -rf "${dest}"
        git init -q "${dest}"
        git -C "${dest}" fetch -q --depth 1 "https://github.com/${repo}.git" "${sha}"
        git -C "${dest}" -c advice.detachedHead=false checkout -q FETCH_HEAD
    fi
    # Start each prepare from the pinned contents and an empty cache.
    git -C "${dest}" reset -q --hard
    git -C "${dest}" clean -q -fdx
}

# The default config makes error-severity findings exit 1, and the exec
# harness rejects a non-zero exit. The bench config keeps every default and
# only turns each "error" rule into "warn", so the analysis work is the same.
write_bench_config() {
    "${FALLOW_BIN}" schema config | python3 -c '
import json, sys
rules = json.load(sys.stdin)["properties"]["rules"]["default"]
warned = {rule: "warn" for rule, severity in rules.items() if severity == "error"}
print(json.dumps({"rules": warned}, indent=2, sort_keys=True))
' > "${CONFIG_FILE}"
}

run_checked() {
    local name="$1" project_dir="$2" command="$3" state="$4"
    benchmark_args "${project_dir}" "${command}" "${state}"
    if ! "${BENCH_ARGS[@]}" > /dev/null; then
        echo "Error: '${name}' did not exit 0; the exec harness would reject it" >&2
        return 1
    fi
    if [[ "${MEASURE}" == "walltime" ]]; then
        check_report "$@"
        # `check-reports` must see only the reports of the measured runs.
        rm -f "$(report_file "${project_dir}" "${command}" "${state}")"
    else
        echo "  ok: ${name}" >&2
    fi
}

# Fail when the report file of one benchmark is not a fallow JSON report of
# its command. The output gives the time that fallow measured itself. A
# walltime that is much longer shows a delay outside the analysis.
check_report() {
    local name="$1" project_dir="$2" command="$3" state="$4" kind
    kind="${command}"
    if [[ "${command}" == "bare" ]]; then
        kind="combined"
    fi
    python3 - "${name}" "$(report_file "${project_dir}" "${command}" "${state}")" "${kind}" >&2 <<'PYTHON'
import json, sys
name, path, kind = sys.argv[1:]

def reject_constant(constant):
    raise ValueError(f"{constant} is not valid JSON")

try:
    with open(path, "rb") as file:
        content = file.read()
    report = json.loads(content, parse_constant=reject_constant)
    elapsed = report["elapsed_ms"]
    if report["kind"] != kind:
        raise ValueError(f"kind is {report['kind']!r}, expected {kind!r}")
    if type(elapsed) is not int or elapsed < 0:
        raise ValueError(f"elapsed_ms is {elapsed!r}, expected a whole number")
except (OSError, ValueError, KeyError, TypeError) as error:
    sys.exit(f"Error: '{name}' wrote no valid report to {path}: {error!r}")
print(f"  ok: {name}, {len(content)} bytes, elapsed_ms {elapsed}")
PYTHON
}

cmd_prepare() {
    local entry name repo sha
    mkdir -p "${WORK_DIR}"
    if [[ "${MEASURE}" == "walltime" ]]; then
        mkdir -p "${REPORT_DIR}"
    fi
    write_bench_config
    for entry in "${PROJECTS[@]}"; do
        read -r name repo sha <<< "${entry}"
        echo "Cloning ${name} at ${sha}" >&2
        clone_project "${name}" "${repo}" "${sha}"
    done
    # The warm benchmarks run after this, so this run fills their caches. Each
    # cold run uses --no-cache and does not read or change them.
    for_each_benchmark run_checked
}

# Fail when the measured report differs from the report of BASE_BIN. A binary
# that skips work only in the measured run fails here.
check_against_base() {
    local name="$1" project_dir="$2" command="$3" state="$4" base_report
    base_report="$(mktemp)"
    # The base run must not replace the measured report.
    (
        REPORT_DIR="$(mktemp -d)"
        FALLOW_BIN="${BASE_BIN}"
        benchmark_args "${project_dir}" "${command}" "${state}"
        "${BENCH_ARGS[@]}"
        mv "$(report_file "${project_dir}" "${command}" "${state}")" "${base_report}"
        rmdir "${REPORT_DIR}"
    )
    python3 - "${name}" "$(report_file "${project_dir}" "${command}" "${state}")" "${base_report}" >&2 <<'PYTHON'
import json, sys
name, measured, base = sys.argv[1:]

def read(path):
    with open(path, "rb") as file:
        report = json.load(file)
    del report["elapsed_ms"]
    report.get("_meta", {}).get("telemetry", {}).pop("analysis_run_id", None)
    return report

if read(measured) != read(base):
    sys.exit(f"Error: '{name}' reported other results than the base binary: {measured}, {base}")
print(f"  same results as the base binary: {name}")
PYTHON
    rm -f "${base_report}"
}

cmd_check_reports() {
    if [[ "${MEASURE}" != "walltime" ]]; then
        echo "Error: check-reports needs --walltime; the simulation writes no report files" >&2
        exit 2
    fi
    for_each_benchmark check_report
    if [[ -n "${BASE_BIN}" ]]; then
        for_each_benchmark check_against_base
    fi
}

print_config_entry() {
    local name="$1" project_dir="$2" command="$3" state="$4"
    benchmark_args "${project_dir}" "${command}" "${state}"
    printf '  - name: %s\n    exec: %s\n' \
        "$(python3 -c 'import json, sys; print(json.dumps(sys.argv[1]))' "${name}")" \
        "$(python3 -c 'import json, sys; print(json.dumps(sys.argv[1]))' "$(quoted_bench_args)")"
}

cmd_config() {
    echo "# Generated by benchmarks/cli-instructions.sh config. Do not edit."
    echo "benchmarks:"
    for_each_benchmark print_config_entry
}

print_command() {
    local name="$1" project_dir="$2" command="$3" state="$4"
    benchmark_args "${project_dir}" "${command}" "${state}"
    printf '%s\t%s\n' "${name}" "$(quoted_bench_args)"
}

cmd_commands() {
    for_each_benchmark print_command
}

case "${subcommand}" in
    prepare)  cmd_prepare ;;
    config)   cmd_config ;;
    commands) cmd_commands ;;
    check-reports) cmd_check_reports ;;
    *) echo "Unknown subcommand: ${subcommand}" >&2; exit 2 ;;
esac
