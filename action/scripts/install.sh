#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=workflow-command.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/workflow-command.sh"

# Install fallow binary via npm, plus the exact-version fallow-type-aware
# sidecar when the project or the action opts into type-aware analysis.
# Optional env: FALLOW_VERSION, INPUT_ROOT, INPUT_CONFIG, INPUT_TYPE_AWARE,
# INPUT_CHECK_RUN, FALLOW_INSTALL_DRY_RUN, GITHUB_ENV, GITHUB_ACTION_PATH,
# GITHUB_ACTION_REF, RUNNER_TEMP, RUNNER_OS.

# Validate check-run before any network or broker step runs, so typos fail fast
# with exit 2 instead of silently skipping check publication later.
if [ -n "${INPUT_CHECK_RUN+set}" ]; then
  case "$INPUT_CHECK_RUN" in
    auto|true|false) ;;
    *)
      echo "::error::Invalid 'check-run' input. Use 'auto', 'true', or 'false'."
      exit 2
      ;;
  esac
fi

# Each optional variable gets its default here, so `set -u` fails on a typo in
# a name instead of on an input that the workflow did not set.
: "${FALLOW_VERSION:=}" "${INPUT_ROOT:=.}" "${INPUT_CONFIG:=}"
: "${INPUT_TYPE_AWARE:=}" "${FALLOW_INSTALL_DRY_RUN:=}" "${GITHUB_ENV:=}"
: "${GITHUB_ACTION_PATH:=}" "${GITHUB_ACTION_REF:=}" "${RUNNER_TEMP:=}"
: "${RUNNER_OS:=}"

