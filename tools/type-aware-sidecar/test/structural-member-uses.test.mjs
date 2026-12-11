import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { sync } from "../src/backend.mjs";
import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";
import { parseRequest } from "../src/protocol.mjs";
import { analyzeSemanticQueries } from "../src/semantic.mjs";

const write = (root, relativePath, contents) => {
  const fileName = path.join(root, relativePath);
  mkdirSync(path.dirname(fileName), { recursive: true });
  writeFileSync(fileName, contents);
};

const utf8Position = (source, marker, occurrence = 1) => {
  let offset = -1;
  for (let count = 0; count < occurrence; count += 1) {
    offset = source.indexOf(marker, offset + 1);
    assert.notEqual(offset, -1, `missing marker ${marker} (#${occurrence})`);
  }
  const before = source.slice(0, offset);
  const lines = before.split("\n");
  return {
    line: lines.length,
    col: Buffer.byteLength(lines.at(-1), "utf8"),
  };
};

const memberQuery = (
  id,
  { file, source, owner, name, kind = "class_method", marker = name, occurrence = 1 },
) => ({
  id,
  operation: "symbol-use",
  framework_contracts: [],
  symbol: {
    path: file,
    namespace: "value",
    declaration_kind: kind,
    exported_name: name,
    local_name: name,
    owner,
    ...utf8Position(source, marker, occurrence),
  },
});

const analyzeProject = (files, queries) => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-type-aware-structural-"));
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: {
          target: "ES2022",
          module: "ESNext",
          moduleResolution: "bundler",
          strict: true,
          allowImportingTsExtensions: true,
          noEmit: true,
        },
        include: ["src/**/*.ts"],
      }),
    );
    for (const [relativePath, contents] of Object.entries(files)) {
      write(root, relativePath, contents);
    }
    const request = parseRequest({
      protocol_version: WIRE_PROTOCOL_VERSION,
      operation: ANALYSIS_OPERATION,
      root,
      projects: ["tsconfig.json"],
      evidence_limit: 40,
      queries,
    });
    return analyzeSemanticQueries(request);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

test("credits structural-interface and generic-constraint calls with witnessed flow", () => {
  const consumer = [
    "export interface Pingable {",
    "  ping(): void;",
    "}",
    "export function notify(target: Pingable): void {",
    "  target.ping();",
    "}",
    "export function stopAll<T extends { stop(): void }>(items: readonly T[]): void {",
    "  for (const item of items) item.stop();",
    "}",
    "",
  ].join("\n");
  const impl = [
    "export class Concrete {",
    "  ping(): void {}",
    "  stop(): void {}",
    "  unused(): void {}",
    "}",
    "",
  ].join("\n");
  const entry = [
    'import { notify, stopAll } from "./consumer.ts";',
    'import { Concrete } from "./impl.ts";',
    "const c = new Concrete();",
    "notify(c);",
    "stopAll([c]);",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/consumer.ts": consumer, "src/impl.ts": impl, "src/entry.ts": entry },
    [
      memberQuery(0, { file: "src/impl.ts", source: impl, owner: "Concrete", name: "ping" }),
      memberQuery(1, { file: "src/impl.ts", source: impl, owner: "Concrete", name: "stop" }),
      memberQuery(2, { file: "src/impl.ts", source: impl, owner: "Concrete", name: "unused" }),
    ],
  );

  const [ping, stop, unused] = response.results;
  assert.equal(ping.assertion, "confirmed-used");
  assert.equal(ping.status, "complete");
  assert.equal(ping.data.closed_world_eligible, false);
  assert.equal(ping.evidence[0].path, "src/consumer.ts");
  assert.equal(ping.evidence[0].role, "structural-call");

  assert.equal(stop.assertion, "confirmed-used");
  assert.equal(stop.status, "complete");
  assert.equal(stop.data.closed_world_eligible, false);
  assert.equal(stop.evidence[0].path, "src/consumer.ts");
  assert.equal(stop.evidence[0].role, "structural-call");

  assert.equal(unused.assertion, "confirmed-no-static-references");
  assert.equal(unused.status, "complete");
  assert.equal(unused.data.closed_world_eligible, true);
});

test("witnessed-flow guard credits only the flowed class and abstains unrelated structural matches", () => {
  const classCount = 30;
  const classesSource = [
    ...Array.from(
      { length: classCount },
      (_, index) => `export class C${index} {\n  dispose(): void {}\n}`,
    ),
    "",
  ].join("\n");
  const consumer = [
    "export function consume(target: { dispose(): void }): void {",
    "  target.dispose();",
    "}",
    "",
  ].join("\n");
  const entry = [
    'import { consume } from "./consumer.ts";',
    'import { C0, C1, C2 } from "./classes.ts";',
    "consume(new C0());",
    // Passing C1 to `any`, `object`, `{}`, or its own class type must not witness flow.
    "const raw: unknown = new C1();",
    "const obj: object = new C1();",
    "const empty: {} = new C1();",
    "const same: C1 = new C1();",
    "console.log(new C2(), raw, obj, empty, same);",
    "",
  ].join("\n");

  const queries = Array.from({ length: classCount }, (_, index) =>
    memberQuery(index, {
      file: "src/classes.ts",
      source: classesSource,
      owner: `C${index}`,
      name: "dispose",
      occurrence: index + 1,
    }),
  );

  const response = analyzeProject(
    { "src/classes.ts": classesSource, "src/consumer.ts": consumer, "src/entry.ts": entry },
    queries,
  );

  const c0 = response.results[0];
  assert.equal(c0.assertion, "confirmed-used");
  assert.equal(c0.status, "complete");
  assert.equal(c0.evidence[0].role, "structural-call");
  assert.equal(c0.data.closed_world_eligible, false);

  for (let index = 1; index < classCount; index += 1) {
    const result = response.results[index];
    assert.equal(result.assertion, "no-confirmed-use", `C${index}`);
    assert.equal(result.status, "partial", `C${index}`);
    assert.equal(result.reasonCode, "virtual-dispatch", `C${index}`);
    assert.equal(result.data.closed_world_eligible, false, `C${index}`);
  }
});

