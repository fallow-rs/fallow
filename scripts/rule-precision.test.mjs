import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  buildRow,
  carryVerdicts,
  combineReviews,
  defaultErrorSampleErrors,
  findingAnchor,
  findingsByRule,
  ledgerErrors,
  ledgerTransitionErrors,
  renderSummary,
  retireProject,
  securityFloorErrors,
  seededSample,
  selectProjects,
  clopperPearson,
  stratifiedPrecision,
  upsertRow,
} from "./rule-precision/ledger.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SHA = "a".repeat(40);
const finding = (id, extra = {}) => ({ finding_id: id, path: "src/a.ts", line: 3, ...extra });
const corpus = { app: { repo: "owner/app", commit: SHA, role: "held_out", tuned_by: [] } };
const row = (projects) => ({
  rule: "unused-export",
  command: "dead-code",
  fallow_version: "3.48.0",
  reviewed_on: "2026-11-25",
  sample_size: 30,
  args: [],
  reviews: 1,
  agreement_percent: null,
  projects,
  noise_classes: [],
});
const counts = (c) => ({
  project: "app",
  commit: SHA,
  findings: 40,
  sampled: 30,
  real: 20,
  noise: 8,
  unsure: 2,
  ...c,
});

test("only findings count, and each finding ID names its rule", () => {
  const rules = findingsByRule({
    version: "3.48.0",
    unused_exports: [finding("dc1:unused-export:1")],
    unused_files: [],
    entry_points: [{ path: "src/main.ts" }],
    next_steps: ["run fix"],
    deprecated_exports_in_use: [finding("dc1:deprecated-export-in-use:2")],
    stale_suppressions: [
      finding("dc1:stale-suppression:3"),
      finding("dc1:missing-suppression-reason:4", { missing_reason: true }),
    ],
  });
  assert.deepEqual(
    [...rules.keys()],
    [
      "unused-export",
      "deprecated-export-in-use",
      "stale-suppression",
      "missing-suppression-reason",
    ],
  );
  assert.deepEqual(
    rules.get("stale-suppression").map((f) => f.finding_id),
    ["dc1:stale-suppression:3"],
  );
});

test("security findings group by category and keep their stable ID", () => {
  const rules = findingsByRule({
    kind: "security",
    security_findings: [
      { finding_id: "1a", stable_finding_id: "sec1:aa", category: "ssrf", path: "a.ts" },
      { finding_id: "2b", stable_finding_id: "sec1:bb", category: "client-server-leak" },
      { finding_id: "3c", stable_finding_id: "sec1:cc", category: "ssrf", path: "b.ts" },
    ],
  });
  assert.deepEqual([...rules.keys()], ["ssrf", "client-server-leak"]);
  assert.deepEqual(
    rules.get("ssrf").map((f) => f.finding_id),
    ["sec1:ssrf:aa", "sec1:ssrf:cc"],
  );
});

test("health and duplication findings get stable IDs from their identifying fields", () => {
  const report = {
    clone_groups: [{ fingerprint: "abc", instances: [{ file: "src/a.ts", start_line: 4 }] }],
    coverage_gaps: {
      files: [{ path: "src/b.ts" }],
      exports: [{ path: "src/b.ts", export_name: "b", line: 2 }],
    },
    shallow_directories: { directories: [{ path: "src/lib", anchor_file: "src/lib/x.ts" }] },
    styling_findings: [
      { code: "css-dead-surface", path: "a.css", line: 3, sub_kind: "class", value: ".x" },
      { code: "css-dead-surface", path: "a.css", line: 3, sub_kind: "class", value: ".x" },
    ],
    mirrored_directories: [{ dir_a: "src/a/", dir_b: "src/b/" }],
  };
  const rules = findingsByRule(report);
  assert.deepEqual([...rules.keys()].toSorted(), [
    "code-duplication",
    "css-dead-surface",
    "mirrored-directory",
    "shallow-directory",
    "untested-export",
    "untested-file",
  ]);
  const ids = rules.get("css-dead-surface").map((f) => f.finding_id);
  assert.equal(ids.length, 2);
  assert.notEqual(ids[0], ids[1]);
  assert.match(ids[1], /^rp1:css-dead-surface:[0-9a-f]+~1$/);
  const reversed = {
    ...report,
    clone_groups: [{ fingerprint: "def", instances: [] }, ...report.clone_groups].toReversed(),
    coverage_gaps: {
      ...report.coverage_gaps,
      files: [{ path: "src/c.ts" }, ...report.coverage_gaps.files].toReversed(),
    },
  };
  const again = findingsByRule(reversed);
  const idOf = (map, rule, pick) => map.get(rule).find(pick).finding_id;
  assert.equal(
    idOf(again, "code-duplication", (f) => f.fingerprint === "abc"),
    idOf(rules, "code-duplication", () => true),
  );
  assert.equal(
    idOf(again, "untested-file", (f) => f.path === "src/b.ts"),
    idOf(rules, "untested-file", () => true),
  );
  assert.notEqual(
    idOf(again, "untested-file", (f) => f.path === "src/c.ts"),
    idOf(again, "untested-file", (f) => f.path === "src/b.ts"),
  );
  assert.deepEqual(findingAnchor(rules.get("code-duplication")[0]), { path: "src/a.ts", line: 4 });
  assert.deepEqual(findingAnchor(rules.get("shallow-directory")[0]), {
    path: "src/lib/x.ts",
    line: null,
  });
  assert.deepEqual(findingAnchor(rules.get("mirrored-directory")[0]), {
    path: "src/a/",
    line: null,
  });
});

test("the anchor falls back to the first nested location", () => {
  assert.deepEqual(findingAnchor(finding("x")), { path: "src/a.ts", line: 3 });
  assert.deepEqual(
    findingAnchor({ finding_id: "d", imported_from: [{ path: "src/b.ts", line: 9 }] }),
    { path: "src/b.ts", line: 9 },
  );
  assert.deepEqual(findingAnchor({ finding_id: "c", files: ["src/c.ts"] }), {
    path: "src/c.ts",
    line: null,
  });
  assert.deepEqual(
    findingAnchor({ finding_id: "b", used_in: [{ path: "package.json", line: 12 }] }),
    { path: "package.json", line: 12 },
  );
  assert.deepEqual(
    findingAnchor({ finding_id: "p", edges: [{ path: "packages/a/package.json", line: 4 }] }),
    { path: "packages/a/package.json", line: 4 },
  );
  assert.deepEqual(findingAnchor({ finding_id: "v", from_path: "src/ui/a.ts", line: 2 }), {
    path: "src/ui/a.ts",
    line: 2,
  });
});