trim() {
  local value="$1"
  value="${value#"${value%%[![:space:]]*}"}"
  value="${value%"${value##*[![:space:]]}"}"
  printf '%s' "$value"
}

is_safe_version_spec() {
  local spec
  spec="$(trim "$1")"
  if [ "$spec" = "latest" ]; then
    return 0
  fi
  local start_re='^[0-9xX*~^<>=]'
  local safe_re='^[0-9A-Za-z.*~^<>=| -]+$'
  # Accept semver versions and ranges, while rejecting protocols, paths, and
  # package aliases such as file:, link:, workspace:, git URLs, or /tmp/foo.
  [[ "$spec" =~ $start_re ]] &&
    [[ "$spec" =~ $safe_re ]] &&
    [[ ! "$spec" =~ : ]] &&
    [[ ! "$spec" =~ / ]] &&
    [[ ! "$spec" =~ [[:space:]]-[A-Za-z] ]]
}

SEMVER_RE='(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?(\+[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?'

is_exact_version() {
  local re="^${SEMVER_RE}$"
  [[ "$1" =~ $re ]]
}

# Parse `fallow --version` stdout: one version line from a native binary, or
# the version line plus the npm launcher's trailing `verified:` status line.
# Expects the raw output with a trailing `.` sentinel so trailing blank lines
# survive command substitution.
parse_fallow_version() {
  local raw="${1%.}" line
  local -a lines=()
  raw="${raw%$'\n'}"
  [ -n "$raw" ] || return 1
  while IFS= read -r line; do
    line="${line%$'\r'}"
    [[ "$line" == *[[:cntrl:]]* ]] && return 1
    lines+=("$line")
  done <<< "$raw"
  if [ "${#lines[@]}" -lt 1 ] || [ "${#lines[@]}" -gt 2 ]; then
    return 1
  fi
  local version_re="^fallow[[:space:]]+(${SEMVER_RE})$"
  if [[ ! "${lines[0]}" =~ $version_re ]]; then
    return 1
  fi
  installed_version="${lines[0]}"
  installed_semver="${BASH_REMATCH[1]}"
  installed_major="${BASH_REMATCH[2]}"
  installed_verified=""
  if [ "${#lines[@]}" -eq 2 ]; then
    local verified_re="^verified: (yes|skipped) \(.+\)(; fallow ${SEMVER_RE} (signed|unsigned \(predates 2\.77\.0\)))?$"
    if [[ ! "${lines[1]}" =~ $verified_re ]]; then
      return 1
    fi
    installed_verified="${lines[1]}"
  fi
}

CONFIG_SHOW_CAUSE=""

extract_config_show_cause() {
  local stdout_text="$1" err_file="$2"
  printf '%s' "$stdout_text" | node -e '
const fs = require("node:fs");
const errFile = process.argv[1] || "";
const stdout = fs.readFileSync(0, "utf8");
let cause = "";
try {
  const parsed = JSON.parse(stdout);
  if (parsed && typeof parsed === "object" && parsed.error === true && typeof parsed.message === "string") {
    cause = parsed.message;
  }
} catch {}
if (!cause && errFile) {
  try {
    cause = fs.readFileSync(errFile, "utf8");
  } catch {}
}
const cleaned = cause.replace(/[\x00-\x09\x0b-\x1f\x7f]/g, "").trim().slice(0, 2000);
process.stdout.write(cleaned);
' -- "$err_file"
}

resolved_type_aware_enabled() {
  local root="$1" explicit="$2" resolved="" err_file="" cleanup_err=false rc=0
  CONFIG_SHOW_CAUSE=""
  command -v fallow > /dev/null 2>&1 || return 2
  local args=(config show --root "$root" --quiet)
  [ -n "$explicit" ] && args+=(--config "$explicit")
  if err_file="$(mktemp "${RUNNER_TEMP:-/tmp}/fallow-config-show.XXXXXX" 2> /dev/null)"; then
    cleanup_err=true
  else
    err_file="/dev/null"
  fi
  resolved="$(fallow "${args[@]}" 2> "$err_file")" || rc=$?
  if [ "$rc" -ne 0 ]; then
    CONFIG_SHOW_CAUSE="$(extract_config_show_cause "$resolved" "$err_file" || true)"
    [ "$cleanup_err" = true ] && rm -f "$err_file"
    return 2
  fi
  [ "$cleanup_err" = true ] && rm -f "$err_file"
  printf '%s' "$resolved" | node -e '
let input = "";
process.stdin.on("data", (chunk) => { input += chunk; });
process.stdin.on("end", () => {
  let config;
  try {
    config = JSON.parse(input);
  } catch {
    process.exit(2);
  }
  const enabled = config?.typeAware?.enabled === true || config?.audit?.typeAware === true;
  process.exit(enabled ? 0 : 1);
});
'
}

auto_type_aware_enabled() {
  local status=0
  resolved_type_aware_enabled "$@" || status=$?
  case "$status" in
    0) return 0 ;;
    1) return 1 ;;
    *)
      if [ -n "$CONFIG_SHOW_CAUSE" ]; then
        echo "::error::Fallow cannot load the project config. $(escape_command_data "$CONFIG_SHOW_CAUSE")"
      else
        echo "::error::Fallow cannot load the project config. Run 'fallow config show' in the project to see the error."
      fi
      exit 2
      ;;
  esac
}

# The environment lines that point the fallow CLI at the sidecar. Windows
# cannot start the `.mjs` file as a program, so on Windows the CLI starts Node
# with the file as its script, as the npm wrapper of fallow does.
sidecar_env_lines() {
  local sidecar_bin="$1"
  if [ "$RUNNER_OS" = "Windows" ]; then
    local node_bin script
    node_bin="$(node -p 'process.execPath' | tr -d '\r\n')"
    script="$(cygpath -w "$sidecar_bin" 2> /dev/null || printf '%s' "$sidecar_bin")"
    script="$(printf '%s' "$script" | tr -d '\r\n')"
    printf 'FALLOW_TYPE_AWARE_BIN=%s\n' "$node_bin"
    printf 'FALLOW_TYPE_AWARE_SCRIPT=%s\n' "$script"
  else
    printf 'FALLOW_TYPE_AWARE_BIN=%s\n' "$sidecar_bin"
  fi
  # Marks the wiring as Action-provisioned so `type-aware status` reports
  # github-action instead of environment-override.
  printf 'FALLOW_TYPE_AWARE_BIN_SOURCE=github-action\n'
}

