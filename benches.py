"""benches.py: user instructions of each benchmarked call, one thread, all variants on this machine in turn."""
import glob, json, os, re, shutil, statistics, subprocess
from variant import VARIANTS, apply
package, target, only = os.environ["PACKAGE"], os.environ["TARGET"], os.environ["ONLY"]
runs, rounds = os.environ["RUNS"], int(os.environ["ROUNDS"])
shard, shards = map(int, os.environ["SHARD"].split("/"))
here = os.path.dirname(os.path.abspath(__file__))
bench = {"fallow-core": "crates/core"}.get(package, "crates/benchmarks") + f"/benches/{target}.rs"
os.umask(0o022)
os.makedirs("/tmp/bin", exist_ok=True)
os.makedirs("/tmp/prof", exist_ok=True)
sh = lambda *a, **k: subprocess.run(a, check=True, **k)
cases = None
for name, (sha, _) in VARIANTS.items():
    sh("git", "checkout", "-q", "--force", sha)
    apply(name)
    print("VARIANT", name, subprocess.run(["git", "diff", "-U0", "Cargo.toml"], stdout=subprocess.PIPE, text=True).stdout.count("\n+"), flush=True)
    text = open(bench).read()
    found = []
    for fn, body in re.findall(r"^fn (\w+)\(c: &mut Criterion\) \{\n(.*?)^\}", text, re.M | re.S):
        found += [(fn, b) for b in re.findall(r'bench_function\(\s*"([^"]+)"', body)]
    cases = found if cases is None else [c for c in cases if c in found]
    text, n = re.subn(r"^use criterion::\{[^}]*\};\n", lambda _: open(here + "/shim.rs").read(), text, flags=re.M)
    assert n == 1
    open(bench, "w").write(text)
    out = sh("cargo", "bench", "--locked", "-p", package, "--bench", target, "--no-run", "--message-format=json",
             stdout=subprocess.PIPE, text=True, env=dict(os.environ, CARGO_PROFILE_BENCH_STRIP="none")).stdout
    exe = [m["executable"] for m in map(json.loads, out.splitlines()) if m.get("executable") and m["target"]["name"] == target]
    shutil.copy(exe[-1], "/tmp/bin/" + name)
cases = [c for c in cases if re.search(only, c[1])][shard::shards]
print("BENCHES", len(cases), [b for _, b in cases], flush=True)
medians = {}
for number in range(1, rounds + 1):
    for fn, case in cases:
        order = list(VARIANTS)
        for name in order[number % len(order):] + order[:number % len(order)]:
            shutil.rmtree("/tmp/o", ignore_errors=True)
            os.makedirs("/tmp/o")
            done = subprocess.run(["valgrind", "--tool=callgrind", "--callgrind-out-file=/tmp/o/c", "/tmp/bin/" + name], cwd="/tmp/o",
                                  env=dict(os.environ, RAYON_NUM_THREADS="1", FALLOW_TELEMETRY="0", CALL_RUNS=runs, CALL_FN=fn, CALL_ONLY=case),
                                  stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
            if done.returncode:
                print("FAILED", case, name, done.stderr[-600:], flush=True)
            calls = []
            for path in glob.glob("/tmp/o/c.*"):
                text = open(path, errors="replace").read()
                if "Client Request: call" in text:
                    total = re.search(r"^(?:totals|summary): (\d+)", text, re.M)
                    calls.append((int(path.rsplit(".", 1)[1]), int(total[1])))
            calls = sorted(calls)[5:]
            if not calls:
                print("EMPTY", case, name, sorted(os.listdir("/tmp/o"))[:5], flush=True)
                continue
            if number == 1:
                shutil.copy(f"/tmp/o/c.{calls[-1][0]}", f"/tmp/prof/{case}.{name}")
            counts = [c for _, c in calls]
            medians.setdefault((case, name), []).append(statistics.median(counts))
            print("CALL", case, "round", number, name, "n", len(counts), "median", int(medians[case, name][-1]), "min", min(counts), "max", max(counts), flush=True)
for _, case in cases:
    base = medians.get((case, "old"))
    for name in VARIANTS:
        got = medians.get((case, name))
        if base and got:
            print("SUMMARY", case, name, "M", " ".join(f"{m / 1e6:.4f}" for m in sorted(got)),
                  f"to old {(statistics.median(got) / statistics.median(base) - 1) * 100:+.2f}%", flush=True)