test("the sample is deterministic and does not depend on input order", () => {
  const all = Array.from({ length: 50 }, (_, i) => finding(`f${i}`));
  const first = seededSample(all, 10, "unused-export:app:sha");
  const again = seededSample(all.toReversed(), 10, "unused-export:app:sha");
  assert.deepEqual(first, again);
  assert.equal(new Set(first.map((f) => f.finding_id)).size, 10);
  assert.notDeepEqual(first, seededSample(all, 10, "unused-file:app:sha"));
  assert.equal(seededSample(all.slice(0, 4), 10, "s").length, 4);
});

const stratum = (project, findings, sampled, real, noise) => ({
  project,
  findings,
  sampled,
  real,
  noise,
  unsure: sampled - real - noise,
});

test("the estimate weights each project by its count of findings", () => {
  const { result } = stratifiedPrecision([
    stratum("small", 30, 30, 30, 0),
    stratum("large", 3000, 30, 0, 30),
  ]);
  assert.deepEqual(result, { estimate: 1, low: 1, high: 14 });
});

test("the exact interval matches its reference values", () => {
  const seven = clopperPearson(7, 10, 0.05);
  assert.equal(seven.low.toFixed(4), "0.3475");
  assert.equal(seven.high.toFixed(4), "0.9333");
  assert.deepEqual(clopperPearson(0, 10, 0.05).low, 0);
  assert.deepEqual(clopperPearson(10, 10, 0.05).high, 1);
});

// Sums the probability of every outcome whose range contains the true
// precision, for `projects` equal projects with `n` verdicts each.
const exactCoverage = (n, projects, truth) => {
  const pmf = (x) => {
    let ways = 1;
    for (let i = 0; i < x; i += 1) ways = (ways * (n - i)) / (i + 1);
    return ways * truth ** x * (1 - truth) ** (n - x);
  };
  const walk = (reals, weight) => {
    if (reals.length === projects) {
      const { result } = stratifiedPrecision(
        reals.map((x, i) => stratum(`p${i}`, 100, n, x, n - x)),
      );
      return result.low <= truth * 100 && result.high >= truth * 100 ? weight : 0;
    }
    let sum = 0;
    for (let x = 0; x <= n; x += 1) sum += walk([...reals, x], weight * pmf(x));
    return sum;
  };
  return walk([], 1);
};

test("the range covers the true precision in at least 95 percent of samples", () => {
  for (const truth of [0.5, 0.7, 0.95]) {
    const one = exactCoverage(30, 1, truth);
    assert.ok(one >= 0.95, `one project at ${truth}: ${one}`);
  }
  const four = exactCoverage(3, 4, 0.95);
  assert.ok(four >= 0.95, `four projects: ${four}`);
});

test("a project with findings but no verdict makes the estimate unavailable", () => {
  const value = stratifiedPrecision([
    stratum("small", 30, 30, 30, 0),
    stratum("large", 3000, 30, 0, 0),
  ]);
  assert.deepEqual(value, { result: null, unjudged: ["large"] });
  const text = renderSummary({
    schema_version: 1,
    corpus,
    rows: [row([counts({ real: 0, noise: 0, unsure: 30 })])],
  });
  assert.match(text, /\| n\/a \(no verdict in app\) \|/);
});

const sample = {
  rule: "unused-export",
  command: "dead-code",
  fallow_version: "3.48.0",
  sample_size: 30,
  projects: [{ project: "app", commit: SHA, findings: 5, sampled_ids: ["a", "b", "c"] }],
};

test("verdicts become a row with counts and noise classes", () => {
  const result = buildRow({
    sample,
    verdicts: {
      reviewed_on: "2026-11-25",
      verdicts: [
        { project: "app", id: "a", verdict: "real" },
        { project: "app", id: "b", verdict: "noise", class: "framework convention" },
        { project: "app", id: "c", verdict: "unsure" },
      ],
    },
  });
  assert.equal(result.ok, true);
  assert.deepEqual(result.row.projects, [
    { project: "app", commit: SHA, findings: 5, sampled: 3, real: 1, noise: 1, unsure: 1 },
  ]);
  assert.deepEqual(result.row.noise_classes, [{ class: "framework convention", count: 1 }]);
});

test("a missing, extra or duplicate verdict is an error", () => {
  const result = buildRow({
    sample,
    verdicts: {
      reviewed_on: "2026-11-25",
      verdicts: [
        { project: "app", id: "a", verdict: "real" },
        { project: "app", id: "a", verdict: "real" },
        { project: "app", id: "b", verdict: "real" },
        { project: "app", id: "z", verdict: "real" },
      ],
    },
  });
  assert.equal(result.ok, false);
  assert.deepEqual(result.errors.toSorted(), [
    "app a: two verdicts",
    "app c: no verdict",
    "app z: not in the sample",
  ]);
});

test("an unknown verdict and a noise verdict without a class are errors", () => {
  const result = buildRow({
    sample,
    verdicts: {
      reviewed_on: "2026-11-25",
      verdicts: [
        { project: "app", id: "a", verdict: "maybe" },
        { project: "app", id: "b", verdict: "noise" },
        { project: "app", id: "c", verdict: "real" },
      ],
    },
  });
  assert.deepEqual(result.errors, [
    'app a: unknown verdict "maybe"',
    "app b: a noise verdict needs a class",
  ]);
});

test("upsert keys rows by command, args, and rule", () => {
  const base = row([counts()]);
  const typeAware = { ...row([counts({ real: 29, noise: 1, unsure: 0 })]), args: ["--type-aware"] };
  const ledger = { schema_version: 1, corpus, rows: [base] };
  const updated = upsertRow(ledger, { ...row([counts({ real: 28, noise: 0, unsure: 2 })]) });
  assert.equal(updated.rows.length, 1);
  assert.equal(updated.rows[0].projects[0].real, 28);
  const both = upsertRow(updated, typeAware);
  assert.equal(both.rows.length, 2);
  assert.deepEqual(
    both.rows.map((r) => r.args),
    [[], ["--type-aware"]],
  );
  assert.deepEqual(ledgerErrors(both), []);
  const dup = { ...both, rows: [...both.rows, typeAware] };
  assert.deepEqual(ledgerErrors(dup), ["dead-code --type-aware unused-export: duplicate row"]);
  const noiseSummary = renderSummary({
    schema_version: 1,
    corpus,
    rows: [
      { ...base, noise_classes: [{ class: "syntactic gap", count: 2 }] },
      { ...typeAware, noise_classes: [{ class: "runtime reflection", count: 1 }] },
    ],
  });
  assert.match(noiseSummary, /- `unused-export` \(`dead-code`\): syntactic gap \(2\)/);
  assert.match(
    noiseSummary,
    /- `unused-export` \(`dead-code --type-aware`\): runtime reflection \(1\)/,
  );
});