test("abstains with virtual-dispatch for external interfaces, unrelated classes, and object literals", () => {
  const impl = [
    "export class Worker {",
    "  fromExt(): void {}",
    "  fromClass(): void {}",
    "  fromLiteral(): void {}",
    "}",
    "",
  ].join("\n");
  const consumer = [
    'import type { ExternalRunner } from "ext-lib";',
    'import { Worker } from "./impl.ts";',
    "class OtherClass {",
    "  fromClass(): void {}",
    "}",
    "export function runExt(runner: ExternalRunner): void {",
    "  runner.fromExt();",
    "}",
    "export function runClass(other: OtherClass): void {",
    "  other.fromClass();",
    "}",
    "export function runLiteral(): void {",
    "  const literal = { fromLiteral(): void {} };",
    "  literal.fromLiteral();",
    "}",
    "runExt(new Worker());",
    "runClass(new OtherClass());",
    "runLiteral();",
    "",
  ].join("\n");

  const response = analyzeProject(
    {
      "node_modules/ext-lib/package.json": JSON.stringify({
        name: "ext-lib",
        version: "1.0.0",
        types: "index.d.ts",
      }),
      "node_modules/ext-lib/index.d.ts": "export interface ExternalRunner { fromExt(): void; }\n",
      "src/impl.ts": impl,
      "src/consumer.ts": consumer,
    },
    [
      memberQuery(0, { file: "src/impl.ts", source: impl, owner: "Worker", name: "fromExt" }),
      memberQuery(1, { file: "src/impl.ts", source: impl, owner: "Worker", name: "fromClass" }),
      memberQuery(2, { file: "src/impl.ts", source: impl, owner: "Worker", name: "fromLiteral" }),
    ],
  );

  for (const result of response.results) {
    assert.equal(result.assertion, "no-confirmed-use", `query ${result.queryId}`);
    assert.equal(result.status, "partial", `query ${result.queryId}`);
    assert.equal(result.reasonCode, "virtual-dispatch", `query ${result.queryId}`);
    assert.equal(result.data.closed_world_eligible, false, `query ${result.queryId}`);
  }
});

test("rejects incompatible signatures, unsatisfied intersections, and non-public members", () => {
  const impl = [
    "export class Service {",
    "  run(value: number): void { void value; }",
    "  ping(): void {}",
    "  private hidden(): void {}",
    "  protected subOnly(): void {}",
    "}",
    "",
  ].join("\n");
  const consumer = [
    "export interface StringRunner<T> { run(value: T): void; }",
    "export interface ExtraPing { ping(): void; extra: number; }",
    "export interface PublicHidden { hidden(): void; }",
    "export interface PublicSub { subOnly(): void; }",
    "export function callRunner(r: StringRunner<string>): void { r.run('ok'); }",
    "export function callExtra(x: ExtraPing & { tag: string }): void { x.ping(); }",
    "export function callHidden(x: PublicHidden): void { x.hidden(); }",
    "export function callSub(x: PublicSub): void { x.subOnly(); }",
    "export function callAny(x: any): void { x.ping(); }",
    "",
  ].join("\n");

  const response = analyzeProject({ "src/impl.ts": impl, "src/consumer.ts": consumer }, [
    memberQuery(0, { file: "src/impl.ts", source: impl, owner: "Service", name: "run" }),
    memberQuery(1, { file: "src/impl.ts", source: impl, owner: "Service", name: "ping" }),
    memberQuery(2, { file: "src/impl.ts", source: impl, owner: "Service", name: "hidden" }),
    memberQuery(3, { file: "src/impl.ts", source: impl, owner: "Service", name: "subOnly" }),
  ]);

  for (const result of response.results) {
    assert.equal(result.assertion, "confirmed-no-static-references", `query ${result.queryId}`);
    assert.equal(result.status, "complete", `query ${result.queryId}`);
    assert.equal(result.data.closed_world_eligible, true, `query ${result.queryId}`);
  }
});