requested_version="$(trim "${FALLOW_VERSION:-}")"
root="${INPUT_ROOT:-.}"

# Force code config execution off before the first `fallow` invocation on
# untrusted workflow events (for example `pull_request_target`) so even
# `fallow config show` cannot execute fork code when the workflow sets
# `FALLOW_CODE_CONFIG=allow`.
case "${EVENT_NAME:-${GITHUB_EVENT_NAME:-}}" in
  ""|push|pull_request|workflow_dispatch|schedule|merge_group|dynamic) ;;
  *)
    export FALLOW_CODE_CONFIG=deny
    if [ -n "${GITHUB_ENV:-}" ]; then
      printf 'FALLOW_CODE_CONFIG=deny\n' >> "$GITHUB_ENV"
    fi
    ;;
esac
install_spec="${requested_version:-^4}"
version_source="the Action default (^4)"
if [ -n "$requested_version" ]; then
  version_source="the version input"
fi

if ! is_safe_version_spec "$install_spec"; then
  echo "::error::Invalid version specifier: $(escape_command_data "$install_spec"). Use 'latest' or a semver version/range like '4.1.0' or '^4.0.0'."
  exit 2
fi

if [ "$install_spec" = "latest" ]; then
  install_arg="fallow"
else
  install_arg="fallow@${install_spec}"
fi

# Sidecar provisioning decision. 'true' forces it, 'false' skips it, and
# 'auto' (default) reads the project's fallow config, so typeAware-enabled
# projects work in CI without extra workflow wiring (#2107).
type_aware_input="$(trim "${INPUT_TYPE_AWARE:-auto}")"
[ -n "$type_aware_input" ] || type_aware_input="auto"
case "${INPUT_COMMAND:-}:$type_aware_input" in
  security:true|security:auto|duplication:true|duplication:auto) type_aware_input=false ;;
esac
sidecar_wanted=false
case "$type_aware_input" in
  true)
    sidecar_wanted=true
    echo "::notice::Type-aware sidecar enabled via the action 'type-aware' input"
    ;;
  false)
    ;;
  auto)
    # The installed CLI resolves the config after the install below. The dry
    # run installs nothing, so it asks a fallow CLI on PATH, if any.
    if [ "${FALLOW_INSTALL_DRY_RUN:-}" = "true" ] \
      && command -v fallow >/dev/null 2>&1 && auto_type_aware_enabled "$root" "$(trim "${INPUT_CONFIG:-}")"; then
      sidecar_wanted=true
      echo "::notice::Type-aware sidecar enabled via the project fallow config"
    fi
    ;;
  *)
    echo "::error::Invalid 'type-aware' input: $(escape_command_data "$type_aware_input"). Use 'true', 'false', or 'auto'."
    exit 2
    ;;
esac

if [ "${FALLOW_INSTALL_DRY_RUN:-}" = "true" ]; then
  echo "DRY RUN: npm install -g --ignore-scripts ${install_arg}"
  if [ "$sidecar_wanted" = "true" ]; then
    if is_exact_version "$install_spec"; then
      echo "DRY RUN: npm install --prefix <tool-dir> --ignore-scripts fallow-type-aware@${install_spec}"
    else
      echo "DRY RUN: npm install --prefix <tool-dir> --ignore-scripts fallow-type-aware@<resolved CLI version>"
    fi
    sidecar_env_lines "<tool-dir>/node_modules/fallow-type-aware/fallow-type-aware.mjs" \
      | sed 's/^/DRY RUN: env /'
  fi
  exit 0
fi

npm install -g --ignore-scripts "$install_arg"

