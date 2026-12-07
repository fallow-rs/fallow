#!/usr/bin/env bash

# Escapes a workflow command message, so a newline or a percent sign in an
# error message cannot end the command or start a new one.
escape_command_data() {
  local value=$1
  value=${value//'%'/'%25'}
  value=${value//$'\r'/'%0D'}
  value=${value//$'\n'/'%0A'}
  printf '%s' "$value"
}

# Prints each line of the given files with a `fallow: ` prefix while the
# runner ignores workflow commands. A prefix alone is not enough: the runner
# also splits a line at a bare CR and finds a legacy `##[command]` anywhere in
# a line. The stop token is random, so the replayed text cannot end the pause.
replay_without_commands() {
  local token file line
  token=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
  echo "::stop-commands::${token}"
  for file in "$@"; do
    [ -s "$file" ] || continue
    while IFS= read -r line || [ -n "$line" ]; do
      printf 'fallow: %s\n' "$line"
    done < "$file"
  done
  echo "::${token}::"
}