test("supports getters, setters, properties, static members, optional chaining, element access, and destructuring", () => {
  const impl = [
    "export class Model {",
    "  get label(): string { return 'x'; }",
    "  set written(value: number) { void value; }",
    "  count = 1;",
    "  opt(): void {}",
    "  bracket(): void {}",
    "  destruct(): void {}",
    "  static boot(): void {}",
    "}",
    "",
  ].join("\n");
  const consumer = [
    "export interface Labeled { readonly label: string; }",
    "export interface Writable { written: number; }",
    "export interface Counted { count: number; }",
    "export interface OptionalPing { opt(): void; }",
    "export interface Bracketed { bracket(): void; }",
    "export interface Destructured { destruct(): void; }",
    "export interface Bootable { boot(): void; }",
    "export function readLabel(x: Labeled): string { return x.label; }",
    "export function writeVal(x: Writable): void { x.written = 2; }",
    "export function readCount(x: Counted): number { return x.count; }",
    "export function callOpt(x: OptionalPing | null): void { x?.opt(); }",
    "export function callBracket(x: Bracketed): void { x['bracket'](); }",
    "export function callDestruct(x: Destructured): void { const { destruct } = x; destruct(); }",
    "export function callBoot(x: Bootable): void { x.boot(); }",
    "",
  ].join("\n");
  const entry = [
    'import { readLabel, writeVal, readCount, callOpt, callBracket, callDestruct, callBoot } from "./consumer.ts";',
    'import { Model } from "./impl.ts";',
    "const m = new Model();",
    "readLabel(m);",
    "writeVal(m);",
    "readCount(m);",
    "callOpt(m);",
    "callBracket(m);",
    "callDestruct(m);",
    "callBoot(Model);",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/impl.ts": impl, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [
      memberQuery(0, { file: "src/impl.ts", source: impl, owner: "Model", name: "label" }),
      memberQuery(1, { file: "src/impl.ts", source: impl, owner: "Model", name: "written" }),
      memberQuery(2, {
        file: "src/impl.ts",
        source: impl,
        owner: "Model",
        name: "count",
        kind: "class_property",
      }),
      memberQuery(3, { file: "src/impl.ts", source: impl, owner: "Model", name: "opt" }),
      memberQuery(4, { file: "src/impl.ts", source: impl, owner: "Model", name: "bracket" }),
      memberQuery(5, { file: "src/impl.ts", source: impl, owner: "Model", name: "destruct" }),
      memberQuery(6, { file: "src/impl.ts", source: impl, owner: "Model", name: "boot" }),
    ],
  );

  for (const result of response.results) {
    assert.equal(result.assertion, "confirmed-used", `query ${result.queryId}`);
    assert.equal(result.status, "complete", `query ${result.queryId}`);
    assert.equal(result.evidence[0].role, "structural-call", `query ${result.queryId}`);
    assert.equal(result.data.closed_world_eligible, false, `query ${result.queryId}`);
  }
});

test("handles generic containers, utility types, generic classes, callbacks, and multi-parameter isolation", () => {
  const impl = [
    "export class Concrete {",
    "  fromReadonly(): void {}",
    "  fromBus(): void {}",
    "  fromCallback(): void {}",
    "  fromFirst(): void {}",
    "  fromSecond(): void {}",
    "}",
    "export class Box<T> {",
    "  constructor(private value: T) {}",
    "  getValue(): T { return this.value; }",
    "}",
    "export default class {",
    "  anonPing(): void {}",
    "}",
    "",
  ].join("\n");
  const consumer = [
    "export interface ReadonlyBase { fromReadonly(): void; }",
    "export interface BusItem { fromBus(): void; }",
    "export interface CallbackItem { fromCallback(): void; }",
    "export interface First { fromFirst(): void; }",
    "export interface Second { fromSecond(): void; }",
    "export interface NumGetter { getValue(): number; }",
    "export interface AnonPingable { anonPing(): void; }",
    "export class Bus<T extends BusItem> {",
    "  items: T[] = [];",
    "  add(item: T): void { this.items.push(item); }",
    "  flush(): void { for (const item of this.items) item.fromBus(); }",
    "}",
    "export function useReadonly(x: Readonly<ReadonlyBase>): void { x.fromReadonly(); }",
    "export function handleCb(x: CallbackItem): void { x.fromCallback(); }",
    "export function pair<A extends First, B extends Second>(a: A, b: B): void {",
    "  a.fromFirst();",
    "  b.fromSecond();",
    "}",
    "export function readNum(g: NumGetter): number { return g.getValue(); }",
    "export function pingAnon(x: AnonPingable): void { x.anonPing(); }",
    "",
  ].join("\n");
  const entry = [
    'import { Bus, useReadonly, handleCb, pair, readNum, pingAnon } from "./consumer.ts";',
    'import DefaultAnon, { Concrete, Box } from "./impl.ts";',
    "class OnlySecond { fromSecond(): void {} }",
    "const c = new Concrete();",
    "useReadonly(c);",
    "const bus = new Bus<Concrete>();",
    "bus.add(c);",
    "[c].forEach(handleCb);",
    // Concrete is passed only as A (First), never as B (Second).
    "pair(c, new OnlySecond());",
    "readNum(new Box(42));",
    "pingAnon(new DefaultAnon());",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/impl.ts": impl, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [
      memberQuery(0, {
        file: "src/impl.ts",
        source: impl,
        owner: "Concrete",
        name: "fromReadonly",
      }),
      memberQuery(1, { file: "src/impl.ts", source: impl, owner: "Concrete", name: "fromBus" }),
      memberQuery(2, {
        file: "src/impl.ts",
        source: impl,
        owner: "Concrete",
        name: "fromCallback",
      }),
      memberQuery(3, { file: "src/impl.ts", source: impl, owner: "Concrete", name: "fromFirst" }),
      memberQuery(4, { file: "src/impl.ts", source: impl, owner: "Concrete", name: "fromSecond" }),
      memberQuery(5, { file: "src/impl.ts", source: impl, owner: "Box", name: "getValue" }),
      memberQuery(6, { file: "src/impl.ts", source: impl, owner: "default", name: "anonPing" }),
    ],
  );

  for (const id of [0, 1, 2, 3, 5, 6]) {
    const result = response.results[id];
    assert.equal(result.assertion, "confirmed-used", `query ${id}`);
    assert.equal(result.status, "complete", `query ${id}`);
    assert.equal(result.evidence[0].role, "structural-call", `query ${id}`);
  }

  // Concrete was passed only for type parameter A, not B.
  const fromSecond = response.results[4];
  assert.equal(fromSecond.assertion, "no-confirmed-use");
  assert.equal(fromSecond.status, "partial");
  assert.equal(fromSecond.reasonCode, "virtual-dispatch");
  assert.equal(fromSecond.data.closed_world_eligible, false);
});

