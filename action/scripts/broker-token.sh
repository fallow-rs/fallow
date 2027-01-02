#!/usr/bin/env bash
# Mint a Fallow-branded GitHub App installation token from the Fallow token
# broker so PR comments, check runs, and reviews are authored by the Fallow app
# instead of github-actions. Fails safe: on any problem it emits branded=false,
# branded_pr=false, and branded_checks=false, and the action posts with the
# default GITHUB_TOKEN. Never exits non-zero, so a broker outage or a workflow
# without id-token permission never breaks the check.
#
# When the broker returns data.permissions, branded_pr and branded_checks
# reflect whether the token grants pull_requests: write and checks: write.
# An omitted or null permissions field grants both for compatibility with older
# brokers.
#
# The outcome also goes to $GITHUB_ENV as FALLOW_TOKEN_BRANDED and
# FALLOW_TOKEN_FALLBACK_REASON. When the run requests PR comment or review
# access, FALLOW_TOKEN_BRANDED records whether PR posting is branded, so the
# pull-request comment smoke test knows which author to expect. Otherwise it
# records whether any surface is branded. The reason is empty for a branded
# outcome, so a second run of the action in one job clears an earlier cause.
# A composite action exposes only its declared outputs, and this internal
# outcome is not one of them.
set -uo pipefail

record_outcome() {
  [ -n "${GITHUB_ENV:-}" ] || return 0
  {
    echo "FALLOW_TOKEN_BRANDED=$1"
    echo "FALLOW_TOKEN_FALLBACK_REASON=${2:-}"
  } >>"$GITHUB_ENV"
}

emit_fallback() {
  echo "fallow: posting unbranded via GITHUB_TOKEN ($1)" >&2
  fallback_quietly "$1"
}

fallback_quietly() {
  {
    echo "branded=false"
    echo "branded_pr=false"
    echo "branded_checks=false"
  } >>"$GITHUB_OUTPUT"
  record_outcome false "$1"
  exit 0
}

# A missing id-token permission is the normal state of a workflow that never
# asked for branded posting. Only an explicit `branded-token: true` names it,
# and no line asks the workflow for more permissions.
no_id_token() {
  if [ "${BRANDED_TOKEN:-auto}" = "true" ]; then
    emit_fallback "no id-token permission"
  fi
  fallback_quietly "no id-token permission"
}

is_https_url() {
  local LC_ALL=C
  [[ "$1" =~ ^https://[^[:space:][:cntrl:]]+$ ]]
}

case "${BRANDED_TOKEN:-auto}" in
  auto|true) ;;
  false) emit_fallback "branded token disabled" ;;
  *) emit_fallback "invalid branded-token setting" ;;
esac
[ -n "${ACTIONS_ID_TOKEN_REQUEST_URL:-}" ] || no_id_token
[ -n "${ACTIONS_ID_TOKEN_REQUEST_TOKEN:-}" ] || no_id_token
command -v jq >/dev/null 2>&1 || emit_fallback "jq unavailable"

broker="${BROKER_URL:-https://api.fallow.cloud}"
audience="fallow-ci"
sticky_comment=false
[ "${BROKER_STICKY_COMMENT:-false}" = "true" ] && sticky_comment=true

is_https_url "$ACTIONS_ID_TOKEN_REQUEST_URL" || emit_fallback "invalid OIDC request URL"
is_https_url "$broker" || emit_fallback "invalid broker URL"
# These characters can end the quoted header value in the curl config file.
case "$ACTIONS_ID_TOKEN_REQUEST_TOKEN" in
  *[[:cntrl:]]*|*\"*|*\\*) emit_fallback "invalid OIDC request token" ;;
esac

# The request token goes to curl in a private config file, because other
# processes on the runner can read the process argv.
_OIDC_CURL_CFG=""
trap 'if [ -n "${_OIDC_CURL_CFG:-}" ]; then rm -f -- "$_OIDC_CURL_CFG"; fi' EXIT
_OIDC_CURL_CFG=$(umask 077 && mktemp "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fallow-oidc.XXXXXX") || emit_fallback "unable to allocate curl config"
printf 'header = "Authorization: Bearer %s"\n' "$ACTIONS_ID_TOKEN_REQUEST_TOKEN" > "$_OIDC_CURL_CFG" \
  || emit_fallback "unable to write curl config"
oidc_json=$(curl -sf --max-time 10 --proto '=https' --tlsv1.2 --globoff \
  -K "$_OIDC_CURL_CFG" \
  -- "${ACTIONS_ID_TOKEN_REQUEST_URL}&audience=${audience}") || emit_fallback "OIDC request failed"
rm -f -- "$_OIDC_CURL_CFG"
_OIDC_CURL_CFG=""
oidc=$(printf '%s' "$oidc_json" | jq -r '.value // empty')
[ -n "$oidc" ] || emit_fallback "empty OIDC token"
case "$oidc" in
  *[[:cntrl:]]*) emit_fallback "malformed OIDC token" ;;
esac
echo "::add-mask::${oidc}"

# jq and curl read the OIDC token from stdin, so it is in no process argv.
resp=$(printf '%s' "$oidc" | jq -Rsc --argjson sticky "$sticky_comment" \
  '{token: ., stickyComment: $sticky}' |
  curl -sf --max-time 10 --proto '=https' --tlsv1.2 --globoff \
    -X POST -H 'content-type: application/json' --data @- \
    -- "${broker%/}/v1/ci/github-token") || emit_fallback "broker unavailable or declined"
token=$(printf '%s' "$resp" | jq -sr '
  if length == 1 and (.[0] | type == "object")
     and (.[0].data | type == "object")
     and (.[0].data.token | type == "string") then
    .[0].data.token
  else
    empty
  end
' 2>/dev/null) || token=""
[ -n "$token" ] || emit_fallback "broker returned no token"
case "$token" in
  *[[:cntrl:]]*) emit_fallback "broker returned a malformed token" ;;
esac
echo "::add-mask::${token}"

perms=$(printf '%s' "$resp" | jq -sr '
  if length != 1 then
    "false false"
  elif .[0].data.permissions == null then
    "true true"
  elif (.[0].data.permissions | type) == "object" then
    "\(.[0].data.permissions.pull_requests == "write") \(.[0].data.permissions.checks == "write")"
  else
    "false false"
  end
' 2>/dev/null) || perms="false false"
read -r branded_pr branded_checks <<< "$perms"
[ "$branded_pr" = "true" ] || branded_pr=false
[ "$branded_checks" = "true" ] || branded_checks=false

if [ "$branded_pr" != "true" ] && [ "$branded_checks" != "true" ]; then
  emit_fallback "broker granted no write permissions"
fi

{
  echo "token=${token}"
  echo "branded=true"
  echo "branded_pr=${branded_pr}"
  echo "branded_checks=${branded_checks}"
} >>"$GITHUB_OUTPUT"

if [ "$sticky_comment" = "true" ] && [ "$branded_pr" != "true" ]; then
  record_outcome false "broker did not grant pull_requests write"
else
  record_outcome true
fi

if [ "$branded_pr" = "true" ] && [ "$branded_checks" = "true" ]; then
  echo "fallow: posting as the Fallow app (branded)" >&2
elif [ "$branded_pr" = "true" ]; then
  echo "fallow: branded token covers PR comments and reviews" >&2
else
  echo "fallow: branded token covers check runs" >&2
fi
