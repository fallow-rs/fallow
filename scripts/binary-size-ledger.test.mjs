import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  bloat,
  combine,
  compare,
  groupReport,
  llvmTools,
  machSections,
  machSymbols,
  parseCrates,
  parseSections,
  parseSymbols,
  payloads,
  record,
  sectionSizes,
  sizeTargetDir,
} from "./binary-size-ledger.mjs";

test("size addresses are decimal and nm keeps the largest alias in either order", () => {
  const sections = parseSections(
    "fallow  :\nsection size addr\n.text 240 4096\n.rodata 16385 8192\nTotal 16625",
  );
  assert.deepEqual(sections[".rodata"], { address: 8192, size: 16385 });
  const rows = parseSymbols(`00001000 000a t short
00001000 001f T largest
00001000 000c T other
00002000 4001 r TABLE`);
  assert.equal(rows.length, 2);
  assert.deepEqual(rows[1], { address: 4096, size: 31, name: "largest" });
  assert.throws(() => parseSymbols("no symbols"));
});

test("Mach-O resolves both constant sections and bounds the last symbol in each", () => {
  const sections = machSections(`Section
  sectname __const
   segname __TEXT
      addr 0x1000
      size 0x18
    offset 0
Section
  sectname __const
   segname __DATA_CONST
      addr 0x2000
      size 0x7`);
  assert.equal(sections["__TEXT,__const"].size, 24);
  assert.equal(sections["__DATA_CONST,__const"].size, 7);
  const rows = machSymbols("1000 t foo\n100a T bar\n2000 r baz", sections);
  assert.deepEqual(
    rows.map((row) => row.size),
    [14, 10, 7],
  );
});

test("keep small workspace crates outside the first sixty dependencies", () => {
  const crates = Array.from({ length: 63 }, (_, i) => ({ name: "dep" + i, size: 100 - i }));
  crates.push({ name: "fallow_cli", size: 2 }, { name: "fallow_config", size: 1 });
  const rows = parseCrates(JSON.stringify({ crates }));
  assert.equal(rows.length, 62);
  assert.equal(rows.at(-1).name, "fallow_config");
  assert.throws(() => parseCrates('{"crates":[]}'));
});

const examples = {
  clapDerive: [
    "<fallow_cli::DuplicationArgs as clap_builder::derive::Args>::augment_args",
    "augment_args_extra",
  ],
  clapRuntime: ["clap_builder::command::Command::build", "clap_builders::command"],
  audit: ["fallow_engine::audit_run::run", "fallow_engine::auditor::run"],
  results: [
    "<fallow_types::AnalysisResults as core::clone::Clone>::clone",
    "OtherAnalysisResults as core::clone::Clone",
  ],
  sort: ["core::slice::sort::stable::merge", "core::slice::sorter::merge"],
  serde: ["serde_core::de::Deserialize", "serde_core::decode::Value"],
  plugins: ["fallow_core::plugins::jest", "fallow_core::plugins_test::jest"],
  mutation: ["fallow_engine::mutation::plan::build_staged", "fallow_engine::mutations::plan"],
  css: ["cssparser_color::parse", "other_cssparser_color::parse"],
  typeAware: ["fallow_type_aware::run", "fallow_type_awareness::run"],
  similar: ["fallow_cli::similar_code_cli::run", "fallow_cli::similar_code_client::run"],
  setup: ["fallow_cli::init::write", "fallow_cli::initialize::write"],
  ruleDocs: ["fallow_output::explain::rule", "fallow_output::explainer::rule"],
  skills: ["fallow_output::released_skills::read", "fallow_output::unreleased_skills::read"],
  impact: ["fallow_cli::cli_impact::dispatch_impact", "fallow_cli::impactful::run"],
};