test("keeps directly used and contract-preserved members complete despite unflowed structural calls", () => {
  const source = [
    "export interface DirectSibling { work(): void; }",
    "export interface Contracted { run(): void; }",
    "export interface OtherContracted { run(): void; }",
    "export function callSibling(x: DirectSibling): void { x.work(); }",
    "export function callOther(x: OtherContracted): void { x.run(); }",
    "export class Worker implements Contracted {",
    "  work(): void {}",
    "  run(): void {}",
    "}",
    "new Worker().work();",
    "",
  ].join("\n");

  const response = analyzeProject({ "src/worker.ts": source }, [
    memberQuery(0, {
      file: "src/worker.ts",
      source,
      owner: "Worker",
      name: "work",
      marker: "work(): void {}",
    }),
    memberQuery(1, {
      file: "src/worker.ts",
      source,
      owner: "Worker",
      name: "run",
      marker: "run(): void {}",
    }),
  ]);

  const [work, run] = response.results;
  assert.equal(work.assertion, "confirmed-used");
  assert.equal(work.status, "complete");
  assert.deepEqual(work.omissions, []);

  assert.equal(run.assertion, "contract-preserved");
  assert.equal(run.status, "complete");
  assert.deepEqual(run.omissions, []);
});

test("fails closed with virtual-dispatch for generic classes on external or unproved receivers", () => {
  const impl = [
    "export class GenericBox<T> {",
    "  constructor(private value: T) {}",
    "  ping(): T { return this.value; }",
    "}",
    "",
  ].join("\n");
  const consumer = [
    'import type { ExtNum } from "ext-num";',
    'import { GenericBox } from "./impl.ts";',
    "export function runExt(x: ExtNum): number { return x.ping(); }",
    "runExt(new GenericBox(42));",
    "",
  ].join("\n");

  const response = analyzeProject(
    {
      "node_modules/ext-num/package.json": JSON.stringify({
        name: "ext-num",
        version: "1.0.0",
        types: "index.d.ts",
      }),
      "node_modules/ext-num/index.d.ts": "export interface ExtNum { ping(): number; }\n",
      "src/impl.ts": impl,
      "src/consumer.ts": consumer,
    },
    [memberQuery(0, { file: "src/impl.ts", source: impl, owner: "GenericBox", name: "ping" })],
  );

  const [result] = response.results;
  assert.equal(result.assertion, "no-confirmed-use");
  assert.equal(result.status, "partial");
  assert.equal(result.reasonCode, "virtual-dispatch");
  assert.equal(result.data.closed_world_eligible, false);
});

test("evaluates nominal subclasses inheriting a base member for structural receivers", () => {
  const impl = [
    "export class Base {",
    "  ping(): void {}",
    "  unflowed(): void {}",
    "}",
    "export class Sub extends Base {",
    "  flag = 1;",
    "}",
    "",
  ].join("\n");
  const consumer = [
    "export function run(x: { ping(): void; flag: number }): void { x.ping(); }",
    "export function runOther(x: { unflowed(): void; flag: number }): void { x.unflowed(); }",
    "",
  ].join("\n");
  const entry = [
    'import { run } from "./consumer.ts";',
    'import { Sub } from "./impl.ts";',
    "run(new Sub());",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/impl.ts": impl, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [
      memberQuery(0, { file: "src/impl.ts", source: impl, owner: "Base", name: "ping" }),
      memberQuery(1, { file: "src/impl.ts", source: impl, owner: "Base", name: "unflowed" }),
    ],
  );

  const [ping, unflowed] = response.results;
  assert.equal(ping.assertion, "confirmed-used");
  assert.equal(ping.status, "complete");
  assert.equal(ping.evidence[0].role, "structural-call");
  assert.equal(ping.evidence[0].via[0].path, "src/entry.ts");
  assert.equal(ping.evidence[0].via[0].relation, "structural-flow");

  assert.equal(unflowed.assertion, "no-confirmed-use");
  assert.equal(unflowed.status, "partial");
  assert.equal(unflowed.reasonCode, "virtual-dispatch");
  assert.equal(unflowed.data.closed_world_eligible, false);
});

test("does not credit when flow enters an unrelated function taking the same interface", () => {
  const impl = [
    "export class C { ping(): void {} }",
    "export class Other { ping(): void {} }",
    "",
  ].join("\n");
  const consumer = [
    "export interface R { ping(): void; }",
    "export function park(r: R): void { void r; }",
    "export function run(r: R): void { r.ping(); }",
    "",
  ].join("\n");
  const entry = [
    'import { park, run } from "./consumer.ts";',
    'import { C, Other } from "./impl.ts";',
    "park(new C());",
    "run(new Other());",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/impl.ts": impl, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [
      memberQuery(0, {
        file: "src/impl.ts",
        source: impl,
        owner: "C",
        name: "ping",
        occurrence: 1,
      }),
      memberQuery(1, {
        file: "src/impl.ts",
        source: impl,
        owner: "Other",
        name: "ping",
        occurrence: 2,
      }),
    ],
  );

  const [cPing, otherPing] = response.results;
  assert.equal(cPing.assertion, "no-confirmed-use");
  assert.equal(cPing.status, "partial");
  assert.equal(cPing.reasonCode, "virtual-dispatch");
  assert.equal(cPing.data.closed_world_eligible, false);

  assert.equal(otherPing.assertion, "confirmed-used");
  assert.equal(otherPing.status, "complete");
  assert.equal(otherPing.evidence[0].role, "structural-call");
});

