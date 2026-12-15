import { execFileSync } from "node:child_process";
import {
  globSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statfsSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const path = "benchmarks/ledger/binary-size.json";
const mac = process.platform === "darwin";
const platform = mac ? "macos-arm64" : "linux-x86_64-musl";
const target = mac ? "aarch64-apple-darwin" : "x86_64-unknown-linux-musl";
const sectionNames = [".text", ".rodata", ".data.rel.ro", ".eh_frame", ".gcc_except_table"];
const descending = (a, b) => b.size - a.size || a.name.localeCompare(b.name, "en");
const sum = (rows) => rows.reduce((total, row) => total + row.size, 0);

export function parseSections(output) {
  const sections = {};
  for (const line of output.split("\n")) {
    const [, name, size, address] = line.match(/^\s*(\S+)\s+(\d+)\s+(\d+)\s*$/u) ?? [];
    if (name) sections[name] = { size: Number(size), address: Number(address) };
  }
  return sections;
}

export function parseSymbols(output) {
  const symbols = [];
  const seen = new Set();
  for (const line of output.split("\n")) {
    const match = line.match(/^([\da-f]+)\s+([\da-f]+)\s+\S\s+(.+)$/iu);
    if (!match) continue;
    const [, addr, hex, name] = match;
    // Aliases share the same bytes after identical code folding.
    if (seen.has(addr)) continue;
    seen.add(addr);
    symbols.push({ address: parseInt(addr, 16), size: parseInt(hex, 16), name });
  }
  if (!symbols.length) throw new Error("No sized symbols");
  return symbols.toSorted(descending);
}

export function parseCrates(output) {
  const { crates } = JSON.parse(output);
  if (!crates.some((row) => row.name === "fallow_cli" && row.size > 0))
    throw new Error("Missing fallow_cli in cargo bloat");
  const own = (row) => row.name.startsWith("fallow_");
  return [
    ...crates.filter(own),
    ...crates
      .filter((row) => !own(row))
      .toSorted(descending)
      .slice(0, 60),
  ].toSorted(descending);
}

const patterns = {
  clap: /augment_subcommands|augment_args|from_arg_matches/u,
  audit: /audit_run|audit_|diff_risk/u,
  results: /visit_families|AnalysisResults as core::clone::Clone/u,
  sort: /driftsort|core::slice::sort/u,
  serde: /serde_json|serde(?:_core)?::(?:s[e]r|de)::/u,
  plugins: /fallow_core::plugins/u,
  // Use symbol paths for the budgets. cargo-bloat can assign the same
  // generic function to different crates on two reads of one file.
  mutation: /\bfallow_mutation(?:_runner)?::|fallow_cli::.*mutation_/u,
  css: /\b(?:lightningcss|cssparser|parcel_selectors|cssparser_color)::/u,
  typeAware: /\bfallow_type_aware::/u,
  similar: /\bfallow_similar::/u,
  setup: /fallow_cli::(?:setup_hooks|agent_install|init\b)/u,
  ruleDocs: /::explain/u,
  skills: /released_skills/u,
  impact: /fallow_\w+::impact/u,
};

export function groups(symbols, rodata, tables) {
  const result = {};
  for (const [group, pattern] of Object.entries(patterns)) {
    result[group] = sum(symbols.filter((row) => pattern.test(row.name)));
  }
  result.embeddedData = sum(rodata.filter((row) => row.size > 16384));
  result.skills += tables.skills;
  result.ruleDocs += tables.ruleDocs;
  return result;
}

export function violations(measurement, budget) {
  const failures = [];
  for (const build of ["minimal", "default"]) {
    const current = measurement[build];
    const limits = budget[build];
    for (const key of new Set([
      ...Object.keys(current.groups),
      ...Object.keys(limits.groups),
      "stripped",
    ])) {
      const actual = key === "stripped" ? current.stripped : current.groups[key];
      const limit = key === "stripped" ? limits.stripped : limits.groups[key];
      if (![actual, limit].every((n) => Number.isSafeInteger(n) && n >= 0))
        throw new Error("Invalid bytes for " + build + "." + key);
      if (actual > limit) failures.push(build + "." + key + ": " + actual + " > " + limit + " B");
    }
  }
  return failures;
}

function run(command, ...args) {
  return execFileSync(command, args, {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
    maxBuffer: 256 * 1024 * 1024,
  });
}

// Cargo 1.100 reads cargo-bloat 0.12.1's CARGO_PROFILE_RELEASE_DEBUG_STRIP
// as release.debug. The release-debug profile already keeps symbols.
function bloat(...args) {
  const dir = mkdtempSync(join(tmpdir(), "fallow-bloat-"));
  try {
    writeFileSync(
      join(dir, "cargo"),
      `#!/bin/sh
unset CARGO_PROFILE_RELEASE_DEBUG_STRIP
PATH=\${PATH#*:}
exec cargo "$@"
`,
      { mode: 0o700 },
    );
    return execFileSync("cargo-bloat", ["bloat", ...args], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "inherit"],
      env: { ...process.env, PATH: dir + ":" + process.env.PATH },
    });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function checkSpace() {
  if (process.env.GITHUB_ACTIONS === "true") return;
  const { bavail, bsize } = statfsSync("/");
  if (bavail * bsize < 30 * 1024 ** 3) throw new Error("Less than 30 GiB free on /");
}

// Mach-O does not store symbol sizes. Bound each symbol by the next address
// in the same section or by the end of the section.
export function machSymbols(output, sections) {
  const lines = [];
  for (const { address, size } of Object.values(sections)) {
    let end = address + size;
    for (const line of output.trim().split("\n").toReversed()) {
      const match = line.match(/^([\da-f]+)\s+(\S .+)$/iu);
      if (!match) continue;
      const start = parseInt(match[1], 16);
      if (start >= address && start < end) {
        lines.push(match[1] + " " + (end - start).toString(16) + " " + match[2]);
        end = start;
      }
    }
  }
  return parseSymbols(lines.join("\n"));
}

// LTO can fold string literals into anonymous constants. Count distinct
// payloads only when the stripped file contains their exact bytes.
function payloads(binary, dir) {
  const skills = new Set();
  for (const file of globSync("build/**/out/embedded-skill/**/*.gz", { cwd: dir })) {
    const bytes = readFileSync(join(dir, file));
    if (binary.includes(bytes)) skills.add(bytes.toString("base64"));
  }
  if (!skills.size) throw new Error("No embedded skill payloads");
  const docs = new Set();
  const root = "crates/output/src/explain";
  for (const file of globSync("*.rs", { cwd: root, exclude: ["*tests.rs"] })) {
    const source = readFileSync(join(root, file), "utf8");
    for (const [literal] of source.matchAll(/"(?:[^"\\\n]|\\.){24,}"/gu)) {
      let value;
      try {
        value = JSON.parse(literal);
      } catch {
        continue;
      }
      if (binary.includes(value)) docs.add(value);
    }
  }
  return {
    skills: [...skills].reduce((n, s) => n + Buffer.byteLength(s, "base64"), 0),
    ruleDocs: [...docs].reduce((n, s) => n + Buffer.byteLength(s), 0),
  };
}

