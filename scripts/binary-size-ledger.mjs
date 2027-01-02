import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  globSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statfsSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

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

export function sectionSizes(all, names = sectionNames) {
  return Object.fromEntries(
    names.map((name, i) => {
      const section = all[name];
      if (
        !Number.isSafeInteger(section?.size) ||
        section.size <= 0 ||
        !Number.isSafeInteger(section.address) ||
        section.address < 0
      )
        throw new Error("Missing or invalid section " + name);
      return [sectionNames[i], section.size];
    }),
  );
}

export function parseSymbols(output) {
  const symbols = new Map();
  for (const line of output.split("\n")) {
    const match = line.match(/^([\da-f]+)\s+([\da-f]+)\s+\S\s+(.+)$/iu);
    if (!match) continue;
    const [, addr, hex, name] = match;
    // Aliases share the same bytes after identical code folding.
    const address = parseInt(addr, 16);
    const size = parseInt(hex, 16);
    if (size > (symbols.get(address)?.size ?? 0)) symbols.set(address, { address, size, name });
  }
  if (!symbols.size) throw new Error("No sized symbols");
  return [...symbols.values()].toSorted(descending);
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
  clapDerive: /\b(?:augment_subcommands|augment_args|from_arg_matches(?:_mut)?)\b/u,
  clapRuntime: /\bclap_builder::|\bParser(?:::|>::)get_matches\w*/u,
  audit: /\baudit(?:_|::)|\bdiff_risk/u,
  results: /\bvisit_families\b|\bAnalysisResults as core::clone::Clone/u,
  sort: /\bdriftsort\w*|\bcore::slice::sort::/u,
  serde: /\bserde_json::|\bserde(?:_core)?::(?:s[e]r|de)::/u,
  plugins: /\bfallow_core::plugins::/u,
  mutation: /\bfallow_mutation(?:_runner)?::|\bfallow_\w+::(?:\w+::)*mutation(?:_|::|\b)/u,
  css: /\b(?:lightningcss|cssparser|parcel_selectors|cssparser_color)::/u,
  typeAware: /\bfallow_type_aware::/u,
  similar: /\bfallow_similar::|\bfallow_cli::similar_code_cli::/u,
  setup: /\bfallow_cli::(?:setup_hooks\w*|agent_install|init)::/u,
  ruleDocs: /\bexplain(?:_|::|\b)/u,
  skills: /\breleased_skills::/u,
  impact: /\bfallow_\w+::(?:\w+::)*(?:cli_)?impact(?:_|::|\b)/u,
};

// A generic function can appear in several groups. Use each symbol once
// for the combined estimates. Crate attribution by cargo-bloat can vary.
export function groupReport(symbols, rodata, tables, textSection) {
  const members = {};
  for (const [group, pattern] of Object.entries(patterns)) {
    members[group] = symbols.filter((row) => pattern.test(row.name));
  }
  members.clapRuntime = members.clapRuntime.filter((row) => !patterns.clapDerive.test(row.name));
  members.embeddedData = rodata.filter((row) => row.size > 16384);
  const groups = {};
  const largest = {};
  const textBytes = {};
  const inText = ({ address }) =>
    address >= textSection.address && address < textSection.address + textSection.size;
  for (const [key, rows] of Object.entries(members)) {
    groups[key] = sum(rows) + (tables[key] ?? 0);
    textBytes[key] = sum(rows.filter(inText));
    largest[key] = rows.slice(0, 5);
  }
  largest.skills = [...largest.skills, ...(tables.largestSkills ?? [])]
    .toSorted(descending)
    .slice(0, 5);
  const optional = ["typeAware", "similar", "mutation", "setup", "ruleDocs", "skills", "impact"];
  const coreCuts = ["clapDerive", "clapRuntime", "css", "audit", "results", "sort", "serde"];
  function union(keys) {
    const rows = [...new Set(keys.flatMap((key) => members[key]))];
    return {
      text: sum(rows.filter(inText)),
      bytes: sum(rows) + keys.reduce((total, k) => total + (tables[k] ?? 0), 0),
    };
  }
  const estimates = {
    optional: union(optional),
    sortAndSerde: union(["sort", "serde"]),
    allCuts: union([...coreCuts, ...optional]),
    keepAnalyses: union([...coreCuts, "setup", "ruleDocs", "skills"]),
  };
  return { groups, largest, textBytes, estimates };
}

// The same minimal build was 44,573,512 B on devbox and 44,569,416 B on
// the hosted runner. Its .text size and group totals were identical.
const pageBytes = 4096;