function report(names, rodata = []) {
  return groupReport(
    names.map((name, address) => ({ name, address, size: 10 })),
    rodata,
    { skills: 0, ruleDocs: 0 },
    { address: 0, size: 2048 },
  );
}
test("each named group accepts the intended path and rejects a similar name", () => {
  for (const [group, [hit, miss]] of Object.entries(examples)) {
    assert.equal(report([hit]).groups[group], 10, hit);
    assert.equal(report([miss]).groups[group], 0, miss);
  }
  const rows = report(
    [
      "fallow_output::mutation::summary",
      "fallow_mutation_runner::run",
      "fallow_cli::nested::impact::run",
      "Parser::get_matches_from",
      "clap_builder::derive::Args::augment_args",
      "fallow_engine::diff_risk::run",
      "fallow_types::identity::visit_families",
      "fallow_similar::run",
    ],
    [
      { name: "LARGE", size: 16385 },
      { name: "SMALL", size: 16384 },
    ],
  );
  assert.equal(rows.groups.mutation, 20);
  for (const key of ["impact", "clapRuntime", "clapDerive", "audit", "results", "similar"])
    assert.equal(rows.groups[key], 10, key);
  assert.equal(rows.groups.embeddedData, 16385);
  assert.equal(rows.largest.embeddedData[0].name, "LARGE");
  assert.equal(rows.estimates.allCuts.text, 80);
});

test("payloads count distinct compressed files and embedded rule strings", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "ledger-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const root = join(dir, "build/pkg/out/embedded-skill/fallow");
  mkdirSync(root, { recursive: true });
  for (const file of ["a.gz", "b.gz"]) writeFileSync(join(root, file), "packed");
  writeFileSync(join(root, "missing.gz"), "absent");
  const doc = "This is a full rule explanation.";
  writeFileSync(
    join(dir, "rules.rs"),
    `full: "${doc}"\nfull: "${doc}"\nfull: "This literal is absent from the file."`,
  );
  writeFileSync(join(dir, "tests.rs"), 'full: "This text only appears in tests."');
  const data = payloads(Buffer.from("packed" + doc + "This text only appears in tests."), dir, dir);
  assert.equal(data.skills, 6);
  assert.equal(data.ruleDocs, Buffer.byteLength(doc));
  assert.equal(data.largestSkills.length, 1);
  assert.throws(() => payloads(Buffer.from("empty"), dir, dir), /No embedded skill/u);
});

const baseline = {
  minimal: { stripped: 10000, groups: { audit: 7, sort: 3 } },
  default: { stripped: 13000, groups: { audit: 8, sort: 4 } },
};

test("one page passes and one more byte fails on either stripped build", () => {
  for (const build of ["minimal", "default"]) {
    const current = structuredClone(baseline);
    current[build].stripped += 4096;
    const passed = compare(current, baseline);
    assert.deepEqual(passed.failures, []);
    assert.equal(passed.exitCode, 0);
    current[build].stripped++;
    const failed = compare(current, baseline);
    assert.equal(failed.failures.length, 1);
    assert.equal(failed.exitCode, 1);
    assert.match(failed.report, /minimal stripped[\s\S]*default stripped/u);
    const budget = structuredClone(baseline);
    budget[build].stripped -= 4097;
    assert.equal(compare(baseline, budget).failures.length, 1);
  }
});

test("group growth is marked in descending delta order and missing groups are errors", () => {
  const current = structuredClone(baseline);
  current.minimal.groups.sort += 5;
  const { failures, report: table } = compare(current, baseline);
  assert.deepEqual(failures, []);
  assert.match(table, /sort \| 3 \| 8 \| \+5 growth[^\n]*\n\| audit/u);
  delete current.minimal.groups.audit;
  assert.throws(() => compare(current, baseline), /Invalid bytes for minimal.audit/u);
});

test("write preserves budgets unless update-budgets is set", () => {
  const ledger = { linux: { budget: baseline }, notes: ["fixture"] };
  const current = structuredClone(baseline);
  current.minimal.groups.audit++;
  const source = { image: "example" };
  const preserved = record(ledger, "linux", current, source, false);
  assert.equal(preserved.linux.measurement.minimal.groups.audit, 8);
  assert.equal(preserved.linux.budget.minimal.groups.audit, 7);
  const refreshed = record(ledger, "linux", current, source, true);
  assert.deepEqual(refreshed.linux.budget, current);
  assert.deepEqual(refreshed.linux.source, source);
  assert.deepEqual(refreshed.notes, ledger.notes);
});

