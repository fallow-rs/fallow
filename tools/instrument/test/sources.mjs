// Inputs of the comparison with `oxc-coverage-instrument`: ES modules,
// CommonJS, scripts, JSX, TypeScript and TSX.

export const sources = [
  {
    name: "esm.mjs",
    text: `import fs from "node:fs";
export const read = (path) => fs.readFileSync(path, "utf8");
export default function size(path) {
  return read(path).length;
}
`,
  },
  {
    name: "commonjs.cjs",
    text: `"use strict";
const path = require("node:path");
module.exports = function name(file) {
  if (!file) return;
  return path.basename(file);
};
`,
  },
  {
    name: "script.js",
    text: `#!/usr/bin/env node
var total = 0;
for (var i = 0; i < 3; i++) { total += i; }
label: while (true) { break label; }
do { total--; } while (total > 0);
`,
  },
  {
    name: "branches.js",
    text: `function pick(a, b = 2) {
  if (a > b) { return "a"; } else if (a === b) { return "same"; }
  switch (a) { case 1: return "one"; case 2: break; default: return "none"; }
  return a ? b : a || b && a;
}
const defaults = (options) => { options.x ??= 1; options.y ||= 2; return options; };
`,
  },
  {
    name: "optional-chain.js",
    text: `const city = (user) => user?.address?.city ?? "none";
const call = (user) => user?.getName?.(user?.id);
[1, 2].map((value) => value * 2).filter(Boolean);
`,
  },
  {
    name: "classes.js",
    text: `class Store extends Map {
  static #count = 0;
  #items = [];
  constructor() { super(); Store.#count++; }
  get size() { return this.#items.length; }
  set first(value) { this.#items[0] = value; }
  static { this.ready = true; }
  add = (item) => { this.#items.push(item); };
  render() { return this.#items.join(); }
}
`,
  },
  {
    name: "async.js",
    text: `async function load(urls) {
  for await (const url of urls) { await fetch(url); }
  try { return await Promise.all(urls); } catch { return []; } finally { done(); }
}
function* ids() { let id = 0; while (id < 3) yield id++; }
async function* pages() { yield* ids(); }
const later = () => new Promise((resolve) => setTimeout(resolve, 1));
`,
  },
  {
    name: "pragmas.js",
    text: `/* istanbul ignore next */
function skipped() { return 1; }
/* istanbul ignore if */
if (globalThis.debug) { skipped(); }
/* v8 ignore start */
function hidden() {}
/* v8 ignore stop */
/* istanbul ignore unknown */
const kept = () => 2;
`,
  },
  {
    name: "ignored-file.js",
    text: `/* istanbul ignore file */
export const value = () => 1;
`,
  },
  {
    name: "unicode.js",
    text: `const naam = "caf\u00e9 \u{1f600}"; const label = () => \`\${naam} \u2028\`;\r\nif (naam) { label(); }\r\n`,
  },
  {
    name: "component.jsx",
    text: `import { useState } from "react";
export function Counter({ start = 0, ...rest }) {
  const [count, setCount] = useState(start);
  return <button {...rest} onClick={() => setCount(count + 1)}>{count > 0 && <b>{count}</b>}</button>;
}
`,
  },
  {
    name: "types.ts",
    typescript: true,
    text: `import type { User } from "./user";
import { Role, type Permission } from "./role";
interface Named { name: string }
export enum Level { Low = 1, High }
export namespace Text { export const trim = (value: string) => value.trim(); }
export function label<T extends Named>(value: T, role?: Role): string {
  return role ? \`\${value.name}: \${role as unknown as string}\` : value.name!;
}
export abstract class Base { constructor(protected readonly user: User) {} abstract run(): void }
`,
  },
  {
    name: "decorators.ts",
    typescript: true,
    text: `import { Injectable, Inject } from "./container";
import { Clock } from "./clock";
@Injectable()
export class Service {
  @Inject() name: string | null = null;
  constructor(private readonly clock: Clock) {}
  now(): number { return this.clock.now(); }
}
`,
  },
  {
    name: "view.tsx",
    typescript: true,
    text: `type Props<T> = { items: T[]; render: (item: T) => JSX.Element };
export const List = <T,>({ items, render }: Props<T>) => (
  <ul>{items.length ? items.map((item) => <li>{render(item)}</li>) : null}</ul>
);
`,
  },
];

// The map of a file `original.ts` for the first two lines of each source.
const inputSourceMap = JSON.stringify({
  version: 3,
  file: "generated.js",
  sources: ["original.ts"],
  sourcesContent: ["// original\n"],
  names: [],
  mappings: "AACA,SAAS,KAAK;AAEd,OAAO",
});

export const optionSets = {
  none: () => undefined,
  "all outputs": ({ typescript }) => ({
    sourceMap: true,
    reportLogic: true,
    nameCallbackArguments: true,
    ifConsequentLocation: true,
    ignoreClassMethods: ["render"],
    stripTypescript: typescript === true,
  }),
  "istanbul profile": ({ typescript }) => ({
    compat: "istanbul",
    coverageVariable: "__custom__",
    trackOptionalChainBranches: false,
    sourceMap: true,
    stripTypescript: typescript === true,
  }),
  "decorators and input source map": () => ({
    sourceMap: true,
    inputSourceMap,
    composeOutputSourceMap: false,
    stripTypescript: true,
    experimentalDecorators: true,
    emitDecoratorMetadata: true,
    strictNullChecks: false,
  }),
  "composed input source map": () => ({
    sourceMap: true,
    inputSourceMap,
    composeInputSourceMap: true,
    stripTypescript: true,
  }),
  "function counters only": ({ typescript }) => ({
    counters: "functions",
    nameCallbackArguments: true,
    stripTypescript: typescript === true,
  }),
  "external coverage map": ({ typescript }) => ({
    coverageMapStorage: "external",
    sourceMap: true,
    stripTypescript: typescript === true,
  }),
  "function counters with external coverage map": ({ typescript }) => ({
    counters: "functions",
    coverageMapStorage: "external",
    nameCallbackArguments: true,
    stripTypescript: typescript === true,
  }),
};