export function compare(measurement, budget, reportOnly = false) {
  const warnings = [];
  const failures = [];
  const report = [];
  for (const build of ["minimal", "default"]) {
    const current = measurement[build];
    const limits = budget[build];
    const rows = [];
    function delta(key, actual, limit) {
      if (![actual, limit].every((n) => Number.isSafeInteger(n) && n >= 0))
        throw new Error("Invalid bytes for " + build + "." + key);
      return actual - limit;
    }
    const sizeDelta = delta("stripped", current.stripped, limits.stripped);
    const line = `${build} stripped: ${current.stripped} B (budget ${limits.stripped} B + ${pageBytes} B tolerance)`;
    if (reportOnly && sizeDelta > 0)
      warnings.push(
        `::warning::${build} stripped is +${sizeDelta} B above budget (${current.stripped} B vs ${limits.stripped} B)`,
      );
    if (!reportOnly && sizeDelta > pageBytes) failures.push(line);
    report.push(
      "### " + line,
      "",
      "| Group | Budget B | Measured B | Delta B |",
      "|---|---:|---:|---:|",
    );
    for (const name of new Set([...Object.keys(current.groups), ...Object.keys(limits.groups)])) {
      const actual = current.groups[name];
      const limit = limits.groups[name];
      rows.push({ name, actual, limit, diff: delta(name, actual, limit) });
    }
    for (const { name, actual, limit, diff } of rows.toSorted((a, b) => b.diff - a.diff)) {
      const change = diff > 0 ? `+${diff} growth` : diff;
      report.push(`| ${name} | ${limit} | ${actual} | ${change} |`);
    }
    report.push("");
  }
  return { failures, warnings, exitCode: failures.length ? 1 : 0, report: report.join("\n") };
}

export function record(ledger, key, measurement, source, updateBudgets) {
  const previous = ledger[key]?.budget;
  const budget =
    previous && !updateBudgets
      ? previous
      : Object.fromEntries(
          Object.entries(measurement).map(([name, { stripped, groups }]) => [
            name,
            { stripped, groups },
          ]),
        );
  return { ...ledger, [key]: { budget, measurement, source } };
}

function run(command, ...args) {
  return execFileSync(command, args, {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
    maxBuffer: 256 * 1024 * 1024,
  });
}

const wrapper = fileURLToPath(new URL("size-rustc-wrapper.sh", import.meta.url));

// The wrapper needs opt and llvm-ar of the same LLVM version as rustc.
export function llvmTools(libdir = run("rustc", "--print", "target-libdir").trim()) {
  const dir = join(dirname(libdir), "bin");
  for (const tool of ["opt", "llvm-ar"]) {
    if (!existsSync(join(dir, tool)))
      throw new Error(`Missing ${tool}. Run "rustup component add llvm-tools"`);
  }
  return dir;
}

// The wrapper finds its libraries in the rustc arguments. Cargo's own messages
// show which libraries it built, so a changed argument cannot hide from both.
export function checkStripped(messages, stripped) {
  const artifacts = messages
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line))
    .filter(({ reason }) => reason === "compiler-artifact");
  if (!artifacts.length) throw new Error("Cargo reported no build artifacts");
  // Build scripts and procedural macros use libraries outside the target folder.
  const compiled = artifacts.filter(
    ({ fresh, filenames }) =>
      !fresh && filenames.some((file) => file.endsWith(".rlib") && file.includes(`/${target}/`)),
  ).length;
  const count = stripped.split("\n").filter(Boolean).length;
  if (compiled && !count)
    throw new Error(
      `size-rustc-wrapper.sh removed debug information from none of ${compiled} compiled libraries`,
    );
  return `Removed debug information from ${count} of ${compiled} compiled libraries`;
}

