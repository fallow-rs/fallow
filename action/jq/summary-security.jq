# Legacy renderer for fallow before 3.4.2. The action runs this file only when
# the binary has no `fallow report`. Do not add new finding kinds: the binaries
# that use this file do not emit them. Newer binaries render natively.

def plural(n; word): "\(n) \(word)\(if n == 1 then "" else "s" end)";
def rel_path:
  if startswith("/") then
    (split("/") | if length > 3 then .[-3:] | join("/") else join("/") end)
  else . end;
def path_line:
  "`\(.path | rel_path)\(if .line then ":\(.line)" else "" end)`";
# Mirrors markdown_table_code_span in the native renderer: code span whose
# fence grows past inner backticks, pipes escaped, line endings collapsed.
def code_cell:
  gsub("\r\n"; " ") | gsub("[\r\n]"; " ") | gsub("\\|"; "\\|")
  | ([scan("`+") | length] | max // 0) as $run
  | ("`" * ($run + 1)) as $fence
  | if startswith("`") or endswith("`")
       or (startswith(" ") and endswith(" ") and (gsub(" "; "") != ""))
    then "\($fence) \(.) \($fence)"
    else "\($fence)\(.)\($fence)"
    end;
def finding_count:
  if .gate then (.gate.new_count // 0)
  else (.summary.security_findings // ((.security_findings // []) | length))
  end;
def gate_line:
  if .gate then
    "\n\nSecurity gate: `\(.gate.mode)`, verdict: `\(.gate.verdict)`, matching candidates: **\(.gate.new_count // 0)**."
  else "" end;
def finding_rows:
  [(.security_findings // [])[:15][] |
    "| \(path_line) | \(.kind) | \(.severity // "unknown") | \((.candidate.sink.callee // "-") | code_cell) |"
  ];

finding_count as $count |
(.elapsed_ms // 0) as $elapsed |
"## Fallow Security\n\n" +
(if $count == 0 then
  "> [!NOTE]\n> **No security candidates matched** · \($elapsed)ms"
else
  "> [!WARNING]\n> **\(plural($count; "security candidate")) matched** · \($elapsed)ms"
end) +
gate_line +
(if ((.security_findings // []) | length) > 0 then
  "\n\n| Location | Kind | Severity | Sink |\n|:---------|:-----|:---------|:-----|\n" +
  (finding_rows | join("\n")) +
  (if ((.security_findings // []) | length) > 15 then "\n\n> \(((.security_findings // []) | length) - 15) more candidates in the full report" else "" end)
else "" end) +
"\n\nTreat these as candidates for verification, not confirmed vulnerabilities."