test("incomplete or malformed tool output fails before budget comparison", () => {
  const output = ".text 1 0\n.rodata 1 1\n.data.rel.ro 1 2\n.eh_frame 1 3\n.gcc_except_table 1 4";
  assert.equal(sectionSizes(parseSections(output))[".eh_frame"], 1);
  for (const line of output.split("\n")) {
    assert.throws(
      () => sectionSizes(parseSections(output.replace(line, ""))),
      /Missing or invalid section/u,
    );
  }
  assert.throws(() => parseSymbols("malformed"), /No sized symbols/u);
  assert.throws(() => parseCrates("{"), SyntaxError);
});

test("two parts must describe the same build and include every section", () => {
  const parts = {};
  for (const [build, row] of Object.entries(baseline)) {
    parts[build] = {
      build,
      source: {
        commit: "abc",
        target:
          process.platform === "darwin" ? "aarch64-apple-darwin" : "x86_64-unknown-linux-musl",
        profile: "release-debug",
        pgo: false,
        image: "v1",
        debug: "full",
      },
      measurement: {
        ...row,
        groups: groupReport([], [], {}, { address: 0, size: 1 }).groups,
        unstripped: 20000,
        sections: {
          ".text": 1,
          ".rodata": 2,
          ".data.rel.ro": 3,
          ".eh_frame": 4,
          ".gcc_except_table": 5,
        },
      },
    };
  }
  assert.equal(combine(parts, "abc").measurement.default.stripped, 13000);
  assert.throws(() => combine(parts, "def"), /Inconsistent/u);
  parts.default.source.debug = "none";
  assert.throws(() => combine(parts, "abc"), /Inconsistent/u);
  parts.default.source.debug = "full";
  delete parts.default.measurement.sections[".text"];
  assert.throws(() => combine(parts, "abc"), /Invalid default/u);
});

test("the size build has its own folder below the default and a set target folder", () => {
  assert.equal(sizeTargetDir("target"), join("target", "binary-size"));
  assert.equal(sizeTargetDir("/build"), join("/build", "binary-size"));
});

const sizeTarget =
  process.platform === "darwin" ? "aarch64-apple-darwin" : "x86_64-unknown-linux-musl";