// Cargo 1.100 reads cargo-bloat 0.12.1's CARGO_PROFILE_RELEASE_DEBUG_STRIP
// as release.debug. The release-debug profile already keeps symbols.
//
// cargo-bloat builds two times. The first build prints no messages, so the
// script asks for them. The second build reads the finished files as JSON.
// cargo-bloat ignores a failed first build, so the script stops the second one.
export function bloat(...args) {
  const dir = mkdtempSync(join(tmpdir(), "fallow-bloat-"));
  const messages = join(dir, "messages");
  const stripped = join(dir, "stripped");
  try {
    writeFileSync(messages, "");
    writeFileSync(stripped, "");
    writeFileSync(
      join(dir, "cargo"),
      `#!/bin/sh
unset CARGO_PROFILE_RELEASE_DEBUG_STRIP
PATH=\${PATH#*:}
case "$*" in
  build*--message-format=*)
    if [ -e "$FALLOW_SIZE_MESSAGES.failed" ]; then exit 1; fi
    ;;
  build*)
    cargo "$@" --message-format=json-render-diagnostics > "$FALLOW_SIZE_MESSAGES" ||
      : > "$FALLOW_SIZE_MESSAGES.failed"
    exit
    ;;
esac
exec cargo "$@"
`,
      { mode: 0o700 },
    );
    const output = execFileSync("cargo-bloat", ["bloat", ...args], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "inherit"],
      env: {
        ...process.env,
        PATH: dir + ":" + process.env.PATH,
        RUSTC_WRAPPER: wrapper,
        FALLOW_SIZE_LLVM_BIN: llvmTools(),
        FALLOW_SIZE_MESSAGES: messages,
        FALLOW_SIZE_STRIPPED: stripped,
      },
    });
    console.log(checkStripped(readFileSync(messages, "utf8"), readFileSync(stripped, "utf8")));
    return output;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function checkSpace() {
  if (process.env.GITHUB_ACTIONS === "true") return;
  const { bavail, bsize } = statfsSync("/");
  if (bavail * bsize < 30 * 1024 ** 3) throw new Error("Less than 30 GiB free on /");
}

// llvm-objdump --macho --private-headers identifies each section by
// segment and name. Both __TEXT and __DATA_CONST can contain __const.
export function machSections(output) {
  const sections = {};
  for (const block of output.split(/^\s*Section\s*$/mu).slice(1)) {
    const fields = Object.fromEntries(
      Array.from(block.matchAll(/^\s*(sectname|segname|addr|size)\s+(\S+)/gmu), (m) => [
        m[1],
        m[2],
      ]),
    );
    const { sectname, segname, addr, size } = fields;
    if (
      !sectname ||
      !segname ||
      !Number.isSafeInteger(Number(addr)) ||
      !Number.isSafeInteger(Number(size))
    )
      throw new Error("Invalid Mach-O section");
    sections[segname + "," + sectname] = { address: Number(addr), size: Number(size) };
  }
  return sections;
}