test("a row measured at another commit than the corpus pin is an error", () => {
  const errors = ledgerErrors({
    schema_version: 1,
    corpus,
    rows: [row([counts({ commit: "b".repeat(40) })])],
  });
  assert.equal(errors.length, 1);
  assert.match(errors[0], /app: measured at b{40}, but the corpus pins a{40}/);
  assert.deepEqual(ledgerErrors({ schema_version: 1 }), [
    "the ledger needs a corpus object and a rows array",
  ]);
  assert.deepEqual(ledgerErrors({ schema_version: 1, corpus: {}, rows: [] }), [
    "the corpus needs at least one project",
  ]);
});

test("a project with default false joins a sample only by name", () => {
  const mixed = {
    ...corpus,
    extra: { repo: "owner/extra", commit: SHA, default: false, role: "held_out", tuned_by: [] },
  };
  assert.deepEqual(selectProjects(mixed, null), { ok: true, names: ["app"] });
  assert.deepEqual(selectProjects(mixed, ["extra"]), { ok: true, names: ["extra"] });
  assert.deepEqual(selectProjects(mixed, ["app", "ghost"]), {
    ok: false,
    error: "--projects names ghost, which is not in the corpus",
  });
  assert.deepEqual(selectProjects(mixed, [" extra ", "app", "extra"]), {
    ok: true,
    names: ["extra", "app"],
  });
  assert.deepEqual(selectProjects(mixed, ["", " "]), {
    ok: false,
    error: "--projects needs at least one project name",
  });
  const errors = ledgerErrors({
    schema_version: 1,
    corpus: {
      ...corpus,
      extra: { repo: "owner/extra", commit: SHA, default: "no", role: "held_out", tuned_by: [] },
    },
    rows: [],
  });
  assert.deepEqual(errors, ["corpus extra: default must be true or false"]);
});

test("corpus role and tuned_by rules are enforced", () => {
  const missingRole = ledgerErrors({
    schema_version: 1,
    corpus: { app: { repo: "owner/app", commit: SHA, tuned_by: [] } },
    rows: [],
  });
  assert.deepEqual(missingRole, ['corpus app: role must be "held_out" or "tuning"']);

  const invalidRole = ledgerErrors({
    schema_version: 1,
    corpus: { app: { repo: "owner/app", commit: SHA, role: "eval", tuned_by: [] } },
    rows: [],
  });
  assert.deepEqual(invalidRole, ['corpus app: role must be "held_out" or "tuning"']);

  const emptyTuning = ledgerErrors({
    schema_version: 1,
    corpus: { app: { repo: "owner/app", commit: SHA, role: "tuning", tuned_by: [] } },
    rows: [],
  });
  assert.deepEqual(emptyTuning, ["corpus app: tuning project needs at least one tuned_by entry"]);

  const revertedToHeldOut = ledgerErrors({
    schema_version: 1,
    corpus: {
      app: {
        repo: "owner/app",
        commit: SHA,
        role: "held_out",
        tuned_by: [{ ref: "https://github.com/fallow-rs/fallow/pull/1", date: "2026-12-27" }],
      },
    },
    rows: [],
  });
  assert.equal(revertedToHeldOut.length, 1);
  assert.match(revertedToHeldOut[0], /cannot return to held_out/);

  const badTunedBy = ledgerErrors({
    schema_version: 1,
    corpus: {
      app: {
        repo: "owner/app",
        commit: SHA,
        role: "tuning",
        tuned_by: [
          { ref: "http:x", date: "2026-02-30" },
          { ref: "https://example.com/image.jpg", date: "2026-12-27" },
        ],
      },
    },
    rows: [],
  });
  assert.deepEqual(badTunedBy, [
    "corpus app: tuned_by[0].ref must be an https issue or PR URL",
    "corpus app: tuned_by[0].date must be a valid YYYY-MM-DD date",
    "corpus app: tuned_by[1].ref must be an https issue or PR URL",
  ]);

  const duplicateRepo = ledgerErrors({
    schema_version: 1,
    corpus: {
      dub: {
        repo: "dubinc/dub",
        commit: SHA,
        role: "tuning",
        tuned_by: [{ ref: "https://github.com/fallow-rs/fallow/pull/1", date: "2026-12-27" }],
      },
      dub2: { repo: "DubInc/dub", commit: SHA, role: "held_out", tuned_by: [] },
    },
    rows: [],
  });
  assert.deepEqual(duplicateRepo, [
    "corpus dub2: duplicate repository DubInc/dub (already listed as dub)",
  ]);

  const baseLedger = {
    schema_version: 1,
    corpus: {
      app: {
        repo: "owner/app",
        commit: SHA,
        role: "tuning",
        tuned_by: [{ ref: "https://github.com/fallow-rs/fallow/pull/1", date: "2026-12-27" }],
      },
    },
    rows: [],
  };
  const revertedLedger = {
    schema_version: 1,
    corpus: { app: { repo: "owner/app", commit: SHA, role: "held_out", tuned_by: [] } },
    rows: [],
  };
  assert.deepEqual(ledgerTransitionErrors(baseLedger, revertedLedger), [
    "corpus app: tuning project cannot return to held_out",
    "corpus app: tuning history entry https://github.com/fallow-rs/fallow/pull/1 (2026-12-27) cannot be removed",
  ]);
  const aliasedLedger = {
    schema_version: 1,
    corpus: { app2: { repo: "owner/app", commit: SHA, role: "held_out", tuned_by: [] } },
    rows: [],
  };
  assert.deepEqual(ledgerTransitionErrors(baseLedger, aliasedLedger), [
    "corpus app2: repository owner/app was tuning as app and cannot return to held_out",
  ]);
});