test("preserves witness provenance across files and keeps structural evidence alongside direct fixture uses", () => {
  const impl = "export class Concrete {\n  ping(): void {}\n}\n";
  const consumer = [
    "export interface Pingable { ping(): void; }",
    "export function run(x: Pingable): void { x.ping(); }",
    "",
  ].join("\n");
  const fixtureHelper = [
    'import { Concrete } from "../impl.ts";',
    "export function unusedFixture(): void { new Concrete().ping(); }",
    "",
  ].join("\n");
  const testCaller = [
    'import { run } from "./consumer.ts";',
    'import { Concrete } from "./impl.ts";',
    "run(new Concrete());",
    "",
  ].join("\n");
  const prodCaller = [
    'import { run } from "./consumer.ts";',
    'import { Concrete } from "./impl.ts";',
    "run(new Concrete());",
    "",
  ].join("\n");

  const response = analyzeProject(
    {
      "src/impl.ts": impl,
      "src/consumer.ts": consumer,
      "src/fixtures/helper.ts": fixtureHelper,
      "src/consumer.test.ts": testCaller,
      "src/entry.ts": prodCaller,
    },
    [memberQuery(0, { file: "src/impl.ts", source: impl, owner: "Concrete", name: "ping" })],
  );

  const [result] = response.results;
  assert.equal(result.assertion, "confirmed-used");
  const witnessPaths = result.evidence
    .filter((item) => item.role === "structural-call")
    .map((item) => item.via?.[0]?.path)
    .toSorted();
  assert.deepEqual(witnessPaths, ["src/consumer.test.ts", "src/entry.ts"]);
});

test("isolates nested tuple generic parameters and ignores phantom explicit type arguments", () => {
  const impl = [
    "export class First { ping(): void {} }",
    "export class Second { ping(): void {} }",
    "export class Phantom { ping(): void {} }",
    "",
  ].join("\n");
  const consumer = [
    "export interface A { ping(): void; }",
    "export interface B { ping(): void; }",
    "export function runSecond<X extends A, Y extends B>(pair: [X, Y]): void {",
    "  pair[1].ping();",
    "}",
    "export function phantom<T extends A>(value?: T): void {",
    "  value?.ping();",
    "}",
    "",
  ].join("\n");
  const entry = [
    'import { runSecond, phantom } from "./consumer.ts";',
    'import { First, Second, Phantom } from "./impl.ts";',
    "runSecond([new First(), new Second()]);",
    "phantom<Phantom>();",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/impl.ts": impl, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [
      memberQuery(0, {
        file: "src/impl.ts",
        source: impl,
        owner: "First",
        name: "ping",
        occurrence: 1,
      }),
      memberQuery(1, {
        file: "src/impl.ts",
        source: impl,
        owner: "Second",
        name: "ping",
        occurrence: 2,
      }),
      memberQuery(2, {
        file: "src/impl.ts",
        source: impl,
        owner: "Phantom",
        name: "ping",
        occurrence: 3,
      }),
    ],
  );

  const [first, second, phantom] = response.results;
  assert.equal(first.assertion, "no-confirmed-use");
  assert.equal(first.reasonCode, "virtual-dispatch");
  assert.equal(first.data.closed_world_eligible, false);

  assert.equal(second.assertion, "confirmed-used");
  assert.equal(second.status, "complete");
  assert.equal(second.evidence[0].role, "structural-call");

  assert.equal(phantom.assertion, "no-confirmed-use");
  assert.equal(phantom.reasonCode, "virtual-dispatch");
  assert.equal(phantom.data.closed_world_eligible, false);
});

test("fails closed with virtual-dispatch when isTypeAssignableTo throws", () => {
  const impl = "export class Concrete {\n  ping(): void {}\n}\n";
  const consumer = [
    "export interface Pingable { ping(): void; }",
    "export function run(x: Pingable): void { x.ping(); }",
    "",
  ].join("\n");
  const entry = [
    'import { run } from "./consumer.ts";',
    'import { Concrete } from "./impl.ts";',
    "run(new Concrete());",
    "",
  ].join("\n");

  const prototype = sync.Checker.prototype;
  const original = Object.getOwnPropertyDescriptor(prototype, "isTypeAssignableTo");
  const throwingDescriptor = original.get
    ? {
        ...original,
        get() {
          return () => {
            throw new Error("injected checker failure");
          };
        },
      }
    : {
        ...original,
        value() {
          throw new Error("injected checker failure");
        },
      };
  Object.defineProperty(prototype, "isTypeAssignableTo", throwingDescriptor);
  try {
    const response = analyzeProject(
      { "src/impl.ts": impl, "src/consumer.ts": consumer, "src/entry.ts": entry },
      [memberQuery(0, { file: "src/impl.ts", source: impl, owner: "Concrete", name: "ping" })],
    );
    const [result] = response.results;
    assert.equal(result.assertion, "no-confirmed-use");
    assert.equal(result.status, "partial");
    assert.equal(result.reasonCode, "virtual-dispatch");
    assert.equal(result.data.closed_world_eligible, false);
  } finally {
    Object.defineProperty(prototype, "isTypeAssignableTo", original);
  }
});

