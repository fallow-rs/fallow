#!/usr/bin/env bash
# Append a memory and load sample to <file> until the process is stopped.
set -u
out="$1"
case "$(uname -s)" in
  Darwin)
    while :; do
      {
        echo "== $(date +%s)"
        sysctl -n vm.swapusage vm.loadavg
        vm_stat | grep -E 'free|active|wired|compress|Swap|Pageouts'
        memory_pressure -Q | tail -1
        ps -Ao rss,pcpu,comm -r | head -8
      } >> "$out" 2>&1
      sleep 30
    done
    ;;
  Linux)
    while :; do
      {
        echo "== $(date +%s)"
        grep -E '^(MemTotal|MemAvailable|SwapTotal|SwapFree):' /proc/meminfo
        grep -E '^(pswpin|pswpout|oom_kill) ' /proc/vmstat
        cat /proc/loadavg
        grep -lx 'Name:.rustc' /proc/[0-9]*/status 2>/dev/null | while read -r f; do
          echo "rustc $(awk '/^Vm(HWM|RSS|Swap):/ {printf "%s%s ", $1, $2}' "$f" 2>/dev/null)"
        done
      } >> "$out" 2>&1
      sleep 10
    done
    ;;
  *)
    exec typeperf '\Memory\Available MBytes' '\Memory\Pages/sec' '\Memory\Committed Bytes' \
      '\Paging File(_Total)\% Usage' '\Processor(_Total)\% Processor Time' -si 10 -o "$out" -f CSV -y
    ;;
esac
