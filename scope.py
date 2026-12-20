"""scope.py: instructions of `dead-code --workspace <package>` for the base and the head, one thread, cold and warm."""
import hashlib, json, os, re, shutil, statistics, subprocess, sys
project, package, rounds = os.environ["PROJECT"], os.environ["PACKAGE"], int(os.environ["ROUNDS"])
BIN = {n: "/tmp/bin/" + n for n in ("base", "head")}
norm = lambda b: re.sub(rb'"elapsed_ms": ?[\d.]+', b"", re.sub(rb'"(analysis_run_id|run_id)": ?"[^"]*"', b"", b))
def env(who): return dict(os.environ, FALLOW_TELEMETRY="0", FALLOW_UPDATE_CHECK="off", FALLOW_CACHE_DIR="/tmp/cache/" + who)
def args(scope, cold): return ["dead-code", *(["--workspace", package] if scope else []), "--format", "json", "--quiet", "--threads", "1", *(["--no-cache"] if cold else [])]
def digest(done): out = norm(done.stdout); return done.returncode, len(out), hashlib.sha256(out).hexdigest()
def plain(who, a): return subprocess.run([BIN[who], *a], cwd="/tmp/p", env=env(who), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
def count(who, a):
    if os.path.exists("/tmp/cg"): os.remove("/tmp/cg")
    done = subprocess.run(["valgrind", "--tool=cachegrind", "--cache-sim=no", "--cachegrind-out-file=/dev/null", "--log-file=/tmp/cg", BIN[who], *a], cwd="/tmp/p", env=env(who), stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    return int(re.search(r"I +refs: +([\d,]+)", open("/tmp/cg").read()).group(1).replace(",", "")), digest(done)
def findings(a):
    summary = json.loads(plain("head", a).stdout); return summary.get("total_issues", summary.get("summary", {}).get("total_issues"))
print("FINDINGS", project, "all", findings(args(False, True)), "selected", package, findings(args(True, True)), flush=True)
bad = 0
for state in ("cold", "warm"):
    a = args(True, state == "cold"); counts = {"base": [], "head": []}; seen = set()
    shutil.rmtree("/tmp/cache", ignore_errors=True)
    if state == "warm":
        for who in BIN: plain(who, a); plain(who, a)
    for number in range(rounds):
        for who in (("base", "head") if number % 2 == 0 else ("head", "base")):
            value, report = count(who, a); counts[who].append(value); seen.add(report)
            print("COUNT", project, state, number + 1, who, value, *report[:2], report[2][:12], flush=True)
    ok = len(seen) == 1 and next(iter(seen))[0] in (0, 1) and next(iter(seen))[1] > 200
    base, head = (statistics.median(counts[w]) for w in ("base", "head")); change = (head / base - 1) * 100
    spread = {w: (max(counts[w]) - min(counts[w])) / statistics.median(counts[w]) * 100 for w in counts}
    bad += not ok
    print(f"ROW {project} {state} base {base} head {head} change {change:+.3f}% spread base {spread['base']:.3f}% head {spread['head']:.3f}% rounds {rounds} reports {'EQUAL' if ok else 'DIFFERENT'} {'OK' if change <= 0.5 else 'ABOVE-LIMIT'}", flush=True)
sys.exit(bad != 0)