test("keeps getSignaturesOfType calls bounded linearly across many pending classes", () => {
  const count = 30;
  const classesSource = [
    ...Array.from({ length: count }, (_, i) => `export class C${i} { dispose(): void {} }`),
    ...Array.from({ length: count }, (_, i) => `export class U${i} { tag = ${i}; }`),
    "",
  ].join("\n");
  const consumer = [
    "export interface Disposable { dispose(): void; }",
    "export function consume(d: Disposable): void { d.dispose(); }",
    "export function ignore(x: unknown): void { void x; }",
    "",
  ].join("\n");
  const entry = [
    'import { consume, ignore } from "./consumer.ts";',
    `import { C0, ${Array.from({ length: count }, (_, i) => `U${i}`).join(", ")} } from "./classes.ts";`,
    "consume(new C0());",
    ...Array.from({ length: count }, (_, i) => `ignore(new U${i}());`),
    "",
  ].join("\n");

  const queries = Array.from({ length: count }, (_, i) =>
    memberQuery(i, {
      file: "src/classes.ts",
      source: classesSource,
      owner: `C${i}`,
      name: "dispose",
      occurrence: i + 1,
    }),
  );

  const prototype = sync.Checker.prototype;
  const original = Object.getOwnPropertyDescriptor(prototype, "getSignaturesOfType");
  let sigCalls = 0;
  const counted = original.get
    ? {
        ...original,
        get() {
          const method = original.get.call(this);
          return (...args) => {
            sigCalls += 1;
            return method(...args);
          };
        },
      }
    : {
        ...original,
        value(...args) {
          sigCalls += 1;
          return original.value.apply(this, args);
        },
      };
  Object.defineProperty(prototype, "getSignaturesOfType", counted);
  try {
    const response = analyzeProject(
      { "src/classes.ts": classesSource, "src/consumer.ts": consumer, "src/entry.ts": entry },
      queries,
    );
    assert.equal(response.results[0].assertion, "confirmed-used");
    assert.equal(response.results[1].reasonCode, "virtual-dispatch");
    assert.ok(sigCalls < 100, `expected O(N) getSignaturesOfType calls, got ${sigCalls}`);
  } finally {
    Object.defineProperty(prototype, "getSignaturesOfType", original);
  }
});

