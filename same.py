"""same.py <project>: byte-equal reports and exit codes of all builds; cold, first cached run and warm."""
import hashlib, os, re, shutil, subprocess, sys
project = sys.argv[1]; package = {"next.js": "next", "backstage": "@backstage/core-components"}[project]
BIN = {n: "/tmp/bin/" + n for n in ("old", "never", "u32", "revert")}
norm = lambda b: re.sub(rb'"elapsed_ms": ?[\d.]+', b"", re.sub(rb'"(analysis_run_id|run_id)": ?"[^"]*"', b"", b))
bad = 0
for args in (["project", "workspaces"], ["dead-code"], [], ["audit", "--base", "HEAD~10"], ["dead-code", "--format", "sarif"], ["dead-code", "--format", "codeclimate"], ["health"],
             ["dead-code", "--workspace", package], ["--workspace", package], ["health", "--workspace", package], ["dead-code", "--changed-workspaces", "HEAD~10"]):
    shutil.rmtree("/tmp/cache", ignore_errors=True)
    full = args + ([] if "--format" in args else ["--format", "json"]) + ["--quiet"]
    for state in ("cold", "first", "warm") if args != ["project", "workspaces"] else ("cold",):
        got, err = {}, b""
        for who, exe in BIN.items():
            env = dict(os.environ, FALLOW_TELEMETRY="0", FALLOW_UPDATE_CHECK="off", FALLOW_CACHE_DIR="/tmp/cache/" + who)
            done = subprocess.run([exe, *full, *(["--no-cache"] if state == "cold" and args[:1] != ["project"] else [])], cwd="/tmp/p", env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            out = norm(done.stdout); err = done.stderr
            got[who] = (done.returncode, len(out), hashlib.sha256(out).hexdigest()[:12])
        equal = len(set(got.values())) == 1 and got["old"][0] in (0, 1) and got["old"][1] > 200
        bad += not equal
        print("PARITY", project, " ".join(args) or "bare", state, "EQUAL" if equal else "DIFFERENT", got["old"] if equal else (got, err[-300:]), flush=True)
print("PARITY-RESULT", project, "bad", bad); sys.exit(bad != 0)