// Mach-O does not store symbol sizes. Bound each symbol by the next address
// in the same section or by the end of the section.
export function machSymbols(output, sections) {
  const lines = [];
  const reversed = output.trim().split("\n").toReversed();
  for (const { address, size } of Object.values(sections)) {
    let end = address + size;
    for (const line of reversed) {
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
export function payloads(binary, dir, root = "crates/output/src/explain") {
  const skills = new Map();
  for (const file of globSync("build/**/out/embedded-skill/**/*.gz", { cwd: dir })) {
    const bytes = readFileSync(join(dir, file));
    if (binary.includes(bytes))
      skills.set(bytes.toString("base64"), {
        name: file.split("embedded-skill/").at(-1),
        size: bytes.length,
      });
  }
  if (!skills.size) throw new Error("No embedded skill payloads");
  const docs = new Set();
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
    skills: sum([...skills.values()]),
    largestSkills: [...skills.values()].toSorted(descending).slice(0, 5),
    ruleDocs: [...docs].reduce((n, s) => n + Buffer.byteLength(s), 0),
  };
}

// Cargo does not rebuild a library when RUSTC_WRAPPER changes. A separate folder
// keeps the stripped libraries out of other release-debug builds.
export function sizeTargetDir(base = process.env.CARGO_TARGET_DIR || "target") {
  return join(base, "binary-size");
}

function measure(minimal, symbolCount = 300) {
  const root = sizeTargetDir();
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
  const all = mac
    ? machSections(run("llvm-objdump", "--macho", "--private-headers", binary))
    : parseSections(run("size", "-A", binary));
  const names = mac
    ? [
        "__TEXT,__text",
        "__TEXT,__const",
        "__DATA_CONST,__const",
        "__TEXT,__eh_frame",
        "__TEXT,__gcc_except_tab",
      ]
    : sectionNames;
  const sections = sectionSizes(all, names);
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
    const report = groupReport(symbols, rodata, tables, all[names[0]]);
    console.log(minimal ? "minimal" : "default", stripped, report.groups);
    return {
      stripped,
      unstripped: statSync(binary).size,
      sections,
      ...report,
      tables,
      crates,
      symbols: symbols.slice(0, symbolCount),
      rodata: rodata.filter((row, i) => i < 20 || row.size > 16384),
    };
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}

function environment() {
  const rustc = run("rustc", "-Vv").trim();
  const binutils = run(mac ? "llvm-objdump" : "size", "--version").split("\n")[0];
  const image = process.env.ImageVersion ?? null;
  const imageOS = process.env.ImageOS ?? null;
  console.log("ImageOS", imageOS, "ImageVersion", image, "\n" + rustc + "\n" + binutils);
  const { GITHUB_SERVER_URL, GITHUB_REPOSITORY, GITHUB_RUN_ID } = process.env;
  return {
    run: GITHUB_RUN_ID
      ? `${GITHUB_SERVER_URL}/${GITHUB_REPOSITORY}/actions/runs/${GITHUB_RUN_ID}`
      : null,
    commit: run("git", "rev-parse", "HEAD").trim(),
    imageOS,
    image,
    rustc: rustc.split("\n")[0],
    binutils,
    cargoBloat: run("cargo-bloat", "bloat", "--version").trim(),
    target,
    profile: "release-debug",
    debug: "full",
    pgo: false,
  };
}

const builds = ["minimal", "default"];

export function combine(parts, commit) {
  const source = parts.minimal.source;
  const measurement = {};
  for (const build of builds) {
    const part = parts[build];
    if (
      part.build !== build ||
      part.source.commit !== commit ||
      part.source.target !== target ||
      part.source.run !== source.run ||
      part.source.profile !== "release-debug" ||
      part.source.pgo !== false ||
      part.source.rustc !== source.rustc ||
      part.source.binutils !== source.binutils ||
      part.source.cargoBloat !== source.cargoBloat ||
      part.source.debug !== "full"
    )
      throw new Error("Inconsistent measurement for " + build);
    const row = part.measurement;
    for (const key of ["stripped", "unstripped", ...sectionNames]) {
      const size = sectionNames.includes(key) ? row.sections[key] : row[key];
      if (!Number.isSafeInteger(size) || size <= 0) throw new Error("Invalid " + build + " " + key);
    }
    measurement[build] = row;
    for (const group of [...Object.keys(patterns), "embeddedData"]) {
      const size = measurement[build].groups[group];
      if (!Number.isSafeInteger(size) || size < 0)
        throw new Error("Invalid " + build + " " + group);
    }
  }
  return {
    source: { ...source, images: builds.map((build) => parts[build].source.image) },
    measurement,
  };
}

function main(args) {
  if (args[0] === "--measure" && builds.includes(args[1])) {
    const build = args[1];
    const count = args.length === 2 ? undefined : Number(args[3]);
    if (
      args.length !== 2 &&
      (args.length !== 4 || args[2] !== "--symbols" || !Number.isSafeInteger(count) || count < 1)
    )
      throw new Error("Use --measure <build> [--symbols <positive integer>]");
    const source = environment();
    const measurement = measure(build === "minimal", count);
    writeFileSync(build + ".json", JSON.stringify({ build, source, measurement }) + "\n");
    return;
  }
  const directory = args[0] === "--from" ? args.splice(0, 2)[1] : null;
  const mode = args.join(" ");
  const reportOnly = mode === "--report-only";
  const check = reportOnly || mode === "--check";
  if (!check && !["--write", "--write --update-budgets"].includes(mode))
    throw new Error("Use --check, --report-only or --write [--update-budgets]");
  const ledger = JSON.parse(readFileSync(path, "utf8"));
  const previous = ledger[platform];
  if (check && !previous) throw new Error("No budget for " + platform);
  const { source, measurement } = directory
    ? combine(
        Object.fromEntries(
          builds.map((build) => [
            build,
            JSON.parse(readFileSync(join(directory, build + ".json"), "utf8")),
          ]),
        ),
        run("git", "rev-parse", "HEAD").trim(),
      )
    : { source: environment(), measurement: { minimal: measure(true), default: measure(false) } };
  if (
    check &&
    (source.images ?? [source.image]).some((image) => previous.source?.image !== image)
  ) {
    console.warn(
      `Warning: runner image ${source.images ?? source.image} differs from baseline ${previous.source?.image}`,
    );
  }
  if (check) {
    const { failures, warnings, exitCode, report } = compare(
      measurement,
      previous.budget,
      reportOnly,
    );
    for (const warning of warnings) console.log(warning);
    console.log(report);
    if (process.env.GITHUB_STEP_SUMMARY)
      appendFileSync(process.env.GITHUB_STEP_SUMMARY, report + "\n");
    if (failures.length) {
      console.error("CLI size above budget:\n" + failures.join("\n"));
    }
    process.exitCode = exitCode;
  } else {
    const updated = record(
      ledger,
      platform,
      measurement,
      source,
      mode === "--write --update-budgets",
    );
    writeFileSync(path, JSON.stringify(updated, null, 2) + "\n");
  }
}

if (import.meta.main) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error("CLI size measurement did not complete.", error);
    process.exitCode = 2;
  }
}