test("retireProject marks a project as tuning and selectProjects refuses tuning projects", () => {
  const ledger = {
    schema_version: 1,
    corpus: {
      ...corpus,
      extra: { repo: "owner/extra", commit: SHA, role: "held_out", tuned_by: [] },
    },
    rows: [],
  };
  const retired = retireProject(ledger, "app", {
    ref: "https://github.com/fallow-rs/fallow/pull/99",
    date: "2026-12-27",
  });
  assert.equal(retired.ok, true);
  assert.deepEqual(ledgerErrors(retired.ledger), []);
  assert.equal(retired.ledger.corpus.app.role, "tuning");
  assert.deepEqual(retired.ledger.corpus.app.tuned_by, [
    { ref: "https://github.com/fallow-rs/fallow/pull/99", date: "2026-12-27" },
  ]);

  assert.deepEqual(selectProjects(retired.ledger.corpus, null), { ok: true, names: ["extra"] });
  const refused = selectProjects(retired.ledger.corpus, ["app"]);
  assert.equal(refused.ok, false);
  assert.match(refused.error, /app.*not a held_out project/);

  const again = retireProject(retired.ledger, "app", {
    ref: "https://github.com/fallow-rs/fallow/issues/100",
    date: "2026-12-28",
  });
  assert.equal(again.ok, true);
  assert.equal(again.ledger.corpus.app.tuned_by.length, 2);

  assert.equal(
    retireProject(ledger, "missing", {
      ref: "https://github.com/fallow-rs/fallow/pull/99",
      date: "2026-12-27",
    }).ok,
    false,
  );
  assert.equal(retireProject(ledger, "app", { ref: "http:x", date: "2026-12-27" }).ok, false);
  assert.equal(
    retireProject(ledger, "app", { ref: "https://example.com/image.jpg", date: "2026-12-27" }).ok,
    false,
  );
  const malformedLedger = {
    schema_version: 1,
    corpus: { app: { repo: "owner/app", commit: SHA, role: "held_out", tuned_by: {} } },
    rows: [],
  };
  const malformedResult = retireProject(malformedLedger, "app", {
    ref: "https://github.com/fallow-rs/fallow/pull/99",
    date: "2026-12-27",
  });
  assert.equal(malformedResult.ok, false);
  assert.match(malformedResult.error, /tuned_by must be an array/);
  assert.equal(
    retireProject(ledger, "app", {
      ref: "https://github.com/fallow-rs/fallow/pull/99",
      date: "2026-13-01",
    }).ok,
    false,
  );
});

test("ledger validation catches bad counts and unknown projects", () => {
  assert.deepEqual(ledgerErrors({ schema_version: 1, corpus, rows: [row([counts()])] }), []);
  const errors = ledgerErrors({
    schema_version: 1,
    corpus: {
      ...corpus,
      lib: { repo: "owner/lib", commit: "main", role: "held_out", tuned_by: [] },
    },
    rows: [row([counts({ real: 21 }), counts({ project: "ghost", sampled: 50, real: 40 })])],
  });
  assert.deepEqual(errors, [
    "corpus lib: commit must be a full SHA",
    "dead-code unused-export app: real + noise + unsure must equal sampled",
    "dead-code unused-export ghost: project is not in the corpus",
    "dead-code unused-export ghost: sampled exceeds findings",
    "dead-code unused-export ghost: sampled exceeds sample_size",
  ]);
});

test("the summary shows precision with its interval and leaves unsure out", () => {
  const text = renderSummary({ schema_version: 1, corpus, rows: [row([counts()])] });
  assert.match(
    text,
    /\| `dead-code` \| `unused-export` \| 40 \| 30 \| 20 \| 8 \| 2 \| 71% \(51 to 87\) \| n\/a \| 1 \|/,
  );
  const twice = renderSummary({
    schema_version: 1,
    corpus,
    rows: [{ ...row([counts()]), reviews: 3, agreement_percent: 83 }],
  });
  assert.match(twice, /\| 3 \(83% agree\) \|/);
  const withArgs = renderSummary({
    schema_version: 1,
    corpus,
    rows: [{ ...row([counts()]), command: "health", args: ["--css"] }],
  });
  assert.match(withArgs, /\| `health --css` \| `unused-export` \|/);
  assert.match(text, /\| app \| `held_out` \| owner\/app \| `aaaaaaaaaaaa` \|/);

  const splitCorpus = {
    ...corpus,
    tuned: {
      repo: "owner/tuned",
      commit: SHA,
      role: "tuning",
      tuned_by: [{ ref: "https://github.com/fallow-rs/fallow/pull/1", date: "2026-12-27" }],
    },
  };
  const splitSummary = renderSummary({
    schema_version: 1,
    corpus: splitCorpus,
    rows: [
      row([
        counts({ project: "app", findings: 40, sampled: 30, real: 15, noise: 15, unsure: 0 }),
        counts({ project: "tuned", findings: 100, sampled: 30, real: 30, noise: 0, unsure: 0 }),
      ]),
    ],
  });
  assert.match(
    splitSummary,
    /\| `dead-code` \| `unused-export` \| 140 \| 60 \| 45 \| 15 \| 0 \| 50% \(31 to 69\) \| 100% \(88 to 100\) \| 1 \|/,
  );
  assert.match(splitSummary, /\| tuned \| `tuning` \| owner\/tuned \| `aaaaaaaaaaaa` \|/);
});

test("the tracked ledger is valid and its summary is current", () => {
  const ledger = JSON.parse(
    readFileSync(resolve(REPO_ROOT, "benchmarks/rule-precision.json"), "utf8"),
  );
  assert.deepEqual(ledgerErrors(ledger), []);
  const summary = readFileSync(resolve(REPO_ROOT, "benchmarks/rule-precision-summary.md"), "utf8");
  assert.equal(summary, renderSummary(ledger));
  const checked = run(["check"]);
  assert.equal(checked.status, 0, checked.stderr);
});

test("default security categories meet the measured precision floor", () => {
  const ledger = JSON.parse(
    readFileSync(resolve(REPO_ROOT, "benchmarks/rule-precision.json"), "utf8"),
  );
  const { security_categories } = JSON.parse(
    readFileSync(resolve(REPO_ROOT, "npm/fallow/capabilities.json"), "utf8"),
  );
  assert.ok(security_categories.categories.length > 0);
  for (const category of security_categories.categories) {
    assert.equal(typeof category.default_without_source, "boolean", category.id);
  }
  const defaults = security_categories.categories.filter((c) => c.default_without_source);
  assert.deepEqual(
    securityFloorErrors(
      ledger,
      defaults.map((c) => c.id),
    ),
    [],
  );
});