test("scans shared structural call sites regardless of multi-project order", () => {
  const shared = ["export function run(r: { ping(): void }): void {", "  r.ping();", "}", ""].join(
    "\n",
  );
  const target = ["export class C {", "  ping(): void {}", "}", ""].join("\n");
  const main = [
    'import { run } from "./shared.ts";',
    'import { C } from "./target.ts";',
    "run(new C());",
    "",
  ].join("\n");

  const runWithProjects = (projects) => {
    const root = mkdtempSync(path.join(tmpdir(), "fallow-type-aware-multiproj-"));
    try {
      const compilerOptions = {
        target: "ES2022",
        module: "ESNext",
        moduleResolution: "bundler",
        strict: true,
        allowImportingTsExtensions: true,
        noEmit: true,
      };
      write(root, "tsconfig.a.json", JSON.stringify({ compilerOptions, files: ["src/shared.ts"] }));
      write(
        root,
        "tsconfig.b.json",
        JSON.stringify({
          compilerOptions,
          files: ["src/shared.ts", "src/target.ts", "src/main.ts"],
        }),
      );
      write(root, "src/shared.ts", shared);
      write(root, "src/target.ts", target);
      write(root, "src/main.ts", main);
      const request = parseRequest({
        protocol_version: WIRE_PROTOCOL_VERSION,
        operation: ANALYSIS_OPERATION,
        root,
        projects,
        evidence_limit: 40,
        queries: [
          memberQuery(0, { file: "src/target.ts", source: target, owner: "C", name: "ping" }),
        ],
      });
      return analyzeSemanticQueries(request);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  };

  for (const order of [
    ["tsconfig.a.json", "tsconfig.b.json"],
    ["tsconfig.b.json", "tsconfig.a.json"],
  ]) {
    const response = runWithProjects(order);
    const result = response.results[0];
    assert.equal(result.status, "complete", `order ${order.join(",")}`);
    assert.equal(result.assertion, "confirmed-used", `order ${order.join(",")}`);
    assert.equal(result.data.closed_world_eligible, false);
    assert.equal(result.evidence[0].role, "structural-call");
    assert.equal(result.evidence[0].path, "src/shared.ts");
    assert.ok(
      result.evidence[0].via.some(
        (hop) => hop.relation === "structural-flow" && hop.path === "src/main.ts",
      ),
    );
  }
});

test("fails closed when getBaseTypes throws during subclass collection", () => {
  const files = {
    "src/base.ts": ["export class C {", "  ping(): void {}", "}", ""].join("\n"),
    "src/derived.ts": [
      'import { C } from "./base.ts";',
      "export class D extends C {",
      "  flag = 1;",
      "}",
      "",
    ].join("\n"),
    "src/consumer.ts": [
      "export function run(r: { ping(): void; flag: number }): void {",
      "  r.ping();",
      "}",
      "",
    ].join("\n"),
    "src/entry.ts": [
      'import { run } from "./consumer.ts";',
      'import { D } from "./derived.ts";',
      "run(new D());",
      "",
    ].join("\n"),
  };

  const prototype = sync.Checker.prototype;
  const original = Object.getOwnPropertyDescriptor(prototype, "getBaseTypes");
  if (!original) {
    return;
  }
  const failing = original.get
    ? {
        ...original,
        get() {
          return () => {
            throw new Error("injected getBaseTypes failure");
          };
        },
      }
    : {
        ...original,
        value() {
          throw new Error("injected getBaseTypes failure");
        },
      };
  Object.defineProperty(prototype, "getBaseTypes", failing);
  try {
    const response = analyzeProject(files, [
      memberQuery(0, {
        file: "src/base.ts",
        source: files["src/base.ts"],
        owner: "C",
        name: "ping",
      }),
    ]);
    assert.equal(response.results[0].assertion, "no-confirmed-use");
    assert.equal(response.results[0].status, "partial");
    assert.equal(response.results[0].reasonCode, "virtual-dispatch");
    assert.equal(response.results[0].data.closed_world_eligible, false);
  } finally {
    Object.defineProperty(prototype, "getBaseTypes", original);
  }
});

test("credits Object.assign intersection-augmented instances passed to structural receivers", () => {
  const target = ["export class C {", "  ping(): void {}", "}", ""].join("\n");
  const consumer = [
    "export function run(r: { ping(): void; flag: number }): void {",
    "  r.ping();",
    "}",
    "",
  ].join("\n");
  const entry = [
    'import { run } from "./consumer.ts";',
    'import { C } from "./target.ts";',
    "run(Object.assign(new C(), { flag: 1 }));",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/target.ts": target, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [memberQuery(0, { file: "src/target.ts", source: target, owner: "C", name: "ping" })],
  );
  const result = response.results[0];
  assert.equal(result.status, "complete");
  assert.equal(result.assertion, "confirmed-used");
  assert.equal(result.data.closed_world_eligible, false);
  assert.equal(result.evidence[0].role, "structural-call");
  assert.ok(
    result.evidence[0].via.some(
      (hop) => hop.relation === "structural-flow" && hop.path === "src/entry.ts",
    ),
  );
});

test("does not credit a base method when a subclass overrides it and only the subclass flows", () => {
  const hierarchy = [
    "export class C {",
    "  ping(): void {}",
    "}",
    "export class D extends C {",
    "  override ping(): void {}",
    "}",
    "",
  ].join("\n");
  const consumer = [
    "export function run(r: { ping(): void }): void {",
    "  r.ping();",
    "}",
    "",
  ].join("\n");
  const entry = [
    'import { run } from "./consumer.ts";',
    'import { D } from "./hierarchy.ts";',
    "run(new D());",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/hierarchy.ts": hierarchy, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [
      memberQuery(0, {
        file: "src/hierarchy.ts",
        source: hierarchy,
        owner: "C",
        name: "ping",
        occurrence: 1,
      }),
      memberQuery(1, {
        file: "src/hierarchy.ts",
        source: hierarchy,
        owner: "D",
        name: "ping",
        occurrence: 2,
      }),
    ],
  );
  assert.equal(response.results[0].assertion, "no-confirmed-use");
  assert.equal(response.results[0].status, "partial");
  assert.equal(response.results[0].reasonCode, "virtual-dispatch");
  assert.equal(response.results[0].data.closed_world_eligible, false);
  assert.equal(response.results[1].status, "complete");
  assert.equal(response.results[1].assertion, "contract-preserved");
});

test("isolates receiver property paths, class fields, and reassigned parameters", () => {
  const models = [
    "export class Other {",
    "  ping(): void {}",
    "}",
    "export class ParkedProp {",
    "  ping(): void {}",
    "}",
    "export class ParkedMethod {",
    "  ping(): void {}",
    "}",
    "export class ParkedField {",
    "  ping(): void {}",
    "}",
    "export class Reassigned {",
    "  ping(): void {}",
    "}",
    "",
  ].join("\n");
  const consumer = [
    'import { Other } from "./models.ts";',
    "export interface R { ping(): void; }",
    "export function runProp(p: { live: R; parked: R }): void {",
    "  p.live.ping();",
    "}",
    "export class Holder {",
    "  live: R = new Other();",
    "  parked?: R;",
    "  park(value: R): void { void value; }",
    "  fire(): void { this.live.ping(); }",
    "}",
    "export function runReassigned(r: R): void {",
    "  r = new Other();",
    "  r.ping();",
    "}",
    "",
  ].join("\n");
  const entry = [
    'import { Holder, runProp, runReassigned } from "./consumer.ts";',
    'import { Other, ParkedField, ParkedMethod, ParkedProp, Reassigned } from "./models.ts";',
    "runProp({ live: new Other(), parked: new ParkedProp() });",
    "const h = new Holder();",
    "h.park(new ParkedMethod());",
    "h.parked = new ParkedField();",
    "h.fire();",
    "runReassigned(new Reassigned());",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/models.ts": models, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [
      memberQuery(0, {
        file: "src/models.ts",
        source: models,
        owner: "Other",
        name: "ping",
        occurrence: 1,
      }),
      memberQuery(1, {
        file: "src/models.ts",
        source: models,
        owner: "ParkedProp",
        name: "ping",
        occurrence: 2,
      }),
      memberQuery(2, {
        file: "src/models.ts",
        source: models,
        owner: "ParkedMethod",
        name: "ping",
        occurrence: 3,
      }),
      memberQuery(3, {
        file: "src/models.ts",
        source: models,
        owner: "ParkedField",
        name: "ping",
        occurrence: 4,
      }),
      memberQuery(4, {
        file: "src/models.ts",
        source: models,
        owner: "Reassigned",
        name: "ping",
        occurrence: 5,
      }),
    ],
  );
  assert.equal(response.results[0].assertion, "confirmed-used");
  for (const index of [1, 2, 3, 4]) {
    assert.equal(response.results[index].assertion, "no-confirmed-use", `result ${index}`);
    assert.equal(response.results[index].status, "partial", `result ${index}`);
    assert.equal(response.results[index].reasonCode, "virtual-dispatch", `result ${index}`);
    assert.equal(response.results[index].data.closed_world_eligible, false);
  }
});