function measure(minimal) {
  const root = process.env.CARGO_TARGET_DIR || "target";
  const dir = join(root, target, "release-debug");
  const binary = join(dir, "fallow");
  const args = [
    "--locked",
    "-p",
    "fallow-cli",
    "--bin",
    "fallow",
    "--target",
    target,
    "--target-dir",
    root,
  ];
  if (minimal) args.push("--no-default-features");
  checkSpace();
  const output = bloat(
    ...args,
    "--profile",
    "release-debug",
    "--crates",
    "-n",
    "0",
    "--message-format",
    "json",
  );
  const crates = parseCrates(output);
  const all = parseSections(run(mac ? "llvm-size" : "size", "-A", binary));
  const names = mac
    ? ["__text", "__const", "__data_const", "__eh_frame", "__gcc_except_tab"]
    : sectionNames;
  const sections = Object.fromEntries(
    names.map((name, i) => [sectionNames[i], all[name]?.size ?? 0]),
  );
  if (!sections[".text"] || !sections[".rodata"]) throw new Error("Missing code or read-only data");
  const symbols = mac
    ? machSymbols(run("llvm-nm", "-n", "-C", "--defined-only", binary), all)
    : parseSymbols(run("nm", "-C", "--size-sort", "--print-size", binary));
  const { address, size } = all[names[1]];
  const rodata = symbols.filter((row) => row.address >= address && row.address < address + size);
  const temp = mkdtempSync(join(tmpdir(), "fallow-size-"));
  try {
    const file = join(temp, "fallow");
    run("strip", "-o", file, binary);
    const stripped = statSync(file).size;
    const tables = payloads(readFileSync(file), dir);
    const totals = groups(symbols, rodata, tables);
    console.log(minimal ? "minimal" : "default", stripped, totals);
    return {
      stripped,
      unstripped: statSync(binary).size,
      sections,
      groups: totals,
      tables,
      crates,
      symbols: symbols.slice(0, 300),
      rodata: rodata.filter((row, i) => i < 20 || row.size > 16384),
    };
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}

if (import.meta.main) {
  const mode = process.argv[2];
  if (!["--write", "--check"].includes(mode) || process.argv.length !== 3)
    throw new Error("Use --write or --check");
  const ledger = JSON.parse(readFileSync(path, "utf8"));
  const previous = ledger[platform];
  if (mode === "--check" && !previous) throw new Error("No budget for " + platform);
  const measurement = { minimal: measure(true), default: measure(false) };
  if (mode === "--write") {
    const budget =
      previous?.budget ??
      Object.fromEntries(
        Object.entries(measurement).map(([name, { stripped, groups: totals }]) => [
          name,
          { stripped, groups: totals },
        ]),
      );
    ledger[platform] = { budget, measurement };
    writeFileSync(path, JSON.stringify(ledger, null, 2) + "\n");
  } else {
    const failures = violations(measurement, previous.budget);
    if (failures.length) {
      console.error(failures.join("\n"));
      process.exitCode = 1;
    }
  }
}