// The fake archive is a text file that holds the content of its one object.
function fakeTools(t) {
  const dir = mkdtempSync(join(tmpdir(), "fallow-size-wrapper-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const bin = join(dir, "bin");
  mkdirSync(bin);
  const script = (name, body) =>
    writeFileSync(join(bin, name), "#!/bin/sh\n" + body, { mode: 0o755 });
  script("llvm-ar", 'case "$1" in x) cp "$2" demo.rcgu.o ;; r) cp "$3" "$2" ;; esac\n');
  script("opt", '[ "$1" = --strip-debug ] && sed "s/ debug//" "$2" > "$4"\n');
  return { dir, bin, script };
}

test("the compiler wrapper strips debug information only from the LTO bitcode of libraries", (t) => {
  const { dir, bin, script } = fakeTools(t);
  assert.equal(llvmTools(join(dir, "lib")), bin);
  assert.throws(() => llvmTools(join(dir, "other", "lib")), /rustup component add llvm-tools/u);
  script("rustc", 'printf "code debug" > "$OUT/libdemo-1a.rlib"\nexit "${STATUS:-0}"\n');
  const wrapper = fileURLToPath(new URL("size-rustc-wrapper.sh", import.meta.url));
  const stripped = join(dir, "stripped");
  const compile = (args, status = "0") => {
    writeFileSync(stripped, "");
    const result = spawnSync(wrapper, [join(bin, "rustc"), ...args], {
      env: {
        ...process.env,
        FALLOW_SIZE_LLVM_BIN: bin,
        FALLOW_SIZE_STRIPPED: stripped,
        OUT: dir,
        STATUS: status,
      },
      encoding: "utf8",
    });
    const library = readFileSync(join(dir, "libdemo-1a.rlib"), "utf8");
    return [result.status, library, readFileSync(stripped, "utf8")];
  };
  const separate = (type, ...flags) => {
    const args = ["--crate-name", "demo", "--crate-type", type, ...flags];
    return args.concat("-C", "extra-filename=-1a", "--out-dir", dir);
  };
  const lto = ["-C", "linker-plugin-lto"];
  assert.deepEqual(compile(separate("lib", ...lto)), [0, "code", "demo\n"]);
  assert.deepEqual(compile(separate("lib", ...lto), "7"), [7, "code debug", ""]);
  assert.deepEqual(compile(separate("lib")), [0, "code debug", ""]);
  assert.deepEqual(compile(separate("bin", ...lto)), [0, "code debug", ""]);

  const joined = (type) => [
    "--crate-name=demo",
    `--crate-type=${type}`,
    "-Clinker-plugin-lto",
    "-Cextra-filename=-1a",
    `--out-dir=${dir}`,
  ];
  assert.deepEqual(compile(joined("lib")), [0, "code", "demo\n"]);
  assert.deepEqual(compile(joined("rlib")), [0, "code", "demo\n"]);
  assert.deepEqual(compile(joined("bin")), [0, "code debug", ""]);
});

test("the measurement fails when Cargo compiles libraries and the wrapper strips none", (t) => {
  const { dir, bin, script } = fakeTools(t);
  const library = join(dir, sizeTarget, "libdemo-1a.rlib");
  mkdirSync(join(dir, sizeTarget));
  script(
    "rustc",
    `if [ "$1" = --print ]; then echo "${dir}/lib"; else printf "code debug" > "${library}"; fi\n`,
  );
  // cargo-bloat 0.12.1 ignores the result of its first build. Its second build
  // reports each library of the first build as fresh.
  script(
    "cargo-bloat",
    "cargo build --bin=demo\ncargo build --message-format=json --bin=demo > /dev/null && echo report\n",
  );
  script(
    "cargo",
    `echo build >> "$CALLS"
case "$*" in *--message-format=json\\ *) exit 0 ;; *--message-format=*) echo "$MESSAGE" ;; esac
if [ -n "$RUSTC_ARGS" ]; then "$RUSTC_WRAPPER" rustc $RUSTC_ARGS; fi
exit "$STATUS"
`,
  );
  const artifact = (fresh, file = library) =>
    JSON.stringify({ reason: "compiler-artifact", fresh, filenames: [file] });
  const calls = join(dir, "calls");
  const build = (args, message, status = "0") => {
    writeFileSync(calls, "");
    const env = {
      PATH: `${bin}:${process.env.PATH}`,
      CALLS: calls,
      RUSTC_ARGS: args,
      MESSAGE: message,
      STATUS: status,
    };
    const path = process.env.PATH;
    Object.assign(process.env, env);
    try {
      return bloat();
    } finally {
      for (const name of Object.keys(env)) delete process.env[name];
      process.env.PATH = path;
    }
  };
  const args = `--crate-name demo --crate-type lib --out-dir ${join(dir, sizeTarget)} -C extra-filename=-1a`;
  const compiled = artifact(false);
  assert.equal(build(args + " -C linker-plugin-lto", compiled), "report\n");
  assert.throws(() => build(args + " -C new-lto-flag", compiled), /none of 1 compiled/u);
  // A build with no new library has nothing to strip.
  assert.equal(build("", artifact(true)), "report\n");
  assert.equal(build("", artifact(false, join(dir, "release-debug", "libsyn.rlib"))), "report\n");
  assert.throws(() => build("", "{}"), /no build artifacts/u);
  assert.throws(() => build("", compiled, "9"), /Command failed/u);
  assert.equal(readFileSync(calls, "utf8"), "build\n");
});

test("CLI entry point runs when invoked directly or through a symlink", () => {
  const script = fileURLToPath(new URL("./binary-size-ledger.mjs", import.meta.url));
  const dir = mkdtempSync(join(tmpdir(), "fallow-binary-size-ledger-start-"));
  try {
    const link = join(dir, "binary-size-ledger.mjs");
    symlinkSync(script, link);
    const direct = spawnSync(process.execPath, [script], { encoding: "utf8" });
    assert.equal(direct.status, 2);
    assert.match(direct.stderr, /Use --check or --write/u);
    const viaLink = spawnSync(process.execPath, [link], { encoding: "utf8" });
    assert.equal(viaLink.status, 2);
    assert.match(viaLink.stderr, /Use --check or --write/u);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