test("matches overloaded generic call signatures by literal tag and type-parameter position", () => {
  const target = ["export class C {", "  ping(): void {}", "}", ""].join("\n");
  const consumer = [
    "export interface R { ping(): void; }",
    "export function run<T extends R>(tag: 1, x: T): void;",
    "export function run<T extends R>(tag: 2, x: T): void;",
    "export function run<T extends R>(_tag: 1 | 2, x: T): void {",
    "  x.ping();",
    "}",
    "",
  ].join("\n");
  const entry = [
    'import { run } from "./consumer.ts";',
    'import { C } from "./target.ts";',
    "run(2, new C());",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/target.ts": target, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [memberQuery(0, { file: "src/target.ts", source: target, owner: "C", name: "ping" })],
  );
  const result = response.results[0];
  assert.equal(result.status, "complete");
  assert.equal(result.assertion, "confirmed-used");
  assert.equal(result.data.closed_world_eligible, false);
  assert.equal(result.evidence[0].role, "structural-call");
  assert.ok(
    result.evidence[0].via.some(
      (hop) => hop.relation === "structural-flow" && hop.path === "src/entry.ts",
    ),
  );
});

test("fails closed when getAliasedSymbol throws on an imported callee", () => {
  const target = ["export class C {", "  ping(): void {}", "}", ""].join("\n");
  const consumer = [
    "export interface R { ping(): void; }",
    "export function run(r: R): void {",
    "  r.ping();",
    "}",
    "",
  ].join("\n");
  const entry = [
    'import { run } from "./consumer.ts";',
    'import { C } from "./target.ts";',
    "run(new C());",
    "",
  ].join("\n");

  const prototype = sync.Checker.prototype;
  const original = Object.getOwnPropertyDescriptor(prototype, "getAliasedSymbol");
  if (!original) {
    return;
  }
  const failing = original.get
    ? {
        ...original,
        get() {
          return () => {
            throw new Error("injected getAliasedSymbol failure");
          };
        },
      }
    : {
        ...original,
        value() {
          throw new Error("injected getAliasedSymbol failure");
        },
      };
  Object.defineProperty(prototype, "getAliasedSymbol", failing);
  try {
    const response = analyzeProject(
      { "src/target.ts": target, "src/consumer.ts": consumer, "src/entry.ts": entry },
      [memberQuery(0, { file: "src/target.ts", source: target, owner: "C", name: "ping" })],
    );
    assert.equal(response.results[0].assertion, "no-confirmed-use");
    assert.equal(response.results[0].status, "partial");
    assert.equal(response.results[0].reasonCode, "virtual-dispatch");
    assert.equal(response.results[0].data.closed_world_eligible, false);
  } finally {
    Object.defineProperty(prototype, "getAliasedSymbol", original);
  }
});

test("handles declarationless argument symbols and shorthand destructuring without crashing", () => {
  const target = ["export class C {", "  ping(): void {}", "}", ""].join("\n");
  const consumer = [
    "export interface R { ping(): void; }",
    "export function helper(a: unknown): void {",
    "  void a;",
    "}",
    "export function run(box: { r: R }): void {",
    "  const { r } = box;",
    "  helper(undefined);",
    "  r.ping();",
    "}",
    "",
  ].join("\n");
  const entry = [
    'import { run } from "./consumer.ts";',
    'import { C } from "./target.ts";',
    "run({ r: new C() });",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/target.ts": target, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [memberQuery(0, { file: "src/target.ts", source: target, owner: "C", name: "ping" })],
  );
  const result = response.results[0];
  assert.equal(result.status, "complete");
  assert.equal(result.assertion, "confirmed-used");
  assert.equal(result.evidence[0].role, "structural-call");
});

test("handles synthesized default constructors without crashing in scanNewContainer", () => {
  const target = ["export class C {", "  ping(): void {}", "}", ""].join("\n");
  const consumer = [
    "export interface R { ping(): void; }",
    "export class Holder<T extends R> {",
    "  r!: T;",
    "  run(): void {",
    "    this.r.ping();",
    "  }",
    "}",
    "",
  ].join("\n");
  const entry = [
    'import { Holder } from "./consumer.ts";',
    'import { C } from "./target.ts";',
    "// @ts-expect-error default constructor takes no arguments",
    "const h = new Holder(new C());",
    "h.run();",
    "",
  ].join("\n");

  const response = analyzeProject(
    { "src/target.ts": target, "src/consumer.ts": consumer, "src/entry.ts": entry },
    [memberQuery(0, { file: "src/target.ts", source: target, owner: "C", name: "ping" })],
  );
  const result = response.results[0];
  assert.equal(result.assertion, "no-confirmed-use");
  assert.equal(result.status, "partial");
  assert.equal(result.reasonCode, "virtual-dispatch");
});