test("security floor and default-error sample check ignore tuning projects", () => {
  const splitLedger = {
    schema_version: 1,
    corpus: {
      tuned: {
        repo: "owner/tuned",
        commit: SHA,
        role: "tuning",
        tuned_by: [{ ref: "https://github.com/fallow-rs/fallow/pull/1", date: "2026-12-27" }],
      },
      eval: { repo: "owner/eval", commit: SHA, role: "held_out", tuned_by: [] },
    },
    rows: [
      {
        ...row([
          counts({ project: "tuned", findings: 1000, sampled: 30, real: 30, noise: 0, unsure: 0 }),
          counts({ project: "eval", findings: 40, sampled: 30, real: 15, noise: 15, unsure: 0 }),
        ]),
        command: "security",
        rule: "client-server-leak",
      },
      row([
        counts({ project: "tuned", findings: 1000, sampled: 30, real: 30, noise: 0, unsure: 0 }),
        counts({ project: "eval", findings: 20, sampled: 12, real: 12, noise: 0, unsure: 0 }),
      ]),
    ],
  };

  assert.deepEqual(securityFloorErrors(splitLedger, ["client-server-leak"]), [
    "client-server-leak needs at least 90% held-out precision",
  ]);
  const belowNinetyBeforeRounding = {
    schema_version: 1,
    corpus: { eval: { repo: "owner/eval", commit: SHA, role: "held_out", tuned_by: [] } },
    rows: [
      {
        ...row([
          counts({ project: "eval", findings: 30, sampled: 30, real: 26, noise: 3, unsure: 1 }),
        ]),
        command: "security",
        rule: "client-server-leak",
      },
    ],
  };
  assert.deepEqual(securityFloorErrors(belowNinetyBeforeRounding, ["client-server-leak"]), [
    "client-server-leak needs at least 90% held-out precision",
  ]);
  const duplicateProjectRow = {
    schema_version: 1,
    corpus: { eval: { repo: "owner/eval", commit: SHA, role: "held_out", tuned_by: [] } },
    rows: [
      row([
        counts({ project: "eval", findings: 20, sampled: 19, real: 19, noise: 0, unsure: 0 }),
        counts({ project: "eval", findings: 20, sampled: 19, real: 19, noise: 0, unsure: 0 }),
      ]),
    ],
  };
  assert.deepEqual(ledgerErrors(duplicateProjectRow), [
    "dead-code unused-export eval: duplicate project in row",
  ]);
  assert.deepEqual(
    defaultErrorSampleErrors(splitLedger, [{ command: "dead-code", rule: "unused-export" }]),
    [
      "default error rule unused-export (dead-code) has 12 judged held-out samples (needs at least 30)",
    ],
  );
  assert.deepEqual(
    ledgerErrors(splitLedger, {
      defaultErrorRules: [{ command: "dead-code", rule: "unused-export" }],
    }),
    [
      "default error rule unused-export (dead-code) has 12 judged held-out samples (needs at least 30)",
    ],
  );
});

const review = (pairs) => ({
  reviewed_on: "2026-11-25",
  verdicts: pairs.map(([id, verdict, cls]) => ({
    project: "app",
    id,
    verdict,
    ...(cls && { class: cls }),
  })),
});

test("a later review settles a disagreement by majority", () => {
  const result = combineReviews([
    review([
      ["a", "real"],
      ["b", "noise", "dynamic import"],
      ["c", "real"],
      ["d", "real"],
    ]),
    review([
      ["a", "real"],
      ["b", "real"],
      ["c", "noise", "framework entry"],
      ["d", "real"],
    ]),
    review([
      ["b", "noise", "dynamic import"],
      ["c", "unsure"],
    ]),
  ]);
  assert.equal(result.ok, true);
  assert.equal(result.agreement, 50);
  assert.equal(result.reviews, 3);
  const byId = Object.fromEntries(result.verdicts.verdicts.map((v) => [v.id, v]));
  assert.equal(byId.b.verdict, "noise");
  assert.equal(byId.b.class, "dynamic import");
  assert.equal(byId.c.verdict, "unsure");
  assert.equal(byId.d.verdict, "real");
});

test("a disagreement without a settling review is an error", () => {
  const result = combineReviews([review([["a", "real"]]), review([["a", "noise", "x"]])]);
  assert.equal(result.ok, false);
  assert.match(result.errors[0], /app a: the first two reviews disagree/);
});

test("an invalid review is an error, not a crash or a vote", () => {
  const extra = combineReviews([
    review([["x", "real"]]),
    review([["x", "real"]]),
    review([["extra", "noise", "y"]]),
  ]);
  assert.deepEqual(extra.errors, ["app extra: missing from one of the first two reviews"]);
  const typo = combineReviews([
    review([["x", "rael"]]),
    review([["x", "real"]]),
    review([["x", "real"]]),
  ]);
  assert.deepEqual(typo.errors, ['app x: unknown verdict "rael"']);
  assert.deepEqual(combineReviews([review([]), review([])]).errors, [
    "the reviews have no verdicts",
  ]);
});

// The CLI tests run `sample` against a local bare repository and a stand-in
// fallow binary, so they need git but no network.
const CLI = resolve(REPO_ROOT, "scripts/rule-precision.mjs");
const run = (args, env = {}) =>
  spawnSync(process.execPath, [CLI, ...args], {
    encoding: "utf8",
    env: { ...process.env, ...env },
  });