# Verify with code bundled in the checked-out Action, not code from the
# installed npm package. This keeps CI runners from executing untrusted package
# lifecycle scripts before the binary signature + digest checks complete.
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
action_root="${GITHUB_ACTION_PATH:-$(cd "$script_dir/../.." && pwd)}"
verify_script="$action_root/npm/fallow/scripts/verify-binary.js"
verify_runner="$action_root/action/scripts/verify-installed.mjs"
# npm on Windows can end the line with a carriage return.
global_root="$(npm root -g | tr -d '\r\n')"
global_fallow_root="$global_root/fallow"
if [ ! -f "$verify_script" ]; then
  echo "::error::Verifier script not found at $(escape_command_data "$verify_script"); cannot verify fallow binaries"
  exit 1
fi
if [ ! -f "$verify_runner" ]; then
  echo "::error::Verifier runner not found at $(escape_command_data "$verify_runner"); cannot verify fallow binaries"
  exit 1
fi

# The actually-installed CLI version, read from the global package manifest
# rather than `fallow --version` (which re-runs the lazy verify and would fail
# again on the same binary). Best-effort; used only for the failure context.
# Strip CR/LF before this value lands in a `::error::` workflow command: it is
# read from a manifest that may be tampered with (this context only renders on a
# verification FAILURE), and an embedded newline could otherwise inject a
# spoofed workflow command. `|| true` keeps the pipeline from tripping set -e.
# JSON.parse reads the manifest as data. `require` follows a symlink to a
# JavaScript file and runs it, and this line runs before the verification.
installed_fallow_version="$(node -p 'JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8")).version ?? ""' "${global_fallow_root}/package.json" 2>/dev/null | tr -d '\r\n' || true)"
[ -n "$installed_fallow_version" ] || installed_fallow_version="unknown"

if ACTION_VERIFY_SCRIPT="$verify_script" FALLOW_VERIFY_RESOLVE_FROM="$global_fallow_root" node "$verify_runner"; then
  :
else
  verify_status=$?
  if [ "$verify_status" -eq 124 ]; then
    exit "$verify_status"
  fi
  # The verifier above printed the version-aware fix (bump the pin for a
  # pre-signing version, or treat a missing signature on a signed-era package
  # as tampering). Add the locate-the-knob context: which version was installed
  # and from where, since the Action ref is a different knob from the CLI
  # version. Neutral wording so it stays correct for both failure causes.
  echo "::error::Verification ran against fallow $(escape_command_data "$installed_fallow_version"), installed from $(escape_command_data "$version_source"). The Action ref ($(escape_command_data "${GITHUB_ACTION_REF:-see your workflow}")) selects the Action code, not the CLI version. Apply the recommended fix in the verification error above."
  exit "$verify_status"
fi

# npm puts the fallow command in its global bin folder. Node from pnpm/setup
# does not put that folder on PATH, so later steps cannot find fallow (#5242).
# A different fallow earlier on PATH would run in place of the verified one,
# so the folder goes first on PATH when `fallow` resolves to another file.
# On Windows npm writes the command into the prefix folder itself.
if ! global_prefix="$(npm prefix -g)"; then
  echo "::error::npm prefix -g failed, so the action cannot find the fallow command that npm installed"
  exit 1
fi
global_prefix="$(printf '%s' "$global_prefix" | tr -d '\r\n')"
if [ "${RUNNER_OS:-}" = "Windows" ]; then
  global_bin="$global_prefix"
else
  global_bin="$global_prefix/bin"
fi
shell_bin="$(cygpath -u "$global_bin" 2> /dev/null || printf '%s' "$global_bin")"
if [ ! -f "$shell_bin/fallow" ]; then
  echo "::error::npm installed fallow $(escape_command_data "$installed_fallow_version"), but the npm global bin folder $(escape_command_data "$global_bin") does not contain a fallow command"
  exit 1
