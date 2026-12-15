import assert from "node:assert/strict";
import test from "node:test";
import {
  groups,
  machSymbols,
  parseCrates,
  parseSections,
  parseSymbols,
  violations,
} from "./binary-size-ledger.mjs";

test("size addresses select data and nm sizes are hexadecimal", () => {
  const sections = parseSections(
    "fallow  :\nsection size addr\n.text 240 4096\n.rodata 16385 8192\nTotal 16625",
  );
  assert.deepEqual(sections[".rodata"], { address: 8192, size: 16385 });
  const symbols =
    parseSymbols(`00001000 000a t <fallow_cli::DuplicationArgs as clap::Args>::augment_args
00001000 000a T alias
00001020 001f t <fallow_types::AnalysisResults as core::clone::Clone>::clone
00002000 4001 r TABLE`);
  assert.equal(symbols.length, 3);
  assert.equal(symbols[0].size, 16385);
  const bytes = groups(
    [
      ...symbols,
      { name: "cssparser_color::parse", size: 23 },
      { name: "fallow_mutation_runner::run", size: 10 },
    ],
    symbols.slice(0, 1),
    { skills: 37, ruleDocs: 62 },
  );
  assert.equal(bytes.clap, 10);
  assert.equal(bytes.results, 31);
  assert.equal(bytes.embeddedData, 16385);
  assert.equal(bytes.css, 23);
  assert.equal(bytes.mutation, 10);
  assert.equal(bytes.skills, 37);
  assert.equal(bytes.ruleDocs, 62);
  assert.throws(() => parseSymbols("no symbols"));
});

test("Mach-O estimates stop at section boundaries", () => {
  const rows = machSymbols("1000 t foo\n100a T bar\n2000 r baz", {
    __text: { address: 4096, size: 24 },
    __const: { address: 8192, size: 7 },
  });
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

test("reject one extra group byte and a lower file budget for either build", () => {
  const fixture = {
    minimal: { stripped: 100, groups: { audit: 7 } },
    default: { stripped: 130, groups: { audit: 8 } },
  };
  assert.deepEqual(violations(fixture, fixture), []);
  for (const name of ["minimal", "default"]) {
    const current = structuredClone(fixture);
    current[name].groups.audit++;
    assert.deepEqual(violations(current, fixture), [
      name + ".audit: " + current[name].groups.audit + " > " + fixture[name].groups.audit + " B",
    ]);
    const budget = structuredClone(fixture);
    budget[name].stripped--;
    assert.deepEqual(violations(fixture, budget), [
      name + ".stripped: " + fixture[name].stripped + " > " + budget[name].stripped + " B",
    ]);
    delete budget[name].groups.audit;
    assert.throws(() => violations(fixture, budget), /Invalid bytes/u);
  }
});