const gitIn = (cwd, args) => {
  const result = spawnSync("git", args, { cwd, encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
};

const makeFixture = () => {
  const root = mkdtempSync(join(tmpdir(), "rule-precision-"));
  const source = join(root, "source");
  mkdirSync(join(source, "src"), { recursive: true });
  writeFileSync(join(source, "src", "a.ts"), "export const a = 1;\n");
  gitIn(source, ["init", "-q"]);
  gitIn(source, ["-c", "user.email=t@t", "-c", "user.name=t", "add", "."]);
  gitIn(source, ["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "-m", "x"]);
  const commit = gitIn(source, ["rev-parse", "HEAD"]);
  const bare = join(root, "remotes", "owner", "app.git");
  mkdirSync(dirname(bare), { recursive: true });
  gitIn(root, ["clone", "-q", "--bare", source, bare]);
  gitIn(bare, ["config", "uploadpack.allowAnySHA1InWant", "true"]);
  const fake = join(root, "fake-fallow.mjs");
  const report = {
    unused_exports: [{ finding_id: "dc1:unused-export:1", path: "src/a.ts", line: 1 }],
  };
  writeFileSync(
    fake,
    `#!/usr/bin/env node
import { readFileSync } from "node:fs";
const args = process.argv.slice(2);
if (args[0] === "--version") console.log("fallow 9.9.9");
else if (args[0] === "explain") { if (process.env.FAKE_NO_EXPLAIN) process.exit(2); console.log("Unused exports"); }
else if (process.env.FAKE_BAD_JSON) console.log("not json");
else if (process.env.FAKE_CONFIG_RULE) {
  const idx = args.indexOf("--config");
  if (idx === -1) process.exit(2);
  const cfg = JSON.parse(readFileSync(args[idx + 1], "utf8"));
  if (cfg.rules?.["duplicate-prop-shape"] !== "warn") process.exit(2);
  console.log(JSON.stringify({
    unused_exports: [{ finding_id: "dc1:unused-export:1", path: "src/a.ts", line: 1 }],
    duplicate_prop_shapes: [{ finding_id: "dc1:duplicate-prop-shape:1", file: "src/a.ts", line: 1 }],
  }));
  process.exit(1);
}
else if (process.env.FAKE_DIR_FINDING) {
  if (!args.includes("--css")) process.exit(2);
  console.log(JSON.stringify({ mirrored_directories: [{ dir_a: "src/", dir_b: "lib/" }] }));
}
else { console.log(${JSON.stringify(JSON.stringify(report))}); process.exit(1); }
`,
  );
  chmodSync(fake, 0o755);
  const ledgerCorpus = { app: { repo: "owner/app", commit, role: "held_out", tuned_by: [] } };
  return {
    root,
    commit,
    fake,
    ledgerCorpus,
    env: { RULE_PRECISION_GIT_BASE: `${join(root, "remotes")}/` },
  };
};

// The CLI reads the corpus from the tracked ledger, so these tests use a
// copy of the script with its own ledger next to it.
const withLedger = (fixture) => {
  const scripts = join(fixture.root, "repo", "scripts");
  mkdirSync(join(scripts, "rule-precision"), { recursive: true });
  mkdirSync(join(fixture.root, "repo", "benchmarks"), { recursive: true });
  writeFileSync(join(scripts, "rule-precision.mjs"), readFileSync(CLI));
  writeFileSync(
    join(scripts, "rule-precision", "ledger.mjs"),
    readFileSync(resolve(REPO_ROOT, "scripts/rule-precision/ledger.mjs")),
  );
  writeFileSync(
    join(fixture.root, "repo", "benchmarks", "rule-precision.json"),
    JSON.stringify({ schema_version: 1, corpus: fixture.ledgerCorpus, rows: [] }),
  );
  const cli = join(scripts, "rule-precision.mjs");
  return (args, env = {}) =>
    spawnSync(process.execPath, [cli, ...args], {
      encoding: "utf8",
      env: { ...process.env, ...fixture.env, ...env },
    });
};

test("sample works from an empty corpus folder and again on a second run", () => {
  const fixture = makeFixture();
  try {
    const cli = withLedger(fixture);
    const corpusDir = join(fixture.root, "corpus");
    const args = (out) => [
      "sample",
      "--fallow-bin",
      fixture.fake,
      "--corpus-dir",
      corpusDir,
      "--out",
      out,
    ];
    const first = cli(args(join(fixture.root, "out1")));
    assert.equal(first.status, 0, first.stderr);
    const manifest = JSON.parse(
      readFileSync(join(fixture.root, "out1", "unused-export", "sample.json"), "utf8"),
    );
    assert.equal(manifest.projects[0].commit, fixture.commit);
    const second = cli(args(join(fixture.root, "out2")));
    assert.equal(second.status, 0, second.stderr);
    const reused = cli(args(join(fixture.root, "out2")));
    assert.equal(reused.status, 2);
    assert.match(reused.stderr, /is not empty/);
  } finally {
    rmSync(fixture.root, { recursive: true, force: true });
  }
});

test("sample refuses a plain folder inside another repository", () => {
  const fixture = makeFixture();
  try {
    const cli = withLedger(fixture);
    const parent = join(fixture.root, "parent");
    mkdirSync(join(parent, "corpus", "app"), { recursive: true });
    gitIn(parent, ["init", "-q"]);
    const result = cli([
      "sample",
      "--fallow-bin",
      fixture.fake,
      "--corpus-dir",
      join(parent, "corpus"),
      "--out",
      join(fixture.root, "out"),
    ]);
    assert.equal(result.status, 2);
    assert.match(result.stderr, /is not its own git checkout/);
    assert.equal(
      spawnSync("git", ["rev-parse", "--verify", "-q", "HEAD"], { cwd: parent }).status,
      1,
    );
  } finally {
    rmSync(fixture.root, { recursive: true, force: true });
  }
});

test("sample refuses a checkout with local changes and a bad sample size", () => {
  const fixture = makeFixture();
  try {
    const cli = withLedger(fixture);
    const corpusDir = join(fixture.root, "corpus");
    const base = ["sample", "--fallow-bin", fixture.fake, "--corpus-dir", corpusDir];
    assert.equal(cli([...base, "--out", join(fixture.root, "o1")]).status, 0);
    writeFileSync(join(corpusDir, "app", "src", "scratch.ts"), "export const s = 1;\n");
    const untracked = cli([...base, "--out", join(fixture.root, "o2a")]);
    assert.equal(untracked.status, 2);
    assert.match(untracked.stderr, /untracked files/);
    rmSync(join(corpusDir, "app", "src", "scratch.ts"));
    writeFileSync(join(corpusDir, "app", "src", "a.ts"), "export const a = 2;\n");
    const dirty = cli([...base, "--out", join(fixture.root, "o2")]);
    assert.equal(dirty.status, 2);
    assert.match(dirty.stderr, /local changes/);
    const size = cli([...base, "--out", join(fixture.root, "o3"), "--sample-size=-1"]);
    assert.equal(size.status, 2);
    assert.match(size.stderr, /--sample-size/);
  } finally {
    rmSync(fixture.root, { recursive: true, force: true });
  }
});

test("sample passes --args to fallow and skips excerpts for directory anchors", () => {
  const fixture = makeFixture();
  try {
    const cli = withLedger(fixture);
    const out = join(fixture.root, "out");
    const result = cli(
      [
        "sample",
        "--fallow-bin",
        fixture.fake,
        "--corpus-dir",
        join(fixture.root, "c"),
        "--out",
        out,
        "--args=--css --flag",
      ],
      { FAKE_DIR_FINDING: "1" },
    );
    assert.equal(result.status, 0, result.stderr);
    const manifest = JSON.parse(
      readFileSync(join(out, "mirrored-directory", "sample.json"), "utf8"),
    );
    assert.deepEqual(manifest.args, ["--css", "--flag"]);
    const items = JSON.parse(readFileSync(join(out, "mirrored-directory", "review.json"), "utf8"));
    assert.equal(items[0].snippet, null);
  } finally {
    rmSync(fixture.root, { recursive: true, force: true });
  }
});

test("sample --enable-rules uses a temp config and scopes output to enabled rules", () => {
  const fixture = makeFixture();
  try {
    const cli = withLedger(fixture);
    const out = join(fixture.root, "out");
    const corpusDir = join(fixture.root, "c");
    const result = cli(
      [
        "sample",
        "--fallow-bin",
        fixture.fake,
        "--corpus-dir",
        corpusDir,
        "--out",
        out,
        "--enable-rules=duplicate-prop-shape",
      ],
      { FAKE_CONFIG_RULE: "1" },
    );
    assert.equal(result.status, 0, result.stderr);
    const manifest = JSON.parse(
      readFileSync(join(out, "duplicate-prop-shape", "sample.json"), "utf8"),
    );
    assert.deepEqual(manifest.args, ["--enable-rules=duplicate-prop-shape"]);
    assert.equal(spawnSync("test", ["-e", join(out, "unused-export")]).status, 1);
    assert.equal(gitIn(join(corpusDir, "app"), ["status", "--porcelain"]), "");
    const conflict = cli([
      "sample",
      "--fallow-bin",
      fixture.fake,
      "--corpus-dir",
      corpusDir,
      "--out",
      join(fixture.root, "out2"),
      "--args=--config foo.json",
      "--enable-rules=duplicate-prop-shape",
    ]);
    assert.equal(conflict.status, 2);
    assert.match(conflict.stderr, /cannot be combined/);
  } finally {
    rmSync(fixture.root, { recursive: true, force: true });
  }
});

test("an unknown option is an error with exit code 2", () => {
  const result = run(["summary", "--no-such-option"]);
  assert.equal(result.status, 2);
  assert.match(result.stderr, /no-such-option/);
});

test("a failed install removes an earlier install marker", () => {
  const fixture = makeFixture();
  try {
    const cli = withLedger(fixture);
    const corpusDir = join(fixture.root, "corpus");
    const base = ["sample", "--fallow-bin", fixture.fake, "--corpus-dir", corpusDir];
    assert.equal(cli([...base, "--out", join(fixture.root, "o1")]).status, 0);
    const marker = join(corpusDir, "app", ".git", "rule-precision-installed");
    assert.equal(readFileSync(marker, "utf8").trim(), fixture.commit);
    // A lockfile makes the next run install. The stand-in installer fails.
    writeFileSync(marker, "0".repeat(40));
    const bin = join(fixture.root, "bin");
    mkdirSync(bin);
    writeFileSync(join(bin, "pnpm"), "#!/bin/sh\nexit 9\n");
    chmodSync(join(bin, "pnpm"), 0o755);
    const lockRepo = join(corpusDir, "app");
    writeFileSync(join(lockRepo, ".git", "info", "exclude"), "pnpm-lock.yaml\n");
    writeFileSync(join(lockRepo, "pnpm-lock.yaml"), "lockfileVersion: 9\n");
    const failed = cli([...base, "--out", join(fixture.root, "o2")], {
      PATH: `${bin}:${process.env.PATH}`,
    });
    assert.equal(failed.status, 2);
    assert.match(failed.stderr, /pnpm install .* exited with 9/);
    assert.equal(spawnSync("test", ["-e", marker]).status, 1);
  } finally {
    rmSync(fixture.root, { recursive: true, force: true });
  }
});

test("a rule without explain text gets a warning, and record refuses it", () => {
  const fixture = makeFixture();
  try {
    const cli = withLedger(fixture);
    const out = join(fixture.root, "out");
    const sampled = cli(
      [
        "sample",
        "--fallow-bin",
        fixture.fake,
        "--corpus-dir",
        join(fixture.root, "c"),
        "--out",
        out,
        "--args=--css",
      ],
      { FAKE_DIR_FINDING: "1", FAKE_NO_EXPLAIN: "1" },
    );
    assert.equal(sampled.status, 0, sampled.stderr);
    assert.match(sampled.stderr, /warning: fallow explain mirrored-directory has no text/);
    const ruleDir = join(out, "mirrored-directory");
    const [item] = JSON.parse(readFileSync(join(ruleDir, "review.json"), "utf8"));
    const verdicts = join(fixture.root, "v.json");
    writeFileSync(
      verdicts,
      JSON.stringify({
        reviewed_on: "2026-11-25",
        verdicts: [{ project: "app", id: item.id, verdict: "real" }],
      }),
    );
    const refused = cli(["record", "--in", ruleDir, "--verdicts", verdicts]);
    assert.equal(refused.status, 2);
    assert.match(refused.stderr, /has no claim of the rule/);
  } finally {
    rmSync(fixture.root, { recursive: true, force: true });
  }
});

const item = (project, id) => ({ project, id, anchor: { path: "src/a.ts", line: 1 } });
const verdict = (project, id, value) => ({
  project,
  id,
  verdict: value,
  ...(value === "noise" ? { class: "c" } : {}),
  reason: "r",
});

test("carried verdicts keep only sampled findings, and new findings need a review", () => {
  const items = [item("app", "x"), item("app", "y"), item("lib", "x")];
  const full = {
    reviewed_on: "2026-01-01",
    verdicts: [verdict("app", "x", "real"), verdict("app", "gone", "noise")],
  };
  const tiebreak = { reviewed_on: "2026-01-02", verdicts: [verdict("app", "x", "noise")] };
  const { ok, carried, fresh } = carryVerdicts(items, [full, tiebreak]);
  assert.equal(ok, true);
  assert.deepEqual(carried, [
    { reviewed_on: "2026-01-01", verdicts: [verdict("app", "x", "real")] },
    { reviewed_on: "2026-01-02", verdicts: [verdict("app", "x", "noise")] },
  ]);
  assert.deepEqual(fresh, [item("app", "y"), item("lib", "x")]);
  assert.deepEqual(carryVerdicts(items, [{ reviewed_on: "2026-01-01" }]).errors, [
    "review 1 has no verdicts array",
  ]);
  assert.equal(carryVerdicts(items, []).ok, false);
});

test("carry writes one carried file per earlier review and the new findings", () => {
  const root = mkdtempSync(join(tmpdir(), "rule-precision-carry-"));
  try {
    const dir = join(root, "unused-export");
    mkdirSync(dir);
    writeFileSync(join(dir, "review.json"), JSON.stringify([item("app", "x"), item("app", "y")]));
    const old = join(root, "verdicts.json");
    writeFileSync(
      old,
      JSON.stringify({ reviewed_on: "2026-01-01", verdicts: [verdict("app", "x", "real")] }),
    );
    const result = run(["carry", "--in", dir, "--from", old]);
    assert.equal(result.status, 0, result.stderr);
    const read = (name) => JSON.parse(readFileSync(join(dir, name), "utf8"));
    assert.deepEqual(read("carried.0.json").verdicts, [verdict("app", "x", "real")]);
    assert.deepEqual(read("review.new.json"), [item("app", "y")]);
    assert.match(result.stdout, /1 carried, 1 new/);
    assert.equal(run(["carry", "--in", dir]).status, 2);
    const again = run(["carry", "--in", dir, "--from", old]);
    assert.equal(again.status, 2);
    assert.match(again.stderr, /already has carried\.0\.json/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a v4 report without findings rows is an error, not an empty precision map", () => {
  const report = { kind: "dead-code", protocol_version: 1 };

  assert.equal(findingsByRule({ ...report, findings: [] }).size, 0);
  assert.throws(() => findingsByRule(report), /dead-code report has no findings array/);
});

test("v4 security rows group by category", () => {
  const details = { category: "ssrf", path: "a.ts", line: 1, col: 1 };
  const rules = findingsByRule({
    kind: "security",
    protocol_version: 1,
    findings: [{ rule: "ssrf", finding_id: "sec1:ssrf:1", details }],
  });

  assert.deepEqual([...rules.keys()], ["ssrf"]);
});

test("retire CLI marks a project as tuning and sample refuses to sample it", () => {
  const fixture = makeFixture();
  try {
    const cli = withLedger(fixture);
    const retired = cli([
      "retire",
      "app",
      "--ref",
      "https://github.com/fallow-rs/fallow/pull/7777",
      "--date",
      "2026-12-27",
    ]);
    assert.equal(retired.status, 0, retired.stderr);
    assert.match(retired.stdout, /retired app as tuning/);

    const saved = JSON.parse(
      readFileSync(join(fixture.root, "repo", "benchmarks", "rule-precision.json"), "utf8"),
    );
    assert.equal(saved.corpus.app.role, "tuning");
    assert.deepEqual(saved.corpus.app.tuned_by, [
      { ref: "https://github.com/fallow-rs/fallow/pull/7777", date: "2026-12-27" },
    ]);

    const refusedExplicit = cli([
      "sample",
      "--fallow-bin",
      fixture.fake,
      "--corpus-dir",
      join(fixture.root, "corpus"),
      "--out",
      join(fixture.root, "out1"),
      "--projects",
      "app",
    ]);
    assert.equal(refusedExplicit.status, 2);
    assert.match(refusedExplicit.stderr, /not a held_out project/);

    const refusedDefault = cli([
      "sample",
      "--fallow-bin",
      fixture.fake,
      "--corpus-dir",
      join(fixture.root, "corpus"),
      "--out",
      join(fixture.root, "out2"),
    ]);
    assert.equal(refusedDefault.status, 2);
    assert.match(refusedDefault.stderr, /no held_out default projects/);
  } finally {
    rmSync(fixture.root, { recursive: true, force: true });
  }
});

test("check CLI fails when a default error rule has fewer than 30 judged held-out samples", () => {
  const fixture = makeFixture();
  try {
    const cli = withLedger(fixture);
    const repoDir = join(fixture.root, "repo");
    mkdirSync(join(repoDir, "npm", "fallow"), { recursive: true });
    writeFileSync(
      join(repoDir, "npm", "fallow", "capabilities.json"),
      JSON.stringify({
        rules: [{ id: "unused-export", command: "dead-code", default_severity: "error" }],
      }),
    );
    const ledger = {
      schema_version: 1,
      corpus: {
        app: { repo: "owner/app", commit: fixture.commit, role: "held_out", tuned_by: [] },
      },
      rows: [
        row([
          counts({
            project: "app",
            commit: fixture.commit,
            findings: 20,
            sampled: 10,
            real: 10,
            noise: 0,
            unsure: 0,
          }),
        ]),
      ],
    };
    writeFileSync(join(repoDir, "benchmarks", "rule-precision.json"), JSON.stringify(ledger));
    writeFileSync(join(repoDir, "benchmarks", "rule-precision-summary.md"), renderSummary(ledger));
    const failed = cli(["check"]);
    assert.equal(failed.status, 2);
    assert.match(
      failed.stderr,
      /default error rule unused-export \(dead-code\) has 10 judged held-out samples/,
    );

    const baseFile = join(fixture.root, "base-ledger.json");
    writeFileSync(
      baseFile,
      JSON.stringify({
        ...ledger,
        corpus: {
          app: {
            repo: "owner/app",
            commit: fixture.commit,
            role: "tuning",
            tuned_by: [{ ref: "https://github.com/fallow-rs/fallow/pull/1", date: "2026-12-27" }],
          },
        },
      }),
    );
    const reverted = cli(["check", "--base", baseFile]);
    assert.equal(reverted.status, 2);
    assert.match(reverted.stderr, /tuning project cannot return to held_out/);

    writeFileSync(
      join(repoDir, "npm", "fallow", "capabilities.json"),
      JSON.stringify({ rules: [] }),
    );
    const emptyCaps = cli(["check"]);
    assert.equal(emptyCaps.status, 2);
    assert.match(emptyCaps.stderr, /has no rules array/);

    rmSync(join(repoDir, "npm", "fallow", "capabilities.json"));
    const missingCaps = cli(["check"]);
    assert.equal(missingCaps.status, 2);
    assert.match(missingCaps.stderr, /does not exist/);
  } finally {
    rmSync(fixture.root, { recursive: true, force: true });
  }
});