fi
if [ "$(command -v fallow 2> /dev/null || true)" != "$shell_bin/fallow" ]; then
  export PATH="${shell_bin}:${PATH}"
  if [ -n "${GITHUB_PATH:-}" ]; then
    printf '%s\n' "$global_bin" >> "$GITHUB_PATH"
  fi
  echo "::notice::Put the npm global bin folder $(escape_command_data "$global_bin") first on PATH, so later steps run the fallow that npm installed"
fi

if ! version_output="$(fallow --version; rc=$?; printf .; exit "$rc")" || ! parse_fallow_version "$version_output"; then
  echo "::error::Cannot read the installed Fallow version. Install Fallow 4."
  exit 2
fi
if [ "$installed_major" != 4 ]; then
  case "$installed_major" in
    0|1|2|3) ref=v3 ;;
    *) ref=v5 ;;
  esac
  echo "::error::Fallow Action v4 needs fallow 4.0.0 or later, found $(escape_command_data "$installed_semver"). Use fallow-rs/fallow@$ref or upgrade fallow."
  exit 2
fi
echo "Installed $installed_version"
if [ -n "$installed_verified" ]; then
  stop_token="$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')"
  echo "::stop-commands::${stop_token}"
  printf '%s\n' "$installed_verified"
  echo "::${stop_token}::"
fi

if [ "$type_aware_input" = "auto" ] \
  && auto_type_aware_enabled "$root" "$(trim "${INPUT_CONFIG:-}")"; then
  sidecar_wanted=true
  echo "::notice::Type-aware sidecar enabled via the project fallow config"
fi

if [ "$sidecar_wanted" = "true" ]; then
  # The exact-version-match contract: the sidecar must be the SAME version as
  # the CLI the action just resolved, or the native binary rejects it.
  sidecar_version="$installed_semver"
  if ! is_exact_version "$sidecar_version"; then
    sidecar_version="$installed_fallow_version"
  fi
  if ! is_exact_version "$sidecar_version"; then
    echo "::error::Cannot determine the installed fallow version, so the exact-version fallow-type-aware sidecar cannot be provisioned. Pin a fallow version with the version input."
    exit 1
  fi

  tool_dir="${RUNNER_TEMP:-$(mktemp -d)}/fallow-type-aware"
  mkdir -p "$tool_dir"
  if ! npm install --prefix "$tool_dir" --ignore-scripts "fallow-type-aware@${sidecar_version}"; then
    echo "::error::Failed to install fallow-type-aware@$(escape_command_data "$sidecar_version"). The sidecar must match the resolved CLI version exactly; check that this version exists on npm, or set the action input 'type-aware: false' to skip provisioning."
    exit 1
  fi

  sidecar_bin="$tool_dir/node_modules/fallow-type-aware/fallow-type-aware.mjs"
  if [ ! -f "$sidecar_bin" ]; then
    echo "::error::fallow-type-aware@$(escape_command_data "$sidecar_version") installed, but $(escape_command_data "$sidecar_bin") does not exist."
    exit 1
  fi
  # The path goes in as an argument: a Windows path such as D:\a\_temp holds
  # backslashes that a JavaScript string literal would read as escapes.
  sidecar_installed_version="$(node -p 'JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8")).version ?? ""' "${tool_dir}/node_modules/fallow-type-aware/package.json" 2>/dev/null | tr -d '\r\n' || true)"
  if [ "$sidecar_installed_version" != "$sidecar_version" ]; then
    echo "::error::Installed fallow-type-aware $(escape_command_data "${sidecar_installed_version:-unknown}"), expected $(escape_command_data "$sidecar_version"). The exact-version-match contract does not hold; aborting."
    exit 1
  fi

  if [ -n "${GITHUB_ENV:-}" ]; then
    sidecar_env_lines "$sidecar_bin" >> "$GITHUB_ENV"
  fi
  echo "Installed fallow-type-aware ${sidecar_version} sidecar at ${sidecar_bin}"
fi
